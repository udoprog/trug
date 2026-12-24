//! `Trug.toml`: what to build and where it goes.
//!
//! A trunk project's `Trunk.toml` is read too, when there is no `Trug.toml`: see [`read`].

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::DeserializeOwned;

use terrarium_core::Filesystem;

use crate::inputs::normalize;

pub const FILE_NAME: &str = "Trug.toml";

/// trunk's config file, read in place of a missing `Trug.toml` with a warning.
pub const TRUNK_FILE_NAME: &str = "Trunk.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub trug: Trug,
    #[serde(default)]
    pub build: Build,
    #[serde(default)]
    pub serve: Serve,
    #[serde(default)]
    pub watch: Watch,
    #[serde(default)]
    pub style: Style,
    #[serde(default)]
    pub hooks: Vec<Hook>,
    #[serde(default)]
    pub proxy: Vec<Proxy>,
    /// `[[module]]`: wasm modules whose output goes into dist.
    #[serde(default, rename = "module")]
    pub modules: Vec<Module>,
}

/// `[trug]`: what the project needs of trug itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trug {
    /// A cargo version requirement the running trug must meet, such as `">=0.3"`. Checked
    /// before anything else in the file; see [`check_version`].
    pub version: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    /// The index.html to build, relative to `Trug.toml`.
    pub target: Option<PathBuf>,
    /// The output directory, relative to `Trug.toml`; `dist` beside the target by default.
    pub dist: Option<PathBuf>,
    /// Run `wasm-opt -Oz` on `--release` builds; true by default.
    pub wasm_opt: Option<bool>,
    /// A path inside dist, such as `404.html`, that gets a copy of the built index.html: the
    /// page static hosts like GitHub Pages serve for unknown paths.
    pub not_found: Option<PathBuf>,
}

/// `[style]`: what trug derives from the app's stylesheets.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Style {
    /// Generate the app's class constants: `true` for `src/style.rs`, or a path relative to
    /// the app's package directory.
    pub classes: Option<Classes>,
    /// Stripped from each constant's name; an app class without it is an error.
    pub prefix: Option<String>,
    /// The most bytes each compiled `rel="scss"` stylesheet may be, without its source map.
    pub budget: Option<u64>,
    /// Drop the rules of libraries with a class module for classes no reached code writes.
    #[serde(default)]
    pub prune: bool,
    /// Patterns (`*` matches any run of characters) of the app's classes that something else
    /// writes, such as a dependency's markup: they get no constant, need no prefix, and are
    /// never dead in `trug check`.
    #[serde(default)]
    pub foreign: Vec<String>,
    /// Patterns of classes the app builds at runtime (`"app-tone-*"`): never dead in
    /// `trug check`.
    #[serde(default)]
    pub dynamic: Vec<String>,
    /// Patterns of words a class-position literal writes that are no class, though the prefix
    /// and the word is one (`"button"` beside `.app-button`).
    #[serde(default)]
    pub unprefixed: Vec<String>,
    /// Patterns of custom properties (`"--popover-*"`) something else sets, such as a
    /// dependency's JavaScript: never undefined in `trug check`.
    #[serde(default)]
    pub properties: Vec<String>,
    /// Files or directories, relative to the project root, that `trug check` also reads for
    /// the classes the app writes.
    #[serde(default)]
    pub sources: Vec<PathBuf>,
    /// Crates whose library sources `trug check` also reads.
    #[serde(default)]
    pub crates: Vec<String>,
}

impl Style {
    /// The generated file relative to the app's package directory, when it is on.
    pub fn classes_path(&self) -> Option<&Path> {
        match &self.classes {
            None | Some(Classes::On(false)) => None,
            Some(Classes::On(true)) => Some(Path::new(crate::classes::DEFAULT_PATH)),
            Some(Classes::Path(path)) => Some(path),
        }
    }
}

/// `[style] classes`: on or off, or the path to write.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(untagged, expecting = "true, false or a path such as \"src/style.rs\"")]
pub enum Classes {
    On(bool),
    Path(PathBuf),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Serve {
    /// Addresses to listen on; `127.0.0.1` by default.
    pub addresses: Option<Vec<String>>,
    pub port: Option<u16>,
    /// Headers added to every response.
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    /// Host names trug answers to, beside `localhost`, `*.localhost` and IP addresses:
    /// `example.com`, or `*.example.com` for any name below it.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// Paths to watch, relative to `Trug.toml`; its directory by default.
    pub watch: Option<Vec<PathBuf>>,
    /// Glob patterns, relative to `Trug.toml`, of paths whose changes are ignored.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Whether changes git's ignore files ignore are ignored too, unless a step reads them;
    /// true by default.
    pub gitignore: Option<bool>,
    /// Quiet time before a rebuild starts, in milliseconds; 200 by default.
    pub debounce_ms: Option<u64>,
}

/// A `[[proxy]]` entry; see `manual/reference/serve.md` §Proxies.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawProxy")]
pub struct Proxy {
    /// Backend URL: `http`, `https`, `ws` or `wss`. A WebSocket upgrade is proxied as one
    /// whatever the scheme; `ws` and `wss` mean the same as `http` and `https`.
    pub backend: String,
    /// The prefix trug serves, replaced by the backend's path; the backend's path by default.
    pub path: Option<String>,
    /// Prefixes trug serves that are forwarded as they are, below the backend's path. Not
    /// with `path`.
    pub paths: Vec<String>,
    /// Follow backend redirects instead of handing them to the browser.
    pub follow_redirects: bool,
    /// Rewrite the `Origin` header of requests from pages trug serves to the backend's origin.
    pub change_origin: bool,
}

impl Proxy {
    /// A proxy to `backend` mounted at its own path.
    pub fn new(backend: impl Into<String>) -> Self {
        Self {
            backend: backend.into(),
            path: None,
            paths: Vec::new(),
            follow_redirects: false,
            change_origin: false,
        }
    }
}

/// `[[proxy]]` as written, with the keys that were removed so they can be named in the error.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProxy {
    backend: String,
    path: Option<String>,
    #[serde(default)]
    paths: Vec<String>,
    #[serde(default)]
    follow_redirects: bool,
    #[serde(default)]
    change_origin: bool,
    ws: Option<toml::Value>,
    rewrite: Option<toml::Value>,
    no_redirect: Option<toml::Value>,
}

impl TryFrom<RawProxy> for Proxy {
    type Error = String;

    fn try_from(raw: RawProxy) -> Result<Self, String> {
        if raw.ws.is_some() {
            return Err(
                "`ws` was removed: WebSocket upgrades are proxied by any entry, so \
                 delete it"
                    .into(),
            );
        }
        if raw.rewrite.is_some() {
            return Err(
                "`rewrite` was renamed to `path`; delete it where it equals the \
                 backend's path, which is the default"
                    .into(),
            );
        }
        match raw.no_redirect {
            None => {}
            Some(toml::Value::Boolean(false)) => {
                return Err(
                    "`no_redirect = false` is now `follow_redirects = true`: redirects go to \
                     the browser unless it is set"
                        .into(),
                );
            }
            Some(_) => {
                return Err(
                    "`no_redirect` was removed: redirects go to the browser by default, so \
                     delete it"
                        .into(),
                );
            }
        }
        if raw.path.is_some() && !raw.paths.is_empty() {
            return Err("`path` and `paths` cannot both be set".into());
        }
        for path in raw.path.iter().chain(&raw.paths) {
            if !path.starts_with('/') {
                return Err(format!("proxy path `{path}` must start with `/`"));
            }
        }
        Ok(Self {
            backend: raw.backend,
            path: raw.path,
            paths: raw.paths,
            follow_redirects: raw.follow_redirects,
            change_origin: raw.change_origin,
        })
    }
}

/// A `[[module]]` entry; see `docs/wasm-modules.md` §4.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Module {
    /// The module crate's package name.
    pub package: String,
    /// A cargo version requirement, resolved against crates.io.
    pub version: Option<String>,
    /// The module crate's directory, relative to `Trug.toml`.
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub build: ModuleBuild,
    /// The output directory inside dist; `.` by default.
    pub dir: Option<PathBuf>,
    /// The directory the module's guest paths and read grants are relative
    /// to, itself relative to `Trug.toml`'s directory; `.` by default.
    pub root: Option<PathBuf>,
    /// Read grants: globs relative to `root`.
    #[serde(default)]
    pub read: Vec<String>,
    /// Environment variables the module may read.
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub limits: ModuleLimits,
    /// Passed to the module as JSON, unread by trug.
    #[serde(default)]
    pub config: toml::Table,
}

/// Where a module's wasm comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuild {
    /// The package's prebuilt wasm when it is from a registry or git, else built from source.
    #[default]
    Auto,
    Source,
    Prebuilt,
}

/// Overrides of a module's default run limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleLimits {
    pub fuel: Option<u64>,
    pub memory: Option<usize>,
    pub read_bytes: Option<u64>,
    pub write_bytes: Option<u64>,
    pub write_files: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    PreBuild,
}

/// A `[[hooks]]` entry.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawHook")]
pub struct Hook {
    pub stage: Stage,
    /// The program, from `command` as a string or the first item of `command` as a list.
    pub command: String,
    /// Its arguments: `command_arguments`, or the rest of `command` as a list.
    pub command_arguments: Vec<String>,
    /// Globs, relative to `Trug.toml`, of the files the hook reads. With them the hook runs
    /// only when one of those files changed, appeared or went away, or an output is missing;
    /// without them it runs on every build.
    pub inputs: Option<Vec<String>>,
    /// Paths, relative to `Trug.toml`, the hook writes outside dist: never watched, never
    /// taken as its inputs, and the hook runs again when one is missing.
    pub outputs: Vec<PathBuf>,
}

impl Hook {
    /// Whether the hook says what it reads, so it can be skipped when that is unchanged.
    pub fn declared(&self) -> bool {
        self.inputs.is_some()
    }
}

/// `[[hooks]] command`: a program name, or the program and its arguments.
#[derive(Clone, Debug, Deserialize)]
#[serde(
    untagged,
    expecting = "a program name, or a list of the program and its arguments"
)]
enum CommandLine {
    Program(String),
    Line(Vec<String>),
}

/// A `[[hooks]]` entry as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHook {
    stage: Stage,
    command: CommandLine,
    command_arguments: Option<Vec<String>>,
    inputs: Option<Vec<String>>,
    #[serde(default)]
    outputs: Vec<PathBuf>,
}

impl TryFrom<RawHook> for Hook {
    type Error = String;

    fn try_from(raw: RawHook) -> Result<Self, Self::Error> {
        let (command, command_arguments) = match (raw.command, raw.command_arguments) {
            (CommandLine::Program(program), arguments) => (program, arguments.unwrap_or_default()),
            (CommandLine::Line(_), Some(_)) => {
                return Err(
                    "`command_arguments` goes with `command` as a string; put the arguments in \
                     the `command` list instead"
                        .to_owned(),
                );
            }
            (CommandLine::Line(line), None) => {
                let mut line = line.into_iter();
                let Some(program) = line.next() else {
                    return Err("`command` is an empty list".to_owned());
                };
                (program, line.collect())
            }
        };
        Ok(Hook {
            stage: raw.stage,
            command,
            command_arguments,
            inputs: raw.inputs,
            outputs: raw.outputs,
        })
    }
}

#[derive(Debug)]
pub enum Error {
    Io(PathBuf, std::io::Error),
    Parse(PathBuf, ParseError),
}

/// Why a config file's text was rejected.
#[derive(Debug)]
pub enum ParseError {
    Toml(toml::de::Error),
    /// `[trug] version` that this trug does not meet, or that is not a version requirement.
    Version(String),
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::Toml(error) => error.fmt(f),
            ParseError::Version(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for ParseError {}

impl From<toml::de::Error> for ParseError {
    fn from(error: toml::de::Error) -> Self {
        ParseError::Toml(error)
    }
}

/// The running trug's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Checks a `[trug] version` requirement against the `running` version of trug.
pub fn check_version(required: &str, running: &str) -> Result<(), String> {
    let req = semver::VersionReq::parse(required)
        .map_err(|e| format!("[trug] version = \"{required}\": {e}"))?;
    let version = semver::Version::parse(running).map_err(|e| format!("trug {running}: {e}"))?;
    if req.matches(&version) {
        return Ok(());
    }
    Err(format!(
        "this project needs trug {required} ([trug] version), but this is trug {running}; \
         upgrade it with `trug update`"
    ))
}

/// Checks `[trug] version` in `text` before the rest is deserialized, so that a file using
/// keys a newer trug added says which trug it needs instead of naming an unknown key. Text
/// that is not TOML, or a `version` that is not a string, is left to the full parse.
fn check_required(text: &str) -> Result<(), ParseError> {
    let Ok(table) = toml::from_str::<toml::Table>(text) else {
        return Ok(());
    };
    if let Some(toml::Value::Table(trug)) = table.get("trug")
        && let Some(toml::Value::String(required)) = trug.get("version")
    {
        check_version(required, VERSION).map_err(ParseError::Version)?;
    }
    Ok(())
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Error::Parse(path, error) => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for Error {}

impl Config {
    /// Parses a `Trug.toml`: any key trug does not know is an error. `[trug] version` is
    /// checked first.
    pub fn parse(text: &str) -> Result<Self, ParseError> {
        check_required(text)?;
        Ok(toml::from_str(text)?)
    }

    /// Parses a `Trunk.toml`: the keys and tables trug does not support, and `[[hooks]]` with a
    /// stage it does not run, are left out rather than errors. Returns them too, by their
    /// paths (such as `build.public_url` or `hooks[1]`). The keys it supports mean what they
    /// do in a `Trug.toml`.
    pub fn parse_trunk(text: &str) -> Result<(Self, Vec<String>), ParseError> {
        check_required(text)?;
        let mut table: toml::Table = toml::from_str(text)?;
        let mut skipped = Vec::new();
        retain_known(&mut table, "", keys::<Config>(), &mut skipped);
        for (name, known) in [
            ("trug", keys::<Trug>()),
            ("build", keys::<Build>()),
            ("serve", keys::<Serve>()),
            ("watch", keys::<Watch>()),
            ("style", keys::<Style>()),
        ] {
            if let Some(toml::Value::Table(inner)) = table.get_mut(name) {
                retain_known(inner, name, known, &mut skipped);
            }
        }
        for (name, known) in [
            ("hooks", keys::<Hook>()),
            ("proxy", keys::<Proxy>()),
            ("module", keys::<Module>()),
        ] {
            let Some(toml::Value::Array(items)) = table.get_mut(name) else {
                continue;
            };
            let mut kept = Vec::with_capacity(items.len());
            for (index, mut item) in std::mem::take(items).into_iter().enumerate() {
                let path = format!("{name}[{index}]");
                if name == "hooks"
                    && let Some(stage @ toml::Value::String(text)) = item.get("stage")
                    && Stage::deserialize(stage.clone()).is_err()
                {
                    skipped.push(format!("{path} (stage `{text}`)"));
                    continue;
                }
                if let toml::Value::Table(inner) = &mut item {
                    if name == "proxy" {
                        trunk_proxy(inner);
                    }
                    retain_known(inner, &path, known, &mut skipped);
                    if let Some(toml::Value::Table(limits)) = inner.get_mut("limits") {
                        retain_known(
                            limits,
                            &format!("{path}.limits"),
                            keys::<ModuleLimits>(),
                            &mut skipped,
                        );
                    }
                }
                kept.push(item);
            }
            *items = kept;
        }
        let config = toml::Value::Table(table).try_into()?;
        Ok((config, skipped))
    }

    /// Loads a `Trug.toml`, strictly as [`Config::parse`] does whatever the file is called.
    pub fn load(fs: &Filesystem, path: &Path) -> Result<Self, Error> {
        let text = fs
            .read_to_string(path)
            .map_err(|e| Error::Io(path.to_owned(), e))?;
        Self::parse(&text).map_err(|e| Error::Parse(path.to_owned(), e))
    }
}

/// A config file as [`read`] found it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub config: Config,
    /// The file it came from; `None` for the default configuration.
    pub path: Option<PathBuf>,
    /// What the user should hear about it: a `Trunk.toml` read or ignored, and the keys a
    /// `Trunk.toml` has that trug left out.
    pub warnings: Vec<String>,
}

/// Whether `path` is named like trunk's config file, and so is read as [`Config::parse_trunk`]
/// does.
pub fn is_trunk(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name == std::ffi::OsStr::new(TRUNK_FILE_NAME))
}

/// The files [`read`] may read for `path` and `default`: `path`, and with `default` the
/// `Trunk.toml` beside it. All of them are worth watching, existing or not.
pub fn candidates(path: &Path, default: bool) -> Vec<PathBuf> {
    let mut files = vec![path.to_owned()];
    if default && !is_trunk(path) {
        files.push(path.with_file_name(TRUNK_FILE_NAME));
    }
    files
}

/// Reads the configuration at `path`.
///
/// With `default` (no `-c`), `path` is where `Trug.toml` is looked for: without it a
/// `Trunk.toml` beside it is read instead, and without either the configuration is the
/// default. Without `default` the file at `path` must exist.
///
/// A file named `Trunk.toml` is read as [`Config::parse_trunk`] does, with a warning to rename
/// it and one per key left out; any other file as [`Config::parse`] does.
pub fn read(fs: &Filesystem, path: &Path, default: bool) -> Result<Loaded, Error> {
    let mut warnings = Vec::new();
    let file = if default && !fs.exists(path) {
        let trunk = path.with_file_name(TRUNK_FILE_NAME);
        if is_trunk(path) || !fs.exists(&trunk) {
            return Ok(Loaded::default());
        }
        trunk
    } else {
        if default && !is_trunk(path) {
            let trunk = path.with_file_name(TRUNK_FILE_NAME);
            if fs.exists(&trunk) {
                warnings.push(format!(
                    "ignoring {}: {} is used instead",
                    shown(&trunk),
                    shown(path)
                ));
            }
        }
        path.to_owned()
    };
    let text = fs
        .read_to_string(&file)
        .map_err(|e| Error::Io(file.clone(), e))?;
    let config = if is_trunk(&file) {
        let shown = shown(&file);
        warnings.push(format!(
            "reading trunk's {shown}; rename it to {FILE_NAME} to silence this warning"
        ));
        let (config, skipped) =
            Config::parse_trunk(&text).map_err(|e| Error::Parse(file.clone(), e))?;
        warnings.extend(
            skipped
                .into_iter()
                .map(|key| format!("{shown}: `{key}` is not supported by trug; ignored")),
        );
        config
    } else {
        Config::parse(&text).map_err(|e| Error::Parse(file.clone(), e))?
    };
    Ok(Loaded {
        config,
        path: Some(file),
        warnings,
    })
}

/// `path` relative to the current directory when below it, for messages.
fn shown(path: &Path) -> String {
    let relative = std::env::current_dir()
        .ok()
        .and_then(|cwd| path.strip_prefix(cwd).ok().map(Path::to_owned));
    relative.as_deref().unwrap_or(path).display().to_string()
}

/// Translates a `Trunk.toml` `[[proxy]]` to trug's keys: trunk's `rewrite` is trug's `path`,
/// `ws` is implied by a WebSocket upgrade, and `no_redirect` is the default, which `false` turns
/// off.
fn trunk_proxy(table: &mut toml::Table) {
    table.remove("ws");
    if let Some(toml::Value::Boolean(false)) = table.remove("no_redirect") {
        table.insert("follow_redirects".to_owned(), true.into());
    }
    if let Some(rewrite) = table.remove("rewrite") {
        table.insert("path".to_owned(), rewrite);
    }
}

/// Removes the keys of `table` not in `known`, adding their paths below `prefix` to `skipped`.
fn retain_known(table: &mut toml::Table, prefix: &str, known: &[&str], skipped: &mut Vec<String>) {
    table.retain(|key, _| {
        let keep = known.contains(&key);
        if !keep {
            skipped.push(if prefix.is_empty() {
                key.to_owned()
            } else {
                format!("{prefix}.{key}")
            });
        }
        keep
    });
}

/// The keys the table `T` deserializes from, as serde names them; empty for a type that is
/// not a struct.
fn keys<T: DeserializeOwned>() -> &'static [&'static str] {
    let mut fields: &'static [&'static str] = &[];
    let _ = T::deserialize(Keys(&mut fields));
    fields
}

/// A deserializer that only records the fields a struct asks for, then gives up.
struct Keys<'a>(&'a mut &'static [&'static str]);

impl<'de> serde::Deserializer<'de> for Keys<'_> {
    type Error = serde::de::value::Error;

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(serde::de::Error::custom("not a struct"))
    }

    fn deserialize_struct<V: serde::de::Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Self::Error> {
        *self.0 = fields;
        Err(serde::de::Error::custom("fields recorded"))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map enum identifier
        ignored_any
    }
}

/// The paths a build works with, all absolute and without `.` or `..`, as the paths steps read
/// and the watcher reports are, which they are compared with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// Hooks run here.
    pub root: PathBuf,
    pub target: PathBuf,
    pub dist: PathBuf,
}

impl Config {
    /// The paths of a build in the absolute directory `root`.
    pub fn paths(&self, root: &Path) -> Paths {
        let root = normalize(root);
        let target = normalize(
            &root.join(
                self.build
                    .target
                    .as_deref()
                    .unwrap_or(Path::new("index.html")),
            ),
        );
        let dist = match &self.build.dist {
            Some(dist) => normalize(&root.join(dist)),
            None => target.parent().unwrap_or(&root).join("dist"),
        };
        Paths { root, target, dist }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_build_and_hooks() {
        let config = Config::parse(
            r#"
[build]
target = "web/index.html"
dist = "out"

[[hooks]]
stage = "pre_build"
command = "cargo"
command_arguments = ["run", "-p", "tools"]

[[hooks]]
stage = "pre_build"
command = "true"
"#,
        )
        .unwrap();
        assert_eq!(
            config.build.target.as_deref(),
            Some(Path::new("web/index.html"))
        );
        assert_eq!(config.hooks.len(), 2);
        assert_eq!(config.hooks[0].command_arguments, ["run", "-p", "tools"]);
        assert!(config.hooks[1].command_arguments.is_empty());
        let paths = config.paths(Path::new("/app"));
        assert_eq!(paths.target, Path::new("/app/web/index.html"));
        assert_eq!(paths.dist, Path::new("/app/out"));
    }

    #[test]
    fn hooks_take_a_command_list_inputs_and_outputs() {
        let config = Config::parse(
            r#"
[[hooks]]
stage = "pre_build"
command = ["cargo", "run", "-p", "tools", "--", "scss"]
inputs = ["style/**/*.scss", "tools/src/**"]
outputs = ["style/_generated.scss"]
"#,
        )
        .unwrap();
        let [hook] = config.hooks.as_slice() else {
            panic!("one hook");
        };
        assert_eq!(hook.command, "cargo");
        assert_eq!(hook.command_arguments, ["run", "-p", "tools", "--", "scss"]);
        assert_eq!(
            hook.inputs.as_deref(),
            Some(&["style/**/*.scss".to_owned(), "tools/src/**".to_owned()][..])
        );
        assert_eq!(hook.outputs, [PathBuf::from("style/_generated.scss")]);
        assert!(hook.declared());
        // An empty list of inputs is declared too: the hook runs only for missing outputs.
        let config =
            Config::parse("[[hooks]]\nstage = \"pre_build\"\ncommand = \"x\"\ninputs = []")
                .unwrap();
        assert!(config.hooks[0].declared());

        let error = |text: &str| Config::parse(text).unwrap_err().to_string();
        assert!(error("[[hooks]]\nstage = \"pre_build\"\ncommand = []").contains("empty list"),);
        assert!(
            error(
                "[[hooks]]\nstage = \"pre_build\"\ncommand = [\"a\"]\ncommand_arguments = [\"b\"]"
            )
            .contains("command_arguments")
        );
        assert!(error("[[hooks]]\nstage = \"pre_build\"\ncommand = 1").contains("program name"));
        assert!(
            Config::parse("[[hooks]]\nstage = \"pre_build\"\ncommand = \"x\"\nshell = 1").is_err()
        );
    }

    #[test]
    fn defaults_dist_beside_target() {
        let paths = Config::default().paths(Path::new("/app"));
        assert_eq!(paths.target, Path::new("/app/index.html"));
        assert_eq!(paths.dist, Path::new("/app/dist"));
        let config = Config::parse("[build]\ntarget = \"w/index.html\"").unwrap();
        assert_eq!(
            config.paths(Path::new("/app")).dist,
            Path::new("/app/w/dist")
        );
    }

    #[test]
    fn paths_have_no_dots() {
        let config = Config::parse("[build]\ntarget = \"./web/../index.html\"\ndist = \"../out\"");
        let paths = config.unwrap().paths(Path::new("/x/other/../site"));
        assert_eq!(paths.root.as_os_str(), normalize(Path::new("/x/site")));
        assert_eq!(
            paths.target.as_os_str(),
            normalize(Path::new("/x/site/index.html"))
        );
        assert_eq!(paths.dist.as_os_str(), normalize(Path::new("/x/out")));
    }

    #[test]
    fn parses_wasm_opt() {
        assert_eq!(Config::default().build.wasm_opt, None);
        let config = Config::parse("[build]\nwasm_opt = false").unwrap();
        assert_eq!(config.build.wasm_opt, Some(false));
        assert!(Config::parse("[build]\nwasm_opt = \"no\"").is_err());
    }

    #[test]
    fn parses_modules() {
        let config = Config::parse(
            r#"
[[module]]
package = "reinstallme-trug"
version = "0.1"
read = ["Cargo.toml", "docs/**/*.md"]
env = ["HOME"]
limits = { fuel = 10, write_files = 2 }
config = { platforms = ["x86_64-linux"], windows = "zip" }

[[module]]
package = "local"
path = "../local"
build = "source"
dir = "gen"
root = ".."
"#,
        )
        .unwrap();
        let [first, second] = config.modules.as_slice() else {
            panic!("two modules");
        };
        assert_eq!(first.package, "reinstallme-trug");
        assert_eq!(first.version.as_deref(), Some("0.1"));
        assert_eq!(first.build, ModuleBuild::Auto);
        assert_eq!(first.read, ["Cargo.toml", "docs/**/*.md"]);
        assert_eq!(first.limits.fuel, Some(10));
        assert_eq!(first.limits.memory, None);
        assert_eq!(first.config["windows"].as_str(), Some("zip"));
        assert_eq!(second.path.as_deref(), Some(Path::new("../local")));
        assert_eq!(second.build, ModuleBuild::Source);
        assert_eq!(second.dir.as_deref(), Some(Path::new("gen")));
        assert_eq!(first.root, None);
        assert_eq!(second.root.as_deref(), Some(Path::new("..")));
        assert!(second.config.is_empty());
        assert!(Config::parse("[[module]]\npackage = \"a\"\nbuild = \"never\"").is_err());
        assert!(Config::parse("[[module]]\npackage = \"a\"\ninputs = []").is_err());
        assert!(Config::parse("[[module]]\npackage = \"a\"\nlimits = { time = 1 }").is_err());
    }

    #[test]
    fn rejects_unknown_keys_and_stages() {
        assert!(Config::parse("[serve]\nspeed = 1").is_err());
        assert!(Config::parse("[build]\nminify = true").is_err());
        assert!(Config::parse("[[hooks]]\nstage = \"post_build\"\ncommand = \"x\"").is_err());
    }

    #[test]
    fn proxy_keys() {
        let config = Config::parse(
            "[[proxy]]\nbackend = \"http://h:1\"\npaths = [\"/api/\", \"/ws\"]\n\n\
             [[proxy]]\nbackend = \"wss://h/events\"\npath = \"/ws\"\nchange_origin = true\n",
        )
        .unwrap();
        let [many, one] = config.proxy.as_slice() else {
            panic!("two proxies");
        };
        assert_eq!(many.paths, ["/api/", "/ws"]);
        assert_eq!(many.path, None);
        assert_eq!(one.path.as_deref(), Some("/ws"));
        assert!(one.change_origin && !one.follow_redirects);

        let error = |text: &str| Config::parse(text).unwrap_err().to_string();
        let e = error("[[proxy]]\nbackend = \"ws://h/ws\"\nws = true");
        assert!(e.contains("`ws` was removed"), "{e}");
        let e = error("[[proxy]]\nbackend = \"http://h/v2\"\nrewrite = \"/api\"");
        assert!(e.contains("`rewrite` was renamed to `path`"), "{e}");
        let e = error("[[proxy]]\nbackend = \"http://h\"\npath = \"/a\"\npaths = [\"/b\"]");
        assert!(e.contains("cannot both be set"), "{e}");
        let e = error("[[proxy]]\nbackend = \"http://h\"\npaths = [\"b\"]");
        assert!(e.contains("must start with `/`"), "{e}");
        assert!(Config::parse("[[proxy]]\nbackend = \"http://h/a\"\nspeed = 1").is_err());
    }

    #[test]
    fn trunk_proxies_are_translated() {
        let (config, skipped) = Config::parse_trunk(
            "[[proxy]]\nbackend = \"ws://h/events\"\nrewrite = \"/ws\"\nws = true\n",
        )
        .unwrap();
        assert!(skipped.is_empty(), "{skipped:?}");
        assert_eq!(config.proxy[0].path.as_deref(), Some("/ws"));
        let (config, skipped) = Config::parse_trunk(
            "[[proxy]]\nbackend = \"http://h/a\"\nno_redirect = true\n\
             [[proxy]]\nbackend = \"http://h/b\"\nno_redirect = false\n\
             [[proxy]]\nbackend = \"http://h/c\"\n",
        )
        .unwrap();
        assert!(skipped.is_empty(), "{skipped:?}");
        let follow: Vec<_> = config.proxy.iter().map(|p| p.follow_redirects).collect();
        assert_eq!(follow, [false, true, false]);
    }

    #[test]
    fn no_redirect_says_what_took_its_place() {
        let error = |value: &str| {
            let text = format!("[[proxy]]\nbackend = \"http://h/a\"\nno_redirect = {value}\n");
            Config::parse(&text).unwrap_err().to_string()
        };
        assert!(error("true").contains("so delete it"), "{}", error("true"));
        assert!(
            error("false").contains("`follow_redirects = true`"),
            "{}",
            error("false")
        );
        let config = Config::parse("[[proxy]]\nbackend = \"http://h/a\"\nfollow_redirects = true");
        assert!(config.unwrap().proxy[0].follow_redirects);
    }

    #[test]
    fn keys_are_serdes_field_names() {
        assert_eq!(keys::<Build>(), ["target", "dist", "wasm_opt", "not_found"]);
        assert!(keys::<Config>().contains(&"module"));
        assert!(!keys::<Config>().contains(&"modules"));
        assert_eq!(keys::<ModuleLimits>().len(), 5);
        assert!(keys::<Stage>().is_empty());
        assert_eq!(
            keys::<Hook>(),
            ["stage", "command", "command_arguments", "inputs", "outputs"]
        );
    }

    #[test]
    fn style_classes_is_a_switch_or_a_path() {
        let style = |text: &str| Config::parse(text).map(|c| c.style);
        assert_eq!(style("").unwrap().classes_path(), None);
        assert_eq!(
            style("[style]\nclasses = false").unwrap().classes_path(),
            None
        );
        assert_eq!(
            style("[style]\nclasses = true").unwrap().classes_path(),
            Some(Path::new("src/style.rs"))
        );
        let custom = style(
            "[style]\nclasses = \"src/ui/style.rs\"\nprefix = \"app-\"\nforeign = [\"auth-*\"]",
        )
        .unwrap();
        assert_eq!(custom.classes_path(), Some(Path::new("src/ui/style.rs")));
        assert_eq!(custom.prefix.as_deref(), Some("app-"));
        assert_eq!(custom.foreign, ["auth-*"]);
        assert!(style("[style]\nclasses = 1").is_err());
        assert!(style("[style]\nclass = true").is_err());
    }

    #[test]
    fn minimum_trug_version() {
        assert!(check_version(">=0.2", "0.2.1").is_ok());
        assert!(check_version("0.2", "0.2.1").is_ok());
        let error = check_version(">=0.3", "0.2.1").unwrap_err();
        assert!(error.contains("needs trug >=0.3"), "{error}");
        assert!(error.contains("this is trug 0.2.1"), "{error}");
        assert!(error.contains("trug update"), "{error}");
        assert!(check_version("not a version", "0.2.1").is_err());

        let config = Config::parse(&format!("[trug]\nversion = \"={VERSION}\"")).unwrap();
        assert_eq!(config.trug.version, Some(format!("={VERSION}")));
        // The requirement is checked before keys this trug does not know are.
        let error =
            Config::parse("[trug]\nversion = \">=999\"\n[build]\nfrom_the_future = 1").unwrap_err();
        assert!(matches!(error, ParseError::Version(_)), "{error}");
        assert!(error.to_string().contains("needs trug >=999"), "{error}");
        // Met, the rest is as strict as ever.
        let error =
            Config::parse("[trug]\nversion = \">=0\"\n[build]\nfrom_the_future = 1").unwrap_err();
        assert!(matches!(error, ParseError::Toml(_)), "{error}");
        assert!(Config::parse("[trug]\nversion = 3").is_err());
        assert!(Config::parse("[trug]\nother = 3").is_err());
        assert!(matches!(
            Config::parse_trunk("[trug]\nversion = \">=999\""),
            Err(ParseError::Version(_))
        ));
    }

    #[test]
    fn trunk_files_drop_what_trug_does_not_support() {
        let (config, skipped) = Config::parse_trunk(
            r#"
trunk-version = "^0.21"

[build]
target = "web/index.html"
dist = "out"
public_url = "/app/"
release = true

[serve]
port = 9000
open = true

[clean]
cargo = true

[[hooks]]
stage = "build"
command = "make"

[[hooks]]
stage = "pre_build"
command = "true"
shell = "bash"

[[proxy]]
backend = "http://localhost:3000/api/"
insecure = true
"#,
        )
        .unwrap();
        assert_eq!(
            skipped,
            [
                "clean",
                "trunk-version",
                "build.public_url",
                "build.release",
                "serve.open",
                "hooks[0] (stage `build`)",
                "hooks[1].shell",
                "proxy[0].insecure",
            ]
        );
        assert_eq!(
            config.build.target.as_deref(),
            Some(Path::new("web/index.html"))
        );
        assert_eq!(config.build.dist.as_deref(), Some(Path::new("out")));
        assert_eq!(config.serve.port, Some(9000));
        let [hook] = config.hooks.as_slice() else {
            panic!("one hook");
        };
        assert_eq!(hook.command, "true");
        assert_eq!(config.proxy[0].backend, "http://localhost:3000/api/");
    }

    #[test]
    fn trunk_files_with_only_shared_keys_parse_as_trug_toml_does() {
        let text = "[build]\ntarget = \"index.html\"\n\n[watch]\nignore = [\"gen\"]\n";
        let (config, skipped) = Config::parse_trunk(text).unwrap();
        assert!(skipped.is_empty(), "{skipped:?}");
        assert_eq!(config, Config::parse(text).unwrap());
        // A supported key with a bad value is still an error.
        assert!(Config::parse_trunk("[serve]\nport = \"x\"").is_err());
    }

    /// A fresh directory holding `files`.
    fn dir_with(fs: &Filesystem, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = crate::testing::temp(fs, name);
        for (file, text) in files {
            fs.write(dir.join(file), text).unwrap();
        }
        dir
    }

    #[test]
    fn reads_trunk_toml_without_trug_toml() {
        let fs = &crate::testing::memory();
        let dir = dir_with(
            fs,
            "trunk-only",
            &[(
                "Trunk.toml",
                "[build]\ndist = \"out\"\npublic_url = \"/\"\n",
            )],
        );
        let loaded = read(fs, &dir.join(FILE_NAME), true).unwrap();
        let trunk = dir.join(TRUNK_FILE_NAME);
        assert_eq!(loaded.path.as_deref(), Some(trunk.as_path()));
        assert_eq!(loaded.config.build.dist.as_deref(), Some(Path::new("out")));
        let [rename, skipped] = loaded.warnings.as_slice() else {
            panic!("{:?}", loaded.warnings);
        };
        assert!(rename.contains("rename it to Trug.toml"), "{rename}");
        assert!(rename.contains("Trunk.toml"), "{rename}");
        assert!(skipped.contains("`build.public_url`"), "{skipped}");
        // Named with `-c`, it is read the same way.
        assert_eq!(read(fs, &trunk, false).unwrap(), loaded);
        assert_eq!(
            candidates(&dir.join(FILE_NAME), true),
            [dir.join(FILE_NAME), trunk.clone()]
        );
        assert_eq!(
            candidates(&dir.join(FILE_NAME), false),
            [dir.join(FILE_NAME)]
        );
        assert_eq!(candidates(&trunk, true), [trunk]);
    }

    #[test]
    fn trug_toml_wins_over_trunk_toml_and_stays_strict() {
        let fs = &crate::testing::memory();
        let dir = dir_with(
            fs,
            "both",
            &[
                ("Trug.toml", "[build]\ndist = \"trug\"\n"),
                ("Trunk.toml", "[build]\ndist = \"trunk\"\n"),
            ],
        );
        let path = dir.join(FILE_NAME);
        let loaded = read(fs, &path, true).unwrap();
        assert_eq!(loaded.path.as_deref(), Some(path.as_path()));
        assert_eq!(loaded.config.build.dist.as_deref(), Some(Path::new("trug")));
        let [ignored] = loaded.warnings.as_slice() else {
            panic!("{:?}", loaded.warnings);
        };
        assert!(
            ignored.contains("ignoring") && ignored.contains("Trunk.toml"),
            "{ignored}"
        );
        // Named with `-c`, the Trunk.toml beside it is not looked at.
        assert!(read(fs, &path, false).unwrap().warnings.is_empty());

        fs.write(&path, "[build]\npublic_url = \"/\"\n").unwrap();
        assert!(matches!(read(fs, &path, true), Err(Error::Parse(..))));
    }

    #[test]
    fn reads_the_defaults_without_either_file() {
        let fs = &crate::testing::memory();
        let dir = dir_with(fs, "neither", &[]);
        assert_eq!(
            read(fs, &dir.join(FILE_NAME), true).unwrap(),
            Loaded::default()
        );
        assert!(matches!(
            read(fs, &dir.join(FILE_NAME), false),
            Err(Error::Io(..))
        ));
    }
}
