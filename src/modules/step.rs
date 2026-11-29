//! The `modules` build step: resolves and obtains each `[[module]]`, runs it
//! (or replays its verified trace from the output cache) and writes its files
//! into staging. See `docs/wasm-modules.md` §4 and §5.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Error, Obtain, Workspace, obtain};
use crate::config::{Module, ModuleLimits};
use crate::module::{self, Grants, Level, Limits, Observation, Outcome, Runtime, Sandbox};
use crate::packages::{Query, normalize};
use crate::report::{Event, Reporter};

/// What the step needs besides the `[[module]]` list.
pub struct StepRequest<'a> {
    /// The directory of `Trug.toml`.
    pub root: &'a Path,
    /// The cargo target dir the hidden workspace lives under.
    pub target: &'a Path,
    /// Never readable by modules, beside the target dir and `Trug.lock`.
    pub forbidden: &'a [&'a Path],
    pub query: &'a Query,
    /// The app's root package as module input; `null` without a Rust app.
    pub package: serde_json::Value,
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
    /// What the context denied, in call order.
    pub denied: Vec<String>,
    /// Paths to watch: what the module observed and its grants' prefixes.
    pub watch: Vec<PathBuf>,
}

/// Runs every module of `modules` and writes their files into `staging`.
pub fn run(
    modules: &[Module],
    request: &StepRequest<'_>,
    staging: &Path,
) -> Result<Vec<ModuleRun>, Error> {
    if modules.is_empty() {
        return Ok(Vec::new());
    }
    let workspace = Workspace::new(request.root, request.target);
    let resolved = workspace.resolve(modules, request.query)?;
    let mut runtime = None;
    let cache = request
        .cache
        .as_ref()
        .map(|dir| Cache::new(dir.join("out")));
    let mut written: BTreeMap<PathBuf, String> = BTreeMap::new();
    let mut runs = Vec::new();
    for module in modules {
        let key = normalize(&module.package);
        let Some(package) = resolved.iter().find(|r| normalize(&r.name) == key) else {
            return Err(Error::Command(format!(
                "cargo did not resolve module {}",
                module.package
            )));
        };
        let how = obtain(module.build, package)?;
        let wasm_path = match &how {
            Obtain::Prebuilt(path) => path.clone(),
            Obtain::Build => {
                workspace.build(package, request.query, request.jobs, request.quiet)?
            }
        };
        let wasm = std::fs::read(&wasm_path).map_err(|e| Error::Io(wasm_path.clone(), e))?;
        let grants = Grants {
            read: module.read.clone(),
            env: module.env.clone(),
        };
        let mut sandbox = Sandbox::new(request.root, &grants)
            .map_err(Error::Run)?
            .with_limits(limits(module.limits));
        sandbox.forbid(request.target);
        sandbox.forbid(staging);
        for path in request.forbidden {
            sandbox.forbid(path);
        }
        let sandbox = Arc::new(sandbox);
        let input = input(module, request);
        let key = cache_key(&wasm, &input, &grants, &limits(module.limits));
        let (outcome, cached) = match cache.as_ref().and_then(|c| c.lookup(&key, &sandbox)) {
            Some(outcome) => (outcome, true),
            None => {
                let runtime = match &mut runtime {
                    Some(runtime) => runtime,
                    None => runtime.insert(
                        Runtime::new(request.cache.as_ref().map(|d| d.join("compiled")))
                            .map_err(Error::Run)?,
                    ),
                };
                let loaded = runtime.load(&package.name, &wasm).map_err(Error::Run)?;
                let outcome = runtime.run(&loaded, &sandbox, &input).map_err(Error::Run)?;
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
        for denied in &outcome.denied {
            request.reporter.emit(&Event::Warning(&format!(
                "module {} was denied: {denied}; grant it with `read = [...]` or `env = [...]` in its [[module]]",
                package.name
            )));
        }
        let dir = output_dir(module)?;
        let mut files = Vec::new();
        for (rel, bytes) in &outcome.files {
            let path = dir.join(rel);
            if let Some(other) = written.get(&path) {
                return Err(Error::Config(format!(
                    "{} writes {}, which module {other} also writes",
                    package.name,
                    path.display()
                )));
            }
            let to = staging.join(&path);
            if to.exists() {
                return Err(Error::Config(format!(
                    "{} writes {}, which another build step already wrote",
                    package.name,
                    path.display()
                )));
            }
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| Error::Io(parent.to_owned(), e))?;
            }
            std::fs::write(&to, bytes).map_err(|e| Error::Io(to.clone(), e))?;
            written.insert(path.clone(), package.name.clone());
            files.push((path, bytes.len() as u64));
        }
        runs.push(ModuleRun {
            name: package.name.clone(),
            obtained: how.label(),
            cached,
            files,
            denied: outcome.denied.clone(),
            watch: watch_paths(&outcome.trace, &grants, request.root),
        });
    }
    Ok(runs)
}

fn limits(overrides: ModuleLimits) -> Limits {
    let default = Limits::default();
    Limits {
        fuel: overrides.fuel.unwrap_or(default.fuel),
        memory: overrides.memory.unwrap_or(default.memory),
        read_bytes: overrides.read_bytes.unwrap_or(default.read_bytes),
        write_bytes: overrides.write_bytes.unwrap_or(default.write_bytes),
        write_files: overrides.write_files.unwrap_or(default.write_files),
    }
}

/// The input JSON of one `[[module]]` entry.
fn input(module: &Module, request: &StepRequest<'_>) -> Vec<u8> {
    let config = serde_json::to_value(&module.config).unwrap_or(serde_json::Value::Null);
    let input = serde_json::json!({
        "config": config,
        "package": request.package,
        "release": request.release,
    });
    serde_json::to_vec(&input).unwrap_or_default()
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

/// What a run observed and where its grants could match a new file, absolute.
fn watch_paths(trace: &[Observation], grants: &Grants, root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = trace
        .iter()
        .filter_map(|o| match o {
            Observation::Read { path, .. }
            | Observation::List { path, .. }
            | Observation::Stat { path, .. } => Some(root.join(path)),
            Observation::Env { .. } => None,
        })
        .collect();
    for pattern in &grants.read {
        let literal: Vec<&str> = pattern
            .split('/')
            .take_while(|p| !p.contains(['*', '?', '[', '{', '\\']))
            .collect();
        out.push(root.join(literal.join("/")));
    }
    out.sort();
    out.dedup();
    out
}

/// The output cache key of a run: the ABI, the wasm, the input JSON, the
/// grants and the limits.
pub fn cache_key(wasm: &[u8], input: &[u8], grants: &Grants, limits: &Limits) -> String {
    let wasm = Sha256::digest(wasm);
    let digest = Sha256::new()
        .chain_update(module::ABI.to_le_bytes())
        .chain_update(wasm)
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
    denied: Vec<String>,
    /// Output paths, in order; the bytes of the n-th are in `files/<n>`.
    files: Vec<String>,
}

const ENTRY: &str = "entry.json";

/// Verified-trace output cache under `$TRUG_CACHE_DIR/modules/out`.
pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// The stored outcome of `key` if replaying its trace against `sandbox`
    /// gives every answer it recorded.
    pub fn lookup(&self, key: &str, sandbox: &Sandbox) -> Option<Outcome> {
        let dir = self.dir.join(key);
        let entry: Entry = serde_json::from_slice(&std::fs::read(dir.join(ENTRY)).ok()?).ok()?;
        if !sandbox.replay(&entry.trace) {
            return None;
        }
        let mut files = BTreeMap::new();
        for (n, path) in entry.files.into_iter().enumerate() {
            let bytes = std::fs::read(dir.join("files").join(n.to_string())).ok()?;
            files.insert(path, bytes);
        }
        Some(Outcome {
            files,
            trace: entry.trace,
            logs: entry.logs,
            denied: entry.denied,
        })
    }

    /// Replaces the entry of `key`; best effort, since a cache that cannot
    /// be written only costs a run.
    pub fn store(&self, key: &str, outcome: &Outcome) {
        let dir = self.dir.join(key);
        let tmp = self.dir.join(format!("{key}.{}.tmp", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let entry = Entry {
            trace: outcome.trace.clone(),
            logs: outcome.logs.clone(),
            denied: outcome.denied.clone(),
            files: outcome.files.keys().cloned().collect(),
        };
        let written = (|| {
            std::fs::create_dir_all(tmp.join("files"))?;
            for (n, bytes) in outcome.files.values().enumerate() {
                std::fs::write(tmp.join("files").join(n.to_string()), bytes)?;
            }
            std::fs::write(tmp.join(ENTRY), serde_json::to_vec(&entry)?)?;
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::rename(&tmp, &dir)
        })();
        if written.is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
}

#[cfg(test)]
mod tests;
