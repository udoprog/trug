//! The build pipeline: hooks, cargo, wasm-bindgen, the output index.html, the dist swap.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fmt;
use std::io::{self, IsTerminal, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cargo_metadata::diagnostic::{Diagnostic, DiagnosticLevel};
use cargo_metadata::{Message, Metadata, PackageId};
use sha2::{Digest, Sha256};

use terrarium_core::Filesystem;

use crate::bindgen::Cache;
use crate::config::{Config, Hook, Paths, Stage};
use crate::dist::{Place, Staging};
use crate::hooks::Declared;
use crate::html::{self, Directive};
use crate::inputs::{Inputs, absolute};
use crate::packages::{Packages, Query};
use crate::report::{Event, Reporter, SourceLocation, command_line};
use crate::stage::{Blob, Outputs, Value, in_staging, stage};
use crate::stamp::{Before, Hash, Key, Seen, Slot, Walk};
use crate::stop::Stop;

pub use crate::stage::StepId;

pub const WASM_TARGET: &str = "wasm32-unknown-unknown";

#[derive(Debug)]
pub enum Error {
    Io(PathBuf, io::Error),
    Packages(crate::packages::Error),
    Html(String),
    Hook(String),
    /// `message` is the one-line failure; `output` holds cargo's error diagnostics and
    /// build-script output, which already went to the terminal.
    Cargo {
        message: String,
        output: String,
    },
    Bindgen(String),
    Css(String),
    /// A stylesheet is over `[style] budget`.
    Budget(String),
    /// `[style] classes` could not be generated, or is stale under `--locked`.
    Classes(String),
    Modules(crate::modules::Error),
    Config(crate::config::Error),
    /// [`crate::Query::stop`] ended it.
    Stopped,
    /// The build failed with `error` after reading `inputs`.
    Failed {
        error: Box<Error>,
        inputs: Inputs,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Error::Packages(error) => error.fmt(f),
            Error::Html(m)
            | Error::Hook(m)
            | Error::Cargo { message: m, .. }
            | Error::Bindgen(m)
            | Error::Css(m)
            | Error::Budget(m)
            | Error::Classes(m) => m.fmt(f),
            Error::Modules(error) => error.fmt(f),
            Error::Config(error) => error.fmt(f),
            Error::Stopped => f.write_str("the build was stopped"),
            Error::Failed { error, .. } => error.fmt(f),
        }
    }
}

static NO_INPUTS: Inputs = Inputs::new();

impl Error {
    /// What the build had read when it failed, the failed step's reads included: what
    /// `trug serve` should watch for this failure to be fixed.
    pub fn inputs(&self) -> &Inputs {
        match self {
            Error::Failed { inputs, .. } => inputs,
            _ => &NO_INPUTS,
        }
    }

    /// The error with what the terminal already showed of cargo, without ANSI codes: for a page.
    pub fn detail(&self) -> String {
        match self {
            Error::Failed { error, .. } => error.detail(),
            Error::Cargo { message, output } if !output.is_empty() => {
                format!("{message}\n\n{}", strip_ansi(output).trim_end())
            }
            _ => self.to_string(),
        }
    }
}

/// `text` without ANSI escape sequences.
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
        } else if chars.next_if_eq(&'[').is_some() {
            while chars.next().is_some_and(|c| !('@'..='~').contains(&c)) {}
        }
    }
    out
}

impl std::error::Error for Error {}

impl From<crate::packages::Error> for Error {
    fn from(error: crate::packages::Error) -> Self {
        Error::Packages(error)
    }
}

#[derive(Clone, Debug)]
pub struct BuildRequest {
    /// What the build reads and writes. What it runs, cargo and the hooks among it, uses the
    /// machine's own, so only a page without either can be built in another.
    pub fs: Filesystem,
    pub config: Config,
    /// The directory holding Trug.toml.
    pub root: PathBuf,
    /// Cargo flags; `manifest_path` is overridden by the rust link.
    pub query: Query,
    pub release: bool,
    pub jobs: Option<u32>,
    /// Prefix of every URL in the output html; overrides the document's base tag.
    pub public_url: Option<String>,
    /// Passes `--quiet` to cargo.
    pub quiet: bool,
    /// Passes `--color always` to cargo and keeps colour in the diagnostics written to stderr;
    /// `--color never` and plain diagnostics otherwise.
    pub color: bool,
    /// Gets the build's progress; silent by default.
    pub reporter: Reporter,
}

#[derive(Debug, Default)]
pub struct Report {
    pub steps: Vec<(&'static str, Duration)>,
    pub dist: PathBuf,
    pub public_url: String,
    /// What the build wrote to dist, in the order it was written.
    pub files: Vec<Output>,
    /// Each `rel="scss"` stylesheet, in the page's order.
    pub stylesheets: Vec<Stylesheet>,
    /// Whether wasm-opt ran.
    pub wasm_opt: WasmOpt,
    /// The wasm's size before wasm-opt, when it ran.
    pub wasm_unoptimized: Option<u64>,
    /// Each `[[module]]` entry's run, in order.
    pub modules: Vec<crate::modules::step::ModuleRun>,
    /// What the build's steps read, for `trug serve` to watch.
    pub inputs: Inputs,
    /// The `cargo metadata` the build ran or reused, if it was a Rust app.
    pub metadata: Option<Arc<Metadata>>,
    /// The steps that ran, in order.
    pub ran: Vec<StepId>,
    /// The steps whose last outputs were used again; `Module(0)` stands for every module.
    pub reused: Vec<StepId>,
}

/// A compiled `rel="scss"` stylesheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stylesheet {
    /// The file its link names, relative to the project root when below it.
    pub source: PathBuf,
    /// Of the compiled CSS in bytes, without a source map; after pruning.
    pub size: u64,
    /// With `[style] prune`, what it dropped.
    pub pruned: Option<crate::prune::Pruned>,
}

/// The compiled size `outputs` of a style step records, for Sass, and what pruning dropped.
fn style_size(outputs: &Outputs) -> (Option<u64>, Option<crate::prune::Pruned>) {
    match &outputs.value {
        Value::Style {
            compiled, pruned, ..
        } => (*compiled, pruned.clone()),
        _ => (None, None),
    }
}

impl Stylesheet {
    fn new(
        style: &Style,
        (size, pruned): (Option<u64>, Option<crate::prune::Pruned>),
        root: &Path,
    ) -> Option<Self> {
        let size = size?;
        let source = style
            .path
            .strip_prefix(absolute(root))
            .unwrap_or(&style.path);
        Some(Self {
            source: source.to_owned(),
            size,
            pruned,
        })
    }

    /// What is wrong with it under a `[style] budget` of `budget` bytes.
    pub(crate) fn over_budget(&self, budget: u64) -> Option<String> {
        (self.size > budget).then(|| {
            format!(
                "{}: the compiled stylesheet is {} bytes, over the [style] budget of {budget} \
                 bytes",
                self.source.display(),
                self.size
            )
        })
    }
}

/// A file or directory the build wrote to dist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub kind: OutputKind,
    /// Relative to dist.
    pub path: PathBuf,
    /// In bytes; the sum of its files for a directory.
    pub size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputKind {
    Html,
    Wasm,
    Js,
    Style,
    Icon,
    /// A copied directory with this many files.
    Assets(usize),
    /// A file copied unchanged by a `rel="copy-file"` link.
    File,
    /// A file a module wrote.
    Module,
}

/// Whether and why wasm-opt ran.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WasmOpt {
    /// Dev builds never run it.
    #[default]
    DevBuild,
    /// `[build] wasm_opt = false`.
    Disabled,
    /// No wasm-opt could be found or downloaded.
    Missing,
    Ran,
    /// This wasm was optimized by an earlier build.
    Cached,
    /// The site has no Rust app, so there is no wasm.
    NoApp,
}

struct Timer<'a> {
    report: &'a mut Report,
    reporter: &'a Reporter,
    stop: &'a Stop,
}

impl Timer<'_> {
    fn step<T>(
        &mut self,
        step: &'static str,
        child_output: bool,
        f: impl FnOnce() -> Result<T, Error>,
    ) -> Result<T, Error> {
        if self.stop.is_stopped() {
            return Err(Error::Stopped);
        }
        self.reporter
            .emit(&Event::StepStarted { step, child_output });
        let start = Instant::now();
        let result = f();
        let took = start.elapsed();
        self.reporter.emit(&match result {
            Ok(_) => Event::StepFinished { step, took },
            Err(_) => Event::StepFailed { step, took },
        });
        self.report.steps.push((step, took));
        result
    }
}

/// Builds once, with no records of earlier builds: every step runs.
pub fn build(request: &BuildRequest) -> Result<Report, Error> {
    Pipeline::new(request.clone()).build()
}

/// A build's steps and the record of each one's last run. [`Pipeline::build`] runs again only
/// the steps whose configuration, inputs or upstream outputs changed since their record, and
/// reuses the outputs of the rest; staging is still assembled whole and swapped over dist.
pub struct Pipeline {
    request: BuildRequest,
    records: Records,
    config_file: Option<ConfigFile>,
    /// `Trug.toml` as the last build read it, before `dist` was applied.
    read: Option<Config>,
    /// The file the last build read its config from.
    read_path: Option<PathBuf>,
    /// The config file's warnings the last build gave, so a rebuild repeats none of them.
    warned: Vec<String>,
    /// Told of each file trug writes outside dist, before it is written.
    on_write: Option<OnWrite>,
}

/// See [`Pipeline::on_write`].
type OnWrite = Box<dyn Fn(&Path, &[u8]) + Send>;

/// The `Trug.toml` a [`Pipeline`] reads again before each build, as
/// [`crate::config::read`] reads it.
#[derive(Clone, Debug)]
pub struct ConfigFile {
    pub path: PathBuf,
    /// Overrides its `[build] dist`.
    pub dist: Option<PathBuf>,
    /// A missing file is the default configuration rather than an error, and a `Trunk.toml`
    /// beside it is read in its place.
    pub optional: bool,
}

impl ConfigFile {
    fn load(&self, fs: &Filesystem) -> Result<crate::config::Loaded, crate::config::Error> {
        crate::config::read(fs, &self.path, self.optional)
    }

    /// Every file whose change may change what [`ConfigFile::load`] reads.
    fn candidates(&self) -> Vec<PathBuf> {
        crate::config::candidates(&self.path, self.optional)
    }
}

#[derive(Default)]
struct Records {
    /// The target html.
    plan: Inputs,
    /// The page and Trug.toml, which are read before there is a `start`.
    before: Before,
    /// The first file time after its staging directory was made, before any step ran.
    start: Option<std::time::SystemTime>,
    /// What the last build left out of the trees it read.
    walk: Option<Walk>,
    /// One per `[[hooks]]` entry: the files it wrote into staging.
    hooks: Vec<Slot<HookRun>>,
    /// The declared hooks' inputs and outputs, as the last build resolved them.
    declared: Vec<Declared>,
    metadata: Slot<Arc<Metadata>>,
    styles: Vec<Slot<Outputs>>,
    modules: Slot<Vec<Outputs>>,
    statics: Vec<Slot<Outputs>>,
    cargo: Slot<Built>,
    bindgen: Slot<Bindgen>,
    wasm_opt: Slot<Optimized>,
}

/// What one hook wrote into staging, relative to it: written again when the hook is skipped.
type HookRun = Arc<[(PathBuf, Arc<[u8]>)]>;

/// The wasm-bindgen files after wasm-opt, as the html loads them.
#[derive(Clone)]
struct Optimized {
    outputs: Outputs,
    ran: WasmOpt,
    unoptimized: Option<u64>,
}

impl Pipeline {
    pub fn new(request: BuildRequest) -> Self {
        Self {
            request,
            records: Records::default(),
            config_file: None,
            read: None,
            read_path: None,
            warned: Vec::new(),
            on_write: None,
        }
    }

    /// Calls `f` with each file a build writes outside dist (the `[style] classes` file) and
    /// its new contents, just before writing it: a watcher can expect the change.
    pub fn on_write(&mut self, f: impl Fn(&Path, &[u8]) + Send + 'static) {
        self.on_write = Some(Box::new(f));
    }

    /// Reads `file` at the start of every build, so its edits apply to the next one; a file
    /// that fails to load fails that build.
    pub fn with_config_file(mut self, mut file: ConfigFile) -> Self {
        let fs = &self.request.fs;
        // Named as the root is when it is there, so that it is not watched under a second name.
        let root = &self.request.root;
        let real = |dir: &Path| fs.canonicalize(dir).ok();
        if let (Some(dir), Some(name)) = (file.path.parent(), file.path.file_name())
            && real(dir).is_some_and(|dir| real(root) == Some(dir))
        {
            file.path = root.join(name);
        }
        self.config_file = Some(file);
        self
    }

    /// The request the next build runs with, its config as the last build read it.
    pub fn request(&self) -> &BuildRequest {
        &self.request
    }

    /// `Trug.toml` as the last build read it, before [`ConfigFile::dist`] was applied; `None`
    /// without a config file or before a build has read it.
    pub fn config_read(&self) -> Option<&Config> {
        self.read.as_ref()
    }

    /// The file [`Pipeline::config_read`] came from: the config file, or the `Trunk.toml` read
    /// in its place. `None` when it was the default configuration.
    pub fn config_read_path(&self) -> Option<&Path> {
        self.read_path.as_deref()
    }

    /// Runs the steps that are dirty, then stages every step's outputs and swaps them over
    /// dist. Dirtiness is decided by fingerprints, never by which files a watcher saw change.
    pub fn build(&mut self) -> Result<Report, Error> {
        match self.run() {
            Ok(mut report) => {
                report.inputs = self.inputs();
                Ok(report)
            }
            Err(error) => {
                // What it ran failed for having been ended.
                let error = if self.request.query.stop.is_stopped() {
                    Error::Stopped
                } else {
                    error
                };
                Err(Error::Failed {
                    error: Box::new(error),
                    inputs: self.inputs(),
                })
            }
        }
    }

    /// What every step read and watches, failed ones included: what `trug serve` watches.
    pub fn inputs(&self) -> Inputs {
        let records = &self.records;
        let mut inputs = records.plan.clone();
        for slot in &records.hooks {
            slot.add_inputs(&mut inputs);
        }
        records.metadata.add_inputs(&mut inputs);
        for slot in records.styles.iter().chain(&records.statics) {
            slot.add_inputs(&mut inputs);
        }
        records.modules.add_inputs(&mut inputs);
        records.cargo.add_inputs(&mut inputs);
        records.bindgen.add_inputs(&mut inputs);
        records.wasm_opt.add_inputs(&mut inputs);
        inputs
    }

    /// Whether a change to `path` (absolute) could reach any step.
    pub fn reads(&self, path: &Path) -> bool {
        let inputs = self.inputs();
        inputs.files.contains(path)
            || inputs.dirs.contains(path)
            || path.parent().is_some_and(|dir| inputs.dirs.contains(dir))
            || inputs.trees.iter().any(|tree| path.starts_with(tree))
            || self.records.declared.iter().any(|d| d.matches(path))
    }

    /// The inputs which may have changed since the last build's steps read them. Those written
    /// while a step ran are among them, whether or not it read them before.
    pub fn stale(&mut self) -> Vec<PathBuf> {
        let records = &mut self.records;
        let mut stale: BTreeSet<_> = records.before.stale(&self.request.fs).cloned().collect();
        let (Some(walk), Some(start)) = (&records.walk, records.start) else {
            return stale.into_iter().collect();
        };
        for slot in &mut records.hooks {
            slot.stale(walk, start, &mut stale);
        }
        records.metadata.stale(walk, start, &mut stale);
        for slot in records.styles.iter_mut().chain(&mut records.statics) {
            slot.stale(walk, start, &mut stale);
        }
        records.modules.stale(walk, start, &mut stale);
        records.cargo.stale(walk, start, &mut stale);
        records.bindgen.stale(walk, start, &mut stale);
        records.wasm_opt.stale(walk, start, &mut stale);
        stale.into_iter().collect()
    }

    /// Drops every record, so the next build runs every step.
    pub fn forget(&mut self) {
        self.records = Records::default();
    }

    /// Builds, reusing each step's record when it is clean. Every step returns its
    /// [`Outputs`]; [`stage`] writes them all into staging once the last has run.
    fn run(&mut self) -> Result<Report, Error> {
        let Pipeline {
            request,
            records,
            config_file,
            read,
            read_path,
            warned,
            on_write,
        } = self;
        let fs = &request.fs.clone();
        records.before = Before::default();
        if let Some(file) = config_file {
            // Until it loads, what the last good plan read is still watched.
            for path in file.candidates() {
                let path = absolute(&path);
                records.before.note(fs, path.clone());
                records.plan.files.insert(path);
            }
            let loaded = file.load(fs).map_err(Error::Config)?;
            for warning in loaded.warnings.iter().filter(|w| !warned.contains(w)) {
                request.reporter.emit(&Event::Warning(warning));
            }
            *warned = loaded.warnings;
            request.config = loaded.config.clone();
            if let Some(dist) = &file.dist {
                request.config.build.dist = Some(dist.clone());
            }
            *read = Some(loaded.config);
            *read_path = loaded.path;
        }
        let paths = request.config.paths(&request.root);
        let mut report = Report {
            dist: paths.dist.clone(),
            ..Report::default()
        };
        let reporter = &request.reporter;
        let stop = &request.query.stop;
        let mut timer = Timer {
            report: &mut report,
            reporter,
            stop,
        };
        records.plan = Inputs::new();
        if let Some(file) = config_file {
            for path in file.candidates() {
                records.plan.files.insert(absolute(&path));
            }
        }
        let page = absolute(&paths.target);
        records.before.note(fs, page.clone());
        records.plan.files.insert(page);
        let html = fs
            .read_to_string(&paths.target)
            .map_err(|e| Error::Io(paths.target.clone(), e))?;
        if let Some(line) = html::missed_directive(&html) {
            return Err(Error::Html(format!(
                "{}:{line}: this `<link data-trug>` is no link to a browser: it is in the text of \
                 an element such as <title>, or a tag or quote before it is never closed; write \
                 `&lt;link` where text is meant",
                paths.target.display()
            )));
        }
        let directives = html::directives(&html);
        let base = html::public_url_base(&html);
        let public_url = public_url_of(request, base.as_ref());
        timer.report.public_url = public_url.clone();
        let plan = Plan::new(fs, &directives, &paths)?;
        let not_found = request
            .config
            .build
            .not_found
            .as_deref()
            .map(crate::manifest::not_found_path)
            .transpose()?;
        if plan.rust_app {
            classes_file(&request.config.style, &plan.manifest)?;
        }
        crate::dist::check(
            fs,
            &paths.dist,
            &dist_keep(fs, &request.config, &paths, &directives),
        )
        .map_err(|e| Error::Io(paths.dist.clone(), e))?;
        let mut walk = Walk {
            fs: fs.clone(),
            skip: vec![
                paths.dist.clone(),
                crate::dist::real(fs, &paths.dist),
                paths.root.join("target"),
            ],
            staging_prefix: crate::dist::sibling_prefix(&paths.dist),
            beside: None,
        };

        let mut query = request.query.clone();
        query.manifest_path = Some(plan.manifest.clone());
        query.target = Some(WASM_TARGET.to_owned());

        // One `cargo metadata` per build at most: the app's, or without one the packages
        // `--manifest-path` names to style with. Its errors are reported as a failed
        // stylesheet when one needs it.
        let first_scss = plan.styles.iter().find(|style| style.scss);
        let metadata_query = if plan.rust_app {
            Some(query.clone())
        } else if let (Some(_), Some(manifest)) = (first_scss, &request.query.manifest_path) {
            let mut query = query.clone();
            query.manifest_path = Some(manifest.clone());
            Some(query)
        } else {
            None
        };
        let metadata_key = metadata_query
            .as_ref()
            .map(|query| Key::new("metadata").debug(query).finish());

        // Refused before the hooks run, and before a dist holding trug's caches is taken for
        // another tool's. The app's metadata is read after the hooks, which may change it, so
        // unless the last build's still holds cargo is asked for the directory alone. Without
        // hooks and with a dist to replace, the check below comes before any step.
        let target = if !plan.rust_app {
            Some(paths.root.join("target"))
        } else if let Some((metadata, _)) = metadata_key
            .as_ref()
            .and_then(|key| records.metadata.reuse(key, &walk))
        {
            Some(metadata.target_directory.clone().into_std_path_buf())
        } else if !request.config.hooks.is_empty()
            || crate::dist::check_replaceable(fs, &paths.dist).is_err()
        {
            crate::modules::cargo_target_dir(&plan.manifest, stop)
        } else {
            None
        };
        if let Some(target) = target {
            check_caches(fs, &paths, &target)?;
        }

        let staging =
            Staging::create(fs, &paths.dist).map_err(|e| Error::Io(paths.dist.clone(), e))?;
        walk.start_beside(staging.parent());
        records.walk = Some(walk.clone());
        // By the clock files get their times from, unlike `since`, so that nothing written before
        // the build counts.
        let made = fs.metadata(staging.path()).and_then(|meta| meta.modified());
        let tick = std::time::Duration::from_nanos(1);
        records.start = made
            .ok()
            .and_then(|made| made.checked_add(tick))
            .map(Into::into);
        let mut steps: Vec<(StepId, Outputs)> = Vec::new();

        if !request.config.hooks.is_empty() {
            let hooks = &request.config.hooks;
            records.hooks.resize_with(hooks.len(), Slot::default);
            let mut declared = Vec::with_capacity(hooks.len());
            for hook in hooks {
                declared.push(
                    Declared::new(hook, &paths.root)
                        .map_err(|e| Error::Hook(format!("hook `{}`: {e}", hook.command)))?,
                );
            }
            records.declared = declared.iter().flatten().cloned().collect();
            // A declared hook is skipped when its inputs and configuration are as they were
            // and its outputs exist; the rest always run.
            let mut planned: Vec<_> = hooks
                .iter()
                .zip(&declared)
                .zip(&mut records.hooks)
                .map(|((hook, declared), slot)| {
                    let files = declared.as_ref().map(|d| d.files(&walk));
                    let key = Key::new("hook").debug(hook).debug(&files).finish();
                    let reused = declared
                        .as_ref()
                        .filter(|d| d.outputs_exist(fs))
                        .and_then(|_| slot.reuse(&key, &walk))
                        .map(|(run, _)| run);
                    (hook, files, slot, key, reused)
                })
                .collect();
            let restore = |run: &HookRun| -> Result<(), Error> {
                for (path, bytes) in run.iter() {
                    let to = staging.path().join(path);
                    crate::stage::create_parent_in(fs, staging.path(), path)?;
                    fs.write(&to, bytes).map_err(|e| Error::Io(to.clone(), e))?;
                }
                Ok(())
            };
            if planned.iter().all(|(.., reused)| reused.is_some()) {
                for (.., reused) in &planned {
                    if let Some(run) = reused {
                        in_staging(fs, staging.path(), restore(run))?;
                    }
                }
                timer.report.reused.push(StepId::Hooks);
            } else {
                timer.step("hooks", true, || {
                    for (hook, files, slot, key, reused) in &mut planned {
                        if let Some(run) = reused {
                            in_staging(fs, staging.path(), restore(run))?;
                            continue;
                        }
                        slot.run(
                            *key,
                            &walk,
                            |seen| {
                                match files {
                                    Some(files) => seen.inputs.files.extend(files.iter().cloned()),
                                    None => seen.unknown = true,
                                }
                                let run =
                                    run_hook(fs, hook, &paths, staging.path(), reporter, stop);
                                in_staging(fs, staging.path(), run)
                            },
                            |_| [0; 32],
                        )?;
                    }
                    Ok(())
                })?;
                timer.report.ran.push(StepId::Hooks);
                // The steps after read what the hooks wrote; written within the racy margin of
                // their start, it would count as changed while they ran and rerun them next time.
                if hooks.iter().any(|hook| !hook.outputs.is_empty()) {
                    std::thread::sleep(crate::stamp::RACY_MARGIN.saturating_mul(2));
                }
            }
            let outputs = in_staging(fs, staging.path(), hook_outputs(fs, staging.path()))?;
            steps.push((StepId::Hooks, outputs));
        } else {
            // What a step read which there no longer is changes nothing.
            records.hooks.clear();
            records.declared.clear();
        }

        let metadata = match metadata_query.as_ref().zip(metadata_key) {
            Some((query, key)) => {
                let found = match records.metadata.reuse(&key, &walk) {
                    Some(found) => {
                        timer.report.reused.push(StepId::Metadata);
                        found
                    }
                    None => {
                        timer.report.ran.push(StepId::Metadata);
                        records
                            .metadata
                            .run(key, &walk, |seen| run_metadata(query, seen), hash_metadata)
                            .map_err(|e| match first_scss {
                                Some(style) => Error::Css(format!("{}: {e}", style.path.display())),
                                None => Error::Packages(e),
                            })?
                    }
                };
                if plan.rust_app {
                    check_caches(fs, &paths, found.0.target_directory.as_std_path())?;
                }
                walk.skip
                    .push(found.0.target_directory.clone().into_std_path_buf());
                records.walk = Some(walk.clone());
                Some(found)
            }
            None => {
                records.metadata = Slot::default();
                None
            }
        };
        let metadata_hash = metadata.as_ref().map_or([0; 32], |(_, hash)| *hash);
        let app_package = module_metadata_package(fs, &query, metadata.as_ref().map(|(m, _)| &**m))
            .filter(|_| plan.rust_app)
            .map(|package| package.id.repr.clone());

        records.styles.resize_with(plan.styles.len(), Slot::default);
        let mut styles: Vec<_> = plan
            .styles
            .iter()
            .zip(&mut records.styles)
            .map(|(style, slot)| {
                let key = Key::new("style")
                    .path(&style.path)
                    .debug(&(style.at, style.scss, request.release))
                    .debug(&request.config.style)
                    .str(&public_url)
                    .bytes(&metadata_hash)
                    .finish();
                let reused = slot.reuse(&key, &walk).map(|(outputs, _)| outputs);
                (style, slot, key, reused)
            })
            .collect();
        let reran: Vec<usize> = (0..styles.len())
            .filter(|n| styles.get(*n).is_some_and(|(.., reused)| reused.is_none()))
            .collect();
        if !reran.is_empty() {
            timer.step("styles", false, || {
                let mut packages = None;
                let mut pruner = None;
                for (style, slot, key, reused) in &mut styles {
                    if reused.is_some() {
                        continue;
                    }
                    let (outputs, _) = slot.run(
                        *key,
                        &walk,
                        |seen| {
                            if style.scss && packages.is_none() {
                                let css = |e: crate::packages::Error| {
                                    Error::Css(format!("{}: {e}", style.path.display()))
                                };
                                packages = Some(match &metadata {
                                    Some((metadata, _)) => Some(
                                        crate::packages::style_packages(fs, metadata)
                                            .map_err(css)?,
                                    ),
                                    None => None,
                                });
                            }
                            if style.scss && pruner.is_none() {
                                pruner = Some(
                                    match (&metadata, packages.as_ref().and_then(Option::as_ref)) {
                                        (Some((metadata, _)), Some(packages)) => pruner_for(
                                            request,
                                            metadata,
                                            packages,
                                            app_package.as_deref(),
                                            plan.rust_app.then_some(plan.manifest.as_path()),
                                        )
                                        .map_err(|e| {
                                            Error::Css(format!("{}: {e}", style.path.display()))
                                        })?,
                                        _ => None,
                                    },
                                );
                            }
                            run_style(
                                fs,
                                style,
                                packages.as_ref().and_then(Option::as_ref),
                                pruner.as_ref().and_then(Option::as_ref),
                                app_package.as_deref(),
                                &public_url,
                                !request.release,
                                reporter,
                                &mut seen.inputs,
                            )
                        },
                        Outputs::hash,
                    )?;
                    *reused = Some(outputs);
                }
                Ok(())
            })?;
        }
        for (n, (style, .., outputs)) in styles.into_iter().enumerate() {
            let outputs = outputs.unwrap_or_default();
            timer.report.stylesheets.extend(Stylesheet::new(
                style,
                style_size(&outputs),
                &paths.root,
            ));
            let id = StepId::Style(n);
            if reran.contains(&n) {
                timer.report.ran.push(id);
            } else {
                timer.report.reused.push(id);
            }
            steps.push((id, outputs));
        }

        if let Some(budget) = request.config.style.budget {
            let over: Vec<_> = timer
                .report
                .stylesheets
                .iter()
                .filter_map(|stylesheet| stylesheet.over_budget(budget))
                .collect();
            if !over.is_empty() {
                return Err(Error::Budget(over.join("\n")));
            }
        }

        // Only an app's metadata reaches cargo and the modules.
        let metadata = metadata.filter(|_| plan.rust_app);

        if !request.config.modules.is_empty() {
            let package = module_package(fs, &query, metadata.as_ref().map(|(m, _)| &**m));
            let dependencies =
                module_dependencies(fs, &query, metadata.as_ref().map(|(m, _)| &**m));
            let key = Key::new("modules")
                .debug(&request.config.modules)
                .debug(&package)
                .debug(&dependencies)
                .debug(&(&request.query, request.release))
                .finish();
            let outputs = match records.modules.reuse(&key, &walk) {
                Some((outputs, _)) => {
                    timer.report.reused.push(StepId::Module(0));
                    outputs
                }
                None => {
                    timer.report.ran.push(StepId::Module(0));
                    let metadata = metadata.as_ref().map(|(m, _)| &**m);
                    let (outputs, _) = timer.step("modules", true, || {
                        records.modules.run(
                            key,
                            &walk,
                            |seen| {
                                let runs = run_modules(
                                    request,
                                    &paths,
                                    package,
                                    metadata,
                                    &dependencies,
                                    staging.path(),
                                )
                                .inspect_err(|error| {
                                    if let Error::Modules(crate::modules::Error::Failed {
                                        watch,
                                        ..
                                    }) = error
                                    {
                                        seen.watch.extend(watch.iter().cloned());
                                    }
                                })?;
                                Ok(runs
                                    .into_iter()
                                    .map(|output| {
                                        seen.inputs.extend(output.run.inputs.clone());
                                        seen.watch.extend(output.run.watch.iter().cloned());
                                        let mut outputs = Outputs {
                                            includes: output
                                                .includes
                                                .into_iter()
                                                .map(|(path, bytes)| (path, bytes.into()))
                                                .collect(),
                                            ..Outputs::default()
                                        };
                                        for (path, bytes) in output.files {
                                            outputs = outputs.file(
                                                path,
                                                Blob::Bytes(bytes.into()),
                                                OutputKind::Module,
                                            );
                                        }
                                        outputs.value = Value::Module(output.run);
                                        outputs
                                    })
                                    .collect::<Vec<_>>())
                            },
                            |outputs| {
                                let mut key = Key::new("modules-out");
                                for outputs in outputs {
                                    key = key.bytes(&outputs.hash());
                                }
                                key.finish()
                            },
                        )
                    })?;
                    outputs
                }
            };
            for (n, outputs) in outputs.into_iter().enumerate() {
                if let Value::Module(run) = &outputs.value {
                    timer.report.modules.push(run.clone());
                }
                steps.push((StepId::Module(n), outputs));
            }
        } else {
            records.modules = Slot::default();
        }

        // After the modules, whose style sections it holds, and before cargo, which reads it.
        write_classes(request, &plan, &steps, on_write.as_ref())?;

        // Checked whether or not there is an app to read them.
        let includes = crate::stage::include_set(
            steps
                .iter()
                .filter(|(id, _)| matches!(id, StepId::Module(_)))
                .map(|(_, outputs)| outputs),
        )?;

        records
            .statics
            .resize_with(plan.statics.len(), Slot::default);
        for (n, ((at, item), slot)) in plan.statics.iter().zip(&mut records.statics).enumerate() {
            let id = StepId::Static(n);
            let key = Key::new("static")
                .debug(&(at, item, directives.get(*at)))
                .str(&public_url)
                .finish();
            let outputs = match slot.reuse(&key, &walk) {
                Some((outputs, _)) => {
                    timer.report.reused.push(id);
                    outputs
                }
                None => {
                    timer.report.ran.push(id);
                    let run = |seen: &mut Seen| {
                        item.sources(&mut seen.inputs);
                        static_outputs(fs, item, *at, &directives, &public_url)
                    };
                    slot.run(key, &walk, run, Outputs::hash)?.0
                }
            };
            steps.push((id, outputs));
        }

        let mut cargo_built = None;
        // Held until dist has what is used of it.
        let mut cache = None;
        if let Some((metadata, metadata_hash)) = &metadata {
            // A hook that does not declare what it reads may write anywhere, so cargo's own
            // fingerprints are the check. A declared hook's outputs that the crate reads are
            // in cargo's dep-info like any other source.
            let hooks = request.config.hooks.iter().any(|hook| !hook.declared());
            // Under the target dir, which cargo's dep-info inputs leave out: the key holds it.
            let include_dir = include_dir(fs, metadata, &query);
            let include_hash = crate::stage::stage_includes(fs, &includes, &include_dir)?;
            let key = Key::new("cargo")
                .debug(&(&query, request.release, request.jobs))
                .bytes(metadata_hash)
                .bytes(&include_hash)
                .finish();
            let wasm = match records.cargo.reuse(&key, &walk) {
                Some(found) => {
                    timer.report.reused.push(StepId::Cargo);
                    found
                }
                None => {
                    timer.report.ran.push(StepId::Cargo);
                    let metadata_inputs = records.metadata.inputs().cloned().unwrap_or_default();
                    timer.step("cargo", true, || {
                        records.cargo.run(
                            key,
                            &walk,
                            |seen| {
                                let default_run =
                                    module_metadata_package(fs, &query, Some(&**metadata))
                                        .and_then(|package| package.default_run.as_deref());
                                let built =
                                    cargo_build(fs, &query, request, &include_dir, default_run);
                                let (inputs, found) = cargo_inputs(
                                    fs,
                                    metadata,
                                    built.as_ref().ok().map(|b| &b.wasm),
                                );
                                seen.inputs = inputs;
                                seen.inputs.extend(metadata_inputs);
                                seen.unknown = hooks || !found;
                                let built = built?;
                                seen.guards.push(built.wasm.clone());
                                Ok(built)
                            },
                            |built| {
                                Key::new("wasm")
                                    .path(&built.wasm)
                                    .stat(fs, &built.wasm)
                                    .finish()
                            },
                        )
                    })?
                }
            };
            let target = metadata.target_directory.as_std_path();
            let outputs = Cache::open(fs, target, &app_key(fs, metadata, &query))
                .map_err(|e| Error::Io(crate::bindgen::dir(target), e))?;
            let key = Key::new("bindgen")
                .bytes(&wasm.1)
                .bytes(metadata_hash)
                .finish();
            let built = match records.bindgen.reuse(&key, &walk) {
                Some(found) => {
                    timer.report.reused.push(StepId::Bindgen);
                    found
                }
                None => {
                    timer.report.ran.push(StepId::Bindgen);
                    timer.step("wasm-bindgen", false, || {
                        records.bindgen.run(
                            key,
                            &walk,
                            |seen| {
                                let built = run_bindgen(
                                    fs,
                                    metadata,
                                    &wasm.0.wasm,
                                    &outputs,
                                    reporter,
                                    stop,
                                )?;
                                seen.guards.push(built.dir.join(&built.wasm));
                                seen.guards
                                    .push(built.dir.join(format!("{}.js", built.name)));
                                Ok(built)
                            },
                            |built| Key::new("bindgen-out").debug(built).finish(),
                        )
                    })?
                }
            };
            let key = Key::new("wasm-opt")
                .bytes(&built.1)
                .debug(&(request.release, request.config.build.wasm_opt))
                .finish();
            let optimized = match records.wasm_opt.reuse(&key, &walk) {
                Some((optimized, _)) => {
                    timer.report.reused.push(StepId::WasmOpt);
                    optimized
                }
                None => {
                    timer.report.ran.push(StepId::WasmOpt);
                    let run = |seen: &mut Seen| {
                        let mut built = built.0.clone();
                        let (ran, unoptimized) = if !request.release {
                            (WasmOpt::DevBuild, None)
                        } else if request.config.build.wasm_opt == Some(false) {
                            (WasmOpt::Disabled, None)
                        } else {
                            let before = fs.metadata(built.dir.join(&built.wasm)).map(|m| m.len());
                            let ran = timer.step("wasm-opt", false, || {
                                built
                                    .optimize(fs, |from, to| run_wasm_opt(from, to, reporter, stop))
                            })?;
                            let unoptimized = matches!(ran, WasmOpt::Ran | WasmOpt::Cached)
                                .then(|| before.ok())
                                .flatten();
                            (ran, unoptimized)
                        };
                        let outputs = built.outputs(fs)?;
                        for file in &outputs.files {
                            if let Blob::Cached(path) = &file.blob {
                                seen.guards.push(path.clone());
                            }
                        }
                        Ok::<_, Error>(Optimized {
                            outputs,
                            ran,
                            unoptimized,
                        })
                    };
                    records
                        .wasm_opt
                        .run(key, &walk, run, |optimized| optimized.outputs.hash())?
                        .0
                }
            };
            timer.report.wasm_opt = optimized.ran;
            timer.report.wasm_unoptimized = optimized.unoptimized;
            steps.push((StepId::WasmOpt, optimized.outputs));
            cargo_built = Some(wasm.0);
            cache = Some((outputs, built.0.dir));
        } else {
            records.cargo = Slot::default();
            records.bindgen = Slot::default();
            records.wasm_opt = Slot::default();
            timer.report.wasm_opt = WasmOpt::NoApp;
        }

        timer.report.ran.push(StepId::Output);
        let files = timer.step("output", false, || {
            // Read on every build, after cargo, so a build script's new output is linked even
            // when nothing trug watches changed.
            if let (Some(built), Some((metadata, _))) = (&cargo_built, &metadata) {
                for style in &plan.cargo_styles {
                    let dir = cargo_out_dir(fs, style, metadata, &plan.manifest, built)?;
                    steps.push((
                        StepId::Cargo,
                        cargo_style_outputs(fs, style, dir, &public_url)?,
                    ));
                }
            }
            let assets = steps.iter().find_map(|(_, outputs)| match &outputs.value {
                Value::Assets(assets) => Some(assets),
                _ => None,
            });
            let links: HashMap<usize, String> = steps
                .iter()
                .flat_map(|(_, outputs)| outputs.links.iter().cloned())
                .collect();
            let mut extra = Vec::new();
            if let Some(base) = &base {
                let tag = html::tag(
                    "base",
                    &base.attrs,
                    &["data-trug-public-url"],
                    ("href", &public_url),
                );
                extra.push((base.range.clone(), tag));
            }
            let out = render(
                &html,
                &directives,
                &plan,
                assets,
                &links,
                &public_url,
                extra,
            );
            let page: Arc<[u8]> = out.as_bytes().into();
            let mut output =
                Outputs::default().file("index.html", Blob::Bytes(page.clone()), OutputKind::Html);
            if let Some(path) = &not_found {
                output = output.file(path.clone(), Blob::Bytes(page), OutputKind::Html);
            }
            let assets = assets.cloned();
            steps.push((StepId::Output, output));
            let steps: Vec<_> = steps.iter().map(|(id, outputs)| (*id, outputs)).collect();
            let files = stage(fs, &steps, staging.path(), &paths.dist)?;
            let manifest = crate::manifest::write(
                fs,
                staging.path(),
                &crate::manifest::Input {
                    public_url: &public_url,
                    html: &out,
                    not_found: not_found.as_deref(),
                    assets: assets.as_ref(),
                    outputs: &files,
                },
            );
            in_staging(fs, staging.path(), manifest)?;
            Ok(files)
        })?;

        timer.step("swap", false, || {
            staging.swap().map_err(|e| Error::Io(paths.dist.clone(), e))
        })?;
        if let Some((cache, current)) = cache
            && timer.report.ran.contains(&StepId::Bindgen)
        {
            cache.prune(&current);
        }
        report.files = files;
        report.metadata = metadata.map(|(metadata, _)| metadata);
        Ok(report)
    }
}

/// Fails when the `dist` of `config` is or contains something its build needs, which building
/// into it or cleaning it would delete. A page that can't be read is left to the build.
pub fn check_dist(fs: &Filesystem, config: &Config, root: &Path) -> Result<(), Error> {
    let paths = config.paths(root);
    let html = fs.read_to_string(&paths.target).unwrap_or_default();
    let keep = dist_keep(fs, config, &paths, &html::directives(&html));
    crate::dist::check(fs, &paths.dist, &keep).map_err(|e| Error::Io(paths.dist, e))
}

/// Fails when a build of `config` would refuse its `dist`: for what [`check_dist`] finds, or
/// for holding something trug did not build.
pub fn check_dist_to_build(fs: &Filesystem, config: &Config, root: &Path) -> Result<(), Error> {
    check_dist(fs, config, root)?;
    let dist = config.paths(root).dist;
    crate::dist::check_replaceable(fs, &dist).map_err(|e| Error::Io(dist, e))
}

/// Fails when the `dist` of `config` collides with what trug keeps under the target directory of
/// the page's app, or under `target` in `root` without one: see [`crate::dist::check_caches`].
pub fn check_dist_caches(
    fs: &Filesystem,
    config: &Config,
    root: &Path,
    stop: &Stop,
) -> Result<(), Error> {
    let paths = config.paths(root);
    let html = fs.read_to_string(&paths.target).unwrap_or_default();
    let manifest = app_manifest(fs, &paths, &html::directives(&html));
    let target = crate::modules::cargo_target_dir(&manifest, stop)
        .unwrap_or_else(|| paths.root.join("target"));
    check_caches(fs, &paths, &target)
}

fn check_caches(fs: &Filesystem, paths: &Paths, target: &Path) -> Result<(), Error> {
    crate::dist::check_caches(fs, &paths.dist, target).map_err(|e| Error::Io(paths.dist.clone(), e))
}

/// The `Cargo.toml` of the page's app, whether or not it is there.
fn app_manifest(fs: &Filesystem, paths: &Paths, directives: &[Directive]) -> PathBuf {
    let dir = paths.target.parent().unwrap_or(&paths.root);
    let href = directives
        .iter()
        .rfind(|directive| directive.attr("rel") == Some("rust"))
        .and_then(|directive| directive.value("href"))
        .unwrap_or_else(|| "Cargo.toml".to_owned());
    manifest_at(fs, dir.join(href))
}

/// What a build of `config` needs, and what to call each in an error.
fn dist_keep(
    fs: &Filesystem,
    config: &Config,
    paths: &Paths,
    directives: &[Directive],
) -> Vec<(&'static str, PathBuf)> {
    let dir = paths.target.parent().unwrap_or(&paths.root);
    let mut keep = vec![("the project root", paths.root.clone())];
    if let Ok(current) = std::env::current_dir() {
        keep.push(("the current directory", current));
    }
    keep.push(("the page", paths.target.clone()));
    for directive in directives {
        if directive.attr("rel") != Some("rust")
            && let Some(href) = directive.value("href")
        {
            keep.push(("a directive's source", dir.join(href)));
        }
    }
    let manifest = app_manifest(fs, paths, directives);
    if fs.is_file(&manifest) {
        for (what, name) in [
            ("the app's sources", "src"),
            ("the app's build script", "build.rs"),
        ] {
            keep.push((what, manifest.with_file_name(name)));
        }
        keep.push(("the app's manifest", manifest));
    }
    for path in config.modules.iter().filter_map(|m| m.path.as_ref()) {
        keep.push(("a module's crate", paths.root.join(path)));
    }
    for path in &config.style.sources {
        keep.push(("a `[style] sources` path", paths.root.join(path)));
    }
    keep
}

/// The `Cargo.toml` a rust link names, itself or by its directory.
fn manifest_at(fs: &Filesystem, mut path: PathBuf) -> PathBuf {
    if fs.is_dir(&path) {
        path.push("Cargo.toml");
    }
    path
}

/// Runs `cargo metadata`; it read every path package's manifest, the lock file and the cargo
/// configuration and toolchain files above the manifest.
fn run_metadata(query: &Query, seen: &mut Seen) -> Result<Arc<Metadata>, crate::packages::Error> {
    let result = query.metadata();
    // Whether or not they are there: one which appears counts too.
    if let Some(manifest) = &query.manifest_path {
        let manifest = absolute(manifest);
        seen.inputs.files.insert(manifest.clone());
        for dir in manifest.ancestors().skip(1) {
            for name in [
                ".cargo/config.toml",
                ".cargo/config",
                "rust-toolchain",
                "rust-toolchain.toml",
            ] {
                seen.inputs.files.insert(dir.join(name));
            }
        }
    }
    if let Some(home) = cargo_home() {
        for name in ["config.toml", "config"] {
            seen.inputs.files.insert(home.join(name));
        }
    }
    let metadata = result?;
    seen.inputs
        .files
        .insert(metadata.workspace_root.as_std_path().join("Cargo.lock"));
    for package in metadata.packages.iter().filter(|p| p.source.is_none()) {
        seen.inputs
            .files
            .insert(package.manifest_path.as_std_path().to_owned());
    }
    Ok(Arc::new(metadata))
}

fn hash_metadata(metadata: &Arc<Metadata>) -> Hash {
    Key::new("metadata-out")
        .bytes(&serde_json::to_vec(&**metadata).unwrap_or_default())
        .finish()
}

/// What the hooks wrote into staging.
fn hook_outputs(fs: &Filesystem, staging: &Path) -> Result<Outputs, Error> {
    let mut outputs = Outputs::default();
    for path in crate::stage::files_under(fs, staging)? {
        outputs = outputs.file(path, Blob::Staged, OutputKind::File);
    }
    Ok(outputs)
}

/// Runs the `modules` step into staging; the app's dist, target dir and staging stay unreadable.
fn run_modules(
    request: &BuildRequest,
    paths: &Paths,
    package: Option<crate::module::Package>,
    metadata: Option<&Metadata>,
    dependencies: &BTreeMap<String, Vec<crate::packages::Dependency>>,
    staging: &Path,
) -> Result<Vec<crate::modules::step::ModuleOutput>, Error> {
    let fs = &request.fs;
    let target = match metadata {
        Some(metadata) => metadata.target_directory.clone().into_std_path_buf(),
        None => request.root.join("target"),
    };
    let step = crate::modules::step::StepRequest {
        fs,
        root: &request.root,
        target: &target,
        forbidden: &[&paths.dist],
        query: &request.query,
        package,
        dependencies,
        release: request.release,
        jobs: request.jobs,
        quiet: request.quiet,
        cache: cache_dir().ok().map(|dir| dir.join("modules")),
        reporter: &request.reporter,
    };
    crate::modules::step::run(&request.config.modules, &step, staging).map_err(Error::Modules)
}

/// The app's package: the one at the query's manifest, else the root package.
fn module_metadata_package<'a>(
    fs: &Filesystem,
    query: &Query,
    metadata: Option<&'a Metadata>,
) -> Option<&'a cargo_metadata::Package> {
    let m = metadata?;
    let manifest = fs.canonicalize(query.manifest_path.as_ref()?).ok()?;
    m.packages
        .iter()
        .find(|p| p.manifest_path.as_std_path() == manifest)
        .or_else(|| m.root_package())
}

/// The app's dependency graph by crate name, for `pkg:` grants.
fn module_dependencies(
    fs: &Filesystem,
    query: &Query,
    metadata: Option<&Metadata>,
) -> BTreeMap<String, Vec<crate::packages::Dependency>> {
    let Some(m) = metadata else {
        return BTreeMap::new();
    };
    crate::packages::dependencies(
        m,
        module_metadata_package(fs, query, metadata).map(|p| &p.id),
    )
}

/// The app's package, as module input.
fn module_package(
    fs: &Filesystem,
    query: &Query,
    metadata: Option<&Metadata>,
) -> Option<crate::module::Package> {
    module_metadata_package(fs, query, metadata).map(|p| crate::module::Package {
        name: p.name.to_string(),
        version: p.version.to_string(),
        repository: p.repository.clone(),
    })
}

/// The public URL a build of `request` would use, without building: `--public-url`, else the
/// target HTML's `<base data-trug-public-url>` (when it can be read), else `/`.
pub fn public_url(request: &BuildRequest) -> String {
    let fs = &request.fs;
    let target = request.config.paths(&request.root).target;
    let html = fs.read_to_string(target).unwrap_or_default();
    public_url_of(request, html::public_url_base(&html).as_ref())
}

fn public_url_of(request: &BuildRequest, base: Option<&html::Directive>) -> String {
    normalize_url(
        request
            .public_url
            .as_deref()
            .or_else(|| base.and_then(|b| b.attr("href")))
            .unwrap_or("/"),
    )
}

pub fn normalize_url(url: &str) -> String {
    let mut url = url.to_owned();
    if !url.ends_with('/') {
        url.push('/');
    }
    url
}

#[derive(Debug)]
enum Static {
    CopyDir { from: PathBuf, to: PathBuf },
    CopyFile { from: PathBuf, to: PathBuf },
    Icon { from: PathBuf },
}

/// What the document's directives ask for.
struct Plan {
    manifest: PathBuf,
    /// The document has a rust link or a Cargo.toml beside it; without one the cargo,
    /// wasm-bindgen and wasm-opt steps are skipped and no loader is inserted.
    rust_app: bool,
    /// The rust link's index in the directives, if the document has one.
    rust: Option<usize>,
    styles: Vec<Style>,
    /// The `rel="css"` links to a file a build script wrote, linked after cargo has run.
    cargo_styles: Vec<CargoStyle>,
    /// Directive index and what to do for each copy-dir, copy-file and icon link.
    statics: Vec<(usize, Static)>,
}

/// A `rel="css"` link with `data-cargo-out`: a file in a package's build-script output
/// directory (`OUT_DIR`).
#[derive(Debug)]
struct CargoStyle {
    at: usize,
    /// `data-cargo-package`; the app's own package when absent.
    package: Option<String>,
    /// Relative to the package's `OUT_DIR`.
    path: PathBuf,
}

/// A `rel="scss"` or `rel="css"` link: the directive's index and the source file.
struct Style {
    at: usize,
    scss: bool,
    path: PathBuf,
}

impl Static {
    /// Adds what it copies.
    fn sources(&self, inputs: &mut Inputs) {
        match self {
            Static::CopyFile { from, .. } | Static::Icon { from } => {
                inputs.files.insert(absolute(from));
            }
            Static::CopyDir { from, .. } => {
                inputs.trees.insert(absolute(from));
            }
        }
    }
}

/// What a copy-dir, copy-file or icon link puts in dist; an icon's link is directive `at`.
fn static_outputs(
    fs: &Filesystem,
    item: &Static,
    at: usize,
    directives: &[Directive],
    public_url: &str,
) -> Result<Outputs, Error> {
    let outputs = Outputs::default();
    Ok(match item {
        Static::CopyDir { from, to } => {
            if !fs.is_dir(from) {
                return Err(Error::Html(format!(
                    "rel=\"copy-dir\" source {} is not a directory",
                    from.display()
                )));
            }
            outputs.file(to, Blob::Source(from.clone()), OutputKind::Assets(0))
        }
        Static::CopyFile { from, to } => {
            if !fs.is_file(from) {
                return Err(Error::Html(format!(
                    "rel=\"copy-file\" source {} is not a file",
                    from.display()
                )));
            }
            outputs.file(to, Blob::Source(from.clone()), OutputKind::File)
        }
        Static::Icon { from } => {
            let bytes = fs.read(from).map_err(|e| Error::Io(from.clone(), e))?;
            let stem = from
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let ext = from
                .extension()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let name = hashed_name(&stem, &ext, &bytes);
            let directive = directives
                .get(at)
                .ok_or_else(|| Error::Html(format!("no directive {at} for {}", from.display())))?;
            let tag = html::tag(
                "link",
                &directive.attrs,
                &["data-trug"],
                ("href", &format!("{public_url}{}", html::encode_name(&name))),
            );
            let mut outputs = outputs.file(name, Blob::Bytes(bytes.into()), OutputKind::Icon);
            outputs.links.push((at, tag));
            outputs
        }
    })
}

/// Copies `from` into `to`, but for `dist` and its staging, which `to` is in; returns how many
/// files and bytes it copied.
pub(crate) fn copy_dir(
    fs: &Filesystem,
    from: &Path,
    to: &Path,
    dist: &Place,
) -> Result<(usize, u64), Error> {
    copy_below(fs, from, to, dist, &mut Vec::new())
}

/// [`copy_dir`] inside the resolved directories `above`.
fn copy_below(
    fs: &Filesystem,
    from: &Path,
    to: &Path,
    dist: &Place,
    above: &mut Vec<PathBuf>,
) -> Result<(usize, u64), Error> {
    let real = fs
        .canonicalize(from)
        .map_err(|e| Error::Io(from.to_owned(), e))?;
    if above.contains(&real) {
        let error = io::Error::other(format!(
            "links to {}, a directory it is in, so copying it would never end",
            real.display()
        ));
        return Err(Error::Io(from.to_owned(), error));
    }
    above.push(real);
    crate::stage::create_dir(fs, to)?;
    let entries = fs
        .read_dir(from)
        .map_err(|e| Error::Io(from.to_owned(), e))?;
    let (mut count, mut size) = (0usize, 0u64);
    for entry in entries {
        let entry = entry.map_err(|e| Error::Io(from.to_owned(), e))?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if dist.is(&path) {
            continue;
        }
        if fs.is_dir(&path) {
            let (c, s) = copy_below(fs, &path, &target, dist, above)?;
            count = count.saturating_add(c);
            size = size.saturating_add(s);
        } else {
            let copied = crate::files::copy(fs, &path, &target).map_err(|e| Error::Io(path, e))?;
            size = size.saturating_add(copied);
            count = count.saturating_add(1);
        }
    }
    above.pop();
    Ok((count, size))
}

/// A copy-file link's default target: its href, which must stay inside the page's directory.
fn copy_file_target(href: &str) -> Result<PathBuf, Error> {
    let mut to = PathBuf::new();
    for c in Path::new(href).components() {
        match c {
            std::path::Component::Normal(part) => to.push(part),
            std::path::Component::CurDir => {}
            _ => {
                return Err(Error::Html(format!(
                    "rel=\"copy-file\" href {href:?} leaves the page's directory; set data-target-path"
                )));
            }
        }
    }
    if to.as_os_str().is_empty() {
        return Err(Error::Html(format!("bad copy-file href {href:?}")));
    }
    Ok(to)
}

/// A `data-cargo-out` path: relative to `OUT_DIR`, of plain segments.
fn relative_out(path: &str) -> Result<PathBuf, Error> {
    let path = Path::new(path);
    let ok = path
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !ok || path.as_os_str().is_empty() {
        return Err(Error::Html(format!(
            "data-cargo-out {:?} must be a relative path inside the build script's OUT_DIR",
            path.display()
        )));
    }
    Ok(path.to_owned())
}

fn relative_target(path: &str) -> Result<PathBuf, Error> {
    let path = Path::new(path);
    let ok = path
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !ok || path.as_os_str().is_empty() {
        return Err(Error::Html(format!(
            "data-target-path {:?} must be a relative path inside dist",
            path.display()
        )));
    }
    Ok(path.to_owned())
}

impl Plan {
    fn new(fs: &Filesystem, directives: &[Directive], paths: &Paths) -> Result<Self, Error> {
        let dir = paths.target.parent().unwrap_or(&paths.root);
        let mut rust = None;
        let mut styles = Vec::new();
        let mut cargo_styles = Vec::new();
        let mut statics = Vec::new();
        for (at, directive) in directives.iter().enumerate() {
            let rel = directive.attr("rel");
            if rel != Some("css") && directive.attr("data-cargo-out").is_some() {
                return Err(Error::Html(format!(
                    "data-cargo-out is only for rel=\"css\" links, not rel={:?}",
                    rel.unwrap_or("")
                )));
            }
            if directive.attr("data-cargo-package").is_some()
                && directive.attr("data-cargo-out").is_none()
            {
                return Err(Error::Html(
                    "data-cargo-package needs data-cargo-out, the file to link".into(),
                ));
            }
            if let Some(out) = directive.value("data-cargo-out") {
                if directive.attr("href").is_some() {
                    return Err(Error::Html(
                        "rel=\"css\" link has both href and data-cargo-out; keep one".into(),
                    ));
                }
                cargo_styles.push(CargoStyle {
                    at,
                    package: directive.value("data-cargo-package"),
                    path: relative_out(&out)?,
                });
                continue;
            }
            match rel {
                Some("rust") => {
                    if rust.replace(at).is_some() {
                        return Err(Error::Html("more than one rel=\"rust\" link".into()));
                    }
                }
                Some(rel @ ("scss" | "css")) => {
                    let href = directive
                        .value("href")
                        .ok_or_else(|| Error::Html(format!("rel=\"{rel}\" link has no href")))?;
                    styles.push(Style {
                        at,
                        scss: rel == "scss",
                        path: dir.join(&href),
                    });
                }
                Some("copy-dir") => {
                    let href = directive
                        .value("href")
                        .ok_or_else(|| Error::Html("rel=\"copy-dir\" link without href".into()))?;
                    let to = match directive.value("data-target-path") {
                        Some(path) => relative_target(&path)?,
                        None => {
                            PathBuf::from(Path::new(&href).file_name().ok_or_else(|| {
                                Error::Html(format!("bad copy-dir href {href:?}"))
                            })?)
                        }
                    };
                    statics.push((
                        at,
                        Static::CopyDir {
                            from: dir.join(&href),
                            to,
                        },
                    ));
                }
                Some("copy-file") => {
                    let href = directive
                        .value("href")
                        .ok_or_else(|| Error::Html("rel=\"copy-file\" link without href".into()))?;
                    let to = match directive.value("data-target-path") {
                        Some(path) => relative_target(&path)?,
                        None => copy_file_target(&href)?,
                    };
                    statics.push((
                        at,
                        Static::CopyFile {
                            from: dir.join(&href),
                            to,
                        },
                    ));
                }
                Some("icon") => {
                    let href = directive
                        .value("href")
                        .ok_or_else(|| Error::Html("rel=\"icon\" link without href".into()))?;
                    statics.push((
                        at,
                        Static::Icon {
                            from: dir.join(&href),
                        },
                    ));
                }
                other => {
                    return Err(Error::Html(format!(
                        "unsupported data-trug link rel={:?}",
                        other.unwrap_or("")
                    )));
                }
            }
        }
        let href = rust
            .and_then(|at| directives.get(at)?.value("href"))
            .unwrap_or_else(|| "Cargo.toml".to_owned());
        let manifest = manifest_at(fs, dir.join(href));
        let rust_app = rust.is_some() || fs.is_file(&manifest);
        if !rust_app && !cargo_styles.is_empty() {
            return Err(Error::Html(format!(
                "data-cargo-out needs a Rust app, a rel=\"rust\" link or {} beside the page",
                manifest.display()
            )));
        }
        Ok(Self {
            rust_app,
            manifest,
            rust,
            styles,
            cargo_styles,
            statics,
        })
    }
}

/// Compiles or copies each style.
#[cfg(test)]
fn run_styles(
    fs: &Filesystem,
    styles: &[Style],
    packages: Option<&Packages>,
    public_url: &str,
    source_map: bool,
    reporter: &Reporter,
    inputs: &mut Inputs,
) -> Result<Vec<Outputs>, Error> {
    styles
        .iter()
        .map(|style| {
            run_style(
                fs, style, packages, None, None, public_url, source_map, reporter, inputs,
            )
        })
        .collect()
}

/// Compiles or copies a style under a hashed name, with the link replacing its directive, and
/// finds its own classes: those of package `app` count as its own. Without `packages` (no
/// Cargo project), `pkg:` URLs fail.
#[allow(clippy::too_many_arguments)]
fn run_style(
    fs: &Filesystem,
    style: &Style,
    packages: Option<&Packages>,
    prune: Option<&crate::prune::Pruner>,
    app: Option<&str>,
    public_url: &str,
    source_map: bool,
    reporter: &Reporter,
    inputs: &mut Inputs,
) -> Result<Outputs, Error> {
    {
        let compiled = compile_style(
            fs, style, packages, prune, app, source_map, reporter, inputs,
        )?;
        let (contents, classes, pruned) = (compiled.css, compiled.own, compiled.pruned);
        let compiled = compiled.plain;
        let stem = style
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = hashed_name(&stem, "css", contents.as_bytes());
        let link = stylesheet_link(public_url, &name);
        let mut outputs = Outputs::default().file(
            name,
            Blob::Bytes(contents.into_bytes().into()),
            OutputKind::Style,
        );
        outputs.links.push((style.at, link));
        outputs.value = Value::Style {
            classes: Arc::new(classes),
            compiled,
            pruned,
        };
        Ok(outputs)
    }
}

fn stylesheet_link(public_url: &str, name: &str) -> String {
    let name = html::encode_name(name);
    format!("<link rel=\"stylesheet\" href=\"{public_url}{name}\">")
}

/// A compiled stylesheet and its classes.
struct Compiled {
    css: String,
    /// For Sass, the size of the CSS without a source map.
    plain: Option<u64>,
    /// Every class its selectors name.
    styled: std::collections::BTreeSet<String>,
    /// Those of them that are the app's own: no library's.
    own: std::collections::BTreeSet<String>,
    /// With `[style] prune`, what it dropped.
    pruned: Option<crate::prune::Pruned>,
}

/// The pruner of a build with `[style] prune`, when a library declares a class module.
fn pruner_for(
    request: &BuildRequest,
    metadata: &Metadata,
    packages: &Packages,
    app: Option<&str>,
    manifest: Option<&Path>,
) -> Result<Option<crate::prune::Pruner>, String> {
    let fs = &request.fs;
    let style = &request.config.style;
    if !style.prune {
        return Ok(None);
    }
    let manifest = manifest.map(absolute);
    let roots = crate::check::rust_roots(
        fs,
        &request.root,
        style,
        manifest.as_deref(),
        Some(metadata),
    )
    .map_err(|e| format!("[style] prune: {e}"))?;
    let skip = crate::check::generated(style, manifest.as_deref());
    let page = request.config.paths(&request.root).target;
    crate::prune::Pruner::new(
        fs,
        metadata,
        packages,
        app,
        &roots,
        skip.as_deref(),
        &page,
        style,
    )
    .map_err(|e| format!("[style] prune: {e}"))
}

/// Compiles (or reads, for plain CSS) `style`, as [`run_style`] does.
#[allow(clippy::too_many_arguments)]
fn compile_style(
    fs: &Filesystem,
    style: &Style,
    packages: Option<&Packages>,
    prune: Option<&crate::prune::Pruner>,
    app: Option<&str>,
    source_map: bool,
    reporter: &Reporter,
    inputs: &mut Inputs,
) -> Result<Compiled, Error> {
    if style.scss {
        let importer = match packages {
            Some(packages) => crate::PackageImporter::new(fs, packages.clone(), Vec::new()),
            None => crate::PackageImporter::without_cargo(fs, Vec::new()),
        }
        .with_app(app);
        // Pruning moves the rules a source map points at: a pruned stylesheet has none.
        let compiled = crate::compile_with_importer(
            &style.path,
            &importer,
            crate::OutputStyle::Expanded,
            source_map && prune.is_none(),
            reporter,
            inputs,
        )
        .map_err(|e| Error::Css(format!("{}: {e}", style.path.display())))?;
        let mut css = compiled.css;
        let mut plain = compiled.plain;
        let mut styled = crate::classes::css_classes(&css);
        let mut pruned = None;
        if let Some(prune) = prune {
            inputs.extend(prune.inputs().clone());
            let mut unused = prune.unreached(&styled);
            // The app's own rules are never pruned: nor any class its own Sass spells out.
            let mut app_classes = importer.app_classes();
            if let Ok(entry) = fs.read_to_string(&style.path) {
                crate::classes::sass_classes(&entry, &mut app_classes);
            }
            unused.retain(|class| !app_classes.contains(class));
            let (kept, rules) = crate::prune::prune(&css, &unused);
            let before = styled;
            styled = crate::classes::css_classes(&kept);
            pruned = Some(crate::prune::Pruned {
                classes: before.difference(&styled).cloned().collect(),
                rules,
                bytes: css.len().saturating_sub(kept.len()) as u64,
            });
            plain = kept.len();
            css = kept;
        }
        let mut own = styled.clone();
        for class in importer.library_classes() {
            own.remove(&class);
        }
        Ok(Compiled {
            css,
            plain: Some(plain as u64),
            styled,
            own,
            pruned,
        })
    } else {
        inputs.files.insert(absolute(&style.path));
        let css = fs
            .read_to_string(&style.path)
            .map_err(|e| Error::Io(style.path.clone(), e))?;
        let styled = crate::classes::css_classes(&css);
        Ok(Compiled {
            own: styled.clone(),
            css,
            plain: None,
            styled,
            pruned: None,
        })
    }
}

/// Writes the app's generated style module: `[style] classes` from the styles' classes in
/// `steps`, then each module's style section (ABI 1.2), unless it already holds them; with
/// `--locked` a stale file is an error instead. With classes off, it is written only when a
/// module sent a section, at `[style] classes`' default path. Never over a file trug did not
/// generate.
fn write_classes(
    request: &BuildRequest,
    plan: &Plan,
    steps: &[(StepId, Outputs)],
    on_write: Option<&OnWrite>,
) -> Result<(), Error> {
    let fs = &request.fs;
    let style = &request.config.style;
    let classes_on = style.classes_path();
    // Each `[[module]]` entry's run, by its index in `[[module]]`.
    let runs: Vec<(usize, &crate::modules::step::ModuleRun)> = steps
        .iter()
        .filter_map(|(id, outputs)| match (id, &outputs.value) {
            (StepId::Module(n), Value::Module(run)) => Some((*n, run)),
            _ => None,
        })
        .collect();
    let dir = |n: usize| {
        let dir = request.config.modules.get(n).and_then(|m| m.dir.as_deref());
        dir.unwrap_or(Path::new(".")).display().to_string()
    };
    let sections: Vec<(String, &str)> = runs
        .iter()
        .filter_map(|&(n, run)| {
            let source = run.style.as_deref()?;
            let same: Vec<usize> = runs
                .iter()
                .filter(|(_, other)| other.name == run.name)
                .map(|&(m, _)| m)
                .collect();
            // A package listed twice is told apart by its dir, else by its place in [[module]].
            let label = if same.len() < 2 {
                run.name.clone()
            } else if same.iter().filter(|&&m| dir(m) == dir(n)).count() < 2 {
                format!("{} (dir {})", run.name, dir(n))
            } else {
                format!("{} ([[module]] {})", run.name, n.saturating_add(1))
            };
            Some((label, source))
        })
        .collect();
    if classes_on.is_none() && sections.is_empty() {
        return Ok(());
    }
    if !plan.rust_app {
        if classes_on.is_none() {
            // Like includes: checked, and written nowhere without an app to read them.
            return Ok(());
        }
        return Err(Error::Classes(
            "[style] classes needs a Rust app: the page has no rel=\"rust\" link and no \
             Cargo.toml beside it"
                .into(),
        ));
    }
    let path = classes_file(style, &plan.manifest)?;
    let mut contents = if classes_on.is_some() {
        let classes = steps.iter().flat_map(|(_, outputs)| match &outputs.value {
            Value::Style { classes, .. } => classes.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        });
        let naming = crate::classes::Naming {
            prefix: style.prefix.as_deref(),
            foreign: &style.foreign,
        };
        crate::classes::render(classes, &naming)
            .map_err(|e| Error::Classes(format!("[style] classes: {e}")))?
    } else {
        crate::classes::HEADER.to_owned()
    };
    if !generated_or_empty(fs, &path)? {
        return Err(Error::Classes(format!(
            "{} holds code trug did not generate, so {} cannot go there; set [style] classes = \
             \"<path>\" to write them elsewhere",
            path.display(),
            if classes_on.is_some() {
                "the class constants"
            } else {
                "module style sections"
            }
        )));
    }
    crate::classes::render_sections(&mut contents, &sections);
    if crate::classes::is_fresh(fs, &path, &contents) {
        return Ok(());
    }
    if request.query.locked {
        return Err(Error::Classes(format!(
            "{} is out of date with the stylesheets (--locked); build without --locked and \
             commit it",
            path.display()
        )));
    }
    if let Some(on_write) = on_write {
        on_write(&path, contents.as_bytes());
    }
    crate::write_atomic(fs, &path, &contents).map_err(|e| Error::Classes(e.to_string()))?;
    request
        .reporter
        .emit(&Event::Info(&format!("wrote {}", path.display())));
    // Cargo reads it next; written within the racy margin of that step's start, it would
    // count as changed while cargo ran and rerun it on the next build.
    std::thread::sleep(crate::stamp::RACY_MARGIN.saturating_mul(2));
    Ok(())
}

/// The file [`write_classes`] writes for the app whose `Cargo.toml` is `manifest`: inside its
/// package, so that building an app writes no other package's sources.
fn classes_file(style: &crate::config::Style, manifest: &Path) -> Result<PathBuf, Error> {
    let path = style
        .classes_path()
        .unwrap_or(Path::new(crate::classes::DEFAULT_PATH));
    let manifest = absolute(manifest);
    let package = manifest.parent().unwrap_or(Path::new(""));
    let file = crate::inputs::normalize(&package.join(path));
    if file == package || !file.starts_with(package) {
        return Err(Error::Classes(format!(
            "[style] classes = \"{}\" must name a file inside the app's package, {}",
            path.display(),
            package.display()
        )));
    }
    Ok(file)
}

/// Whether trug may write its style module to `path`: it generated what is there, or there is
/// nothing to lose.
fn generated_or_empty(fs: &Filesystem, path: &Path) -> Result<bool, Error> {
    match fs.read(path) {
        // Without its line end, which git may have converted.
        Ok(bytes) => Ok(
            bytes.starts_with(crate::classes::HEADER.trim_end().as_bytes())
                || bytes.trim_ascii().is_empty(),
        ),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(Error::Io(path.to_owned(), error)),
    }
}

/// What `trug check` reads of a page, compiled as a build compiles it: no hooks, cargo or wasm.
pub(crate) struct Scanned {
    /// The app's own classes, as [`write_classes`] takes them.
    pub classes: std::collections::BTreeSet<String>,
    /// Every class the compiled stylesheets style, the libraries' included.
    pub styled: std::collections::BTreeSet<String>,
    /// The packages shipping styles, when the page has a Cargo project.
    pub packages: Option<Packages>,
    /// The app's package id, when the page is a Rust app.
    pub app: Option<String>,
    /// The app's `Cargo.toml`, when the page is a Rust app.
    pub manifest: Option<PathBuf>,
    /// The `cargo metadata` the stylesheets were compiled with.
    pub metadata: Option<Arc<Metadata>>,
    /// Each `rel="scss"` stylesheet.
    pub stylesheets: Vec<Stylesheet>,
    /// With `[style] prune`, the library classes it dropped from every stylesheet.
    pub pruned: std::collections::BTreeSet<String>,
    /// Each stylesheet's compiled CSS, by the file its link names (relative to the project
    /// root when below it).
    pub css: Vec<(PathBuf, String)>,
    /// The Sass and CSS files the stylesheets were compiled from.
    pub sources: std::collections::BTreeSet<PathBuf>,
    /// The classes and styles the page itself writes.
    pub page: html::Written,
    /// The Rust pruning read.
    pub rust: crate::source::Sources,
}

/// Compiles the page's `rel="scss"` and `rel="css"` stylesheets as a build would and returns
/// the app's own classes.
pub(crate) fn scan_styles(request: &BuildRequest) -> Result<Scanned, Error> {
    let fs = &request.fs;
    let paths = request.config.paths(&request.root);
    let html = fs
        .read_to_string(&paths.target)
        .map_err(|e| Error::Io(paths.target.clone(), e))?;
    let directives = html::directives(&html);
    let plan = Plan::new(fs, &directives, &paths)?;
    let mut query = request.query.clone();
    query.manifest_path = Some(plan.manifest.clone());
    query.target = Some(WASM_TARGET.to_owned());
    let first_scss = plan.styles.iter().find(|style| style.scss);
    let metadata_query = if plan.rust_app {
        Some(query.clone())
    } else if let (Some(_), Some(manifest)) = (first_scss, &request.query.manifest_path) {
        let mut query = query.clone();
        query.manifest_path = Some(manifest.clone());
        Some(query)
    } else {
        None
    };
    let metadata = match &metadata_query {
        Some(query) => Some(Arc::new(query.metadata().map_err(Error::Packages)?)),
        None => None,
    };
    let target = match metadata.as_deref().filter(|_| plan.rust_app) {
        Some(metadata) => metadata.target_directory.clone().into_std_path_buf(),
        None => paths.root.join("target"),
    };
    check_caches(fs, &paths, &target)?;
    let app_id = module_metadata_package(fs, &query, metadata.as_deref())
        .filter(|_| plan.rust_app)
        .map(|package| package.id.repr.clone());
    let packages = match (&metadata, first_scss) {
        (Some(metadata), Some(style)) => Some(
            crate::packages::style_packages(fs, metadata)
                .map_err(|e| Error::Css(format!("{}: {e}", style.path.display())))?,
        ),
        _ => None,
    };
    let pruner = match (&metadata, &packages, first_scss) {
        (Some(metadata), Some(packages), Some(style)) => pruner_for(
            request,
            metadata,
            packages,
            app_id.as_deref(),
            plan.rust_app.then_some(plan.manifest.as_path()),
        )
        .map_err(|e| Error::Css(format!("{}: {e}", style.path.display())))?,
        _ => None,
    };
    let mut classes = std::collections::BTreeSet::new();
    let mut styled = std::collections::BTreeSet::new();
    let mut pruned = std::collections::BTreeSet::new();
    let mut inputs = Inputs::new();
    let mut stylesheets = Vec::new();
    let mut css = Vec::new();
    for style in &plan.styles {
        let compiled = compile_style(
            fs,
            style,
            packages.as_ref(),
            pruner.as_ref(),
            app_id.as_deref(),
            false,
            &request.reporter,
            &mut inputs,
        )?;
        let dropped = compiled.pruned.clone();
        stylesheets.extend(Stylesheet::new(
            style,
            (compiled.plain, dropped),
            &paths.root,
        ));
        if let Some(dropped) = compiled.pruned {
            pruned.extend(dropped.classes);
        }
        classes.extend(compiled.own);
        styled.extend(compiled.styled);
        let shown = style
            .path
            .strip_prefix(absolute(&paths.root))
            .unwrap_or(&style.path);
        css.push((shown.to_owned(), compiled.css));
    }
    let sources = inputs
        .files
        .into_iter()
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext == "scss" || ext == "sass" || ext == "css")
        })
        .collect();
    // A class one stylesheet prunes and another styles is not left out.
    pruned.retain(|class| !styled.contains(class));
    Ok(Scanned {
        classes,
        styled,
        packages,
        app: app_id,
        manifest: plan.rust_app.then(|| absolute(&plan.manifest)),
        metadata,
        stylesheets,
        pruned,
        css,
        sources,
        page: html::written(&html),
        rust: pruner
            .map(crate::prune::Pruner::into_sources)
            .unwrap_or_default(),
    })
}

/// Runs `hook`, returning what it wrote into staging: the files it added or changed.
fn run_hook(
    fs: &Filesystem,
    hook: &Hook,
    paths: &Paths,
    staging: &Path,
    reporter: &Reporter,
    stop: &Stop,
) -> Result<HookRun, Error> {
    let before = staged(fs, staging)?;
    match hook.stage {
        Stage::PreBuild => {}
    }
    let mut command = Command::new(&hook.command);
    command.args(&hook.command_arguments);
    let line = command_line(&command);
    reporter.emit(&Event::Command(&line));
    command
        .current_dir(&paths.root)
        .env("TRUG_STAGING_DIR", staging)
        .stdin(Stdio::null());
    let status = stop
        .status(&mut command)
        .map_err(|e| Error::Hook(format!("hook `{line}`: {e}")))?;
    if !status.success() {
        return Err(Error::Hook(format!("hook `{line}` failed: {status}")));
    }
    let mut wrote = Vec::new();
    for file in staged_files(fs, staging)? {
        if before.get(&file.path) != Some(&file.hash) {
            wrote.push((file.path, file.bytes));
        }
    }
    Ok(wrote.into())
}

/// A file in staging.
struct StagedFile {
    /// Relative to staging.
    path: PathBuf,
    hash: Hash,
    bytes: Arc<[u8]>,
}

/// The files in staging, relative to it, by content hash.
fn staged(fs: &Filesystem, staging: &Path) -> Result<HashMap<PathBuf, Hash>, Error> {
    Ok(staged_files(fs, staging)?
        .into_iter()
        .map(|file| (file.path, file.hash))
        .collect())
}

/// The files in staging with their contents.
fn staged_files(fs: &Filesystem, staging: &Path) -> Result<Vec<StagedFile>, Error> {
    let mut out = Vec::new();
    for path in crate::stage::files_under(fs, staging)? {
        let from = staging.join(&path);
        let bytes = fs.read(&from).map_err(|e| Error::Io(from, e))?;
        out.push(StagedFile {
            path,
            hash: Sha256::digest(&bytes).into(),
            bytes: bytes.into(),
        });
    }
    Ok(out)
}

/// Where the modules' include set is staged for the app's build, passed to cargo as
/// `TRUG_INCLUDE_DIR`: `<target>/trug/include/<app>`, `<app>` a hash of the app's manifest
/// path. Staging makes the dir hold exactly one app's set, so apps sharing a target dir (a
/// workspace, `CARGO_TARGET_DIR`) each get their own; the path stays the same between one
/// app's builds, so cargo's `rerun-if-env-changed` does not fire.
fn include_dir(fs: &Filesystem, metadata: &Metadata, query: &Query) -> PathBuf {
    let target = metadata.target_directory.as_std_path();
    crate::caches::dir(target, crate::caches::INCLUDE).join(app_key(fs, metadata, query))
}

/// A name for the app's own directories under the cargo target directory: a hash of its
/// manifest path.
fn app_key(fs: &Filesystem, metadata: &Metadata, query: &Query) -> String {
    let app = query
        .manifest_path
        .as_ref()
        .map(|path| fs.canonicalize(path).unwrap_or_else(|_| path.clone()))
        .unwrap_or_else(|| metadata.workspace_root.as_std_path().to_owned());
    let digest = Sha256::digest(app.as_os_str().as_encoded_bytes());
    let short: Vec<u8> = digest.iter().take(8).copied().collect();
    hex(&short)
}

/// The environment variable that names the include dir to the app's build scripts.
pub const INCLUDE_DIR_ENV: &str = "TRUG_INCLUDE_DIR";

/// What cargo built: the app's wasm, and the `OUT_DIR` of every build script that ran (or
/// was fresh) in the build, by package.
#[derive(Clone, Debug)]
struct Built {
    wasm: PathBuf,
    out_dirs: Vec<(PackageId, PathBuf)>,
}

/// Runs `cargo build`; `default_run` is the app package's.
fn cargo_build(
    fs: &Filesystem,
    query: &Query,
    request: &BuildRequest,
    include_dir: &Path,
    default_run: Option<&str>,
) -> Result<Built, Error> {
    let manifest = query
        .manifest_path
        .as_ref()
        .ok_or_else(|| cargo_error("no manifest to build".into()))?;
    let mut command = Command::new("cargo");
    command
        .args([
            "build",
            "--message-format=json-diagnostic-rendered-ansi",
            "--color",
            if request.color { "always" } else { "never" },
            "--target",
        ])
        .arg(WASM_TARGET)
        .arg("--manifest-path")
        .arg(manifest);
    if request.release {
        command.arg("--release");
    }
    if let Some(jobs) = request.jobs {
        command.arg("--jobs").arg(jobs.to_string());
    }
    if !query.features.is_empty() {
        command.arg("--features").arg(query.features.join(","));
    }
    for (on, flag) in [
        (query.all_features, "--all-features"),
        (query.no_default_features, "--no-default-features"),
        (query.locked, "--locked"),
        (query.offline, "--offline"),
        (request.quiet, "--quiet"),
    ] {
        if on {
            command.arg(flag);
        }
    }
    command.env(INCLUDE_DIR_ENV, include_dir);
    let terminal = io::stderr().is_terminal();
    let hidden_bar = !terminal && request.reporter.wants_cargo_total();
    if terminal || hidden_bar {
        // Cargo draws no progress bar when its stderr is a pipe.
        let width = if terminal { terminal_width() } else { 80 };
        command.env("CARGO_TERM_PROGRESS_WHEN", "always");
        command.env("CARGO_TERM_PROGRESS_WIDTH", width.to_string());
    }
    if hidden_bar {
        command.env("CARGO_TERM_PROGRESS_TERM_INTEGRATION", "false");
    }
    let line = command_line(&command);
    request.reporter.emit(&Event::Command(&line));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = query
        .stop
        .spawn(&mut command)
        .map_err(|e| cargo_error(format!("`{line}`: {e}")))?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(cargo_error(format!("`{line}`: no output pipes")));
    };
    let stdout = io::BufReader::new(stdout);
    let mut progress = CargoProgress::default();
    let total = progress.total.clone();
    let stderr = std::thread::Builder::new().spawn(move || {
        let redraw = |line: &str| {
            if let Some(units) = bar_total(line) {
                total.store(units, Ordering::Relaxed);
            }
        };
        if hidden_bar {
            let mut out = WithoutRedraws::new(io::stderr());
            let errors = tee_stderr(stderr, &mut out, redraw);
            out.finish();
            errors
        } else {
            tee_stderr(stderr, io::stderr(), redraw)
        }
    });
    let stderr = stderr.map_err(|e| cargo_error(format!("`{line}`: starting a thread: {e}")))?;
    let ansi = request.color;
    let mut errors = String::new();
    let wanted = fs
        .canonicalize(manifest)
        .unwrap_or_else(|_| manifest.clone());
    let mut cdylib = None;
    let mut bins = BTreeMap::new();
    let mut out_dirs = Vec::new();
    for message in Message::parse_stream(stdout).flatten() {
        let artifact = match message {
            Message::CompilerMessage(m) => {
                if let Some(rendered) = &m.message.rendered {
                    let _ = if ansi {
                        write!(io::stderr(), "{rendered}")
                    } else {
                        write!(io::stderr(), "{}", strip_ansi(rendered))
                    };
                    if matches!(
                        m.message.level,
                        DiagnosticLevel::Error | DiagnosticLevel::Ice
                    ) {
                        errors.push_str(rendered);
                    }
                }
                compiler_message(&request.reporter, &m.package_id, &m.message);
                continue;
            }
            Message::CompilerArtifact(artifact) => {
                progress.finished(
                    &request.reporter,
                    &artifact.package_id,
                    Some(artifact.fresh),
                );
                artifact
            }
            Message::BuildScriptExecuted(script) => {
                progress.finished(&request.reporter, &script.package_id, None);
                out_dirs.push((script.package_id, script.out_dir.into_std_path_buf()));
                continue;
            }
            _ => continue,
        };
        let same = fs
            .canonicalize(&artifact.manifest_path)
            .is_ok_and(|path| path == wanted);
        let kinds = |wanted: &str| artifact.target.kind.iter().any(|k| k.to_string() == wanted);
        if same
            && let Some(file) = artifact
                .filenames
                .iter()
                .find(|f| f.extension() == Some("wasm"))
        {
            let file = file.clone().into_std_path_buf();
            if kinds("cdylib") {
                cdylib = Some(file);
            } else if kinds("bin") {
                bins.insert(artifact.target.name, file);
            }
        }
    }
    let status = child
        .wait()
        .map_err(|e| cargo_error(format!("cargo: {e}")))?;
    let tail = stderr.join().unwrap_or_default();
    if !status.success() {
        errors.push_str(&tail);
        return Err(Error::Cargo {
            message: format!("`{line}` failed: {status}"),
            output: errors,
        });
    }
    let wasm = app_wasm(cdylib, bins, default_run)
        .map_err(|why| cargo_error(format!("{} {why}", manifest.display())))?;
    Ok(Built { wasm, out_dirs })
}

/// Which of the package's wasm files is the app: its cdylib, else its only binary, else the
/// one `default-run` names. Fails with what the package does instead.
fn app_wasm(
    cdylib: Option<PathBuf>,
    mut bins: BTreeMap<String, PathBuf>,
    default_run: Option<&str>,
) -> Result<PathBuf, String> {
    if let Some(wasm) = cdylib {
        return Ok(wasm);
    }
    if let Some(wasm) = default_run.and_then(|name| bins.remove(name)) {
        return Ok(wasm);
    }
    let names = bins.keys().cloned().collect::<Vec<_>>().join(", ");
    let mut files = bins.into_values();
    match (files.next(), files.next()) {
        (Some(wasm), None) => Ok(wasm),
        (None, _) => Err(
            "builds no wasm cdylib or bin; add crate-type = [\"cdylib\"] to its [lib]".to_owned(),
        ),
        _ => Err(format!(
            "builds several binaries ({names}); name the app's with default-run = \"<name>\" in \
             its [package]"
        )),
    }
}

/// Counts the units the cargo step finishes, as cargo's progress bar does.
#[derive(Default)]
struct CargoProgress {
    done: u64,
    /// From the bar, 0 until it is drawn.
    total: Arc<AtomicU64>,
}

impl CargoProgress {
    fn finished(&mut self, reporter: &Reporter, id: &PackageId, fresh: Option<bool>) {
        self.done = self.done.saturating_add(1);
        let total = self.total.load(Ordering::Relaxed);
        let (package, version) = package_name(&id.repr);
        reporter.emit(&Event::CargoProgress {
            package,
            version,
            fresh,
            done: self.done,
            total: (total >= self.done).then_some(total),
        });
    }
}

/// The total in a redraw of cargo's progress bar, `Building [==>  ] 8/12: syn`; `--quiet`
/// leaves out the `Building`.
fn bar_total(line: &str) -> Option<u64> {
    let line = strip_ansi(line);
    let (verb, rest) = line.split_once('[')?;
    let verb = verb.trim();
    if !verb.is_empty() && !verb.ends_with("Building") {
        return None;
    }
    let (_, rest) = rest.split_once(']')?;
    let (done, rest) = rest.trim_start().split_once('/')?;
    let total = rest.split(|c: char| !c.is_ascii_digit()).next()?;
    let (done, total) = (done.parse::<u64>().ok()?, total.parse().ok()?);
    (done <= total).then_some(total)
}

/// The name and version in a package id: `<url>#name@1.0.0`, `<url>/name#1.0.0`, or
/// `name 1.0.0 (<url>)` before cargo 1.77.
fn package_name(id: &str) -> (&str, Option<&str>) {
    if let Some((url, fragment)) = id.rsplit_once('#')
        && !fragment.ends_with(')')
    {
        if let Some((name, version)) = fragment.split_once('@') {
            return (name, Some(version));
        }
        let path = url.split_once('?').map_or(url, |(path, _)| path);
        let name = path.trim_end_matches('/').rsplit('/').next();
        return (name.unwrap_or(path), Some(fragment));
    }
    let mut words = id.split(' ');
    (words.next().unwrap_or(id), words.next())
}

fn compiler_message(reporter: &Reporter, id: &PackageId, diagnostic: &Diagnostic) {
    let level = match diagnostic.level {
        DiagnosticLevel::Ice => "error: internal compiler error",
        DiagnosticLevel::Error => "error",
        DiagnosticLevel::Warning => "warning",
        DiagnosticLevel::FailureNote => "failure-note",
        DiagnosticLevel::Note => "note",
        DiagnosticLevel::Help => "help",
        _ => return,
    };
    if diagnostic.message.is_empty() {
        return;
    }
    let rendered = strip_ansi(diagnostic.rendered.as_ref().unwrap_or(&diagnostic.message));
    let location = diagnostic
        .spans
        .iter()
        .find(|span| span.is_primary)
        .map(|span| SourceLocation {
            file: &span.file_name,
            line: span.line_start as u64,
            column: span.column_start as u64,
        });
    reporter.emit(&Event::CompilerMessage {
        level,
        message: &diagnostic.message,
        code: diagnostic.code.as_ref().map(|code| code.code.as_str()),
        rendered: &rendered,
        package: package_name(&id.repr).0,
        location,
    });
}

/// The `OUT_DIR` a `data-cargo-out` link reads from: its `data-cargo-package`'s, else the app's
/// own package's. A package built both for the host and the wasm target has two; the wasm
/// one is taken.
fn cargo_out_dir<'a>(
    fs: &Filesystem,
    style: &CargoStyle,
    metadata: &Metadata,
    manifest: &Path,
    built: &'a Built,
) -> Result<&'a Path, Error> {
    let error = |message: String| {
        Error::Css(format!(
            "data-cargo-out {:?}: {message}",
            style.path.display()
        ))
    };
    let ids: Vec<&PackageId> = match &style.package {
        Some(name) => metadata
            .packages
            .iter()
            .filter(|p| p.name.as_str() == name)
            .map(|p| &p.id)
            .collect(),
        None => {
            let wanted = fs
                .canonicalize(manifest)
                .unwrap_or_else(|_| manifest.to_owned());
            metadata
                .packages
                .iter()
                .filter(|p| {
                    fs.canonicalize(&p.manifest_path)
                        .is_ok_and(|path| path == wanted)
                })
                .map(|p| &p.id)
                .collect()
        }
    };
    let package = || match &style.package {
        Some(name) => format!("package `{name}`"),
        None => format!("the app's package ({})", manifest.display()),
    };
    if ids.is_empty() {
        return Err(error(format!("{} is not in the build", package())));
    }
    let wasm_dir = metadata.target_directory.as_std_path().join(WASM_TARGET);
    let mut found: Vec<&Path> = built
        .out_dirs
        .iter()
        .filter(|(id, _)| ids.contains(&id))
        .map(|(_, dir)| dir.as_path())
        .collect();
    if found.len() > 1 {
        found.retain(|dir| dir.starts_with(&wasm_dir));
    }
    match found.as_slice() {
        [dir] => Ok(dir),
        [] => Err(error(format!(
            "{} ran no build script in this build",
            package()
        ))),
        _ => Err(error(format!(
            "{} is in the build more than once ({}); data-cargo-out cannot tell which",
            package(),
            ids.iter()
                .map(|id| id.repr.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// The stylesheet a `data-cargo-out` link names, read from `dir` and staged under a hashed
/// name, with the link replacing its directive.
fn cargo_style_outputs(
    fs: &Filesystem,
    style: &CargoStyle,
    dir: &Path,
    public_url: &str,
) -> Result<Outputs, Error> {
    let from = dir.join(&style.path);
    let bytes = fs.read(&from).map_err(|e| {
        Error::Css(format!(
            "data-cargo-out {:?}: {}: {e}; does the build script write it?",
            style.path.display(),
            from.display()
        ))
    })?;
    let stem = style
        .path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = hashed_name(&stem, "css", &bytes);
    let link = stylesheet_link(public_url, &name);
    let mut outputs = Outputs::default().file(name, Blob::Bytes(bytes.into()), OutputKind::Style);
    outputs.links.push((style.at, link));
    Ok(outputs)
}

/// What cargo read for `wasm`: the dep-info file beside it, less what is under the target dir and
/// `$CARGO_HOME`, and every path package with a build script as cargo lists its files (see
/// [`Inputs::add_package`]), since a build script that prints no `rerun-if-changed` reruns on
/// any change to them. Without a dep-info file (cargo failed, or wrote none), every path
/// package so, and `false` with them.
fn cargo_inputs(fs: &Filesystem, metadata: &Metadata, wasm: Option<&PathBuf>) -> (Inputs, bool) {
    let mut inputs = Inputs::new();
    let target = metadata.target_directory.as_std_path();
    let cargo_home = cargo_home();
    let mut dropped = vec![target];
    dropped.extend(cargo_home.as_deref());
    let deps = wasm.and_then(|wasm| {
        crate::depinfo::read(fs, wasm, metadata.workspace_root.as_std_path(), &dropped)
    });
    let path_packages = metadata.packages.iter().filter(|p| p.source.is_none());
    let found = deps.is_some();
    for path in deps.into_iter().flatten() {
        let path = crate::inputs::normalize(&path);
        if fs.is_dir(&path) {
            inputs.trees.insert(path);
        } else {
            inputs.files.insert(path);
        }
    }
    for package in path_packages {
        let build_script = package.targets.iter().any(|t| t.is_custom_build());
        if (build_script || !found)
            && let Some(dir) = package.manifest_path.parent()
        {
            inputs.add_package(fs, dir.as_std_path(), &[target]);
        }
    }
    (inputs, found)
}

/// `$CARGO_HOME`, else `.cargo` in the home directory, as cargo finds it.
fn cargo_home() -> Option<PathBuf> {
    match std::env::var_os("CARGO_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => Some(absolute(Path::new(&dir))),
        None => Some(std::env::home_dir()?.join(".cargo")).filter(|dir| dir.is_absolute()),
    }
}

fn cargo_error(message: String) -> Error {
    Error::Cargo {
        message,
        output: String::new(),
    }
}

/// Copies cargo's stderr to `out` as raw bytes, so progress redraws reach a terminal; returns
/// what follows its first `error` line, which is where build scripts' output and the failure
/// summary start. Text a `\r` overwrites, such as a progress bar, is left out and passed to
/// `redraw`.
fn tee_stderr(
    mut stderr: impl io::Read,
    mut out: impl Write,
    mut redraw: impl FnMut(&str),
) -> String {
    let mut errors = String::new();
    let mut seen = false;
    let mut line = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let n = match stderr.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        let Some(chunk) = buf.get(..n) else {
            break;
        };
        let _ = out.write_all(chunk);
        let _ = out.flush();
        for &b in chunk {
            match b {
                b'\r' => {
                    redraw(&String::from_utf8_lossy(&line));
                    line.clear();
                }
                b'\n' => {
                    let text = String::from_utf8_lossy(&line);
                    seen = seen || strip_ansi(&text).trim_start().starts_with("error");
                    if seen {
                        errors.push_str(&text);
                        errors.push('\n');
                    }
                    line.clear();
                }
                _ => line.push(b),
            }
        }
    }
    errors
}

/// Writes whole lines to `out` without the text a lone `\r` overwrites, which is how cargo
/// redraws its progress, nor the `ESC [K` cargo clears it with when colours are on.
struct WithoutRedraws<W> {
    out: W,
    line: Vec<u8>,
}

impl<W: Write> WithoutRedraws<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            line: Vec::new(),
        }
    }

    fn write_line(&mut self) -> io::Result<()> {
        let mut line = self.line.as_slice();
        while let Some(rest) = line.strip_prefix(b"\x1b[K") {
            line = rest;
        }
        let written = self.out.write_all(line);
        self.line.clear();
        written
    }

    /// Writes a last line that has no newline.
    fn finish(mut self) {
        if self.line.last() != Some(&b'\r') {
            let _ = self.write_line();
            let _ = self.out.flush();
        }
    }
}

impl<W: Write> Write for WithoutRedraws<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        for &b in buf {
            if b != b'\n' && self.line.last() == Some(&b'\r') {
                self.line.clear();
            }
            self.line.push(b);
            if b == b'\n' {
                // A closed stderr must not stop the reading of cargo's.
                let _ = self.write_line();
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// The width of stderr's terminal, 80 when unknown.
#[cfg(unix)]
fn terminal_width() -> usize {
    let mut size = std::mem::MaybeUninit::<libc::winsize>::zeroed();
    // SAFETY: TIOCGWINSZ fills a winsize and nothing else.
    let ok = unsafe { libc::ioctl(2, libc::TIOCGWINSZ, size.as_mut_ptr()) } == 0;
    let cols = if ok {
        usize::from(unsafe { size.assume_init() }.ws_col)
    } else {
        0
    };
    if cols == 0 { 80 } else { cols }
}

#[cfg(not(unix))]
fn terminal_width() -> usize {
    80
}

/// The files wasm-bindgen produced.
#[derive(Clone, Debug)]
struct Bindgen {
    dir: PathBuf,
    name: String,
    /// The wasm file in `dir` to stage.
    wasm: String,
}

/// With the features current wasm-bindgen output uses, which wasm-opt rejects unless enabled.
const WASM_OPT_ARGS: &[&str] = &[
    "-Oz",
    "--enable-bulk-memory",
    "--enable-nontrapping-float-to-int",
    "--enable-reference-types",
    "--enable-sign-ext",
    "--enable-mutable-globals",
    "--enable-multivalue",
];

impl Bindgen {
    fn new(dir: PathBuf, name: String) -> Self {
        let wasm = format!("{name}_bg.wasm");
        Bindgen { dir, name, wasm }
    }

    /// Has `run`, which is [`run_wasm_opt`], optimize the wasm into a file cached beside it,
    /// unless it is there; stages the unoptimized wasm when there is no wasm-opt.
    fn optimize(
        &mut self,
        fs: &Filesystem,
        run: impl FnOnce(&Path, &Path) -> Result<bool, Error>,
    ) -> Result<WasmOpt, Error> {
        let how = Key::new("wasm-opt")
            .str(crate::tools::BINARYEN_VERSION)
            .debug(&WASM_OPT_ARGS)
            .finish();
        let how = hex(how.get(..4).unwrap_or(&how));
        let optimized = format!("{}_bg.opt-{how}.wasm", self.name);
        let out = self.dir.join(&optimized);
        let ran = if fs.exists(&out) {
            WasmOpt::Cached
        } else {
            let tmp = out.with_extension(format!("tmp{}", std::process::id()));
            match run(&self.dir.join(&self.wasm), &tmp) {
                Ok(true) => {}
                Ok(false) => return Ok(WasmOpt::Missing),
                Err(error) => {
                    let _ = fs.remove_file(&tmp);
                    return Err(error);
                }
            }
            fs.rename(&tmp, &out)
                .map_err(|e| Error::Io(out.clone(), e))?;
            WasmOpt::Ran
        };
        self.wasm = optimized;
        Ok(ran)
    }

    /// The wasm, the js and any snippets, under the names the html loads them by.
    fn outputs(&self, fs: &Filesystem) -> Result<Outputs, Error> {
        let named = |file: &str, stem: &str, ext: &str| -> Result<(String, PathBuf), Error> {
            let from = self.dir.join(file);
            let bytes = fs.read(&from).map_err(|e| Error::Io(from.clone(), e))?;
            Ok((hashed_name(stem, ext, &bytes), from))
        };
        let (wasm, wasm_from) = named(&self.wasm, &format!("{}_bg", self.name), "wasm")?;
        let (js, js_from) = named(&format!("{}.js", self.name), &self.name, "js")?;
        let mut outputs = Outputs::default()
            .file(&wasm, Blob::Cached(wasm_from), OutputKind::Wasm)
            .file(&js, Blob::Cached(js_from), OutputKind::Js);
        let snippets = self.dir.join("snippets");
        if fs.is_dir(&snippets) {
            outputs = outputs.file("snippets", Blob::Cached(snippets), OutputKind::Assets(0));
        }
        outputs.value = Value::Assets(Assets { js, wasm });
        Ok(outputs)
    }
}

/// Optimizes the wasm `from` into `to`; false when no wasm-opt can be had.
fn run_wasm_opt(from: &Path, to: &Path, reporter: &Reporter, stop: &Stop) -> Result<bool, Error> {
    let Some(wasm_opt) = crate::tools::wasm_opt(reporter, stop) else {
        return Ok(false);
    };
    let mut command = Command::new(wasm_opt);
    command.args(WASM_OPT_ARGS).arg(from).arg("-o").arg(to);
    let line = command_line(&command);
    reporter.emit(&Event::Command(&line));
    let status = stop
        .status(command.stdin(Stdio::null()))
        .map_err(|e| Error::Bindgen(format!("`{line}`: {e}")))?;
    if !status.success() {
        return Err(Error::Bindgen(format!("`{line}` failed: {status}")));
    }
    Ok(true)
}

fn run_bindgen(
    fs: &Filesystem,
    metadata: &Metadata,
    wasm: &Path,
    cache: &Cache,
    reporter: &Reporter,
    stop: &Stop,
) -> Result<Bindgen, Error> {
    let version = metadata
        .packages
        .iter()
        .find(|p| p.name.as_str() == "wasm-bindgen")
        .map(|p| p.version.to_string())
        .ok_or_else(|| Error::Bindgen("the app does not depend on wasm-bindgen".into()))?;
    let name = wasm
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = fs.read(wasm).map_err(|e| Error::Io(wasm.to_owned(), e))?;
    let key = hex(&Sha256::new()
        .chain_update(&bytes)
        .chain_update(&version)
        .finalize());
    let dir = cache.output(key.get(..16).unwrap_or(&key));
    if fs.exists(dir.join(format!("{name}.js"))) && fs.exists(dir.join(format!("{name}_bg.wasm"))) {
        cache.used(&dir);
        return Ok(Bindgen::new(dir, name));
    }
    let binary = crate::tools::wasm_bindgen(&version, reporter, stop).map_err(Error::Bindgen)?;
    let tmp = crate::bindgen::temporary(&dir);
    let _ = fs.remove_dir_all(&tmp);
    fs.create_dir_all(&tmp)
        .map_err(|e| Error::Io(tmp.clone(), e))?;
    let mut command = Command::new(&binary);
    command
        .args([
            "--target",
            "web",
            "--no-typescript",
            "--out-name",
            &name,
            "--out-dir",
        ])
        .arg(&tmp)
        .arg(wasm);
    let line = command_line(&command);
    reporter.emit(&Event::Command(&line));
    let status = stop
        .status(command.stdin(Stdio::null()))
        .map_err(|e| Error::Bindgen(format!("`{line}`: {e}")))?;
    if !status.success() {
        let _ = fs.remove_dir_all(&tmp);
        return Err(Error::Bindgen(format!("`{line}` failed: {status}")));
    }
    let _ = fs.remove_dir_all(&dir);
    fs.rename(&tmp, &dir)
        .map_err(|e| Error::Io(dir.clone(), e))?;
    cache.used(&dir);
    Ok(Bindgen::new(dir, name))
}

/// Where trug keeps the tools it downloads: `$TRUG_CACHE_DIR`, else `$XDG_CACHE_HOME/trug`, else
/// `~/.cache/trug`. An error when there is no home directory either.
pub fn cache_dir() -> io::Result<PathBuf> {
    cache_dir_from(|name| std::env::var_os(name), home_dir()).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "no directory to cache tools in: there is no home directory; set TRUG_CACHE_DIR",
        )
    })
}

/// [`cache_dir`] with the environment `var` reads. An empty variable is an unset one, and as its
/// specification asks, a relative `XDG_CACHE_HOME` is ignored.
fn cache_dir_from(
    var: impl Fn(&str) -> Option<OsString>,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let path = |name| var(name).filter(|dir| !dir.is_empty()).map(PathBuf::from);
    path("TRUG_CACHE_DIR")
        .or_else(|| {
            let dir = path("XDG_CACHE_HOME").filter(|dir| dir.is_absolute())?;
            Some(dir.join("trug"))
        })
        .or_else(|| Some(home?.join(".cache/trug")))
}

/// The user's home directory: `$HOME`, else what the system says.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .or_else(std::env::home_dir)
        .filter(|home| home.is_absolute())
}

/// Fails when the cache directory `cache` is or contains something a build of `config` needs, or
/// the home directory: removing it would delete that.
pub fn check_cache(
    fs: &Filesystem,
    cache: &Path,
    config: &Config,
    root: &Path,
) -> Result<(), Error> {
    let paths = config.paths(root);
    let html = fs.read_to_string(&paths.target).unwrap_or_default();
    let mut keep = dist_keep(fs, config, &paths, &html::directives(&html));
    keep.extend(home_dir().map(|home| ("the home directory", home)));
    crate::dist::check_as(fs, "the cache", cache, &keep).map_err(|e| Error::Io(cache.to_owned(), e))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// `stem-<hash of contents>.ext`.
pub fn hashed_name(stem: &str, ext: &str, contents: &[u8]) -> String {
    let digest = Sha256::digest(contents);
    let hex = hex(&digest);
    format!("{stem}-{}.{ext}", hex.get(..16).unwrap_or(&hex))
}

/// Hashed file names of what the app loads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Assets {
    pub js: String,
    pub wasm: String,
}

fn loader(assets: &Assets, public_url: &str) -> String {
    let js = format!("{public_url}{}", html::encode_name(&assets.js));
    let wasm = format!("{public_url}{}", html::encode_name(&assets.wasm));
    format!(
        "<link rel=\"modulepreload\" href=\"{js}\" crossorigin>\
<link rel=\"preload\" href=\"{wasm}\" as=\"fetch\" type=\"application/wasm\" crossorigin>\
<script type=\"module\">import init from '{js}'; await init({{ module_or_path: '{wasm}' }});</script>"
    )
}

/// The output document: the loader in place of the rust link (or before `</head>` when the document
/// has none), every other data-trug element removed, all other bytes as they were.
fn render(
    html: &str,
    directives: &[Directive],
    plan: &Plan,
    assets: Option<&Assets>,
    links: &HashMap<usize, String>,
    public_url: &str,
    extra: Vec<(Range<usize>, String)>,
) -> String {
    let loader = assets.map(|assets| loader(assets, public_url));
    let mut edits: Vec<_> = directives
        .iter()
        .enumerate()
        .map(|(at, d)| {
            let text = if Some(at) == plan.rust {
                loader.clone().unwrap_or_default()
            } else {
                links.get(&at).cloned().unwrap_or_default()
            };
            (d.range.clone(), text)
        })
        .collect();
    edits.extend(extra);
    if plan.rust.is_none()
        && let Some(loader) = loader
    {
        let at = html::head_end(html);
        edits.push((at..at, loader));
    }
    html::replace(html, edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packages::StylePackage;

    #[test]
    fn cargo_errors_carry_plain_diagnostics_for_pages_only() {
        let error = Error::Cargo {
            message: "`cargo build` failed: exit status: 101".into(),
            output: "\x1b[1;31merror[E0308]\x1b[0m: mismatched types\n".into(),
        };
        assert_eq!(error.to_string(), "`cargo build` failed: exit status: 101");
        assert_eq!(
            error.detail(),
            "`cargo build` failed: exit status: 101\n\nerror[E0308]: mismatched types"
        );
        assert_eq!(cargo_error("x".into()).detail(), "x");
    }

    #[test]
    fn stderr_keeps_what_follows_the_first_error() {
        let text = "   Compiling a v0.1.0\nerror: failed to run custom build command\n  panic: Undefined variable\n";
        assert_eq!(
            tee_stderr(text.as_bytes(), io::sink(), |_| {}),
            "error: failed to run custom build command\n  panic: Undefined variable\n"
        );
    }

    #[test]
    fn stderr_is_copied_raw_without_progress_redraws() {
        let text = "Building [=>  ] 1/9\rBuilding [==> ] 2/9\r\x1b[K error: boom\r   Compiling a\nerror: failed\nBuilding [=>] 3/9\rnote: x\n";
        let mut out = Vec::new();
        let kept = tee_stderr(text.as_bytes(), &mut out, |_| {});
        assert_eq!(out, text.as_bytes());
        assert_eq!(kept, "error: failed\nnote: x\n");
    }

    #[test]
    fn the_progress_bar_gives_a_total() {
        for (line, total) in [
            ("    Building [==>      ] 8/12: syn, quote   ", Some(12)),
            (
                "\x1b[1m\x1b[96m    Building\x1b[0m [    ] 0/32: a(build.rs)",
                Some(32),
            ),
            (
                "\x1b[K\x1b[1m\x1b[96m    Building\x1b[0m [> ] 1/32",
                Some(32),
            ),
            ("[==>  ] 31/32: app", Some(32)),
            ("       Fetch [==>  ] 12.50%, (3/10) resolving deltas", None),
            ("       Fetch [==>  ] 3/10", None),
            (" Downloading 5 crates, remaining bytes: 1.2MiB", None),
            ("    Building 8 of 12", None),
            ("    Building [==>  ] 8/: syn", None),
            ("    Building [==>  ] 9/8: syn", None),
            ("    Building [==>  ] 8/99999999999999999999999", None),
            ("", None),
        ] {
            assert_eq!(bar_total(line), total, "{line:?}");
        }
    }

    #[test]
    fn package_ids_give_name_and_version() {
        for (id, name, version) in [
            (
                "registry+https://github.com/rust-lang/crates.io-index#syn@3.0.10",
                "syn",
                Some("3.0.10"),
            ),
            ("path+file:///src/app#0.1.0", "app", Some("0.1.0")),
            (
                "git+https://example.com/dep?branch=a/b#1.0.0+x",
                "dep",
                Some("1.0.0+x"),
            ),
            (
                "dep 1.2.0 (git+https://example.com/dep#abcdef)",
                "dep",
                Some("1.2.0"),
            ),
            ("odd", "odd", None),
        ] {
            assert_eq!(package_name(id), (name, version), "{id}");
        }
    }

    #[test]
    fn hidden_redraws_do_not_reach_stderr() {
        let text = "\x1b[1m Downloading\x1b[0m 2 crates   \r\x1b[K  Downloaded a v1\n\
                    Building [=>  ] 1/9\r\x1b[KBuilding [==> ] 2/9\r\x1b[K   Compiling b v1\n\
                    crlf\r\n\x1b[31mred\x1b[0m\nBuilding [===>] 9/9\r\x1b[Klast";
        // Every split, since a read may end anywhere.
        for size in 1..text.len() {
            let mut out = Vec::new();
            let mut filter = WithoutRedraws::new(&mut out);
            for chunk in text.as_bytes().chunks(size) {
                filter.write_all(chunk).unwrap();
            }
            filter.finish();
            assert_eq!(
                String::from_utf8(out).unwrap(),
                "  Downloaded a v1\n   Compiling b v1\ncrlf\r\n\x1b[31mred\x1b[0m\nlast"
            );
        }
        let mut out = Vec::new();
        let mut totals = Vec::new();
        let mut filter = WithoutRedraws::new(&mut out);
        tee_stderr(text.as_bytes(), &mut filter, |line| {
            totals.extend(bar_total(line))
        });
        assert_eq!(totals, [9, 9, 9]);
    }

    #[test]
    fn progress_never_exceeds_a_total() {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = seen.clone();
        let reporter = Reporter::new(move |event| {
            if let Event::CargoProgress { done, total, .. } = *event {
                sink.lock().unwrap().push((done, total));
            }
        });
        let id = PackageId {
            repr: "path+file:///a#0.1.0".into(),
        };
        let mut progress = CargoProgress::default();
        progress.finished(&reporter, &id, Some(true));
        progress.total.store(2, Ordering::Relaxed);
        progress.finished(&reporter, &id, None);
        progress.finished(&reporter, &id, Some(false));
        assert_eq!(*seen.lock().unwrap(), [(1, None), (2, Some(2)), (3, None)]);
    }

    fn assets() -> Assets {
        Assets {
            js: "app-1.js".into(),
            wasm: "app_bg-2.wasm".into(),
        }
    }

    /// Stages `steps` into `to`; returns what was written and every step's links.
    fn staged(
        fs: &Filesystem,
        steps: &[(StepId, Outputs)],
        to: &Path,
    ) -> (Vec<Output>, HashMap<usize, String>) {
        let refs: Vec<_> = steps.iter().map(|(id, outputs)| (*id, outputs)).collect();
        let files = stage(fs, &refs, to, &to.join("dist")).unwrap();
        let links = steps
            .iter()
            .flat_map(|(_, outputs)| outputs.links.iter().cloned())
            .collect();
        (files, links)
    }

    fn plan_for(html: &str) -> (Vec<Directive>, Plan) {
        let fs = &crate::testing::memory();
        let directives = html::directives(html);
        let paths = Config::default().paths(Path::new("/app"));
        let plan = Plan::new(fs, &directives, &paths).unwrap();
        (directives, plan)
    }

    #[test]
    fn hashed_names_follow_contents() {
        let a = hashed_name("app", "js", b"one");
        assert_eq!(a, hashed_name("app", "js", b"one"));
        assert_ne!(a, hashed_name("app", "js", b"two"));
        assert!(a.starts_with("app-") && a.ends_with(".js"));
    }

    #[test]
    fn explicit_rust_link_is_replaced_by_the_loader() {
        let html = "<html><head>\r\n<title>x</title>\r\n<link data-trug rel=\"rust\" href=\"app/Cargo.toml\">\r\n</head><body></body></html>";
        let (directives, plan) = plan_for(html);
        assert_eq!(plan.manifest, Path::new("/app/app/Cargo.toml"));
        let out = render(
            html,
            &directives,
            &plan,
            Some(&assets()),
            &HashMap::new(),
            "/",
            vec![],
        );
        assert!(out.starts_with("<html><head>\r\n<title>x</title>\r\n<link rel=\"modulepreload\" href=\"/app-1.js\" crossorigin>"));
        assert!(out.contains(
            "import init from '/app-1.js'; await init({ module_or_path: '/app_bg-2.wasm' });"
        ));
        assert!(out.contains("rel=\"preload\" href=\"/app_bg-2.wasm\" as=\"fetch\""));
        assert!(out.ends_with("</script>\r\n</head><body></body></html>"));
        assert!(!out.contains("data-trug"));
    }

    #[test]
    fn implicit_rust_link_uses_cargo_toml_beside_index() {
        let html = "<head><meta charset=\"utf-8\"></head><body></body>";
        let (directives, plan) = plan_for(html);
        assert_eq!(plan.manifest, Path::new("/app/Cargo.toml"));
        assert!(plan.rust.is_none());
        let out = render(
            html,
            &directives,
            &plan,
            Some(&assets()),
            &HashMap::new(),
            "/base/",
            vec![],
        );
        assert!(out.starts_with(
            "<head><meta charset=\"utf-8\"><link rel=\"modulepreload\" href=\"/base/app-1.js\""
        ));
        assert!(out.ends_with("</script></head><body></body>"));
    }

    #[test]
    fn wasm_opt_output_is_staged_when_found() {
        let fs = &crate::testing::memory();
        let tmp = crate::testing::temp(fs, "wasm-opt");
        fs.write(tmp.join("app_bg.wasm"), b"\0asm\x01\0\0\0")
            .unwrap();
        let mut bindgen = Bindgen::new(tmp.clone(), "app".into());
        assert_eq!(
            bindgen.optimize(fs, |_, _| Ok(false)).unwrap(),
            WasmOpt::Missing
        );
        assert_eq!(bindgen.wasm, "app_bg.wasm");
        let failed = bindgen.optimize(fs, |_, to| {
            fs.write(to, "half").unwrap();
            Err(Error::Bindgen("failed".into()))
        });
        assert!(failed.is_err());
        assert_eq!(fs.read_dir(&tmp).unwrap().count(), 1);

        let unoptimized = bindgen.clone();
        let copy = |from: &Path, to: &Path| {
            crate::files::copy(fs, from, to).unwrap();
            Ok(true)
        };
        assert_eq!(bindgen.optimize(fs, copy).unwrap(), WasmOpt::Ran);
        // Named for how it was made: another wasm-opt's is not taken for it.
        let name = bindgen.wasm.strip_prefix("app_bg.opt-").unwrap();
        assert_eq!(name.strip_suffix(".wasm").unwrap().len(), 8);
        assert!(fs.exists(tmp.join(&bindgen.wasm)));
        let mut again = unoptimized;
        assert_eq!(
            again.optimize(fs, |_, _| panic!("it is there")).unwrap(),
            WasmOpt::Cached
        );
        assert_eq!(again.wasm, bindgen.wasm);
    }

    #[test]
    fn icon_and_copy_dir_are_staged() {
        let fs = &crate::testing::memory();
        let tmp = crate::testing::temp(fs, "static");
        fs.create_dir_all(tmp.join("icons/sub")).unwrap();
        fs.create_dir_all(tmp.join("out")).unwrap();
        fs.write(tmp.join("icons/a.txt"), "a").unwrap();
        fs.write(tmp.join("icons/sub/b.txt"), "b").unwrap();
        fs.write(tmp.join("fav.png"), "png").unwrap();
        let html = "<head><base data-trug-public-url><link data-trug rel=\"icon\" type=\"image/png\" href=\"fav.png\"><link data-trug rel=\"copy-dir\" href=\"icons\" data-target-path=\"static/icons\"><link data-trug rel=\"copy-dir\" href=\"icons\"></head>";
        let directives = html::directives(html);
        let paths = Config::default().paths(&tmp);
        let plan = Plan::new(fs, &directives, &paths).unwrap();
        let steps: Vec<_> = plan
            .statics
            .iter()
            .enumerate()
            .map(|(n, (at, item))| {
                let outputs = static_outputs(fs, item, *at, &directives, "/app/").unwrap();
                (StepId::Static(n), outputs)
            })
            .collect();
        let (files, links) = staged(fs, &steps, &tmp.join("out"));
        let kinds: Vec<_> = files.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            [
                OutputKind::Icon,
                OutputKind::Assets(2),
                OutputKind::Assets(2)
            ]
        );
        let mut extra = Vec::new();
        let base = html::public_url_base(html).unwrap();
        extra.push((
            base.range.clone(),
            html::tag(
                "base",
                &base.attrs,
                &["data-trug-public-url"],
                ("href", "/app/"),
            ),
        ));
        let out = render(
            html,
            &directives,
            &plan,
            Some(&assets()),
            &links,
            "/app/",
            extra,
        );
        let name = hashed_name("fav", "png", b"png");
        assert!(out.starts_with("<head><base href=\"/app/\">"));
        assert!(out.contains(&format!(
            "<link rel=\"icon\" type=\"image/png\" href=\"/app/{name}\">"
        )));
        assert!(!out.contains("data-trug") && !out.contains("icons"));
        assert!(fs.exists(tmp.join("out").join(&name)));
        assert_eq!(
            fs.read(tmp.join("out/static/icons/sub/b.txt")).unwrap(),
            b"b"
        );
        assert!(fs.exists(tmp.join("out/icons/a.txt")));
    }

    #[test]
    fn a_missing_copy_dir_source_names_its_directive() {
        let fs = &crate::testing::memory();
        let item = Static::CopyDir {
            from: "/nowhere/assets".into(),
            to: "assets".into(),
        };
        let error = static_outputs(fs, &item, 0, &[], "/")
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            "rel=\"copy-dir\" source /nowhere/assets is not a directory"
        );
    }

    #[test]
    fn copied_directories_leave_out_dist_and_end_at_links_to_themselves() {
        let fs = &crate::testing::memory();
        let tmp = crate::testing::temp(fs, "copy-dist");
        let from = tmp.join("site");
        let staging = from.join("app/.dist.trug-staging-1-0");
        for dir in ["app/dist", "app/.dist.trug-staging-1-0", "dist"] {
            fs.create_dir_all(from.join(dir)).unwrap();
            fs.write(from.join(dir).join("f"), "x").unwrap();
        }
        fs.write(from.join("app/.dist.trug-lock-1-0"), "").unwrap();
        let place = Place::new(fs, &from.join("app/dist"));
        // Another directory called dist is like any other.
        let copied = copy_dir(fs, &from, &staging.join("site"), &place).unwrap();
        assert_eq!(copied, (1, 1));
        assert!(fs.is_file(staging.join("site/dist/f")));
        assert!(!fs.exists(staging.join("site/app/dist")));

        #[cfg(unix)]
        {
            fs.symlink("..", from.join("app/up")).unwrap();
            let error = copy_dir(fs, &from, &tmp.join("out"), &place).unwrap_err();
            let error = error.to_string();
            assert!(error.contains("app/up: links to"), "{error}");
        }
    }

    #[test]
    fn the_app_is_the_cdylib_the_only_binary_or_the_default_one() {
        let bins = |names: &[&str]| {
            names
                .iter()
                .map(|name| ((*name).to_owned(), PathBuf::from(name)))
                .collect::<BTreeMap<_, _>>()
        };
        let two = || bins(&["web", "admin"]);
        let path = |name: &str| Ok(PathBuf::from(name));
        assert_eq!(
            app_wasm(Some("lib".into()), two(), Some("web")),
            path("lib")
        );
        assert_eq!(app_wasm(None, bins(&["web"]), None), path("web"));
        assert_eq!(app_wasm(None, two(), Some("web")), path("web"));
        assert_eq!(app_wasm(None, two(), Some("admin")), path("admin"));
        for default_run in [None, Some("other")] {
            let error = app_wasm(None, two(), default_run).unwrap_err();
            assert!(error.contains("several binaries (admin, web)"), "{error}");
        }
        assert!(
            app_wasm(None, bins(&[]), None)
                .unwrap_err()
                .contains("no wasm")
        );
    }

    #[test]
    fn the_cache_is_never_relative_to_the_project_by_accident() {
        let dir = |vars: &[(&str, &str)], home: Option<&str>| {
            let var = |name: &str| {
                let (_, value) = vars.iter().find(|(key, _)| *key == name)?;
                Some(OsString::from(value))
            };
            cache_dir_from(var, home.map(PathBuf::from))
        };
        let home = Some("/home/x");
        let at = |path: &str| Some(PathBuf::from(path));
        assert_eq!(dir(&[], home), at("/home/x/.cache/trug"));
        assert_eq!(dir(&[], None), None);
        assert_eq!(dir(&[("XDG_CACHE_HOME", "")], None), None);
        assert_eq!(
            dir(&[("TRUG_CACHE_DIR", ""), ("XDG_CACHE_HOME", "")], home),
            at("/home/x/.cache/trug")
        );
        assert_eq!(
            dir(&[("XDG_CACHE_HOME", "cache")], home),
            at("/home/x/.cache/trug")
        );
        #[cfg(unix)]
        assert_eq!(dir(&[("XDG_CACHE_HOME", "/c")], home), at("/c/trug"));
        assert_eq!(
            dir(&[("TRUG_CACHE_DIR", "t"), ("XDG_CACHE_HOME", "/c")], home),
            at("t")
        );
    }

    #[test]
    fn copy_file_targets() {
        let fs = &crate::testing::memory();
        let tmp = crate::testing::temp(fs, "copy-file");
        let paths = Config::default().paths(&tmp);
        let plan = |html: &str| Plan::new(fs, &html::directives(html), &paths);
        let to = |html: &str| match plan(html).unwrap().statics.pop() {
            Some((_, Static::CopyFile { to, .. })) => to,
            _ => panic!("no copy-file in {html}"),
        };
        assert_eq!(
            to("<link data-trug rel=\"copy-file\" href=\"./docs/a.html\">"),
            Path::new("docs/a.html")
        );
        assert_eq!(
            to(
                "<link data-trug rel=\"copy-file\" href=\"../a.html\" data-target-path=\"b/a.html\">"
            ),
            Path::new("b/a.html")
        );
        for bad in [
            "<link data-trug rel=\"copy-file\">",
            "<link data-trug rel=\"copy-file\" href=\"../a.html\">",
            "<link data-trug rel=\"copy-file\" href=\"/a.html\">",
            "<link data-trug rel=\"copy-file\" href=\"a\" data-target-path=\"../a\">",
        ] {
            assert!(plan(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rejects_bad_target_paths() {
        assert!(relative_target("../x").is_err());
        assert!(relative_target("/x").is_err());
        assert!(relative_target("a/b").is_ok());
        assert_eq!(normalize_url("/a"), "/a/");
    }

    #[test]
    fn rejects_unsupported_and_duplicate_links() {
        let fs = &crate::testing::memory();
        let paths = Config::default().paths(Path::new("/app"));
        let d = html::directives("<link data-trug rel=\"sass\" href=\"a.scss\">");
        assert!(Plan::new(fs, &d, &paths).is_err());
        let d = html::directives("<link data-trug rel=\"rust\"><link data-trug rel=\"rust\">");
        assert!(Plan::new(fs, &d, &paths).is_err());
    }

    #[test]
    fn cargo_out_links_are_planned_and_checked() {
        let fs = &crate::testing::memory();
        let root = crate::testing::temp(fs, "cargo-out");
        fs.write(root.join("Cargo.toml"), "").unwrap();
        let paths = Config::default().paths(&root);
        let plan = |html: &str| Plan::new(fs, &html::directives(html), &paths);
        let ok = plan(
            "<link data-trug rel=\"css\" data-cargo-out=\"style.css\">\
             <link data-trug rel=\"css\" data-cargo-package=\"dep\" data-cargo-out=\"a/b.css\">",
        )
        .unwrap();
        assert!(ok.styles.is_empty());
        let planned: Vec<_> = ok
            .cargo_styles
            .iter()
            .map(|s| (s.at, s.package.as_deref(), s.path.clone()))
            .collect();
        assert_eq!(
            planned,
            [
                (0, None, PathBuf::from("style.css")),
                (1, Some("dep"), PathBuf::from("a/b.css")),
            ]
        );
        for bad in [
            "<link data-trug rel=\"css\" href=\"x.css\" data-cargo-out=\"style.css\">",
            "<link data-trug rel=\"scss\" data-cargo-out=\"style.css\">",
            "<link data-trug rel=\"css\" data-cargo-out=\"../style.css\">",
            "<link data-trug rel=\"css\" data-cargo-out=\"/style.css\">",
            "<link data-trug rel=\"css\" data-cargo-out=\"\">",
            "<link data-trug rel=\"css\" href=\"x.css\" data-cargo-package=\"dep\">",
        ] {
            assert!(plan(bad).is_err(), "{bad}");
        }
        // A static site has no build scripts to read.
        let paths = Config::default().paths(Path::new("/nowhere"));
        let html = "<link data-trug rel=\"css\" data-cargo-out=\"style.css\">";
        let error = Plan::new(fs, &html::directives(html), &paths)
            .err()
            .unwrap();
        assert!(error.to_string().contains("needs a Rust app"), "{error}");
    }

    #[test]
    fn cargo_out_styles_are_hashed_and_linked() {
        let fs = &crate::testing::memory();
        let root = crate::testing::temp(fs, "cargo-out-css");
        fs.create_dir_all(root.join("sheets")).unwrap();
        fs.write(root.join("sheets/app.css"), "a { b: c }\n")
            .unwrap();
        let style = CargoStyle {
            at: 3,
            package: None,
            path: PathBuf::from("sheets/app.css"),
        };
        let outputs = cargo_style_outputs(fs, &style, &root, "/pub/").unwrap();
        let name = hashed_name("app", "css", b"a { b: c }\n");
        assert_eq!(outputs.files.len(), 1);
        assert_eq!(outputs.files[0].path, PathBuf::from(&name));
        assert_eq!(
            outputs.links,
            [(3, format!("<link rel=\"stylesheet\" href=\"/pub/{name}\">"))]
        );
        let missing = CargoStyle {
            path: PathBuf::from("gone.css"),
            ..style
        };
        let error = cargo_style_outputs(fs, &missing, &root, "/").err().unwrap();
        assert!(
            error.to_string().contains("does the build script write it"),
            "{error}"
        );
    }

    #[test]
    fn scss_and_css_links_are_hashed_and_replaced() {
        let fs = &crate::testing::memory();
        let root = crate::testing::temp(fs, "styles");
        let staging = root.join("staging");
        fs.create_dir_all(&staging).unwrap();
        fs.write(
            root.join("main.scss"),
            "@use \"pkg:dep-a\" as x;\na { b: c }\n",
        )
        .unwrap();
        fs.write(root.join("plain.css"), "p { d: e }\n").unwrap();
        let html = "<head><link data-trug rel=\"scss\" href=\"main.scss\">\n<link data-trug rel=\"css\" href=\"plain.css\"></head>";
        let directives = html::directives(html);
        let paths = Config::default().paths(&root);
        let plan = Plan::new(fs, &directives, &paths).unwrap();
        assert_eq!(plan.styles.len(), 2);
        // Given packages, not ones found by `cargo metadata`: dep-a with `extra` enabled.
        let dir = dep_a_styles(fs);
        let package = crate::StylePackage {
            id: "dep-a".into(),
            name: "dep-a".into(),
            version: "1.0.0".into(),
            entry: dir.join("_index.scss"),
            dir,
            features: ["extra".to_owned()].into(),
            gate: Default::default(),
            deps: Default::default(),
            classes: None,
        };
        let dir = package.dir.clone();
        let packages = crate::Packages::new([package]);
        let mut inputs = Inputs::new();
        let outputs = run_styles(
            fs,
            &plan.styles,
            Some(&packages),
            "/pub/",
            false,
            &Reporter::default(),
            &mut inputs,
        )
        .unwrap();
        assert_eq!(outputs.len(), 2);
        let steps: Vec<_> = outputs
            .into_iter()
            .enumerate()
            .map(|(n, outputs)| (StepId::Style(n), outputs))
            .collect();
        let (_, links) = staged(fs, &steps, &staging);
        // The entry, which the compiler reads itself, every file loaded, and the directories
        // the URLs were resolved in.
        let read = [
            root.join("main.scss"),
            root.join("plain.css"),
            dir.join("_index.scss"),
            dir.join("_base.scss"),
            dir.join("_extra.scss"),
        ];
        assert_eq!(inputs.files, read.into_iter().collect(), "{inputs:?}");
        assert_eq!(inputs.dirs, [dir.clone()].into(), "{inputs:?}");
        assert!(inputs.trees.is_empty());
        let out = render(
            html,
            &directives,
            &plan,
            Some(&assets()),
            &links,
            "/pub/",
            vec![],
        );
        let mut files: Vec<_> = fs
            .read_dir(&staging)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files[0].starts_with("main-") && files[1].starts_with("plain-"));
        for name in &files {
            assert!(
                out.contains(&format!("<link rel=\"stylesheet\" href=\"/pub/{name}\">")),
                "{out}"
            );
        }
        let main = fs.read_to_string(staging.join(&files[0])).unwrap();
        assert!(main.contains("a {"), "{main}");
        assert!(
            main.contains(".a-base") && main.contains(".a-extra-partial"),
            "{main}"
        );
        assert_eq!(
            fs.read_to_string(staging.join(&files[1])).unwrap(),
            "p { d: e }\n"
        );
        assert!(!out.contains("data-trug") && !out.contains(".scss"));
    }

    const DEP_A: &str = "path+file:///dep-a#1.0.0";

    /// Copies the styles of the fixture dep-a into `fs`; returns where they are. Not where they
    /// are on this machine: that may be on a drive which `fs` doesn't have.
    fn dep_a_styles(fs: &Filesystem) -> PathBuf {
        fn copy(fs: &Filesystem, from: &Path, to: &Path) {
            fs.create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap() {
                let entry = entry.unwrap();
                let (from, to) = (entry.path(), to.join(entry.file_name()));
                if from.is_dir() {
                    copy(fs, &from, &to);
                } else {
                    fs.write(to, std::fs::read(from).unwrap()).unwrap();
                }
            }
        }
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dep-a/style");
        let to = crate::testing::temp(fs, "dep-a");
        copy(fs, &from, &to);
        to
    }

    /// The fixture's styles, copied into `fs`.
    fn dep_a(fs: &Filesystem, features: &[&str]) -> StylePackage {
        let dir = dep_a_styles(fs);
        StylePackage {
            id: DEP_A.into(),
            name: "dep-a".into(),
            version: "1.0.0".into(),
            entry: dir.join("_index.scss"),
            gate: [(dir.join("_gated.scss"), "extra".to_owned())].into(),
            dir,
            features: features.iter().map(|f| (*f).to_owned()).collect(),
            deps: Default::default(),
            classes: None,
        }
    }

    fn style_classes(outputs: &Outputs) -> Vec<String> {
        match &outputs.value {
            Value::Style { classes, .. } => classes.iter().cloned().collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_stylesheets_own_classes_leave_out_its_packages() {
        let fs = &crate::testing::memory();
        let root = crate::testing::temp(fs, "own-classes");
        fs.write(
            root.join("main.scss"),
            "@use \"pkg:dep-a\" as a;\n@use \"pkg:dep-a/helper\";\n@use \"pkg:dep-a/uses_gated\";\n\
             .app-x { a: b }\n\
             .app-bar .a-base, .helper.app-mod { a: b }\n\
             .app-ext { @extend .helper; }\n\
             .a-gated { a: b }\n",
        )
        .unwrap();
        let style = Style {
            at: 0,
            scss: true,
            path: root.join("main.scss"),
        };
        let run = |packages: &[StylePackage], app: Option<&str>| {
            let packages = crate::Packages::new(packages.iter().cloned());
            let outputs = run_style(
                fs,
                &style,
                Some(&packages),
                None,
                app,
                "/",
                false,
                &Reporter::default(),
                &mut Inputs::new(),
            )
            .unwrap();
            style_classes(&outputs)
        };
        // `_gated.scss` is off, but its class is still dep-a's.
        assert_eq!(
            run(&[dep_a(fs, &[])], None),
            ["app-bar", "app-ext", "app-mod", "app-x"]
        );
        // Another version of dep-a as the app leaves this one a library.
        assert_eq!(
            run(&[dep_a(fs, &[])], Some("path+file:///dep-a#2.0.0")),
            ["app-bar", "app-ext", "app-mod", "app-x"]
        );
        // The app's own package's stylesheets are the app's.
        let all = run(&[dep_a(fs, &[])], Some(DEP_A));
        assert!(all.contains(&"a-base".to_owned()), "{all:?}");
        assert!(all.contains(&"helper".to_owned()), "{all:?}");

        fs.write(root.join("plain.css"), ".p-one, .p-two:hover { d: e }\n")
            .unwrap();
        let plain = Style {
            at: 1,
            scss: false,
            path: root.join("plain.css"),
        };
        let outputs = run_style(
            fs,
            &plain,
            None,
            None,
            None,
            "/",
            false,
            &Reporter::default(),
            &mut Inputs::new(),
        )
        .unwrap();
        assert_eq!(style_classes(&outputs), ["p-one", "p-two"]);
    }

    #[test]
    fn classes_are_written_only_when_stale_and_fail_when_locked() {
        let fs = &crate::testing::memory();
        let root = crate::testing::temp(fs, "write-classes");
        fs.write(root.join("Cargo.toml"), "").unwrap();
        let mut config = Config::default();
        config.style.classes = Some(crate::config::Classes::Path("gen/classes.rs".into()));
        config.style.prefix = Some("app-".into());
        let mut request = BuildRequest {
            fs: fs.clone(),
            config,
            root: root.clone(),
            query: Query::default(),
            release: false,
            jobs: None,
            public_url: None,
            quiet: true,
            color: false,
            reporter: Reporter::default(),
        };
        let paths = request.config.paths(&root);
        let plan = Plan::new(fs, &[], &paths).unwrap();
        assert!(plan.rust_app);
        let classes = |names: &[&str]| {
            let outputs = Outputs {
                value: Value::Style {
                    classes: Arc::new(names.iter().map(|n| (*n).to_owned()).collect()),
                    compiled: None,
                    pruned: None,
                },
                ..Outputs::default()
            };
            vec![
                (StepId::Style(0), outputs),
                (StepId::Hooks, Outputs::default()),
            ]
        };
        let target = root.join("gen").join("classes.rs");
        let written = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = written.clone();
        let on_write: OnWrite = Box::new(move |path: &Path, bytes: &[u8]| {
            seen.lock().unwrap().push((path.to_owned(), bytes.len()));
        });
        let write = |request: &BuildRequest, steps: &[(StepId, Outputs)]| {
            write_classes(request, &plan, steps, Some(&on_write))
        };

        write(&request, &classes(&["app-b", "app-a"])).unwrap();
        let text = fs.read_to_string(&target).unwrap();
        assert!(text.starts_with(crate::classes::HEADER), "{text}");
        assert!(text.contains("pub const A: &str = \"app-a\";"), "{text}");
        assert_eq!(written.lock().unwrap().len(), 1);
        let mtime = fs.metadata(&target).unwrap().modified().unwrap();

        // Unchanged: not written again.
        write(&request, &classes(&["app-a", "app-b"])).unwrap();
        assert_eq!(fs.metadata(&target).unwrap().modified().unwrap(), mtime);
        assert_eq!(written.lock().unwrap().len(), 1);

        // Stale under --locked: an error naming the file, which is left alone.
        request.query.locked = true;
        let error = write(&request, &classes(&["app-a"]))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&target.display().to_string()) && error.contains("--locked"),
            "{error}"
        );
        assert_eq!(fs.read_to_string(&target).unwrap(), text);
        // Fresh under --locked is fine.
        write(&request, &classes(&["app-a", "app-b"])).unwrap();

        request.query.locked = false;
        let error = write(&request, &classes(&["app-a", "other"]))
            .unwrap_err()
            .to_string();
        assert!(error.contains(".other"), "{error}");

        // A file trug did not generate is left alone, under --locked too; an empty one is taken.
        for (text, locked) in [
            ("mod mine;\n", false),
            ("mod mine;\n", true),
            ("\u{0}", false),
        ] {
            fs.write(&target, text).unwrap();
            request.query.locked = locked;
            let error = write(&request, &classes(&["app-a"]))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains(&format!(
                    "{} holds code trug did not generate",
                    target.display()
                )) && error.contains("[style] classes = \"<path>\""),
                "{error}"
            );
            assert_eq!(fs.read_to_string(&target).unwrap(), text);
        }
        request.query.locked = false;
        fs.write(&target, "\n").unwrap();
        write(&request, &classes(&["app-a"])).unwrap();
        // Checked out with other line ends, it is still trug's.
        let text = fs.read_to_string(&target).unwrap();
        fs.write(&target, text.replace('\n', "\r\n")).unwrap();
        write(&request, &classes(&["app-a"])).unwrap();
        assert_eq!(fs.read_to_string(&target).unwrap(), text);

        // Nor anything outside the package.
        for path in [
            "../outside.rs",
            "gen/../../outside.rs",
            "/outside.rs",
            "gen/..",
        ] {
            request.config.style.classes = Some(crate::config::Classes::Path(path.into()));
            let error = write(&request, &classes(&["app-a"]))
                .unwrap_err()
                .to_string();
            assert!(error.contains("inside the app's package"), "{error}");
        }
        assert!(!fs.exists(root.join("../outside.rs")));
    }

    fn module(package: &str, dir: Option<&str>) -> crate::config::Module {
        crate::config::Module {
            package: package.into(),
            version: None,
            path: Some("m".into()),
            build: crate::config::ModuleBuild::Auto,
            dir: dir.map(PathBuf::from),
            root: None,
            read: Vec::new(),
            env: Vec::new(),
            limits: crate::config::ModuleLimits::default(),
            config: toml::Table::new(),
        }
    }

    fn module_step(n: usize, name: &str, style: Option<&str>) -> (StepId, Outputs) {
        let run = crate::modules::step::ModuleRun {
            name: name.into(),
            style: style.map(str::to_owned),
            ..Default::default()
        };
        (
            StepId::Module(n),
            Outputs {
                value: Value::Module(run),
                ..Outputs::default()
            },
        )
    }

    #[test]
    fn module_style_sections_follow_the_classes_in_module_order() {
        let fs = &crate::testing::memory();
        let root = crate::testing::temp(fs, "style-sections");
        fs.write(root.join("Cargo.toml"), "").unwrap();
        let config = Config {
            modules: vec![
                module("icons", Some("a")),
                module("quiet", None),
                module("icons", Some("b")),
                module("other", None),
                module("twice", None),
                module("twice", Some(".")),
            ],
            ..Config::default()
        };
        let mut request = BuildRequest {
            fs: fs.clone(),
            config,
            root: root.clone(),
            query: Query::default(),
            release: false,
            jobs: None,
            public_url: None,
            quiet: true,
            color: false,
            reporter: Reporter::default(),
        };
        let paths = request.config.paths(&root);
        let plan = Plan::new(fs, &[], &paths).unwrap();
        let target = root.join(crate::classes::DEFAULT_PATH);
        let steps = |first: &str| {
            vec![
                (
                    StepId::Style(0),
                    Outputs {
                        value: Value::Style {
                            classes: Arc::new(["app-a".to_owned()].into_iter().collect()),
                            compiled: None,
                            pruned: None,
                        },
                        ..Outputs::default()
                    },
                ),
                module_step(0, "icons", Some(first)),
                module_step(1, "quiet", None),
                module_step(2, "icons", Some("pub(crate) enum B {}")),
                module_step(3, "other", Some("pub(crate) const O: u8 = 1;\n")),
                module_step(4, "twice", Some("pub(crate) const T: u8 = 4;")),
                module_step(5, "twice", Some("pub(crate) const T2: u8 = 5;")),
            ]
        };
        let writes = Arc::new(std::sync::Mutex::new(0usize));
        let seen = writes.clone();
        let on_write: OnWrite = Box::new(move |_: &Path, _: &[u8]| {
            *seen.lock().unwrap() += 1;
        });
        let write = |request: &BuildRequest, steps: &[(StepId, Outputs)]| {
            write_classes(request, &plan, steps, Some(&on_write))
        };

        // Classes off: a file of sections only, at the default path.
        write(&request, &steps("pub(crate) enum A {}")).unwrap();
        let text = fs.read_to_string(&target).unwrap();
        assert_eq!(
            text,
            concat!(
                "// @generated by trug from the app's stylesheets; do not edit.\n",
                "\n// trug module `icons (dir a)`\npub(crate) enum A {}\n",
                "\n// trug module `icons (dir b)`\npub(crate) enum B {}\n",
                "\n// trug module `other`\npub(crate) const O: u8 = 1;\n",
                "\n// trug module `twice ([[module]] 5)`\npub(crate) const T: u8 = 4;\n",
                "\n// trug module `twice ([[module]] 6)`\npub(crate) const T2: u8 = 5;\n",
            )
        );
        assert_eq!(*writes.lock().unwrap(), 1);
        assert_eq!(crate::classes::class_part(&text), crate::classes::HEADER);

        // Unchanged: not written again; changed under --locked: an error, file untouched.
        write(&request, &steps("pub(crate) enum A {}")).unwrap();
        assert_eq!(*writes.lock().unwrap(), 1);
        request.query.locked = true;
        let error = write(&request, &steps("pub(crate) enum A { X }"))
            .unwrap_err()
            .to_string();
        assert!(error.contains("--locked"), "{error}");
        assert_eq!(fs.read_to_string(&target).unwrap(), text);
        request.query.locked = false;

        // Classes on: the constants, then the sections; the class part is what check compares.
        request.config.style.classes = Some(crate::config::Classes::On(true));
        write(&request, &steps("pub(crate) enum A {}")).unwrap();
        let text = fs.read_to_string(&target).unwrap();
        let classes =
            crate::classes::render(["app-a"], &crate::classes::Naming::default()).unwrap();
        assert_eq!(crate::classes::class_part(&text), classes);
        assert!(text.ends_with("pub(crate) const T2: u8 = 5;\n"), "{text}");
        assert_eq!(*writes.lock().unwrap(), 2);

        // On or off, never over a file trug did not generate.
        fs.write(&target, "mod mine;\n").unwrap();
        for (classes, what) in [
            (Some(crate::config::Classes::On(true)), "class constants"),
            (None, "module style sections"),
        ] {
            request.config.style.classes = classes;
            let error = write(&request, &steps("pub(crate) enum A {}"))
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("did not generate") && error.contains(what),
                "{error}"
            );
            assert_eq!(fs.read_to_string(&target).unwrap(), "mod mine;\n");
        }

        // No sections and classes off: nothing to do, whatever the file holds.
        let none = vec![module_step(0, "icons", None)];
        write(&request, &none).unwrap();
    }
}
