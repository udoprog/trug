//! The hidden workspace that resolves and builds a project's `[[module]]`
//! crates, and its committed `Trug.lock`. See `docs/wasm-modules.md` §1, §2
//! and §6.

#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::string_slice,
    clippy::arithmetic_side_effects
)]

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, BufReader};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use cargo_metadata::{Message, Metadata, MetadataCommand, Package, TargetKind};
use serde::Deserialize;
use terrarium_core::Filesystem;

use crate::config::{Module, ModuleBuild};
use crate::packages::{METADATA_KEY, Query, normalize};
use crate::stop::Stop;

/// The lock file beside `Trug.toml`.
pub const LOCK_FILE: &str = "Trug.lock";

/// The key inside `[package.metadata.trug]` a module crate opts in with.
pub const MODULE_KEY: &str = "module";

const PACKAGE: &str = "trug-modules";
const WASM_TARGET: &str = "wasm32-unknown-unknown";

#[derive(Debug)]
pub enum Error {
    Io(PathBuf, io::Error),
    Cargo(cargo_metadata::Error),
    /// A `[[module]]` entry that cannot be turned into a dependency.
    Config(String),
    /// A module crate's `[package.metadata.trug.module]` that is missing or malformed.
    Metadata {
        package: String,
        message: String,
    },
    /// A cargo command that failed.
    Command(String),
    /// The crates.io index or `Trug.lock` could not be read.
    Registry(String),
    /// A module that could not be loaded or whose run failed.
    Run(crate::module::Error),
    /// A module run that failed, with what the step had to watch by then: the earlier
    /// modules' paths and what the failed run observed and may read.
    Failed {
        error: crate::module::Error,
        watch: Vec<PathBuf>,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Error::Cargo(error) => write!(f, "cargo metadata for modules: {error}"),
            Error::Config(message) => write!(f, "[[module]]: {message}"),
            Error::Metadata { package, message } => write!(
                f,
                "{package}: [package.metadata.{METADATA_KEY}.{MODULE_KEY}]: {message}"
            ),
            Error::Command(message) | Error::Registry(message) => f.write_str(message),
            Error::Run(error) | Error::Failed { error, .. } => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl From<cargo_metadata::Error> for Error {
    fn from(error: cargo_metadata::Error) -> Self {
        Error::Cargo(error)
    }
}

/// Where a resolved module package comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Path,
    Registry,
    Git,
}

/// A module crate's `[package.metadata.trug.module]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModuleMetadata {
    pub abi: crate::module::Abi,
    /// The prebuilt wasm, absolute.
    pub wasm: Option<PathBuf>,
    pub capabilities: Vec<String>,
}

/// A `[[module]]` package as cargo resolved it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub name: String,
    pub version: String,
    pub manifest_path: PathBuf,
    pub source: SourceKind,
    pub metadata: ModuleMetadata,
}

/// How a module's wasm is obtained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obtain {
    /// The package's own `.wasm`.
    Prebuilt(PathBuf),
    /// Built from source in the hidden workspace.
    Build,
}

impl Obtain {
    /// The word the build report uses.
    pub fn label(&self) -> &'static str {
        match self {
            Obtain::Prebuilt(_) => "prebuilt",
            Obtain::Build => "built",
        }
    }
}

/// The hidden workspace of one project.
#[derive(Debug, Clone)]
pub struct Workspace {
    /// The directory of `Trug.toml`.
    pub root: PathBuf,
    /// `<target>/trug/modules`.
    pub dir: PathBuf,
}

/// The cargo target dir modules live under: the app's when there is a Rust
/// app, else `target` beside `Trug.toml`.
pub fn target_dir(root: &Path, query: &Query) -> PathBuf {
    let manifest = query
        .manifest_path
        .clone()
        .unwrap_or_else(|| root.join("Cargo.toml"));
    cargo_target_dir(&manifest, &query.stop).unwrap_or_else(|| root.join("target"))
}

/// The target directory cargo uses for `manifest`, without resolving its dependencies; `None`
/// when there is no such file or cargo fails.
#[allow(
    clippy::disallowed_methods,
    reason = "asks cargo, which reads the manifest itself"
)]
pub(crate) fn cargo_target_dir(manifest: &Path, stop: &Stop) -> Option<PathBuf> {
    if !manifest.is_file() {
        return None;
    }
    let mut command = MetadataCommand::new();
    command.manifest_path(manifest).no_deps();
    let metadata = crate::packages::metadata(&command, stop).ok()?;
    Some(metadata.target_directory.into_std_path_buf())
}

#[allow(
    clippy::disallowed_methods,
    reason = "cargo reads and writes the hidden workspace too"
)]
impl Workspace {
    pub fn new(root: &Path, target: &Path) -> Self {
        Self {
            root: root.to_owned(),
            dir: crate::caches::dir(target, crate::caches::MODULES),
        }
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.dir.join("Cargo.toml")
    }

    pub fn lock_path(&self) -> PathBuf {
        self.root.join(LOCK_FILE)
    }

    fn target_dir(&self) -> PathBuf {
        self.dir.join("target")
    }

    /// Writes the hidden manifest and the working lock, then resolves the
    /// modules with `cargo metadata` and, unless `--locked`, copies the working
    /// lock back to `Trug.lock` if it changed. Does nothing without modules.
    pub fn resolve(&self, modules: &[Module], query: &Query) -> Result<Vec<Resolved>, Error> {
        if modules.is_empty() {
            return Ok(Vec::new());
        }
        self.write(modules)?;
        let metadata = match self.metadata(query, query.locked) {
            Err(cargo_metadata::Error::CargoMetadata { stderr })
                if query.locked && stderr.contains("because --locked was passed") =>
            {
                self.metadata_at_new_path_versions(query)?
            }
            result => result?,
        };
        if !query.locked {
            self.save_lock()?;
        }
        resolved(&metadata, modules)
    }

    fn metadata(&self, query: &Query, locked: bool) -> Result<Metadata, cargo_metadata::Error> {
        let mut command = MetadataCommand::new();
        command.manifest_path(self.manifest_path());
        let mut other = vec!["--filter-platform".to_owned(), WASM_TARGET.to_owned()];
        if locked {
            other.push("--locked".to_owned());
        }
        if query.offline {
            other.push("--offline".to_owned());
        }
        command.other_options(other);
        crate::packages::metadata(&command, &query.stop)
    }

    /// For a lock cargo refuses under `--locked`: lets cargo update the working
    /// lock and accepts the result if only path packages changed version.
    /// `Trug.lock` is left as it is.
    fn metadata_at_new_path_versions(&self, query: &Query) -> Result<Metadata, Error> {
        let lock = self.lock_path();
        let stale = |state: &str| {
            Error::Command(format!(
                "{} {state} and --locked was passed; run `trug build` without --locked to \
                 write it, then commit it",
                lock.display()
            ))
        };
        if !lock.is_file() {
            return Err(stale("does not exist"));
        }
        // Cargo's own message names the working lock under `target`, which is
        // not the file to update.
        let Ok(metadata) = self.metadata(query, false) else {
            return Err(stale("is out of date"));
        };
        let read =
            |path: &Path| std::fs::read_to_string(path).map_err(|e| Error::Io(path.to_owned(), e));
        if !differs_only_in_path_versions(&read(&lock)?, &read(&self.dir.join("Cargo.lock"))?) {
            return Err(stale("is out of date"));
        }
        Ok(metadata)
    }

    /// `cargo update` in the hidden workspace, for one package or all, then
    /// writes `Trug.lock`.
    pub fn update(
        &self,
        modules: &[Module],
        package: Option<&str>,
        query: &Query,
    ) -> Result<(), Error> {
        if modules.is_empty() {
            return Err(Error::Config("Trug.toml has no modules to update".into()));
        }
        self.write(modules)?;
        let mut command = Command::new("cargo");
        command
            .arg("update")
            .arg("--manifest-path")
            .arg(self.manifest_path());
        if let Some(package) = package {
            command.arg("--package").arg(package);
        }
        if query.offline {
            command.arg("--offline");
        }
        run(&mut command, &query.stop)?;
        self.save_lock()
    }

    /// Builds the module from source and returns its `.wasm`.
    pub fn build(
        &self,
        module: &Resolved,
        query: &Query,
        jobs: Option<u32>,
        quiet: bool,
    ) -> Result<PathBuf, Error> {
        let spec = format!("{}@{}", module.name, module.version);
        let mut command = Command::new("cargo");
        command
            .args(["build", "--lib", "--release", "--target", WASM_TARGET])
            .args(["--message-format", "json-render-diagnostics", "-p"])
            .arg(&spec)
            .arg("--manifest-path")
            .arg(self.manifest_path())
            .arg("--target-dir")
            .arg(self.target_dir());
        if let Some(jobs) = jobs {
            command.arg("--jobs").arg(jobs.to_string());
        }
        for (on, flag) in [
            (query.locked, "--locked"),
            (query.offline, "--offline"),
            (quiet, "--quiet"),
        ] {
            if on {
                command.arg(flag);
            }
        }
        let line = format!("cargo build -p {spec} for module {}", module.name);
        command.stdin(Stdio::null()).stdout(Stdio::piped());
        let mut child = query
            .stop
            .spawn(&mut command)
            .map_err(|e| Error::Command(format!("`{line}`: {e}")))?;
        let mut wasm = None;
        if let Some(stdout) = child.stdout.take() {
            for message in Message::parse_stream(BufReader::new(stdout)).flatten() {
                let Message::CompilerArtifact(artifact) = message else {
                    continue;
                };
                if artifact.manifest_path.as_std_path() != module.manifest_path
                    || !artifact.target.kind.contains(&TargetKind::CDyLib)
                {
                    continue;
                }
                wasm = artifact
                    .filenames
                    .into_iter()
                    .find(|f| f.extension() == Some("wasm"))
                    .map(|f| f.into_std_path_buf());
            }
        }
        let status = child
            .wait()
            .map_err(|e| Error::Command(format!("`{line}`: {e}")))?;
        if !status.success() {
            return Err(Error::Command(format!("`{line}` failed: {status}")));
        }
        wasm.ok_or_else(|| {
            Error::Command(format!(
                "`{line}` produced no wasm; the crate needs `crate-type = [\"cdylib\", \"rlib\"]`"
            ))
        })
    }

    /// Writes the hidden manifest and its empty lib, each only when it
    /// changed, and copies `Trug.lock` to the working lock.
    fn write(&self, modules: &[Module]) -> Result<(), Error> {
        let io = |path: &Path| {
            let path = path.to_owned();
            move |e| Error::Io(path, e)
        };
        std::fs::create_dir_all(&self.dir).map_err(io(&self.dir))?;
        let manifest = manifest(&self.root, modules)?;
        write_if_changed(&self.manifest_path(), manifest.as_bytes())?;
        write_if_changed(&self.dir.join("lib.rs"), b"")?;
        let working = self.dir.join("Cargo.lock");
        match std::fs::read(self.lock_path()) {
            Ok(lock) => write_if_changed(&working, &lock),
            Err(e) if e.kind() == io::ErrorKind::NotFound => match std::fs::remove_file(&working) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(Error::Io(working, e)),
                _ => Ok(()),
            },
            Err(e) => Err(Error::Io(self.lock_path(), e)),
        }
    }

    fn save_lock(&self) -> Result<(), Error> {
        let working = self.dir.join("Cargo.lock");
        let lock = std::fs::read(&working).map_err(|e| Error::Io(working, e))?;
        write_if_changed(&self.lock_path(), &lock)
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "for the hidden workspace, which cargo reads and writes too"
)]
fn write_if_changed(path: &Path, contents: &[u8]) -> Result<(), Error> {
    if std::fs::read(path).is_ok_and(|old| old == contents) {
        return Ok(());
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}.tmp", std::process::id()));
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, contents)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            Error::Io(path.to_owned(), e)
        })
}

fn run(command: &mut Command, stop: &Stop) -> Result<(), Error> {
    let line = format!("{command:?}");
    let status = stop
        .status(command.stdin(Stdio::null()))
        .map_err(|e| Error::Command(format!("{line}: {e}")))?;
    if !status.success() {
        return Err(Error::Command(format!("{line} failed: {status}")));
    }
    Ok(())
}

/// The hidden manifest for `modules`; path modules are made absolute against `root`.
pub fn manifest(root: &Path, modules: &[Module]) -> Result<String, Error> {
    let mut deps = toml::Table::new();
    let mut seen: BTreeMap<String, (&str, &Module)> = BTreeMap::new();
    for module in modules {
        let key = normalize(&module.package);
        if let Some((name, first)) = seen.get(&key) {
            if first.version != module.version || first.path != module.path {
                return Err(Error::Config(format!(
                    "{} appears twice with a different version or path",
                    module.package
                )));
            }
            if *name != module.package {
                return Err(Error::Config(format!(
                    "{name} and {} name the same package; spell it one way",
                    module.package
                )));
            }
            continue;
        }
        seen.insert(key, (&module.package, module));
        let mut dep = toml::Table::new();
        match (&module.version, &module.path) {
            (Some(version), None) => {
                dep.insert("version".into(), version.clone().into());
            }
            (None, Some(path)) => {
                let path = std::path::absolute(root.join(path))
                    .map_err(|e| Error::Io(root.join(path), e))?;
                let Some(path) = path.to_str() else {
                    return Err(Error::Config(format!(
                        "{}: path {} is not UTF-8",
                        module.package,
                        path.display()
                    )));
                };
                dep.insert("path".into(), path.into());
            }
            _ => {
                return Err(Error::Config(format!(
                    "{}: needs exactly one of `version` or `path`",
                    module.package
                )));
            }
        }
        deps.insert(module.package.clone(), dep.into());
    }
    let mut package = toml::Table::new();
    package.insert("name".into(), PACKAGE.into());
    package.insert("version".into(), "0.0.0".into());
    package.insert("edition".into(), "2024".into());
    package.insert("publish".into(), false.into());
    let mut lib = toml::Table::new();
    lib.insert("path".into(), "lib.rs".into());
    let mut release = toml::Table::new();
    release.insert("opt-level".into(), "s".into());
    release.insert("lto".into(), true.into());
    release.insert("codegen-units".into(), 1.into());
    let mut profile = toml::Table::new();
    profile.insert("release".into(), release.into());
    let mut doc = toml::Table::new();
    doc.insert("package".into(), package.into());
    doc.insert("lib".into(), lib.into());
    doc.insert("workspace".into(), toml::Table::new().into());
    doc.insert("dependencies".into(), deps.into());
    doc.insert("profile".into(), profile.into());
    let body = toml::to_string(&doc).map_err(|e| Error::Config(e.to_string()))?;
    Ok(format!(
        "# Written by trug from Trug.toml; do not edit.\n{body}"
    ))
}

#[derive(Deserialize, PartialEq)]
struct CargoLock {
    #[serde(default)]
    package: Vec<CargoLockPackage>,
    #[serde(flatten)]
    rest: toml::Table,
}

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct CargoLockPackage {
    name: String,
    version: Option<String>,
    source: Option<String>,
    checksum: Option<String>,
    replace: Option<String>,
    #[serde(default)]
    dependencies: Vec<String>,
}

/// Whether two lock files hold the same packages and dependencies, not counting
/// the versions of path packages (those without a `source`).
fn differs_only_in_path_versions(old: &str, new: &str) -> bool {
    match (without_path_versions(old), without_path_versions(new)) {
        (Some(old), Some(new)) => old == new,
        _ => false,
    }
}

/// Parses a lock, dropping the versions of path packages. Dependency entries are
/// spelled out in full, since how cargo abbreviates them depends on which
/// versions the lock holds.
fn without_path_versions(lock: &str) -> Option<CargoLock> {
    let mut lock: CargoLock = toml::from_str(lock).ok()?;
    // Path packages sharing a name are only told apart by version, so theirs stay.
    let mut paths: BTreeMap<&str, usize> = BTreeMap::new();
    for package in lock.package.iter().filter(|p| p.source.is_none()) {
        let count = paths.entry(&package.name).or_default();
        *count = count.saturating_add(1);
    }
    let unversioned =
        |p: &CargoLockPackage| p.source.is_none() && paths.get(p.name.as_str()) == Some(&1);

    // An entry is `name`, `name version` or `name version (source)`.
    let spell = |entry: &String| {
        let mut parts = entry.splitn(3, ' ');
        let name = parts.next().unwrap_or_default();
        let version = parts.next();
        let source = parts
            .next()
            .map(|s| s.trim_start_matches('(').trim_end_matches(')'));
        let mut found = lock.package.iter().filter(|p| {
            p.name == name
                && version.is_none_or(|v| p.version.as_deref() == Some(v))
                && source.is_none_or(|s| {
                    // A git package's `source` ends in the commit, its entries don't.
                    p.source.as_deref().and_then(|p| p.split('#').next()) == s.split('#').next()
                })
        });
        // Without a source, an entry that several packages match means the path one.
        let first = found.next()?;
        let package = match first.source {
            None => first,
            Some(_) => found.find(|p| p.source.is_none()).unwrap_or(first),
        };
        Some(if unversioned(package) {
            package.name.clone()
        } else {
            format!(
                "{} {} {}",
                package.name,
                package.version.as_deref().unwrap_or_default(),
                package.source.as_deref().unwrap_or_default()
            )
        })
    };

    let mut packages = Vec::new();
    for package in &lock.package {
        let mut dependencies = package
            .dependencies
            .iter()
            .map(spell)
            .collect::<Option<Vec<_>>>()?;
        dependencies.sort();
        packages.push(CargoLockPackage {
            name: package.name.clone(),
            version: package.version.clone().filter(|_| !unversioned(package)),
            source: package.source.clone(),
            checksum: package.checksum.clone(),
            replace: package.replace.clone(),
            dependencies,
        });
    }
    packages.sort();
    lock.package = packages;
    Some(lock)
}

/// The `[[module]]` packages among the hidden package's direct dependencies.
fn resolved(metadata: &Metadata, modules: &[Module]) -> Result<Vec<Resolved>, Error> {
    let resolve = metadata
        .resolve
        .as_ref()
        .ok_or_else(|| Error::Command("cargo metadata returned no resolve".into()))?;
    let root = resolve
        .root
        .as_ref()
        .and_then(|root| resolve.nodes.iter().find(|node| &node.id == root))
        .ok_or_else(|| Error::Command(format!("cargo metadata did not resolve {PACKAGE}")))?;
    let mut found = BTreeMap::new();
    for dep in &root.deps {
        if let Some(package) = metadata.packages.iter().find(|p| p.id == dep.pkg) {
            found.insert(normalize(&package.name), package);
        }
    }
    let mut out: Vec<Resolved> = Vec::new();
    for module in modules {
        let key = normalize(&module.package);
        if out.iter().any(|r| normalize(&r.name) == key) {
            continue;
        }
        let package = found.get(&key).ok_or_else(|| {
            Error::Command(format!("cargo did not resolve module {}", module.package))
        })?;
        out.push(resolve_package(package)?);
    }
    Ok(out)
}

fn resolve_package(package: &Package) -> Result<Resolved, Error> {
    let name = package.name.to_string();
    let source = match &package.source {
        None => SourceKind::Path,
        Some(source) if source.repr.starts_with("git+") => SourceKind::Git,
        Some(_) => SourceKind::Registry,
    };
    let manifest_path = package.manifest_path.clone().into_std_path_buf();
    let crate_dir = manifest_path.parent().unwrap_or(Path::new("")).to_owned();
    let metadata = module_metadata(&name, &crate_dir, &package.metadata)?;
    Ok(Resolved {
        name,
        version: package.version.to_string(),
        manifest_path,
        source,
        metadata,
    })
}

/// Reads `[package.metadata.trug.module]` from a package's metadata.
pub fn module_metadata(
    package: &str,
    crate_dir: &Path,
    metadata: &serde_json::Value,
) -> Result<ModuleMetadata, Error> {
    let error = |message: String| Error::Metadata {
        package: package.to_owned(),
        message,
    };
    let Some(table) = metadata.get(METADATA_KEY).and_then(|t| t.get(MODULE_KEY)) else {
        return Err(error(
            "missing; the crate is not a trug module (it needs `abi`)".into(),
        ));
    };
    let abi = table
        .get("abi")
        .and_then(|abi| abi.as_str())
        .and_then(crate::module::Abi::parse)
        .ok_or_else(|| error("`abi` must be a `major.minor` string, such as \"1.0\"".into()))?;
    abi.check(crate::module::ABI).map_err(error)?;
    let wasm = match table.get("wasm") {
        None => None,
        Some(serde_json::Value::String(wasm)) => {
            let path = Path::new(wasm);
            if !path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
            {
                return Err(error(format!(
                    "`wasm` must be a relative path inside the crate: {wasm}"
                )));
            }
            Some(crate_dir.join(path))
        }
        Some(_) => return Err(error("`wasm` must be a string".into())),
    };
    let capabilities = match table.get("capabilities") {
        None => Vec::new(),
        Some(serde_json::Value::Array(list)) => {
            let mut out = Vec::new();
            for item in list {
                match item.as_str() {
                    Some(c @ ("read" | "env")) => out.push(c.to_owned()),
                    _ => {
                        return Err(error(format!(
                            "unknown capability {item}; known are \"read\" and \"env\""
                        )));
                    }
                }
            }
            out
        }
        Some(_) => return Err(error("`capabilities` must be a list".into())),
    };
    Ok(ModuleMetadata {
        abi,
        wasm,
        capabilities,
    })
}

/// Picks prebuilt or source for `module` (`docs/wasm-modules.md` §1): a path
/// package always builds from source unless `build = "prebuilt"`.
pub fn obtain(fs: &Filesystem, build: ModuleBuild, module: &Resolved) -> Result<Obtain, Error> {
    let prebuilt = |wasm: &Path| {
        if fs.is_file(wasm) {
            Ok(Obtain::Prebuilt(wasm.to_owned()))
        } else {
            Err(Error::Metadata {
                package: module.name.clone(),
                message: format!("prebuilt `wasm` {} does not exist", wasm.display()),
            })
        }
    };
    match (build, &module.metadata.wasm) {
        (ModuleBuild::Source, _) => Ok(Obtain::Build),
        (ModuleBuild::Prebuilt, Some(wasm)) => prebuilt(wasm),
        (ModuleBuild::Prebuilt, None) => Err(Error::Metadata {
            package: module.name.clone(),
            message: "`build = \"prebuilt\"` in Trug.toml, but the crate has no `wasm`".into(),
        }),
        (ModuleBuild::Auto, Some(wasm)) if module.source != SourceKind::Path => prebuilt(wasm),
        (ModuleBuild::Auto, _) => Ok(Obtain::Build),
    }
}

/// The `[package.metadata.trug]` keys that are about a package's styles.
const STYLE_KEYS: [&str; 5] = ["dir", "entry", "gate", "classes", "unstyled"];

/// Whether a `[package.metadata.trug]` table ships styles: it has `dir`, `entry`, `gate`,
/// `classes` or `unstyled`, or is empty (`docs/wasm-modules.md` §2). A table with only other
/// keys (`module`, or keys a module reads, like trug-icons' `icons`) ships none.
pub fn ships_styles(table: &serde_json::Value) -> bool {
    match table.as_object() {
        Some(table) => table.is_empty() || STYLE_KEYS.iter().any(|key| table.contains_key(*key)),
        None => true,
    }
}

pub mod outdated;
pub mod step;

#[cfg(test)]
mod tests;
