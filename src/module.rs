//! Runs build modules: core wasm modules that see the project only through
//! the `trug` runtime context, which checks every call against the module's
//! grants and records what it observed. See `docs/wasm-modules.md` §3.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::arithmetic_side_effects
)]

use terrarium_core::Filesystem;

use std::collections::BTreeMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use musli::en::{MapEncoder, SequenceEncoder};
use musli::{Encode, Encoder};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use wasmtime::{
    Caller, Config, Engine, ExternType, FuncType, Linker, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, Trap, ValType,
};

/// The host ABI version.
pub const ABI: Abi = Abi::new(1, 2);

/// The ABI that added the `include` import; a module importing it must declare at least this.
pub const INCLUDE_ABI: Abi = Abi::new(1, 1);

/// The ABI that added the `style` import; a module importing it must declare at least this.
pub const STYLE_ABI: Abi = Abi::new(1, 2);

/// A module ABI version, `major.minor` (`docs/wasm-modules.md` §3).
///
/// A minor bump is additive, so a host loads a module built for the same
/// major and an equal or older minor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Abi {
    pub major: u16,
    pub minor: u16,
}

impl Abi {
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }

    /// The `trug_abi` export's value: `(major << 16) | minor`.
    pub const fn encode(self) -> i32 {
        ((self.major as u32) << 16 | self.minor as u32) as i32
    }

    pub const fn decode(value: i32) -> Self {
        let value = value as u32;
        Self::new((value >> 16) as u16, value as u16)
    }

    /// Parses `major.minor`, as metadata writes it.
    pub fn parse(text: &str) -> Option<Self> {
        let (major, minor) = text.split_once('.')?;
        let number = |part: &str| {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        Some(Self::new(number(major)?, number(minor)?))
    }

    /// Checks that `host` can load a module built for `self`, else says
    /// why not and which side to update.
    pub fn check(self, host: Abi) -> Result<(), String> {
        let built = format!("built for module ABI {self}, but this trug speaks ABI {host}");
        if self.major < host.major {
            Err(format!(
                "{built}; the module is older, rebuild it against the current trug-module"
            ))
        } else if self.major > host.major || self.minor > host.minor {
            Err(format!("{built}; the module is newer, upgrade trug"))
        } else {
            Ok(())
        }
    }
}

impl fmt::Display for Abi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

const DENIED: i64 = -1;
const NOT_FOUND: i64 = -2;
const INVALID_PATH: i64 = -3;
const QUOTA: i64 = -4;

const MEMORY: usize = 256 * 1024 * 1024;
const QUOTA_BYTES: u64 = 64 * 1024 * 1024;
const TABLES: u32 = 4;
const TABLE_ELEMENTS: usize = 100_000;
const TEXT_BYTES: u64 = 4 * 1024 * 1024;
/// What a call counts against the text quota besides its text, since the host keeps a record
/// of each however short the text is.
const CALL_BYTES: u64 = 64;

/// The context imports, with their signatures as `params->results` (`i` i32, `I` i64).
const IMPORTS: &[(&str, &str)] = &[
    ("read", "ii->I"),
    ("list", "ii->I"),
    ("stat", "ii->I"),
    ("env", "ii->I"),
    ("write", "iiii->i"),
    ("include", "iiii->i"),
    ("style", "ii->i"),
    ("log", "iii->"),
    ("fail", "ii->"),
    ("last_error", "->I"),
];

const EXPORTS: &[(&str, &str)] = &[
    ("trug_abi", "->i"),
    ("trug_alloc", "i->i"),
    ("trug_run", "ii->i"),
];

#[derive(Debug)]
pub enum Error {
    Engine(String),
    Io(PathBuf, io::Error),
    Grant(String),
    /// The module could not be loaded or does not have the shape trug runs.
    Load {
        module: String,
        message: String,
    },
    /// The run trapped, ran out of fuel or memory, or broke a context rule.
    Trap {
        module: String,
        message: String,
    },
    /// `trug_run` returned non-zero, with the message from `fail`.
    Failed {
        module: String,
        message: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Engine(message) => write!(f, "wasm engine: {message}"),
            Error::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Error::Grant(message) => f.write_str(message),
            Error::Load { module, message } => write!(f, "module {module}: {message}"),
            Error::Trap { module, message } => write!(f, "module {module} trapped: {message}"),
            Error::Failed { module, message } => write!(f, "module {module} failed: {message}"),
        }
    }
}

impl std::error::Error for Error {}

/// Per-run limits; quotas are on the context, not on wasm itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub fuel: u64,
    pub memory: usize,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub write_files: usize,
    /// The elements each table may hold.
    pub table_elements: usize,
    /// The bytes of `log` and `fail` messages and of the paths and names calls are given.
    pub text_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: 20_000_000_000,
            memory: MEMORY,
            read_bytes: QUOTA_BYTES,
            write_bytes: QUOTA_BYTES,
            write_files: 1000,
            table_elements: TABLE_ELEMENTS,
            text_bytes: TEXT_BYTES,
        }
    }
}

/// What a module may observe: read globs relative to the root and environment variable names.
#[derive(Debug, Clone, Default)]
pub struct Grants {
    pub read: Vec<String>,
    pub env: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode)]
#[serde(rename_all = "lowercase")]
#[musli(name_all = "snake_case")]
pub enum Kind {
    File,
    Dir,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Encode)]
pub struct Stat {
    pub kind: Kind,
    pub len: u64,
}

/// What `trug_run` gets, as JSON.
#[derive(Encode)]
pub struct Input<'a> {
    pub config: ModuleConfig<'a>,
    /// The app's root package, `null` for a build without a Rust app.
    pub package: Option<&'a Package>,
    pub release: bool,
    /// The `[[module]]` entry's `dir` inside dist, `/`-separated; `.` by default (ABI 1.2).
    pub dir: &'a str,
    /// The crates of the app's dependency graph that the entry's `pkg:` grants name or that
    /// have a `[package.metadata.trug]` table, by normalized name (ABI 1.2).
    pub packages: &'a BTreeMap<String, Dependency>,
}

/// A crate of the app's dependency graph, as module input.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Encode)]
pub struct Dependency {
    pub version: String,
    /// Its `[package.metadata.trug]` table, `null` without one.
    pub metadata: JsonValue,
}

/// A JSON value from `cargo metadata`, encoded as itself.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct JsonValue(pub serde_json::Value);

impl<M> Encode<M> for JsonValue {
    type Encode = Self;

    fn encode<E>(&self, encoder: E) -> Result<(), E::Error>
    where
        E: Encoder<Mode = M>,
    {
        encode_json(&self.0, encoder)
    }

    fn as_encode(&self) -> &Self::Encode {
        self
    }
}

struct JsonRef<'a>(&'a serde_json::Value);

impl<M> Encode<M> for JsonRef<'_> {
    type Encode = Self;

    fn encode<E>(&self, encoder: E) -> Result<(), E::Error>
    where
        E: Encoder<Mode = M>,
    {
        encode_json(self.0, encoder)
    }

    fn as_encode(&self) -> &Self::Encode {
        self
    }
}

fn encode_json<E: Encoder>(value: &serde_json::Value, encoder: E) -> Result<(), E::Error> {
    match value {
        serde_json::Value::Null => encoder.encode_none(),
        serde_json::Value::Bool(b) => encoder.encode_bool(*b),
        serde_json::Value::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(n), _, _) => encoder.encode_i64(n),
            (_, Some(n), _) => encoder.encode_u64(n),
            (_, _, Some(f)) if f.is_finite() => encoder.encode_f64(f),
            _ => encoder.encode_none(),
        },
        serde_json::Value::String(s) => encoder.encode_string(s),
        serde_json::Value::Array(items) => {
            let mut seq = encoder.encode_sequence(items.len())?;
            for item in items {
                seq.push(JsonRef(item))?;
            }
            seq.finish_sequence()
        }
        serde_json::Value::Object(map) => {
            let mut out = encoder.encode_map(map.len())?;
            for (key, value) in map {
                out.insert_entry(key.as_str(), JsonRef(value))?;
            }
            out.finish_map()
        }
    }
}

impl Input<'_> {
    pub fn to_vec(&self) -> Vec<u8> {
        musli::json::to_vec(self).unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Encode)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub repository: Option<String>,
}

/// A `[[module]]` entry's `config` table, encoded as a JSON object;
/// datetimes become strings and non-finite floats `null`.
pub struct ModuleConfig<'a>(pub &'a toml::Table);

impl<M> Encode<M> for ModuleConfig<'_> {
    type Encode = Self;

    fn encode<E>(&self, encoder: E) -> Result<(), E::Error>
    where
        E: Encoder<Mode = M>,
    {
        encode_table(self.0, encoder)
    }

    fn as_encode(&self) -> &Self::Encode {
        self
    }
}

struct TomlValue<'a>(&'a toml::Value);

impl<M> Encode<M> for TomlValue<'_> {
    type Encode = Self;

    fn encode<E>(&self, encoder: E) -> Result<(), E::Error>
    where
        E: Encoder<Mode = M>,
    {
        match self.0 {
            toml::Value::String(s) => encoder.encode_string(s),
            toml::Value::Integer(n) => encoder.encode_i64(*n),
            toml::Value::Float(f) if f.is_finite() => encoder.encode_f64(*f),
            toml::Value::Float(_) => encoder.encode_none(),
            toml::Value::Boolean(b) => encoder.encode_bool(*b),
            toml::Value::Datetime(d) => encoder.encode_string(&d.to_string()),
            toml::Value::Array(items) => {
                let mut seq = encoder.encode_sequence(items.len())?;
                for item in items {
                    seq.push(TomlValue(item))?;
                }
                seq.finish_sequence()
            }
            toml::Value::Table(table) => encode_table(table, encoder),
        }
    }

    fn as_encode(&self) -> &Self::Encode {
        self
    }
}

fn encode_table<E: Encoder>(table: &toml::Table, encoder: E) -> Result<(), E::Error> {
    let mut map = encoder.encode_map(table.len())?;
    for (key, value) in table {
        map.insert_entry(key.as_str(), TomlValue(value))?;
    }
    map.finish_map()
}

/// The answer a context call got, as the output cache replays it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    Sha256(String),
    Stat(Stat),
    Error(i64),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "call", rename_all = "lowercase")]
pub enum Observation {
    Read { path: String, answer: Answer },
    List { path: String, answer: Answer },
    Stat { path: String, answer: Answer },
    Env { name: String, answer: Answer },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warning,
}

/// Everything a successful run produced.
#[derive(Debug, Default)]
pub struct Outcome {
    /// What `write` added, relative to the module's `dir` in dist.
    pub files: BTreeMap<String, Vec<u8>>,
    /// What `include` added, relative to the include dir the app's build reads.
    pub includes: BTreeMap<String, Vec<u8>>,
    /// What `style` sent: Rust items for the app's generated style module (ABI 1.2).
    pub style: Option<String>,
    pub trace: Vec<Observation>,
    pub logs: Vec<(Level, String)>,
    /// Every denied call, in call order; [`Sandbox::reportable`] picks what a build reports.
    pub denied: Vec<Denial>,
}

/// The key of a `[[module]]` entry a grant goes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrantKind {
    Read,
    Env,
}

/// A call the sandbox denied. Displays as its message, with the grant to add if one would help.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Denial {
    /// The guest path the call named; `None` for an environment variable.
    pub path: Option<String>,
    pub message: String,
    /// The grant that would allow the call; `None` when none would, or when `message`
    /// already names it.
    pub grant: Option<GrantKind>,
}

impl fmt::Display for Denial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        match self.grant {
            Some(GrantKind::Read) => {
                f.write_str("; grant it with `read = [...]` in its [[module]]")
            }
            Some(GrantKind::Env) => f.write_str("; grant it with `env = [...]` in its [[module]]"),
            None => Ok(()),
        }
    }
}

/// Why a context call failed: the code and message the guest gets, and the grant that would
/// allow the call when it was denied for want of one.
struct Refused {
    code: i64,
    message: String,
    grant: Option<GrantKind>,
}

impl Refused {
    fn new(code: i64, message: String) -> Self {
        Self {
            code,
            message,
            grant: None,
        }
    }

    fn ungranted(grant: GrantKind, message: String) -> Self {
        Self {
            code: DENIED,
            message,
            grant: Some(grant),
        }
    }
}

type EnvLookup = dyn Fn(&str) -> Option<String> + Send + Sync;

struct ReadGrant {
    /// The literal leading components, `/`-joined.
    prefix: String,
    depth: usize,
    wild: bool,
    recursive: bool,
}

/// The read grants of one place a module may read: its root, or a package's directory.
#[derive(Default)]
struct Scope {
    /// Where the scope's paths resolve, canonical; `None` for a `pkg:` package the app's
    /// dependency graph doesn't hold, whose paths then read as not found.
    dir: Option<PathBuf>,
    read: GlobSet,
    grants: Vec<ReadGrant>,
}

impl Scope {
    fn file_granted(&self, rel: &str) -> bool {
        !rel.is_empty() && self.read.is_match(rel)
    }

    /// A directory is granted when some read grant could match a path under it.
    fn dir_granted(&self, rel: &str) -> bool {
        if rel.is_empty() {
            return !self.grants.is_empty();
        }
        let depth = rel.split('/').count();
        self.grants.iter().any(|g| {
            let ancestor = g
                .prefix
                .strip_prefix(rel)
                .is_some_and(|rest| rest.starts_with('/') || (rest.is_empty() && g.wild));
            let under = g.wild
                && (g.prefix.is_empty()
                    || rel
                        .strip_prefix(g.prefix.as_str())
                        .is_some_and(|rest| rest.starts_with('/')))
                && (g.recursive || depth < g.depth);
            ancestor || under
        })
    }

    fn granted(&self, rel: &str, want: Want) -> bool {
        match want {
            Want::File => self.file_granted(rel),
            Want::Dir => self.dir_granted(rel),
            Want::Any => self.file_granted(rel) || self.dir_granted(rel),
        }
    }
}

/// The scheme of guest paths inside a package of the app's dependency graph:
/// `pkg:<crate>/<path>`.
pub const PKG: &str = "pkg:";

/// A guest path split into its package (for `pkg:<crate>/...`, normalized) and the
/// normalized path inside it, `""` for its top.
fn split_guest(path: &str) -> Option<(Option<String>, String)> {
    let Some(rest) = path.strip_prefix(PKG) else {
        return parse_path(path).map(|rel| (None, rel));
    };
    let (name, rel) = rest.split_once('/').unwrap_or((rest, ""));
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let rel = if rel.is_empty() {
        String::new()
    } else {
        parse_path(rel).filter(|rel| !rel.is_empty())?
    };
    Some((Some(crate::packages::normalize(name)), rel))
}

/// The guest path of `rel` in package `package`, or in the root.
fn join_guest(package: Option<&str>, rel: &str) -> String {
    match (package, rel.is_empty()) {
        (None, _) => rel.to_owned(),
        (Some(name), true) => format!("{PKG}{name}"),
        (Some(name), false) => format!("{PKG}{name}/{rel}"),
    }
}

fn scope(patterns: &[&str]) -> Result<Scope, Error> {
    let mut set = GlobSetBuilder::new();
    let mut grants = Vec::new();
    for pattern in patterns {
        let glob = GlobBuilder::new(pattern)
            .literal_separator(true)
            .build()
            .map_err(|e| Error::Grant(format!("read grant {pattern:?}: {e}")))?;
        set.add(glob);
        grants.push(read_grant(pattern));
    }
    let read = set
        .build()
        .map_err(|e| Error::Grant(format!("read grants: {e}")))?;
    Ok(Scope {
        dir: None,
        read,
        grants,
    })
}

/// The project a module runs against: its root, grants, forbidden paths and limits.
pub struct Sandbox {
    fs: Filesystem,
    root: PathBuf,
    /// Grants on paths under the root.
    main: Scope,
    /// Grants on `pkg:<crate>/...` paths, by normalized crate name.
    packages: BTreeMap<String, Scope>,
    env: Vec<String>,
    forbidden: Vec<PathBuf>,
    limits: Limits,
    lookup: Box<EnvLookup>,
}

impl Sandbox {
    /// `root` is the module's root: the directory of `Trug.toml`, or its
    /// `[[module]] root`. A `Trug.lock` there is never readable. A grant
    /// `pkg:<crate>/<glob>` is on a package of the app's dependency graph, whose
    /// directory [`Sandbox::with_packages`] gives.
    pub fn new(fs: &Filesystem, root: &Path, grants: &Grants) -> Result<Self, Error> {
        let root = fs
            .canonicalize(root)
            .map_err(|e| Error::Io(root.to_owned(), e))?;
        let mut main = Vec::new();
        let mut packages: BTreeMap<String, Vec<&str>> = BTreeMap::new();
        for pattern in &grants.read {
            let invalid = || {
                Error::Grant(format!(
                    "read grant {pattern:?} must be a relative `/`-separated glob without `..`, \
                     or `pkg:<crate>/<glob>`"
                ))
            };
            match split_guest(pattern).ok_or_else(invalid)? {
                (None, _) => main.push(pattern.as_str()),
                (Some(name), rel) if !rel.is_empty() => {
                    let glob = pattern
                        .strip_prefix(PKG)
                        .and_then(|rest| rest.split_once('/'))
                        .map(|(_, glob)| glob)
                        .ok_or_else(invalid)?;
                    packages.entry(name).or_default().push(glob);
                }
                (Some(_), _) => return Err(invalid()),
            }
        }
        let mut main = scope(&main)?;
        main.dir = Some(root.clone());
        let packages = packages
            .into_iter()
            .map(|(name, patterns)| Ok((name, scope(&patterns)?)))
            .collect::<Result<_, Error>>()?;
        let mut sandbox = Self {
            fs: fs.clone(),
            forbidden: Vec::new(),
            root,
            main,
            packages,
            env: grants.env.clone(),
            limits: Limits::default(),
            lookup: Box::new(|name| std::env::var(name).ok()),
        };
        let lock = sandbox.root.join("Trug.lock");
        sandbox.forbid(&lock);
        Ok(sandbox)
    }

    /// The crates `pkg:` grants name, normalized.
    pub fn granted_packages(&self) -> impl Iterator<Item = &str> {
        self.packages.keys().map(String::as_str)
    }

    /// Where each granted `pkg:` crate lives, by normalized name; a granted crate left out
    /// (not in the app's dependency graph) reads as not found.
    pub fn with_packages(mut self, dirs: &BTreeMap<String, PathBuf>) -> Self {
        let fs = &self.fs;
        for (name, scope) in &mut self.packages {
            scope.dir = dirs
                .get(name)
                .map(|dir| fs.canonicalize(dir).unwrap_or_else(|_| dir.clone()));
        }
        self
    }

    /// Makes `path` and everything under it unreadable, whatever the grants say.
    pub fn forbid(&mut self, path: &Path) {
        let fs = &self.fs;
        let path = fs
            .canonicalize(path)
            .or_else(|_| std::path::absolute(path))
            .unwrap_or_else(|_| path.to_owned());
        self.forbidden.push(path);
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Replaces how granted environment variables are looked up (the process environment).
    pub fn with_env_lookup(
        mut self,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.lookup = Box::new(lookup);
        self
    }

    /// The module's root, canonical.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where a guest path is on disk, if it names a place a scope resolves: the root's, or
    /// a package's the dependency graph holds.
    pub fn absolute(&self, guest: &str) -> Option<PathBuf> {
        let (package, rel) = split_guest(guest)?;
        let scope = match &package {
            None => &self.main,
            Some(name) => self.packages.get(name)?,
        };
        let dir = scope.dir.as_ref()?;
        Some(if rel.is_empty() {
            dir.clone()
        } else {
            dir.join(rel)
        })
    }

    /// The denials worth telling the user about, as text, in call order: all but
    /// those of paths which don't exist, where a grant would not change what the module
    /// gets. Asked when reporting, since a path can appear after a run was cached.
    pub fn reportable(&self, denied: &[Denial]) -> Vec<String> {
        denied
            .iter()
            .filter(|d| !d.path.as_deref().is_some_and(|path| self.missing(path)))
            .map(Denial::to_string)
            .collect()
    }

    /// Whether nothing is at a guest path. False when that can't be told, such as for a
    /// package without a grant, whose directory the sandbox doesn't know.
    fn missing(&self, guest: &str) -> bool {
        let Some((package, rel)) = split_guest(guest) else {
            return false;
        };
        let scope = match &package {
            None => Some(&self.main),
            Some(name) => self.packages.get(name),
        };
        scope.is_some_and(|scope| {
            scope
                .dir
                .as_ref()
                .is_none_or(|dir| matches!(self.fs.try_exists(dir.join(&rel)), Ok(false)))
        })
    }

    /// The literal leading path of each read grant, absolute (`<root>/docs` for
    /// `docs/**/*.md`, the package's directory joined for a `pkg:` grant), for watching
    /// where new matches appear. A `pkg:` grant on a package the graph lacks has none.
    pub fn grant_dirs(&self) -> Vec<PathBuf> {
        let scopes = std::iter::once(&self.main).chain(self.packages.values());
        scopes
            .filter_map(|scope| Some((scope.dir.as_ref()?, scope)))
            .flat_map(|(dir, scope)| {
                scope.grants.iter().map(move |g| {
                    if g.prefix.is_empty() {
                        dir.clone()
                    } else {
                        dir.join(&g.prefix)
                    }
                })
            })
            .collect()
    }

    /// Repeats each observation of a run against the file system and
    /// environment as the context would answer it now; true when every
    /// answer is the same.
    pub fn replay(&self, trace: &[Observation]) -> bool {
        let mut read_bytes = 0u64;
        trace.iter().all(|observation| match observation {
            Observation::Read { path, answer } => {
                let left = self.limits.read_bytes.saturating_sub(read_bytes);
                let now = match read_file(self, path, left) {
                    Ok(bytes) => {
                        read_bytes = read_bytes.saturating_add(bytes.len() as u64);
                        Answer::Sha256(sha256(&bytes))
                    }
                    Err(refused) => Answer::Error(refused.code),
                };
                now == *answer
            }
            Observation::List { path, answer } => {
                let now = match list_dir(self, path) {
                    Ok(bytes) => Answer::Sha256(sha256(&bytes)),
                    Err(refused) => Answer::Error(refused.code),
                };
                now == *answer
            }
            Observation::Stat { path, answer } => {
                let now = match stat_path(self, path) {
                    Ok(stat) => Answer::Stat(stat),
                    Err(refused) => Answer::Error(refused.code),
                };
                now == *answer
            }
            Observation::Env { name, answer } => {
                let now = match env_var(self, name) {
                    Ok(value) => Answer::Sha256(sha256(value.as_bytes())),
                    Err(refused) => Answer::Error(refused.code),
                };
                now == *answer
            }
        })
    }

    /// Whether an absolute path is one no grant makes readable.
    fn forbidden(&self, path: &Path) -> bool {
        self.forbidden.iter().any(|f| path.starts_with(f))
    }

    /// Whether a normalized guest path is granted.
    fn granted(&self, guest: &str, want: Want) -> bool {
        match split_guest(guest) {
            Some((None, rel)) => self.main.granted(&rel, want),
            Some((Some(name), rel)) => self
                .packages
                .get(&name)
                .is_some_and(|scope| scope.granted(&rel, want)),
            None => false,
        }
    }

    /// Resolves a guest path for a read-like call to its normalized form and where it is.
    fn resolve(&self, raw: &str, want: Want) -> Result<(String, PathBuf), Refused> {
        let fs = &self.fs;
        let Some((package, rel)) = split_guest(raw) else {
            return Err(Refused::new(
                INVALID_PATH,
                format!(
                    "invalid path {raw:?}: must be relative and `/`-separated, without `..`, \
                     or `pkg:<crate>/<path>`"
                ),
            ));
        };
        let guest = join_guest(package.as_deref(), &rel);
        let scope = match &package {
            None => &self.main,
            Some(name) => match self.packages.get(name) {
                Some(scope) => scope,
                None => {
                    return Err(Refused::new(
                        DENIED,
                        format!(
                            "{raw:?} is not covered by a read grant; \
                             add one like `read = [\"{PKG}{name}/...\"]`"
                        ),
                    ));
                }
            },
        };
        let never = || Refused::new(DENIED, format!("{raw:?} is never readable by modules"));
        if !scope.granted(&rel, want) {
            if scope
                .dir
                .as_ref()
                .is_some_and(|dir| self.forbidden(&dir.join(&rel)))
            {
                return Err(never());
            }
            return Err(Refused::ungranted(
                GrantKind::Read,
                format!("{raw:?} is not covered by a read grant"),
            ));
        }
        let Some(dir) = &scope.dir else {
            let name = package.as_deref().unwrap_or_default();
            return Err(Refused::new(
                NOT_FOUND,
                format!("{raw:?}: the app's dependency graph has no package {name}"),
            ));
        };
        let path = if rel.is_empty() {
            dir.clone()
        } else {
            dir.join(&rel)
        };
        let canonical = match fs.canonicalize(&path) {
            Ok(path) => path,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(Refused::new(NOT_FOUND, format!("{raw:?} does not exist")));
            }
            Err(e) => return Err(Refused::new(NOT_FOUND, format!("{raw:?}: {e}"))),
        };
        let Ok(inside) = canonical.strip_prefix(dir) else {
            let place = match &package {
                None => "the project root".to_owned(),
                Some(name) => format!("package {name}"),
            };
            return Err(Refused::new(
                DENIED,
                format!("{raw:?} leads outside {place}"),
            ));
        };
        if self.forbidden(&canonical) {
            return Err(never());
        }
        let Some(inside) = relative_string(inside) else {
            return Err(Refused::new(
                INVALID_PATH,
                format!("{raw:?} resolves to a non-UTF-8 path"),
            ));
        };
        if inside != rel && !scope.granted(&inside, want) {
            return Err(Refused::ungranted(
                GrantKind::Read,
                format!("{raw:?} links to {inside:?}, which no read grant covers"),
            ));
        }
        Ok((guest, canonical))
    }
}

#[derive(Clone, Copy)]
enum Want {
    File,
    Dir,
    Any,
}

fn read_grant(pattern: &str) -> ReadGrant {
    let parts: Vec<&str> = pattern.split('/').collect();
    let literal = parts
        .iter()
        .take_while(|p| !p.contains(['*', '?', '[', '{', '\\']))
        .copied()
        .collect::<Vec<_>>();
    ReadGrant {
        wild: literal.len() < parts.len(),
        prefix: literal.join("/"),
        depth: parts.len(),
        // Splitting at `/` also splits `{**/*.md,*.txt}`, into `{**` and `*.md,*.txt}`.
        recursive: parts.iter().any(|p| p.contains("**")),
    }
}

/// A guest path as a normalized relative path, `""` for the root.
fn parse_path(path: &str) -> Option<String> {
    if path.is_empty() || path == "." {
        return Some(String::new());
    }
    if path.starts_with('/') || path.contains(['\\', '\0', ':']) {
        return None;
    }
    if path
        .split('/')
        .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return None;
    }
    Some(path.to_owned())
}

fn relative_string(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for component in path.components() {
        parts.push(component.as_os_str().to_str()?);
    }
    Some(parts.join("/"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// A compiled module that passed the shape checks.
pub struct Loaded {
    name: String,
    module: Module,
    sha256: String,
    declared: Option<Abi>,
    /// Whether it imports `include`, which needs [`INCLUDE_ABI`].
    includes: bool,
    /// Whether it imports `style`, which needs [`STYLE_ABI`].
    styles: bool,
}

impl Loaded {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The ABI the module's metadata declares, which its `trug_abi` export
    /// must then equal.
    pub fn declared(mut self, abi: Abi) -> Self {
        self.declared = Some(abi);
        self
    }

    /// The sha256 of the wasm, hex.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// The wasm engine and the `trug` context linker, shared by every run.
pub struct Runtime {
    engine: Engine,
    linker: Linker<State>,
    cache: Option<(Filesystem, PathBuf)>,
}

impl Runtime {
    /// Compiled code is cached in `cache` (`$TRUG_CACHE_DIR/modules/compiled`) when given.
    pub fn new(cache: Option<(Filesystem, PathBuf)>) -> Result<Self, Error> {
        let mut config = Config::new();
        config.consume_fuel(true);
        let engine = Engine::new(&config).map_err(|e| Error::Engine(e.to_string()))?;
        let linker = linker(&engine).map_err(|e| Error::Engine(e.to_string()))?;
        Ok(Self {
            engine,
            linker,
            cache,
        })
    }

    /// Compiles `wasm` (or takes it from the cache) and checks its shape.
    pub fn load(&self, name: &str, wasm: &[u8]) -> Result<Loaded, Error> {
        let load = |message: String| Error::Load {
            module: name.to_owned(),
            message,
        };
        match wasm.get(..8) {
            Some(b"\0asm\x01\0\0\0") => {}
            Some([0, b'a', b's', b'm', ..]) => {
                return Err(load(
                    "is a wasm component; trug runs core modules only".into(),
                ));
            }
            _ => return Err(load("is not a wasm module".into())),
        }
        let sha256 = sha256(wasm);
        let module = match self.cached(&sha256) {
            Some(module) => module,
            None => {
                let module = Module::new(&self.engine, wasm).map_err(|e| load(format!("{e:#}")))?;
                self.store_cached(&sha256, &module);
                module
            }
        };
        check_shape(&module).map_err(load)?;
        let includes = module
            .imports()
            .any(|i| i.module() == "trug" && i.name() == "include");
        let styles = module
            .imports()
            .any(|i| i.module() == "trug" && i.name() == "style");
        Ok(Loaded {
            name: name.to_owned(),
            module,
            sha256,
            declared: None,
            includes,
            styles,
        })
    }

    fn cache_path(&self, sha256: &str) -> Option<(&Filesystem, PathBuf)> {
        let (fs, dir) = self.cache.as_ref()?;
        Some((fs, dir.join(format!("{sha256}.cwasm"))))
    }

    fn cached(&self, sha256: &str) -> Option<Module> {
        let (fs, path) = self.cache_path(sha256)?;
        let bytes = fs.read(path).ok()?;
        // SAFETY: the file is one `store_cached` wrote with `Module::serialize`
        // into trug's own cache; wasmtime rejects one from another engine or version.
        unsafe { Module::deserialize(&self.engine, bytes) }.ok()
    }

    /// Best effort: a cache that cannot be written only costs a recompile.
    fn store_cached(&self, sha256: &str, module: &Module) {
        let (Some((fs, path)), Ok(bytes)) = (self.cache_path(sha256), module.serialize()) else {
            return;
        };
        let Some(dir) = path.parent() else {
            return;
        };
        if fs.create_dir_all(dir).is_err() {
            return;
        }
        let tmp = dir.join(format!("{sha256}.{}.tmp", std::process::id()));
        if fs.write(&tmp, bytes).is_err() || fs.rename(&tmp, &path).is_err() {
            let _ = fs.remove_file(&tmp);
        }
    }

    /// Runs the module with `input` (the input JSON) against `sandbox`.
    pub fn run(
        &self,
        loaded: &Loaded,
        sandbox: &Arc<Sandbox>,
        input: &[u8],
    ) -> Result<Outcome, Error> {
        self.run_traced(loaded, sandbox, input)
            .map_err(|(error, _)| error)
    }

    /// As [`Runtime::run`], but a failed run also returns what it observed before it failed,
    /// for `trug serve` to watch.
    pub fn run_traced(
        &self,
        loaded: &Loaded,
        sandbox: &Arc<Sandbox>,
        input: &[u8],
    ) -> Result<Outcome, (Error, Vec<Observation>)> {
        let limits = sandbox.limits;
        let state = State {
            sandbox: sandbox.clone(),
            limits: StoreLimitsBuilder::new()
                .memory_size(limits.memory)
                .table_elements(limits.table_elements)
                .instances(1)
                .trap_on_grow_failure(true)
                .build(),
            outcome: Outcome::default(),
            read_bytes: 0,
            write_bytes: 0,
            text_bytes: 0,
            last_error: None,
            failure: None,
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|state| &mut state.limits);
        let result = self.call(loaded, &mut store, limits.fuel, input);
        let state = store.into_data();
        match result {
            Ok(0) => Ok(state.outcome),
            Ok(code) => Err((
                Error::Failed {
                    module: loaded.name.clone(),
                    message: state
                        .failure
                        .unwrap_or_else(|| format!("returned {code} without a message")),
                },
                state.outcome.trace,
            )),
            Err(error) => Err((error, state.outcome.trace)),
        }
    }

    /// Instantiates the module in `store` and calls `trug_run`, returning its code.
    fn call(
        &self,
        loaded: &Loaded,
        store: &mut Store<State>,
        fuel: u64,
        input: &[u8],
    ) -> Result<i32, Error> {
        let trap = |e: wasmtime::Error| Error::Trap {
            module: loaded.name.clone(),
            message: trap_message(&e),
        };
        store.set_fuel(fuel).map_err(trap)?;
        let instance = self
            .linker
            .instantiate(&mut *store, &loaded.module)
            .map_err(trap)?;
        let abi = instance
            .get_typed_func::<(), i32>(&mut *store, "trug_abi")
            .and_then(|f| f.call(&mut *store, ()))
            .map_err(trap)?;
        let abi = Abi::decode(abi);
        let mismatch = |message: String| Error::Load {
            module: loaded.name.clone(),
            message,
        };
        if let Some(declared) = loaded.declared
            && declared != abi
        {
            return Err(mismatch(format!(
                "exports module ABI {abi} from `trug_abi`, but its metadata declares ABI {declared}"
            )));
        }
        abi.check(ABI).map_err(mismatch)?;
        if loaded.includes && abi < INCLUDE_ABI {
            return Err(mismatch(format!(
                "imports `trug::include`, added in module ABI {INCLUDE_ABI}, but declares ABI {abi}; \
                 declare abi = \"{INCLUDE_ABI}\" or newer"
            )));
        }
        if loaded.styles && abi < STYLE_ABI {
            return Err(mismatch(format!(
                "imports `trug::style`, added in module ABI {STYLE_ABI}, but declares ABI {abi}; \
                 declare abi = \"{STYLE_ABI}\" or newer"
            )));
        }
        let len = i32::try_from(input.len()).map_err(|_| Error::Trap {
            module: loaded.name.clone(),
            message: "input too large".into(),
        })?;
        let ptr = instance
            .get_typed_func::<i32, i32>(&mut *store, "trug_alloc")
            .and_then(|f| f.call(&mut *store, len))
            .map_err(trap)?;
        let memory = instance
            .get_memory(&mut *store, "memory")
            .ok_or_else(|| wasmtime::Error::msg("no memory export"))
            .map_err(trap)?;
        memory
            .write(&mut *store, ptr as u32 as usize, input)
            .map_err(|e| trap(e.into()))?;
        instance
            .get_typed_func::<(i32, i32), i32>(&mut *store, "trug_run")
            .and_then(|f| f.call(&mut *store, (ptr, len)))
            .map_err(trap)
    }
}

fn trap_message(error: &wasmtime::Error) -> String {
    match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => "out of fuel: the run took too long".into(),
        _ => format!("{error:#}"),
    }
}

fn signature(ty: &FuncType) -> String {
    let letter = |t: ValType| match t {
        ValType::I32 => 'i',
        ValType::I64 => 'I',
        _ => '?',
    };
    let mut out: String = ty.params().map(letter).collect();
    out.push_str("->");
    out.extend(ty.results().map(letter));
    out
}

fn check_shape(module: &Module) -> Result<(), String> {
    let required = module.resources_required();
    // The memory limit is on each memory.
    if required.num_memories > 1 {
        return Err(format!(
            "defines {} memories; a module may have one",
            required.num_memories
        ));
    }
    if required.num_tables > TABLES {
        return Err(format!(
            "defines {} tables; a module may have at most {TABLES}",
            required.num_tables
        ));
    }
    for import in module.imports() {
        let name = format!("{}::{}", import.module(), import.name());
        let known = IMPORTS
            .iter()
            .find(|(n, _)| import.module() == "trug" && *n == import.name());
        let Some((_, want)) = known else {
            return Err(format!("imports unknown function `{name}`"));
        };
        match import.ty() {
            ExternType::Func(ty) if signature(&ty) == *want => {}
            _ => return Err(format!("imports `{name}` with the wrong type")),
        }
    }
    match module.get_export("memory") {
        Some(ExternType::Memory(_)) => {}
        _ => return Err("does not export `memory`".into()),
    }
    for (name, want) in EXPORTS {
        match module.get_export(name) {
            Some(ExternType::Func(ty)) if signature(&ty) == *want => {}
            Some(_) => return Err(format!("exports `{name}` with the wrong type")),
            None => return Err(format!("does not export `{name}`")),
        }
    }
    Ok(())
}

struct State {
    sandbox: Arc<Sandbox>,
    limits: StoreLimits,
    outcome: Outcome,
    read_bytes: u64,
    write_bytes: u64,
    text_bytes: u64,
    last_error: Option<String>,
    failure: Option<String>,
}

impl State {
    fn error(&mut self, code: i64, message: String) -> i64 {
        self.last_error = Some(message);
        code
    }

    /// Counts a call with `len` bytes of text against the text quota, or says that it is
    /// used up.
    fn charge(&mut self, len: i32) -> Result<(), String> {
        let limit = self.sandbox.limits.text_bytes;
        let total = self
            .text_bytes
            .saturating_add(CALL_BYTES)
            .saturating_add(u64::from(len as u32));
        if total > limit {
            return Err(format!(
                "the module's messages and the paths of its calls exceed the quota of {limit} bytes"
            ));
        }
        self.text_bytes = total;
        Ok(())
    }

    /// [`State::error`] for a call that reads `path`, or an environment variable without
    /// one, which also records a denial.
    fn refuse(&mut self, path: Option<&str>, refused: Refused) -> i64 {
        let Refused {
            code,
            message,
            grant,
        } = refused;
        if code == DENIED {
            self.outcome.denied.push(Denial {
                path: path.map(str::to_owned),
                message: message.clone(),
                grant,
            });
        }
        self.error(code, message)
    }
}

fn memory(caller: &mut Caller<'_, State>) -> wasmtime::Result<Memory> {
    caller
        .get_export("memory")
        .and_then(|e| e.into_memory())
        .ok_or_else(|| wasmtime::Error::msg("no memory export"))
}

fn guest_bytes(caller: &mut Caller<'_, State>, ptr: i32, len: i32) -> wasmtime::Result<Vec<u8>> {
    let memory = memory(caller)?;
    let start = ptr as u32 as usize;
    let end = start
        .checked_add(len as u32 as usize)
        .ok_or_else(|| wasmtime::Error::msg("guest buffer out of bounds"))?;
    memory
        .data(&*caller)
        .get(start..end)
        .map(<[u8]>::to_vec)
        .ok_or_else(|| wasmtime::Error::msg("guest buffer out of bounds"))
}

fn guest_str(caller: &mut Caller<'_, State>, ptr: i32, len: i32) -> wasmtime::Result<String> {
    let bytes = guest_bytes(caller, ptr, len)?;
    Ok(String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into()))
}

/// The path or name a call is given; `None`, with the error set, when it exceeds the text
/// quota. Such a call is not in the trace: its answer follows from the calls before it.
fn guest_path(
    caller: &mut Caller<'_, State>,
    ptr: i32,
    len: i32,
) -> wasmtime::Result<Option<String>> {
    let state = caller.data_mut();
    if let Err(message) = state.charge(len) {
        state.error(QUOTA, message);
        return Ok(None);
    }
    guest_str(caller, ptr, len).map(Some)
}

/// The message of `log` or `fail`, which return nothing: exceeding the text quota ends the run.
fn guest_message(caller: &mut Caller<'_, State>, ptr: i32, len: i32) -> wasmtime::Result<String> {
    caller
        .data_mut()
        .charge(len)
        .map_err(wasmtime::Error::msg)?;
    guest_str(caller, ptr, len)
}

/// Copies `data` into a buffer from `trug_alloc` and returns `ptr << 32 | len`.
fn give(caller: &mut Caller<'_, State>, data: &[u8]) -> wasmtime::Result<i64> {
    if data.is_empty() {
        return Ok(0);
    }
    let Ok(len) = i32::try_from(data.len()) else {
        let state = caller.data_mut();
        return Ok(state.error(QUOTA, "reply too large".into()));
    };
    let alloc = caller
        .get_export("trug_alloc")
        .and_then(|e| e.into_func())
        .ok_or_else(|| wasmtime::Error::msg("no trug_alloc export"))?
        .typed::<i32, i32>(&*caller)?;
    let ptr = alloc.call(&mut *caller, len)?;
    if ptr < 0 {
        return Err(wasmtime::Error::msg(
            "trug_alloc returned a pointer above 2 GiB",
        ));
    }
    memory(caller)?.write(&mut *caller, ptr as usize, data)?;
    Ok((i64::from(ptr) << 32) | i64::from(len))
}

fn kind(meta: &terrarium_core::Metadata) -> Kind {
    if meta.is_file() {
        Kind::File
    } else if meta.is_dir() {
        Kind::Dir
    } else {
        Kind::Other
    }
}

/// The bytes of a granted file, if no more than `left` bytes of read quota remain.
fn read_file(sandbox: &Sandbox, raw: &str, left: u64) -> Result<Vec<u8>, Refused> {
    let fs = &sandbox.fs;
    let (_, path) = sandbox.resolve(raw, Want::File)?;
    let meta = fs
        .metadata(&path)
        .map_err(|e| Refused::new(NOT_FOUND, format!("reading {raw:?}: {e}")))?;
    // Opening a named pipe waits for a writer, which may never come.
    if !meta.is_file() {
        return Err(Refused::new(
            INVALID_PATH,
            format!("{raw:?} is not a regular file"),
        ));
    }
    if meta.len() > left {
        return Err(Refused::new(
            QUOTA,
            format!("reading {raw:?} exceeds the read quota"),
        ));
    }
    let bytes = fs
        .read(&path)
        .map_err(|e| Refused::new(NOT_FOUND, format!("reading {raw:?}: {e}")))?;
    if bytes.len() as u64 > left {
        return Err(Refused::new(
            QUOTA,
            format!("reading {raw:?} exceeds the read quota"),
        ));
    }
    Ok(bytes)
}

fn read(caller: &mut Caller<'_, State>, raw: &str) -> wasmtime::Result<i64> {
    let sandbox = caller.data().sandbox.clone();
    let left = sandbox
        .limits
        .read_bytes
        .saturating_sub(caller.data().read_bytes);
    let result = read_file(&sandbox, raw, left);
    let state = caller.data_mut();
    match result {
        Ok(bytes) => {
            state.read_bytes = state.read_bytes.saturating_add(bytes.len() as u64);
            state.outcome.trace.push(Observation::Read {
                path: raw.to_owned(),
                answer: Answer::Sha256(sha256(&bytes)),
            });
            give(caller, &bytes)
        }
        Err(refused) => {
            state.outcome.trace.push(Observation::Read {
                path: raw.to_owned(),
                answer: Answer::Error(refused.code),
            });
            Ok(state.refuse(Some(raw), refused))
        }
    }
}

#[derive(Encode)]
struct ListEntry {
    name: String,
    kind: Kind,
}

/// The JSON entry list of a granted directory.
fn list_dir(sandbox: &Sandbox, raw: &str) -> Result<Vec<u8>, Refused> {
    let fs = &sandbox.fs;
    let (rel, path) = sandbox.resolve(raw, Want::Dir)?;
    let io = |e: io::Error| Refused::new(NOT_FOUND, format!("listing {raw:?}: {e}"));
    if !fs.is_dir(&path) {
        return Err(Refused::new(
            INVALID_PATH,
            format!("{raw:?} is not a directory"),
        ));
    }
    let mut entries = Vec::new();
    for entry in fs.read_dir(&path).map_err(io)? {
        let entry = entry.map_err(io)?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let child = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        let full = path.join(&name);
        // Compared where a link leads, as opening it would be.
        let linked = entry.file_type().is_ok_and(|t| t.is_symlink());
        if sandbox.forbidden(&full)
            || linked
                && fs
                    .canonicalize(&full)
                    .is_ok_and(|to| sandbox.forbidden(&to))
        {
            continue;
        }
        let kind = fs.metadata(&full).map(|m| kind(&m)).unwrap_or(Kind::Other);
        let want = if kind == Kind::Dir {
            Want::Dir
        } else {
            Want::File
        };
        if !sandbox.granted(&child, want) {
            continue;
        }
        entries.push(ListEntry { name, kind });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    musli::json::to_vec(&entries).map_err(|e| Refused::new(INVALID_PATH, e.to_string()))
}

fn list(caller: &mut Caller<'_, State>, raw: &str) -> wasmtime::Result<i64> {
    let sandbox = caller.data().sandbox.clone();
    let result = list_dir(&sandbox, raw);
    let state = caller.data_mut();
    let answer = match &result {
        Ok(bytes) => Answer::Sha256(sha256(bytes)),
        Err(refused) => Answer::Error(refused.code),
    };
    state.outcome.trace.push(Observation::List {
        path: raw.to_owned(),
        answer,
    });
    match result {
        Ok(bytes) => give(caller, &bytes),
        Err(refused) => Ok(state.refuse(Some(raw), refused)),
    }
}

fn stat_path(sandbox: &Sandbox, raw: &str) -> Result<Stat, Refused> {
    let fs = &sandbox.fs;
    let (rel, path) = sandbox.resolve(raw, Want::Any)?;
    let meta = fs
        .metadata(&path)
        .map_err(|e| Refused::new(NOT_FOUND, format!("stat {raw:?}: {e}")))?;
    let want = if meta.is_dir() { Want::Dir } else { Want::File };
    if !sandbox.granted(&rel, want) {
        return Err(Refused::ungranted(
            GrantKind::Read,
            format!("{raw:?} is not covered by a read grant"),
        ));
    }
    Ok(Stat {
        kind: kind(&meta),
        len: meta.len(),
    })
}

fn stat(caller: &mut Caller<'_, State>, raw: &str) -> wasmtime::Result<i64> {
    let sandbox = caller.data().sandbox.clone();
    let result = stat_path(&sandbox, raw);
    let state = caller.data_mut();
    state.outcome.trace.push(Observation::Stat {
        path: raw.to_owned(),
        answer: match &result {
            Ok(stat) => Answer::Stat(*stat),
            Err(refused) => Answer::Error(refused.code),
        },
    });
    match result {
        Ok(stat) => {
            let bytes = musli::json::to_vec(&stat).map_err(wasmtime::Error::msg)?;
            give(caller, &bytes)
        }
        Err(refused) => Ok(state.refuse(Some(raw), refused)),
    }
}

fn env_var(sandbox: &Sandbox, name: &str) -> Result<String, Refused> {
    if !sandbox.env.iter().any(|n| n == name) {
        return Err(Refused::ungranted(
            GrantKind::Env,
            format!("${name} is not covered by an env grant"),
        ));
    }
    (sandbox.lookup)(name).ok_or_else(|| Refused::new(NOT_FOUND, format!("${name} is not set")))
}

fn env(caller: &mut Caller<'_, State>, name: &str) -> wasmtime::Result<i64> {
    let sandbox = caller.data().sandbox.clone();
    let result = env_var(&sandbox, name);
    let state = caller.data_mut();
    state.outcome.trace.push(Observation::Env {
        name: name.to_owned(),
        answer: match &result {
            Ok(value) => Answer::Sha256(sha256(value.as_bytes())),
            Err(refused) => Answer::Error(refused.code),
        },
    });
    match result {
        Ok(value) => give(caller, value.as_bytes()),
        Err(refused) => Ok(state.refuse(None, refused)),
    }
}

/// Which output set `write` or `include` adds to.
#[derive(Clone, Copy)]
enum Set {
    Dist,
    Include,
}

/// Adds a file to the `write` or `include` set; both share the write quotas.
fn write(
    caller: &mut Caller<'_, State>,
    set: Set,
    raw: &str,
    data: Vec<u8>,
) -> wasmtime::Result<i32> {
    let state = caller.data_mut();
    let limits = state.sandbox.limits;
    let (call, inside) = match set {
        Set::Dist => ("wrote", "dist"),
        Set::Include => ("included", "the include dir"),
    };
    let fail = |state: &mut State, code: i64, message: String| -> i32 {
        state.error(code, message);
        code as i32
    };
    let Some(rel) = parse_path(raw).filter(|p| !p.is_empty()) else {
        return Ok(fail(
            state,
            INVALID_PATH,
            format!("invalid output path {raw:?}: must be a relative path inside {inside}"),
        ));
    };
    let files = match set {
        Set::Dist => &state.outcome.files,
        Set::Include => &state.outcome.includes,
    };
    if files.contains_key(&rel) {
        return Err(wasmtime::Error::msg(format!("{call} {rel:?} twice")));
    }
    let count = state
        .outcome
        .files
        .len()
        .saturating_add(state.outcome.includes.len());
    if count >= limits.write_files {
        return Ok(fail(
            state,
            QUOTA,
            format!(
                "writing {raw:?} exceeds the quota of {} files",
                limits.write_files
            ),
        ));
    }
    let total = state.write_bytes.saturating_add(data.len() as u64);
    if total > limits.write_bytes {
        return Ok(fail(
            state,
            QUOTA,
            format!("writing {raw:?} exceeds the write quota"),
        ));
    }
    state.write_bytes = total;
    match set {
        Set::Dist => state.outcome.files.insert(rel, data),
        Set::Include => state.outcome.includes.insert(rel, data),
    };
    Ok(0)
}

/// Sets the run's style section (ABI 1.2): once per run, sharing the write quotas.
fn style(caller: &mut Caller<'_, State>, data: Vec<u8>) -> wasmtime::Result<i32> {
    let state = caller.data_mut();
    let limits = state.sandbox.limits;
    let fail = |state: &mut State, code: i64, message: String| -> i32 {
        state.error(code, message);
        code as i32
    };
    if state.outcome.style.is_some() {
        return Ok(fail(
            state,
            INVALID_PATH,
            "a module sends one style section per run".into(),
        ));
    }
    let Ok(source) = String::from_utf8(data) else {
        return Ok(fail(
            state,
            INVALID_PATH,
            "the style section is not UTF-8".into(),
        ));
    };
    let total = state.write_bytes.saturating_add(source.len() as u64);
    if total > limits.write_bytes {
        return Ok(fail(
            state,
            QUOTA,
            "the style section exceeds the write quota".into(),
        ));
    }
    state.write_bytes = total;
    state.outcome.style = Some(source);
    Ok(0)
}

fn linker(engine: &Engine) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::new(engine);
    linker.func_wrap(
        "trug",
        "read",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| {
            let Some(path) = guest_path(&mut caller, ptr, len)? else {
                return Ok(QUOTA);
            };
            read(&mut caller, &path)
        },
    )?;
    linker.func_wrap(
        "trug",
        "list",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| {
            let Some(path) = guest_path(&mut caller, ptr, len)? else {
                return Ok(QUOTA);
            };
            list(&mut caller, &path)
        },
    )?;
    linker.func_wrap(
        "trug",
        "stat",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| {
            let Some(path) = guest_path(&mut caller, ptr, len)? else {
                return Ok(QUOTA);
            };
            stat(&mut caller, &path)
        },
    )?;
    linker.func_wrap(
        "trug",
        "env",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| {
            let Some(name) = guest_path(&mut caller, ptr, len)? else {
                return Ok(QUOTA);
            };
            env(&mut caller, &name)
        },
    )?;
    linker.func_wrap(
        "trug",
        "write",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32, data: i32, data_len: i32| {
            let Some(path) = guest_path(&mut caller, ptr, len)? else {
                return Ok(QUOTA as i32);
            };
            let data = guest_bytes(&mut caller, data, data_len)?;
            write(&mut caller, Set::Dist, &path, data)
        },
    )?;
    linker.func_wrap(
        "trug",
        "include",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32, data: i32, data_len: i32| {
            let Some(path) = guest_path(&mut caller, ptr, len)? else {
                return Ok(QUOTA as i32);
            };
            let data = guest_bytes(&mut caller, data, data_len)?;
            write(&mut caller, Set::Include, &path, data)
        },
    )?;
    linker.func_wrap(
        "trug",
        "style",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| {
            let data = guest_bytes(&mut caller, ptr, len)?;
            style(&mut caller, data)
        },
    )?;
    linker.func_wrap(
        "trug",
        "log",
        |mut caller: Caller<'_, State>, level: i32, ptr: i32, len: i32| {
            let message = guest_message(&mut caller, ptr, len)?;
            let level = if level == 0 {
                Level::Info
            } else {
                Level::Warning
            };
            caller.data_mut().outcome.logs.push((level, message));
            Ok(())
        },
    )?;
    linker.func_wrap(
        "trug",
        "fail",
        |mut caller: Caller<'_, State>, ptr: i32, len: i32| {
            let message = guest_message(&mut caller, ptr, len)?;
            caller.data_mut().failure = Some(message);
            Ok(())
        },
    )?;
    linker.func_wrap(
        "trug",
        "last_error",
        |mut caller: Caller<'_, State>| match caller.data().last_error.clone() {
            Some(message) => give(&mut caller, message.as_bytes()),
            None => Ok(NOT_FOUND),
        },
    )?;
    Ok(linker)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects
)]
mod tests;
