//! The `modules` build step: resolves and obtains each `[[module]]`, runs it
//! (or replays its verified trace from the output cache) and returns its files
//! for staging. See `docs/wasm-modules.md` §4 and §5.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use terrarium_core::Filesystem;

use super::{Error, Obtain, Workspace, obtain};
use crate::config::{Module, ModuleLimits};
use crate::inputs::Inputs;
use crate::module::{
    self, Abi, Denial, Grants, Level, Limits, Observation, Outcome, Runtime, Sandbox,
};
use crate::packages::{Query, normalize};
use crate::report::{Event, Reporter};

/// What the step needs besides the `[[module]]` list.
pub struct StepRequest<'a> {
    /// What the modules read, and their outputs are cached in.
    pub fs: &'a Filesystem,
    /// The directory of `Trug.toml`.
    pub root: &'a Path,
    /// The cargo target dir the hidden workspace lives under.
    pub target: &'a Path,
    /// Never readable by modules, beside the target dir and `Trug.lock`.
    pub forbidden: &'a [&'a Path],
    pub query: &'a Query,
    /// The app's root package as module input; `None` without a Rust app.
    pub package: Option<module::Package>,
    /// The app's dependency graph by normalized crate name, the nearest packages by each
    /// name, for `pkg:` grants; empty without a Rust app.
    pub dependencies: &'a BTreeMap<String, Vec<crate::packages::Dependency>>,
    pub release: bool,
    pub jobs: Option<u32>,
    pub quiet: bool,
    /// `$TRUG_CACHE_DIR/modules`, or none to run every module.
    pub cache: Option<PathBuf>,
    pub reporter: &'a Reporter,
}

/// One `[[module]]` entry's run, for the build report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleRun {
    pub name: String,
    /// `prebuilt` or `built`.
    pub obtained: &'static str,
    /// The outputs came from the output cache, without running wasm.
    pub cached: bool,
    /// Written files relative to dist, with their sizes.
    pub files: Vec<(PathBuf, u64)>,
    /// Included files relative to the include dir, with their sizes.
    pub includes: Vec<(PathBuf, u64)>,
    /// Its section of the app's generated style module (ABI 1.2), if it sent one.
    pub style: Option<String>,
    /// What the context denied and the grant to add, in call order, without paths which
    /// don't exist.
    pub denied: Vec<String>,
    /// Paths to watch: what the module observed and its grants' prefixes.
    pub watch: Vec<PathBuf>,
    /// What decides whether it would run the same again: what it read, listed and stat'ed,
    /// its wasm or source package, and `Trug.lock`.
    pub inputs: Inputs,
}

/// One `[[module]]` entry's run, the files it wrote, relative to dist, and the files it
/// included, relative to the include dir.
pub struct ModuleOutput {
    pub run: ModuleRun,
    pub files: Vec<(PathBuf, Vec<u8>)>,
    pub includes: Vec<(PathBuf, Vec<u8>)>,
}

/// Runs every module of `modules`; `staging` stays unreadable to them.
pub fn run(
    modules: &[Module],
    request: &StepRequest<'_>,
    staging: &Path,
) -> Result<Vec<ModuleOutput>, Error> {
    let fs = request.fs;
    if modules.is_empty() {
        return Ok(Vec::new());
    }
    let roots = modules
        .iter()
        .map(|module| module_root(fs, module, request.root))
        .collect::<Result<Vec<_>, _>>()?;
    let workspace = Workspace::new(request.root, request.target);
    let resolved = workspace.resolve(modules, request.query)?;
    let mut runtime = None;
    let cache = request
        .cache
        .as_ref()
        .map(|dir| Cache::new(fs, dir.join("out")));
    let mut runs: Vec<ModuleOutput> = Vec::new();
    for (module, module_root) in modules.iter().zip(&roots) {
        let key = normalize(&module.package);
        let Some(package) = resolved.iter().find(|r| normalize(&r.name) == key) else {
            return Err(Error::Command(format!(
                "cargo did not resolve module {}",
                module.package
            )));
        };
        let how = obtain(fs, module.build, package)?;
        let wasm_path = match &how {
            Obtain::Prebuilt(path) => path.clone(),
            Obtain::Build => {
                workspace.build(package, request.query, request.jobs, request.quiet)?
            }
        };
        let wasm = fs
            .read(&wasm_path)
            .map_err(|e| Error::Io(wasm_path.clone(), e))?;
        let grants = Grants {
            read: module.read.clone(),
            env: module.env.clone(),
        };
        let mut forbidden = vec![request.target, staging];
        forbidden.extend(request.forbidden);
        let sandbox = sandbox(fs, module_root, request.root, &grants, &forbidden)?;
        let (dirs, packages) = granted_packages(module, &sandbox, request.dependencies)?;
        let sandbox = Arc::new(
            sandbox
                .with_packages(&dirs)
                .with_limits(limits(module.limits)),
        );
        let input = input(module, request, &packages)?;
        let abi = package.metadata.abi;
        let key = cache_key(&wasm, abi, &input, &grants, &limits(module.limits));
        let (outcome, cached) = match cache.as_ref().and_then(|c| c.lookup(&key, &sandbox)) {
            Some(outcome) => (outcome, true),
            None => {
                let runtime = match &mut runtime {
                    Some(runtime) => runtime,
                    None => runtime.insert(
                        Runtime::new(
                            request
                                .cache
                                .as_ref()
                                .map(|d| (fs.clone(), d.join("compiled"))),
                        )
                        .map_err(Error::Run)?,
                    ),
                };
                let loaded = runtime
                    .load(&package.name, &wasm)
                    .map_err(Error::Run)?
                    .declared(abi);
                let outcome =
                    runtime
                        .run_traced(&loaded, &sandbox, &input)
                        .map_err(|(error, trace)| {
                            let mut watch: Vec<PathBuf> = runs
                                .iter()
                                .flat_map(|r| r.run.watch.iter().cloned())
                                .collect();
                            watch.extend(watch_paths(&trace, &sandbox));
                            watch.sort();
                            watch.dedup();
                            Error::Failed { error, watch }
                        })?;
                if let Some(cache) = &cache {
                    cache.store(&key, &outcome);
                }
                (outcome, false)
            }
        };
        for (level, message) in &outcome.logs {
            let line = format!("module {}: {message}", package.name);
            request.reporter.emit(&match level {
                Level::Info => Event::Info(&line),
                Level::Warning => Event::Warning(&line),
            });
        }
        let denied = sandbox.reportable(&outcome.denied);
        for denied in &denied {
            request.reporter.emit(&Event::Warning(&format!(
                "module {} was denied: {denied}",
                package.name
            )));
        }
        let dir = output_dir(module)?;
        let watch = watch_paths(&outcome.trace, &sandbox);
        let mut inputs = trace_inputs(&outcome.trace, &sandbox);
        inputs.files.insert(request.root.join(super::LOCK_FILE));
        match &how {
            Obtain::Prebuilt(path) => {
                inputs.files.insert(path.clone());
            }
            Obtain::Build => {
                if package.source == super::SourceKind::Path
                    && let Some(dir) = package.manifest_path.parent()
                {
                    inputs.add_package(fs, dir, &[]);
                }
            }
        }
        let files: Vec<_> = outcome
            .files
            .into_iter()
            .map(|(rel, bytes)| (dir.join(rel), bytes))
            .collect();
        let includes: Vec<_> = outcome
            .includes
            .into_iter()
            .map(|(rel, bytes)| (PathBuf::from(rel), bytes))
            .collect();
        runs.push(ModuleOutput {
            run: ModuleRun {
                name: package.name.clone(),
                obtained: how.label(),
                cached,
                files: files
                    .iter()
                    .map(|(path, bytes)| (path.clone(), bytes.len() as u64))
                    .collect(),
                includes: includes
                    .iter()
                    .map(|(path, bytes)| (path.clone(), bytes.len() as u64))
                    .collect(),
                style: outcome.style,
                denied,
                watch,
                inputs,
            },
            files,
            includes,
        });
    }
    Ok(runs)
}

/// The directory a `[[module]]` entry's guest paths are relative to:
/// `root` joined to `project` (the directory of `Trug.toml`), checked to be a
/// directory.
fn module_root(fs: &Filesystem, module: &Module, project: &Path) -> Result<PathBuf, Error> {
    let Some(root) = &module.root else {
        return Ok(project.to_owned());
    };
    let path = project.join(root);
    if !fs.is_dir(&path) {
        return Err(Error::Config(format!(
            "{}: root {:?} is not a directory",
            module.package,
            root.display()
        )));
    }
    Ok(path)
}

/// The sandbox of a module rooted at `root`: `Trug.lock` of `project` and
/// everything under `forbidden` stay unreadable however wide the root is.
fn sandbox(
    fs: &Filesystem,
    root: &Path,
    project: &Path,
    grants: &Grants,
    forbidden: &[&Path],
) -> Result<Sandbox, Error> {
    let mut sandbox = Sandbox::new(fs, root, grants).map_err(Error::Run)?;
    sandbox.forbid(&project.join(super::LOCK_FILE));
    for path in forbidden {
        sandbox.forbid(path);
    }
    Ok(sandbox)
}

fn limits(overrides: ModuleLimits) -> Limits {
    let default = Limits::default();
    Limits {
        fuel: overrides.fuel.unwrap_or(default.fuel),
        memory: overrides.memory.unwrap_or(default.memory),
        read_bytes: overrides.read_bytes.unwrap_or(default.read_bytes),
        write_bytes: overrides.write_bytes.unwrap_or(default.write_bytes),
        write_files: overrides.write_files.unwrap_or(default.write_files),
        ..default
    }
}

/// The directory of each crate a `pkg:` grant names.
pub type PackageDirs = BTreeMap<String, PathBuf>;
/// The crates [`module::Input::packages`] tells a module of.
pub type InputPackages = BTreeMap<String, module::Dependency>;

/// Where each crate `sandbox`'s `pkg:` grants name lives, and what the module is told of
/// the app's graph: those crates and every one with a `[package.metadata.trug]` table, so
/// a module can name the grant a crate's files need. A granted crate the graph lacks (an
/// optional dependency turned off) is in neither. Two granted crates by one name equally
/// near the app are ambiguous; an ungranted tie is left out.
pub fn granted_packages(
    module: &Module,
    sandbox: &Sandbox,
    dependencies: &BTreeMap<String, Vec<crate::packages::Dependency>>,
) -> Result<(PackageDirs, InputPackages), Error> {
    let input = |found: &crate::packages::Dependency| module::Dependency {
        version: found.version.clone(),
        metadata: module::JsonValue(found.metadata.clone()),
    };
    let mut dirs = BTreeMap::new();
    let mut packages = BTreeMap::new();
    for (name, found) in dependencies {
        if let [found] = found.as_slice()
            && !found.metadata.is_null()
        {
            packages.insert(name.clone(), input(found));
        }
    }
    for name in sandbox.granted_packages() {
        match dependencies.get(name).map(Vec::as_slice) {
            None | Some([]) => {}
            Some([found]) => {
                dirs.insert(name.to_owned(), found.dir.clone());
                packages.insert(name.to_owned(), input(found));
            }
            Some(found) => {
                let versions: Vec<_> = found.iter().map(|d| d.version.as_str()).collect();
                return Err(Error::Config(format!(
                    "{}: pkg:{name} is ambiguous: versions {} are equally near the app",
                    module.package,
                    versions.join(" and ")
                )));
            }
        }
    }
    Ok((dirs, packages))
}

/// The input JSON of one `[[module]]` entry.
fn input(
    module: &Module,
    request: &StepRequest<'_>,
    packages: &BTreeMap<String, module::Dependency>,
) -> Result<Vec<u8>, Error> {
    let dir = output_dir(module)?;
    let dir: Vec<_> = dir
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect();
    let dir = if dir.is_empty() {
        ".".to_owned()
    } else {
        dir.join("/")
    };
    Ok(module::Input {
        config: module::ModuleConfig(&module.config),
        package: request.package.as_ref(),
        release: request.release,
        dir: &dir,
        packages,
    }
    .to_vec())
}

/// `dir` of a `[[module]]` entry, checked to stay inside dist.
fn output_dir(module: &Module) -> Result<PathBuf, Error> {
    let Some(dir) = &module.dir else {
        return Ok(PathBuf::new());
    };
    if !dir
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(Error::Config(format!(
            "{}: dir {:?} must be a relative path inside dist",
            module.package,
            dir.display()
        )));
    }
    Ok(dir
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .collect())
}

/// Where each module's `read` grants could match a file, absolute: what `trug serve` watches
/// before any module has run, so a module whose first run fails still rebuilds once its
/// input is fixed. A module whose `root` or grants are invalid is left out; the build
/// reports those.
pub fn grant_paths(fs: &Filesystem, modules: &[Module], project: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = modules
        .iter()
        .filter_map(|module| {
            let root = module_root(fs, module, project).ok()?;
            let grants = Grants {
                read: module.read.clone(),
                env: Vec::new(),
            };
            let sandbox = Sandbox::new(fs, &root, &grants).ok()?;
            Some(watch_paths(&[], &sandbox))
        })
        .flatten()
        .collect();
    out.sort();
    out.dedup();
    out
}

/// What a run observed and where `sandbox`'s grants could match a new file, absolute.
fn watch_paths(trace: &[Observation], sandbox: &Sandbox) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = trace
        .iter()
        .filter_map(|o| match o {
            Observation::Read { path, .. }
            | Observation::List { path, .. }
            | Observation::Stat { path, .. } => sandbox.absolute(path),
            Observation::Env { .. } => None,
        })
        .collect();
    out.extend(sandbox.grant_dirs());
    out.sort();
    out.dedup();
    out
}

/// What a run read, listed and stat'ed, absolute: the run is the same while these are.
fn trace_inputs(trace: &[Observation], sandbox: &Sandbox) -> Inputs {
    let mut inputs = Inputs::new();
    for observation in trace {
        match observation {
            Observation::Read { path, .. } | Observation::Stat { path, .. } => {
                if let Some(path) = sandbox.absolute(path) {
                    inputs.files.insert(crate::inputs::normalize(&path));
                }
            }
            Observation::List { path, .. } => {
                if let Some(path) = sandbox.absolute(path) {
                    inputs.dirs.insert(crate::inputs::normalize(&path));
                }
            }
            Observation::Env { .. } => {}
        }
    }
    inputs
}

/// The output cache key of a run: trug's ABI, the wasm, the ABI its metadata
/// declares, the input JSON, the grants and the limits.
pub fn cache_key(
    wasm: &[u8],
    declared: Abi,
    input: &[u8],
    grants: &Grants,
    limits: &Limits,
) -> String {
    let wasm = Sha256::digest(wasm);
    let digest = Sha256::new()
        .chain_update(module::ABI.encode().to_le_bytes())
        .chain_update(wasm)
        .chain_update(declared.encode().to_le_bytes())
        .chain_update((input.len() as u64).to_le_bytes())
        .chain_update(input)
        .chain_update(serde_json::to_vec(&(&grants.read, &grants.env)).unwrap_or_default())
        .chain_update(format!("{limits:?}"))
        .finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// A stored run: its trace and what it produced.
#[derive(Serialize, Deserialize)]
struct Entry {
    trace: Vec<Observation>,
    logs: Vec<(Level, String)>,
    denied: Vec<Denial>,
    /// Output paths, in order; the bytes of the n-th are in `files/<n>`.
    files: Vec<String>,
    /// Include paths, in order; the bytes of the n-th are in `includes/<n>`.
    #[serde(default)]
    includes: Vec<String>,
    /// The style section (ABI 1.2).
    #[serde(default)]
    style: Option<String>,
}

const ENTRY: &str = "entry.json";

/// Verified-trace output cache under `$TRUG_CACHE_DIR/modules/out`.
pub struct Cache {
    fs: Filesystem,
    dir: PathBuf,
}

impl Cache {
    pub fn new(fs: &Filesystem, dir: PathBuf) -> Self {
        Self {
            fs: fs.clone(),
            dir,
        }
    }

    /// The stored outcome of `key` if replaying its trace against `sandbox`
    /// gives every answer it recorded.
    pub fn lookup(&self, key: &str, sandbox: &Sandbox) -> Option<Outcome> {
        let fs = &self.fs;
        let dir = self.dir.join(key);
        let entry: Entry = serde_json::from_slice(&fs.read(dir.join(ENTRY)).ok()?).ok()?;
        if !sandbox.replay(&entry.trace) {
            return None;
        }
        let stored = |sub: &str, paths: Vec<String>| {
            let mut out = BTreeMap::new();
            for (n, path) in paths.into_iter().enumerate() {
                let bytes = fs.read(dir.join(sub).join(n.to_string())).ok()?;
                out.insert(path, bytes);
            }
            Some(out)
        };
        Some(Outcome {
            files: stored("files", entry.files)?,
            includes: stored("includes", entry.includes)?,
            style: entry.style,
            trace: entry.trace,
            logs: entry.logs,
            denied: entry.denied,
        })
    }

    /// Replaces the entry of `key`; best effort, since a cache that cannot
    /// be written only costs a run.
    pub fn store(&self, key: &str, outcome: &Outcome) {
        let fs = &self.fs;
        let dir = self.dir.join(key);
        let tmp = self.dir.join(format!("{key}.{}.tmp", std::process::id()));
        let _ = fs.remove_dir_all(&tmp);
        let entry = Entry {
            trace: outcome.trace.clone(),
            logs: outcome.logs.clone(),
            denied: outcome.denied.clone(),
            files: outcome.files.keys().cloned().collect(),
            includes: outcome.includes.keys().cloned().collect(),
            style: outcome.style.clone(),
        };
        let written = (|| {
            for (sub, set) in [("files", &outcome.files), ("includes", &outcome.includes)] {
                fs.create_dir_all(tmp.join(sub))?;
                for (n, bytes) in set.values().enumerate() {
                    fs.write(tmp.join(sub).join(n.to_string()), bytes)?;
                }
            }
            fs.write(tmp.join(ENTRY), serde_json::to_vec(&entry)?)?;
            let _ = fs.remove_dir_all(&dir);
            fs.rename(&tmp, &dir)
        })();
        if written.is_err() {
            let _ = fs.remove_dir_all(&tmp);
        }
    }
}

#[cfg(test)]
mod tests;
