//! Watches source files and rebuilds, one build at a time.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};

use terrarium_core::Filesystem;

use crate::config;
use crate::inputs::{Inputs, normalize};
use crate::report::{Event, Reporter};
use crate::stop::Stop;

pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(200);

/// A build waits for writes to stop, but for no more than this many times the debounce.
const LONGEST_WAIT: u32 = 10;

/// On Linux a watch covers one directory, and the user has a limited number of them, so only
/// those directories are watched whose changes count. Elsewhere one watch covers a tree.
const WATCH_EACH: bool = cfg!(target_os = "linux");

/// On Windows a watch goes with its directory when that is renamed, and tells nothing of it: the
/// directory holding it does, so that is watched too.
const WATCH_PARENTS: bool = cfg!(windows);

#[derive(Debug)]
pub enum Error {
    Pattern(String, globset::Error),
    Notify(notify::Error),
    Path(PathBuf, notify::Error),
    /// The thread that builds can't be started.
    Thread(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Pattern(pattern, error) => write!(f, "invalid ignore `{pattern}`: {error}"),
            Error::Notify(error) => write!(f, "cannot watch: {error}"),
            Error::Thread(error) => write!(f, "cannot watch: starting a thread: {error}"),
            Error::Path(path, error) => {
                write!(f, "cannot watch {}: ", path.display())?;
                match &error.kind {
                    notify::ErrorKind::Io(error) => write!(f, "{error}"),
                    notify::ErrorKind::MaxFilesWatch if cfg!(target_os = "linux") => f.write_str(
                        "the limit on watched directories, which all of your programs share, is \
                         reached; raise it with `sudo sysctl fs.inotify.max_user_watches=<number>`",
                    ),
                    _ => write!(f, "{error}"),
                }
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<notify::Error> for Error {
    fn from(error: notify::Error) -> Self {
        Error::Notify(error)
    }
}

/// Decides which changed paths are ignored: a path is ignored when it, or any
/// directory above it, matches a pattern (relative to the root) or lies under
/// one of the excluded directories.
#[derive(Debug, Default)]
pub struct Ignore {
    root: PathBuf,
    globs: GlobSet,
    dirs: Vec<PathBuf>,
    staging_prefix: Option<String>,
    /// What git ignores, when honoured.
    git: Option<GitIgnore>,
}

impl Ignore {
    /// `dist` names the output directory whose staging siblings are ignored.
    pub fn new(
        root: &Path,
        patterns: &[String],
        dirs: Vec<PathBuf>,
        dist: Option<&Path>,
    ) -> Result<Self, Error> {
        let mut builder = GlobSetBuilder::new();
        for pattern in patterns {
            let glob = Glob::new(pattern).map_err(|e| Error::Pattern(pattern.clone(), e))?;
            builder.add(glob);
        }
        Ok(Self {
            root: root.to_owned(),
            globs: builder
                .build()
                .map_err(|e| Error::Pattern(patterns.join(", "), e))?,
            dirs,
            staging_prefix: dist.map(crate::dist::sibling_prefix),
            git: None,
        })
    }

    /// Also ignores what git's ignore files ignore (see [`GitIgnore`]), unless a build step
    /// reads it. They are read from `fs`.
    pub fn with_gitignore(mut self, fs: &Filesystem, on: bool) -> Self {
        self.git = on.then(|| GitIgnore::new(fs.clone()));
        self
    }

    /// Whether git's ignore files ignore `path`; false unless they are honoured.
    pub fn is_gitignored(&self, path: &Path) -> bool {
        self.git.as_ref().is_some_and(|git| git.is_ignored(path))
    }

    /// Reads git's ignore files again when `path` is one of them.
    fn forget(&self, path: &Path) {
        if let Some(git) = &self.git {
            git.forget(path);
        }
    }

    pub fn is_ignored(&self, path: &Path) -> bool {
        if self.dirs.iter().any(|dir| path.starts_with(dir)) {
            return true;
        }
        let relative = path.strip_prefix(&self.root).unwrap_or(path);
        relative.ancestors().any(|p| {
            !p.as_os_str().is_empty() && (self.globs.is_match(p) || self.matches_staging(p))
        })
    }

    /// `path` relative to the root when below it.
    fn relative(&self, path: &Path) -> PathBuf {
        path.strip_prefix(&self.root).unwrap_or(path).to_owned()
    }

    fn matches_staging(&self, path: &Path) -> bool {
        let Some(prefix) = &self.staging_prefix else {
            return false;
        };
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(prefix.as_str()))
    }
}

/// What git ignores: the `.gitignore` and `.ignore` files of each directory from the
/// repository's root down, `.git/info/exclude` and git's global excludes file, with git's
/// precedence (a nearer file wins, `!` re-includes, nothing under an ignored directory comes
/// back). Outside a git repository only `.ignore` files count. Each directory's files are read
/// when first needed, and again after one of them changes.
#[derive(Debug)]
pub struct GitIgnore {
    fs: Filesystem,
    dirs: Mutex<HashMap<PathBuf, Arc<DirRules>>>,
}

/// One directory's ignore files.
#[derive(Debug, Default)]
struct DirRules {
    ignore: Option<Gitignore>,
    gitignore: Option<Gitignore>,
    /// For a directory holding `.git`: `.git/info/exclude`, then the global excludes file.
    repo: Option<Vec<Gitignore>>,
}

impl DirRules {
    fn read(fs: &Filesystem, dir: &Path) -> Self {
        let git = dir.join(".git");
        let repo = fs.exists(&git).then(|| {
            let mut rules: Vec<Gitignore> = read_rules(fs, dir, &git.join("info").join("exclude"))
                .into_iter()
                .collect();
            let (global, _) = GitignoreBuilder::new(dir).build_global();
            if !global.is_empty() {
                rules.push(global);
            }
            rules
        });
        Self {
            ignore: read_rules(fs, dir, &dir.join(".ignore")),
            gitignore: read_rules(fs, dir, &dir.join(".gitignore")),
            repo,
        }
    }
}

/// The rules of the ignore file `path`, relative to `dir`; none when it is missing or empty.
/// A line that is not a valid pattern is skipped, as git does.
fn read_rules(fs: &Filesystem, dir: &Path, path: &Path) -> Option<Gitignore> {
    if !fs.is_file(path) {
        return None;
    }
    let text = fs.read(path).ok()?;
    let mut builder = GitignoreBuilder::new(dir);
    for (n, line) in text.split(|b| *b == b'\n').enumerate() {
        // As the builder reads a file: up to the first line which is no text.
        let Ok(line) = std::str::from_utf8(line) else {
            break;
        };
        let line = line.strip_suffix('\r').unwrap_or(line);
        let line = match n {
            0 => line.trim_start_matches('\u{feff}'),
            _ => line,
        };
        let _ = builder.add_line(Some(path.to_owned()), line);
    }
    builder.build().ok().filter(|rules| !rules.is_empty())
}

impl GitIgnore {
    /// Reads the ignore files of `fs`.
    pub fn new(fs: Filesystem) -> Self {
        Self {
            fs,
            dirs: Mutex::default(),
        }
    }

    /// Whether `path`, absolute, or a directory above it is ignored.
    pub fn is_ignored(&self, path: &Path) -> bool {
        // The directories above `path` with their rules, nearest first, up to the repository's
        // root.
        let mut chain: Vec<(&Path, Arc<DirRules>)> = Vec::new();
        let mut in_repo = false;
        {
            let mut dirs = self.dirs.lock().unwrap_or_else(PoisonError::into_inner);
            for dir in path.ancestors().skip(1) {
                let rules = dirs
                    .entry(dir.to_owned())
                    .or_insert_with(|| Arc::new(DirRules::read(&self.fs, dir)))
                    .clone();
                let top = rules.repo.is_some();
                chain.push((dir, rules));
                if top {
                    in_repo = true;
                    break;
                }
            }
        }
        // Each directory below the top, outermost first, then the path itself: once one is
        // ignored, so is everything under it.
        let below = chain.iter().rev().skip(1).map(|(dir, _)| (*dir, true));
        below
            .chain(std::iter::once((path, self.fs.is_dir(path))))
            .any(|(candidate, is_dir)| decide(&chain, candidate, is_dir, in_repo))
    }

    /// Reads the rules again when `path` is an ignore file.
    pub fn forget(&self, path: &Path) {
        if is_ignore_file(path) {
            self.dirs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
    }
}

fn is_ignore_file(path: &Path) -> bool {
    match path.file_name().and_then(|name| name.to_str()) {
        Some(".gitignore" | ".ignore") => true,
        Some("exclude") => path.parent().is_some_and(|dir| dir.ends_with("info")),
        _ => false,
    }
}

/// Whether the rules in `chain`, nearest directory first, ignore `candidate` itself.
fn decide(chain: &[(&Path, Arc<DirRules>)], candidate: &Path, is_dir: bool, in_repo: bool) -> bool {
    for (dir, rules) in chain {
        if candidate == *dir || !candidate.starts_with(dir) {
            continue;
        }
        let gitignore = rules.gitignore.iter().filter(|_| in_repo);
        let repo = rules.repo.iter().flatten();
        for set in rules.ignore.iter().chain(gitignore).chain(repo) {
            match set.matched(candidate, is_dir) {
                Match::None => {}
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
            }
        }
    }
    false
}

/// Warnings about `[watch]` entries in the config at `root` that do nothing or slow the dev
/// loop, under the rules `ignore` applies: an `ignore` entry for what is ignored anyway, and a
/// `watch` entry naming the project root.
pub fn lint(watch: &config::Watch, root: &Path, ignore: &Ignore) -> Vec<String> {
    let mut warnings = Vec::new();
    for pattern in &watch.ignore {
        let Some(sample) = sample_path(pattern) else {
            continue;
        };
        let path = root.join(&sample);
        if ignore.dirs.iter().any(|dir| path.starts_with(dir)) || ignore.matches_staging(&path) {
            warnings.push(format!(
                "[watch] ignore: `{pattern}` is always ignored; drop it"
            ));
        } else if ignore.is_gitignored(&path) {
            warnings.push(format!(
                "[watch] ignore: `{pattern}` looks ignored by git's ignore files, which trug \
                 honours; drop it"
            ));
        }
    }
    for entry in watch.watch.iter().flatten() {
        let path = normalize(&root.join(entry));
        if root.starts_with(&path) {
            warnings.push(format!(
                "[watch] watch: `{}` names the project root, so every change under it that no \
                 step reads rebuilds everything; trug already watches what the build reads, so \
                 drop it",
                entry.display()
            ));
        }
    }
    warnings
}

/// A path an `ignore` glob matches, with each wildcard standing for `x`, and a leading `./`
/// or `**/` and a trailing `/` dropped; none for a glob with classes or alternatives.
fn sample_path(pattern: &str) -> Option<PathBuf> {
    if pattern.contains(['[', '{', '\\']) {
        return None;
    }
    let mut text = pattern;
    for prefix in ["./", "**/"] {
        text = text.strip_prefix(prefix).unwrap_or(text);
    }
    text = text.strip_suffix('/').unwrap_or(text);
    // `dir/**` stands for what is under `dir`, so a rule that only matches directories sees one.
    let sample = text.replace("**", "x").replace(['*', '?'], "x");
    if sample.is_empty() || Path::new(&sample).is_absolute() {
        return None;
    }
    Some(PathBuf::from(sample))
}

/// What was last seen at each watched path, so that a write which leaves a file as it was (a
/// hook regenerating identical output) is not a change.
#[derive(Debug, Default)]
struct Contents(BTreeMap<PathBuf, Seen>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    Dir,
    /// The hash of its content.
    File(u64),
    /// It is there; its content was not looked at, or can't be.
    Unread,
}

#[allow(
    clippy::disallowed_methods,
    reason = "follows what the system tells of real files"
)]
impl Seen {
    /// What is at `path` now, `None` when nothing is.
    fn at(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        if meta.is_dir() {
            return Some(Seen::Dir);
        }
        // Reading a pipe or a device could wait forever.
        if !meta.is_file() {
            return Some(Seen::Unread);
        }
        Some(std::fs::read(path).map_or(Seen::Unread, |bytes| Seen::File(hash_bytes(&bytes))))
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "follows what the system tells of real files"
)]
impl Contents {
    fn scan(&mut self, dir: &Path, ignore: &Ignore) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if ignore.is_ignored(&path) || ignore.is_gitignored(&path) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let seen = match () {
                () if kind.is_dir() => {
                    self.scan(&path, ignore);
                    Some(Seen::Dir)
                }
                () if kind.is_file() => Seen::at(&path),
                () => Some(Seen::Unread),
            };
            if let Some(seen) = seen {
                self.0.insert(path, seen);
            }
        }
    }

    /// Records that `path`, and what is in it, with `deep` at any depth, is there if it is, so
    /// that its removal is a change. Leaves out what is `skipped`.
    fn note(&mut self, path: &Path, deep: bool, skipped: &impl Fn(&Path) -> bool) {
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let seen = if meta.is_dir() {
            Seen::Dir
        } else {
            Seen::Unread
        };
        self.0.entry(path.to_owned()).or_insert(seen);
        if !meta.is_dir() {
            return;
        }
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            let path = entry.path();
            if skipped(&path) {
                continue;
            }
            if deep && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                self.note(&path, deep, skipped);
            } else {
                self.0.entry(path).or_insert(Seen::Unread);
            }
        }
    }

    /// Records what is at `path` now; true when that differs from the last time. Directories
    /// always count as changed. A path which came and went in between, such as the temporary
    /// file an editor renames, does not.
    fn changed(&mut self, path: &Path) -> bool {
        let now = Seen::at(path);
        let last = match now {
            Some(now) => self.0.insert(path.to_owned(), now),
            None => self.0.remove(path),
        };
        now == Some(Seen::Dir) || now != last
    }

    /// Records what is at each known path now, which may differ without a change being told of.
    fn refresh(&mut self) {
        self.0.retain(|path, seen| {
            let now = match seen {
                Seen::File(_) => Seen::at(path),
                Seen::Dir | Seen::Unread => path.exists().then_some(*seen),
            };
            now.map(|now| *seen = now).is_some()
        });
    }

    /// Adds to `changed` what differs below the directory `path`, which is new, or gone, or
    /// was replaced: nothing told of what was in it before it was watched.
    fn changed_below(
        &mut self,
        path: &Path,
        deep: bool,
        hidden: &impl Fn(&Path) -> bool,
        changed: &mut BTreeSet<PathBuf>,
    ) {
        let known = self.0.range(path.to_owned()..).map(|(known, _)| known);
        let mut below: BTreeSet<PathBuf> = known
            .take_while(|known| known.starts_with(path))
            .cloned()
            .collect();
        let mut dirs = vec![path.to_owned()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if hidden(&path) {
                    continue;
                }
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    self.0.insert(path.clone(), Seen::Dir);
                    if deep {
                        dirs.push(path);
                    }
                } else {
                    below.insert(path);
                }
            }
        }
        for path in below {
            if !path.is_dir() && self.changed(&path) && !hidden(&path) {
                changed.insert(path);
            }
        }
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// What the system told of since the last build.
#[derive(Clone, Debug, Default)]
struct Changes {
    paths: BTreeSet<PathBuf>,
    /// Those of `paths` which were made, removed or renamed, or may have been.
    moved: BTreeSet<PathBuf>,
    /// A step reads one of `paths`.
    read: bool,
    /// The system dropped events, so anything may have changed.
    lost: bool,
    /// A build ended after some of them.
    built: Option<Built>,
}

/// What is known of a build whose changes were kept while it ran.
#[derive(Clone, Debug)]
struct Built {
    /// Where the changed files are.
    fs: Filesystem,
    ended: SystemTime,
    /// What it read that changed since.
    stale: BTreeSet<PathBuf>,
}

impl Built {
    /// Whether the change to `path` is the build's own doing, such as a file its hooks wrote:
    /// it is from before the build ended, and made no difference to a step.
    fn made(&self, path: &Path) -> bool {
        !path.ancestors().any(|path| self.stale.contains(path))
            && !crate::stamp::is_newer(&self.fs, path, self.ended)
    }
}

impl Changes {
    fn extend(&mut self, other: Changes) {
        self.paths.extend(other.paths);
        self.moved.extend(other.moved);
        self.read |= other.read;
        self.lost |= other.lost;
        self.built = self.built.take().or(other.built);
    }
}

/// Runs `build` after changes: waits for `debounce` of quiet, builds, and when changes arrived
/// during the build builds once more. Once something a step reads has changed, only more of
/// that puts the build off, and never for more than [`LONGEST_WAIT`]: a log may be written to
/// all the time. `build` reports the changes itself ([`Event::Changed`] when it builds) and
/// returns whether it built anything; `on_built` fires after each build that returns
/// `Ok(true)`, and a failed build goes to `reporter`. Returns when `changes` is closed and what
/// it held is built, or once stopped, without building more.
fn rebuild_loop<E: fmt::Display>(
    changes: Receiver<Changes>,
    debounce: Duration,
    stop: &Stop,
    reporter: &Reporter,
    mut build: impl FnMut(Changes) -> Result<bool, E>,
    mut on_built: impl FnMut(),
) {
    let longest = debounce.saturating_mul(LONGEST_WAIT);
    while let Ok(mut pending) = changes.recv() {
        let first = Instant::now();
        let mut last = first;
        loop {
            let quiet = debounce.saturating_sub(last.elapsed());
            let left = quiet.min(longest.saturating_sub(first.elapsed()));
            if left.is_zero() {
                break;
            }
            let Ok(more) = changes.recv_timeout(left) else {
                break;
            };
            if more.read || !pending.read {
                last = Instant::now();
            }
            pending.extend(more);
        }
        if stop.is_stopped() {
            return;
        }
        match build(pending) {
            _ if stop.is_stopped() => return,
            Ok(true) => on_built(),
            Ok(false) => {}
            Err(error) => reporter.emit(&Event::BuildFailed(&error.to_string())),
        }
    }
}

/// Watches paths and builds after changes, on a thread of its own; dropping it stops both, and the build
/// which runs.
pub struct Watcher {
    handle: WatchHandle,
    stop: Stop,
    thread: Option<JoinHandle<()>>,
}

pub struct WatchRequest {
    pub paths: Vec<PathBuf>,
    pub ignore: Ignore,
    pub debounce: Duration,
    /// Gets watch errors and failed builds; silent by default.
    pub reporter: Reporter,
    /// Adds paths to the running watcher, such as what a build's modules observed.
    pub handle: WatchHandle,
    /// Stopped with the watcher: ends the build which runs, when it is that build's.
    pub stop: Stop,
}

/// Changes what a [`Watcher`] watches while it runs; clones share it.
#[derive(Clone)]
pub struct WatchHandle {
    watched: Arc<Mutex<Watched>>,
    /// Kept apart from `watched`: the watcher's event thread reads it, and is the thread
    /// [`RecommendedWatcher::watch`] waits on while `watched` is locked.
    ignore: Arc<RwLock<Ignore>>,
    /// What the build reads or is granted, which git's ignore files never hide. Kept apart
    /// from `watched` for the same reason as `ignore`.
    read: Arc<RwLock<Read>>,
    /// The watched files' contents, which changes are compared with once they have settled.
    contents: Arc<Mutex<Contents>>,
}

impl Default for WatchHandle {
    fn default() -> Self {
        let (ignore, read) = <(Arc<RwLock<Ignore>>, Arc<RwLock<Read>>)>::default();
        let watched = Watched {
            ignore: ignore.clone(),
            read: read.clone(),
            ..Watched::default()
        };
        Self {
            watched: Arc::new(Mutex::new(watched)),
            ignore,
            read,
            contents: Arc::default(),
        }
    }
}

/// Paths a build step reads or is granted.
#[derive(Default)]
struct Read {
    files: HashSet<PathBuf>,
    /// Directories whose entries count.
    dirs: HashSet<PathBuf>,
    /// Paths under which everything counts.
    trees: HashSet<PathBuf>,
}

impl Read {
    fn covers(&self, path: &Path) -> bool {
        self.files.contains(path)
            || self.dirs.contains(path)
            || path.parent().is_some_and(|p| self.dirs.contains(p))
            || self.trees.iter().any(|tree| path.starts_with(tree))
    }
}

/// How much of a directory is watched.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Depth {
    /// Its own entries.
    Entries,
    /// Everything below it.
    Tree,
}

#[derive(Default)]
struct Watched {
    watcher: Option<RecommendedWatcher>,
    reporter: Reporter,
    /// The [`WatchHandle`]'s. Never locked while the system is asked to watch something: see
    /// there.
    ignore: Arc<RwLock<Ignore>>,
    read: Arc<RwLock<Read>>,
    /// What to watch, whether or not it is there: directories, and files, whose depth says
    /// nothing.
    wanted: BTreeMap<PathBuf, Depth>,
    /// The directories the system was asked to watch for it.
    placed: BTreeMap<PathBuf, RecursiveMode>,
    /// The directories a warning said can't be watched.
    warned: HashSet<PathBuf>,
}

#[allow(
    clippy::disallowed_methods,
    reason = "follows what the system tells of real files"
)]
impl Watched {
    /// Whether `path` is below a directory all of which is watched.
    fn covers(&self, path: &Path) -> bool {
        self.wanted
            .iter()
            .any(|(dir, depth)| *depth == Depth::Tree && path.starts_with(dir) && dir.is_dir())
    }

    /// The directories to watch for what is wanted: a file is watched through its directory so
    /// editors that replace it are seen, and a missing path through its nearest existing
    /// ancestor so its creation is seen.
    fn plan(&self) -> BTreeMap<PathBuf, RecursiveMode> {
        let ignore = self.ignore.read().unwrap_or_else(PoisonError::into_inner);
        let read = self.read.read().unwrap_or_else(PoisonError::into_inner);
        let mut plan = BTreeMap::new();
        for (path, depth) in &self.wanted {
            if path.is_dir() {
                if *depth == Depth::Tree && WATCH_EACH {
                    directories(path, &|path| hidden(&ignore, &read, path), &mut plan);
                } else if *depth == Depth::Tree {
                    plan.insert(path.clone(), RecursiveMode::Recursive);
                } else {
                    plan.entry(path.clone())
                        .or_insert(RecursiveMode::NonRecursive);
                }
            } else if let Some(dir) = path.ancestors().skip(1).find(|dir| dir.is_dir()) {
                plan.entry(dir.to_owned())
                    .or_insert(RecursiveMode::NonRecursive);
            }
        }
        let trees = plan
            .iter()
            .filter(|(_, mode)| **mode == RecursiveMode::Recursive);
        let trees: HashSet<PathBuf> = trees.map(|(dir, _)| dir.clone()).collect();
        plan.retain(|dir, _| !dir.ancestors().skip(1).any(|above| trees.contains(above)));
        if WATCH_PARENTS {
            let parents = plan.keys().filter_map(|dir| dir.parent());
            for parent in parents.map(Path::to_owned).collect::<Vec<_>>() {
                plan.entry(parent).or_insert(RecursiveMode::NonRecursive);
            }
        }
        plan
    }

    /// Has the system watch what is wanted, and nothing else; returns what it could not.
    fn place(&mut self) -> Vec<(PathBuf, notify::Error)> {
        let mut failed = Vec::new();
        // What is missing may appear before the directory above it is watched, unseen.
        for _ in 0..3 {
            let plan = self.plan();
            let gone = self.placed.keys().filter(|dir| !plan.contains_key(*dir));
            for dir in gone.cloned().collect::<Vec<_>>() {
                self.unplace(&dir);
            }
            let new = plan.into_iter();
            let new: Vec<_> = new
                .filter(|(dir, mode)| self.placed.get(dir) != Some(mode))
                .filter(|(dir, _)| !failed.iter().any(|(failed, _)| failed == dir))
                .collect();
            if new.is_empty() {
                break;
            }
            for (dir, mode) in new {
                let result = match &mut self.watcher {
                    Some(watcher) => watcher.watch(&dir, mode),
                    None => Ok(()),
                };
                match result {
                    Ok(()) => {
                        self.placed.insert(dir, mode);
                    }
                    // None of the others can be watched either.
                    Err(error) if matches!(error.kind, notify::ErrorKind::MaxFilesWatch) => {
                        failed.push((dir, error));
                        return failed;
                    }
                    // Removed since; the next plan has the directory above it.
                    Err(_) if !dir.exists() => {}
                    Err(error) => failed.push((dir, error)),
                }
            }
        }
        failed
    }

    fn unplace(&mut self, dir: &Path) {
        self.placed.remove(dir);
        if let Some(watcher) = &mut self.watcher {
            // It fails when the directory is gone, and its watch with it.
            let _ = watcher.unwatch(dir);
        }
    }

    /// [`Watched::place`], with a warning for each directory which can't be watched, once.
    fn place_or_warn(&mut self) {
        for (dir, error) in self.place() {
            self.warn(dir, error);
        }
    }

    /// Warns that `dir` can't be watched, unless it is only watched for something to appear.
    fn warn(&mut self, dir: PathBuf, error: notify::Error) {
        let is_limit = matches!(error.kind, notify::ErrorKind::MaxFilesWatch);
        let holds =
            |path: &Path| dir.starts_with(path) || path.parent() == Some(&dir) && !path.is_dir();
        if !is_limit && !self.wanted.keys().any(|path| holds(path) && path.exists()) {
            return;
        }
        if self.warned.insert(dir.clone()) {
            let error = Error::Path(dir, error);
            self.reporter.emit(&Event::Warning(&format!(
                "{error}; changes there are not seen"
            )));
        }
    }

    /// Whether what is watched depends on `path`, which was made, removed or renamed.
    fn rests_on(&self, path: &Path) -> bool {
        // What is below a path follows it in order.
        let placed = self.placed.range(path.to_owned()..).map(|(dir, _)| dir);
        let wanted = self.wanted.range(path.to_owned()..).map(|(path, _)| path);
        [{ placed }.next(), { wanted }.next()]
            .into_iter()
            .flatten()
            .any(|first| first.starts_with(path))
    }

    /// Watches what `changes` made a difference to. The system stops watching a directory which
    /// is removed or renamed, also when another takes its name, so those at or below a path
    /// which moved are watched again.
    fn follow(&mut self, changes: &Changes) {
        // Another directory may be ignored now.
        let mut stale = WATCH_EACH && changes.paths.iter().any(|path| is_ignore_file(path));
        for path in &changes.moved {
            stale |= WATCH_EACH && path.is_dir() && self.covers(path);
            if !self.rests_on(path) {
                continue;
            }
            stale = true;
            let placed = self.placed.keys().filter(|dir| dir.starts_with(path));
            for dir in placed.cloned().collect::<Vec<_>>() {
                if dir.is_dir() {
                    self.placed.remove(&dir);
                } else {
                    self.unplace(&dir);
                }
            }
        }
        if stale {
            self.place_or_warn();
        }
    }

    /// Whether a change to `path` is one to what is wanted. Others are told of too, for being
    /// beside a file, or above something missing.
    fn wants(&self, path: &Path) -> bool {
        let entry_of = |dir| self.wanted.get(dir) == Some(&Depth::Entries);
        self.wanted
            .range(path.to_owned()..)
            .next()
            .is_some_and(|(wanted, _)| wanted.starts_with(path))
            || path.parent().is_some_and(entry_of)
            || path
                .ancestors()
                .any(|dir| self.wanted.get(dir) == Some(&Depth::Tree))
    }

    /// What is wanted at or below `path`, which was made or removed, and how deep.
    fn wanted_at(&self, path: &Path) -> Vec<(PathBuf, Depth)> {
        if self.covers(path) {
            return vec![(path.to_owned(), Depth::Tree)];
        }
        self.wanted
            .range(path.to_owned()..)
            .take_while(|(wanted, _)| wanted.starts_with(path))
            .map(|(wanted, depth)| (wanted.clone(), *depth))
            .collect()
    }
}

impl WatchHandle {
    /// Records that trug is about to write `bytes` to `path` itself, so the write is not a
    /// change.
    pub fn expect_write(&self, path: &Path, bytes: &[u8]) {
        let mut contents = self.contents.lock().unwrap_or_else(PoisonError::into_inner);
        contents
            .0
            .insert(path.to_owned(), Seen::File(hash_bytes(bytes)));
    }

    /// Watches each path, whether or not it is there yet, and a directory with all below it.
    /// Returns the paths that were not watched before. They count as read, so git's ignore
    /// files do not hide them.
    pub fn add(&self, paths: &[PathBuf]) -> Vec<PathBuf> {
        self.read(&Inputs {
            trees: paths.iter().cloned().collect(),
            ..Inputs::new()
        });
        self.add_all(paths.iter().map(|path| (path, true)))
    }

    /// Counts what `inputs` names as read.
    fn read(&self, inputs: &Inputs) {
        let new = |set: &mut HashSet<PathBuf>, paths: &BTreeSet<PathBuf>| {
            let new = paths.iter().filter(|path| !set.contains(*path));
            let new: Vec<_> = new.cloned().collect();
            set.extend(new.iter().cloned());
            new
        };
        let (shallow, trees) = {
            let mut read = self.read.write().unwrap_or_else(PoisonError::into_inner);
            let mut shallow = new(&mut read.files, &inputs.files);
            shallow.extend(new(&mut read.dirs, &inputs.dirs));
            (shallow, new(&mut read.trees, &inputs.trees))
        };
        let ignore = self.ignore.read().unwrap_or_else(PoisonError::into_inner);
        let mut contents = lock(&self.contents);
        for path in &shallow {
            contents.note(path, false, &|path| ignore.is_ignored(path));
        }
        for path in &trees {
            contents.note(path, true, &|path| ignore.is_ignored(path));
        }
    }

    /// What changed of what `changes` tells of, relative to the root: the paths whose content
    /// differs from what was last seen of them, none when that is unknown, and `None` when
    /// nothing did. A file is written in steps, emptied first, so this is asked once writes have
    /// stopped rather than at each event: the steps in between are not changes.
    #[allow(
        clippy::disallowed_methods,
        reason = "follows what the system tells of real files"
    )]
    fn settle(&self, changes: &Changes) -> Option<Vec<PathBuf>> {
        let mut wanted = Vec::new();
        let paths: Vec<&PathBuf>;
        {
            let mut watched = lock(&self.watched);
            if changes.lost {
                watched.placed.clear();
                watched.place_or_warn();
            } else {
                watched.follow(changes);
            }
            for path in &changes.moved {
                wanted.extend(watched.wanted_at(path));
            }
            let told = changes.paths.iter();
            paths = told.filter(|path| watched.wants(path)).collect();
        }
        let ignore = self.ignore.read().unwrap_or_else(PoisonError::into_inner);
        let read = self.read.read().unwrap_or_else(PoisonError::into_inner);
        let hidden = |path: &Path| hidden(&ignore, &read, path);
        let mut contents = lock(&self.contents);
        if changes.lost {
            contents.refresh();
            return Some(Vec::new());
        }
        let mut changed = BTreeSet::new();
        for (path, depth) in wanted {
            let deep = depth == Depth::Tree;
            let was_dir = contents.0.get(&path) == Some(&Seen::Dir);
            if (was_dir || path.is_dir()) && !hidden(&path) {
                contents.changed_below(&path, deep, &hidden, &mut changed);
            } else if !changes.paths.contains(&path) && contents.changed(&path) && !hidden(&path) {
                changed.insert(path);
            }
        }
        for path in paths {
            if contents.changed(path) && !hidden(path) {
                changed.insert(path.clone());
            }
        }
        if let Some(built) = &changes.built {
            changed.retain(|path| !built.made(path));
        }
        let changed = changed.iter().map(|path| ignore.relative(path));
        let changed: Vec<_> = changed.collect();
        (!changed.is_empty()).then_some(changed)
    }

    /// Watches what `inputs` names as [`WatchHandle::add`] does, except that a listed
    /// directory is watched for its own entries only.
    pub fn add_inputs(&self, inputs: &Inputs) -> Vec<PathBuf> {
        self.read(inputs);
        let deep = inputs.files.iter().chain(&inputs.trees).map(|p| (p, true));
        self.add_all(deep.chain(inputs.dirs.iter().map(|p| (p, false))))
    }

    /// Replaces the ignore rules with `ignore` and what is watched with `roots`, each with all
    /// below it; everything else stops being watched, and counting as read, until it is added
    /// again. Returns the roots watched.
    pub fn set(&self, roots: &[PathBuf], ignore: Ignore) -> Vec<PathBuf> {
        *self.ignore.write().unwrap_or_else(PoisonError::into_inner) = ignore;
        *self.read.write().unwrap_or_else(PoisonError::into_inner) = Read::default();
        lock(&self.watched).wanted.clear();
        {
            let ignore = self.ignore.read().unwrap_or_else(PoisonError::into_inner);
            let mut contents = lock(&self.contents);
            for path in roots {
                contents.note(path, true, &|path| {
                    ignore.is_ignored(path) || ignore.is_gitignored(path)
                });
            }
        }
        self.add_all(roots.iter().map(|path| (path, true)))
    }

    /// Replaces the ignore rules, and watches what they leave.
    pub fn set_ignore(&self, ignore: Ignore) {
        *self.ignore.write().unwrap_or_else(PoisonError::into_inner) = ignore;
        lock(&self.watched).place_or_warn();
    }

    /// Each path with whether everything below it is watched.
    fn add_all<'a>(&self, paths: impl Iterator<Item = (&'a PathBuf, bool)>) -> Vec<PathBuf> {
        let mut watched = lock(&self.watched);
        let mut added = Vec::new();
        let mut is_new = false;
        for (path, deep) in paths {
            let depth = if deep { Depth::Tree } else { Depth::Entries };
            let known = watched.wanted.get(path).copied();
            if known.is_some_and(|known| known >= depth) {
                continue;
            }
            if known.is_none() && !watched.covers(path) {
                added.push(path.clone());
            }
            watched.wanted.insert(path.clone(), depth);
            is_new = true;
        }
        if is_new {
            watched.place_or_warn();
        }
        added
    }
}

/// Adds `top` and each directory below it whose changes count to `plan`, those behind symbolic
/// links included, as a recursive watch has them.
#[allow(
    clippy::disallowed_methods,
    reason = "follows what the system tells of real files"
)]
fn directories(
    top: &Path,
    hidden: &impl Fn(&Path) -> bool,
    plan: &mut BTreeMap<PathBuf, RecursiveMode>,
) {
    // Each with the links on the way to it, by where they lead: one leading back is not followed.
    let mut pending = vec![(top.to_owned(), top.canonicalize().into_iter().collect())];
    while let Some((dir, links)) = pending.pop() {
        let links: Vec<PathBuf> = links;
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !(kind.is_dir() || kind.is_symlink() && path.is_dir()) || hidden(&path) {
                continue;
            }
            let mut links = links.clone();
            if kind.is_symlink() {
                match path.canonicalize() {
                    Ok(real) if !links.iter().any(|link| link.starts_with(&real)) => {
                        links.push(real);
                    }
                    _ => continue,
                }
            }
            pending.push((path, links));
        }
        plan.insert(dir, RecursiveMode::NonRecursive);
    }
}

/// Whether changes to `path` are ignored, as a change and for what it holds.
fn hidden(ignore: &Ignore, read: &Read, path: &Path) -> bool {
    ignore.is_ignored(path) || (!read.covers(path) && ignore.is_gitignored(path))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Watches, and keeps what changes until [`Prepared::run`] starts building.
pub struct Prepared {
    handle: WatchHandle,
    debounce: Duration,
    reporter: Reporter,
    stop: Stop,
    tx: Sender<Changes>,
    rx: Receiver<Changes>,
}

impl Prepared {
    /// Fails when one of the paths can't be watched.
    pub fn new(request: WatchRequest) -> Result<Self, Error> {
        let (tx, rx) = mpsc::channel();
        let handle = request.handle;
        {
            let mut contents = lock(&handle.contents);
            for path in &request.paths {
                contents.scan(path, &request.ignore);
            }
        }
        handle.set_ignore(request.ignore);
        let watcher = {
            let tx = tx.clone();
            let ignore = handle.ignore.clone();
            let read = handle.read.clone();
            let reporter = request.reporter.clone();
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
                Ok(event) => {
                    let ignore = ignore.read().unwrap_or_else(PoisonError::into_inner);
                    let read = read.read().unwrap_or_else(PoisonError::into_inner);
                    if let Some(changes) = changes(event, &ignore, &read) {
                        let _ = tx.send(changes);
                    }
                }
                Err(error) => reporter.emit(&Event::Warning(&format!("watch error: {error}"))),
            })?
        };
        {
            let mut watched = lock(&handle.watched);
            watched.watcher = Some(watcher);
            watched.reporter = request.reporter.clone();
            watched.placed.clear();
            let paths = request.paths.into_iter();
            watched.wanted.extend(paths.map(|path| (path, Depth::Tree)));
            let required: Vec<_> = watched.wanted.keys().cloned().collect();
            for (path, error) in watched.place() {
                let is_limit = matches!(error.kind, notify::ErrorKind::MaxFilesWatch);
                if is_limit || required.contains(&path) {
                    return Err(Error::Path(path, error));
                }
                watched.warn(path, error);
            }
        }
        Ok(Self {
            handle,
            debounce: request.debounce,
            reporter: request.reporter,
            stop: request.stop,
            tx,
            rx,
        })
    }

    /// A build has ended which ran since [`Prepared::new`], and `stale` is what it read that
    /// changed meanwhile. The rest of what changed is taken for its own doing.
    pub fn built(&self, fs: &Filesystem, stale: Vec<PathBuf>) {
        let stale: BTreeSet<_> = stale.into_iter().collect();
        let _ = self.tx.send(Changes {
            paths: stale.clone(),
            read: true,
            built: Some(Built {
                fs: fs.clone(),
                ended: crate::stamp::racy_since(),
                stale,
            }),
            ..Changes::default()
        });
    }

    /// Calls `build` with the changed paths, relative to the root, after changes, those since
    /// [`Prepared::new`] included. There are none when it isn't known what changed. It returns
    /// whether it built anything, after which `on_built` is called.
    pub fn run<E: fmt::Display>(
        self,
        mut build: impl FnMut(&[PathBuf]) -> Result<bool, E> + Send + 'static,
        on_built: impl FnMut() + Send + 'static,
    ) -> Result<Watcher, Error> {
        let Prepared {
            handle,
            debounce,
            reporter,
            stop,
            tx: _,
            rx,
        } = self;
        let build = {
            let handle = handle.clone();
            move |changes: Changes| match handle.settle(&changes) {
                Some(changed) => build(&changed),
                None => Ok(false),
            }
        };
        let thread = {
            let stop = stop.clone();
            std::thread::Builder::new()
                .spawn(move || rebuild_loop(rx, debounce, &stop, &reporter, build, on_built))
                .map_err(Error::Thread)?
        };
        Ok(Watcher {
            handle,
            stop,
            thread: Some(thread),
        })
    }
}

/// What `event` tells of that isn't ignored.
#[allow(
    clippy::disallowed_methods,
    reason = "follows what the system tells of real files"
)]
fn changes(event: notify::Event, ignore: &Ignore, read: &Read) -> Option<Changes> {
    if event.need_rescan() {
        return Some(Changes {
            lost: true,
            ..Changes::default()
        });
    }
    let moves = match event.kind {
        EventKind::Access(_) => return None,
        EventKind::Modify(kind) => matches!(kind, ModifyKind::Name(_)),
        _ => true,
    };
    let mut changes = Changes::default();
    for path in event.paths {
        ignore.forget(&path);
        if ignore.is_ignored(&path) {
            continue;
        }
        let covered = read.covers(&path);
        // Windows tells of a directory too when something in it changed, which is told of itself.
        if WATCH_PARENTS && !moves && path.is_dir() {
            continue;
        }
        // What is watched may be below a directory git ignores.
        if !covered && !moves && ignore.is_gitignored(&path) {
            continue;
        }
        changes.read |= covered;
        if moves {
            changes.moved.insert(path.clone());
        }
        changes.paths.insert(path);
    }
    (!changes.paths.is_empty()).then_some(changes)
}

impl Watcher {
    /// [`Prepared::new`] and [`Prepared::run`] in one.
    pub fn start<E: fmt::Display>(
        request: WatchRequest,
        build: impl FnMut(&[PathBuf]) -> Result<bool, E> + Send + 'static,
        on_built: impl FnMut() + Send + 'static,
    ) -> Result<Self, Error> {
        Prepared::new(request)?.run(build, on_built)
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.stop();
        let watcher = lock(&self.handle.watched).watcher.take();
        drop(watcher);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn ignore(patterns: &[&str]) -> Ignore {
        let patterns: Vec<String> = patterns.iter().map(|p| p.to_string()).collect();
        Ignore::new(
            Path::new("/app"),
            &patterns,
            vec![PathBuf::from("/app/dist"), PathBuf::from("/ws/target")],
            Some(Path::new("/app/out")),
        )
        .unwrap()
    }

    #[test]
    fn ignores_globs_dirs_and_staging() {
        let ignore = ignore(&["style/generated/**", "*.tmp", "target"]);
        assert!(ignore.is_ignored(Path::new("/app/style/generated/a.scss")));
        assert!(ignore.is_ignored(Path::new("/app/x/y.tmp")));
        assert!(ignore.is_ignored(Path::new("/app/target/debug/foo")));
        assert!(ignore.is_ignored(Path::new("/app/dist/index.html")));
        assert!(ignore.is_ignored(Path::new("/ws/target/debug/x")));
        assert!(ignore.is_ignored(Path::new("/app/.out.trug-staging-1/a.js")));
        assert!(!ignore.is_ignored(Path::new("/app/.dist.trug-staging-1/a.js")));
        assert!(!ignore.is_ignored(Path::new("/app/style/main.scss")));
        assert!(!ignore.is_ignored(Path::new("/app/src/lib.rs")));
    }

    /// A fresh directory under the temp dir, canonical.
    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trug-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_path_dependency_s_build_output_and_ignored_worktrees_are_not_watched() {
        let dep = temp("path-dep");
        for path in [
            ".git/info/exclude",
            "Cargo.toml",
            "build.rs",
            "src/lib.rs",
            ".kanban/board.toml",
            ".kanban/slots/slot-1/target/debug/out",
            "target/debug/out",
        ] {
            write(&dep.join(path), "");
        }
        write(&dep.join(".git/info/exclude"), "/.kanban/slots/\n");
        let mut inputs = Inputs::new();
        inputs.add_package(&terrarium::Real::new().into(), &dep, &[]);
        let handle = WatchHandle::default();
        handle.add_inputs(&inputs);
        let watched = handle.watched.lock().unwrap();
        let read = handle.read.read().unwrap();
        let seen = |path: &Path| {
            watched.placed.iter().any(|(dir, mode)| match mode {
                RecursiveMode::Recursive => path.starts_with(dir),
                RecursiveMode::NonRecursive => path.parent() == Some(dir),
            })
        };
        for written in [
            "target/debug/out",
            "target/debug/deps/libx.rlib",
            ".kanban/slots/slot-1/target/debug/out",
            ".kanban/slots/slot-2/src/lib.rs",
        ] {
            let path = dep.join(written);
            assert!(!seen(&path), "{written} is watched");
            assert!(!read.covers(&path), "{written} counts as read");
        }
        for source in ["src/lib.rs", "src/new.rs", "build.rs", "Cargo.toml"] {
            let path = dep.join(source);
            assert!(seen(&path) && read.covers(&path), "{source} is missed");
        }
        drop((watched, read));
        let _ = std::fs::remove_dir_all(&dep);
    }

    #[test]
    fn gitignore_rules_follow_git() {
        let fs = &crate::testing::memory();
        let repo = crate::testing::temp(fs, "git-rules");
        let write = |path: &Path, text: &str| {
            fs.create_dir_all(path.parent().unwrap()).unwrap();
            fs.write(path, text).unwrap();
        };
        fs.create_dir_all(repo.join(".git")).unwrap();
        write(
            &repo.join(".gitignore"),
            "*.db*\n.claude/\nbuild\n!keep.db\n",
        );
        write(&repo.join("site/.gitignore"), "gen/\n!build\n");
        write(&repo.join("site/.ignore"), "notes.md\n");
        write(&repo.join(".git/info/exclude"), "local.txt\n");
        fs.create_dir_all(repo.join("site/gen")).unwrap();
        fs.create_dir_all(repo.join(".claude")).unwrap();
        fs.create_dir_all(repo.join("site/build")).unwrap();
        let git = GitIgnore::new(fs.clone());
        assert!(git.is_ignored(&repo.join("app.db")));
        assert!(git.is_ignored(&repo.join("site/app.db-wal")));
        assert!(!git.is_ignored(&repo.join("keep.db")));
        assert!(git.is_ignored(&repo.join(".claude/settings.json")));
        assert!(git.is_ignored(&repo.join("site/gen/a.css")));
        assert!(git.is_ignored(&repo.join("site/notes.md")));
        assert!(git.is_ignored(&repo.join("site/local.txt")));
        // A nearer file re-includes what a farther one ignores.
        assert!(!git.is_ignored(&repo.join("site/build/a.css")));
        assert!(git.is_ignored(&repo.join("build/a.css")));
        assert!(!git.is_ignored(&repo.join("site/index.html")));
        assert!(!git.is_ignored(&repo.join("site/gen.scss")));

        // Edited, the file is read again once the watcher sees it.
        write(&repo.join("site/.gitignore"), "index.html\n");
        assert!(!git.is_ignored(&repo.join("site/index.html")));
        git.forget(&repo.join("site/.gitignore"));
        assert!(git.is_ignored(&repo.join("site/index.html")));
    }

    #[test]
    fn outside_a_repository_only_ignore_files_count() {
        let fs = &crate::testing::memory();
        let dir = crate::testing::temp(fs, "no-git");
        let write = |path: &Path, text: &str| {
            fs.create_dir_all(path.parent().unwrap()).unwrap();
            fs.write(path, text).unwrap();
        };
        write(&dir.join(".gitignore"), "a.txt\n");
        write(&dir.join(".ignore"), "b.txt\n");
        let git = GitIgnore::new(fs.clone());
        assert!(!git.is_ignored(&dir.join("a.txt")));
        assert!(git.is_ignored(&dir.join("b.txt")));
    }

    #[test]
    fn lint_names_redundant_ignores_and_root_watches() {
        let root = temp("lint");
        std::fs::create_dir(root.join(".git")).unwrap();
        write(&root.join(".gitignore"), "*.db*\n.claude/\n");
        let ignore = Ignore::new(
            &root,
            &[],
            vec![root.join("dist"), root.join("target"), root.join(".git")],
            Some(&root.join("dist")),
        )
        .unwrap()
        .with_gitignore(&terrarium::Real::new().into(), true);
        let watch = config::Watch {
            watch: Some(vec![".".into(), "../shared".into(), "style".into()]),
            ignore: [
                "target",
                "dist/**",
                "./.git/",
                "**/target",
                "*.db*",
                ".claude/**",
                "generated/**",
                "*.tmp",
                "{a,b}",
            ]
            .map(String::from)
            .to_vec(),
            ..config::Watch::default()
        };
        let warnings = lint(&watch, &root, &ignore);
        let named: Vec<_> = warnings
            .iter()
            .map(|w| w.split('`').nth(1).unwrap())
            .collect();
        assert_eq!(
            named,
            [
                "target",
                "dist/**",
                "./.git/",
                "**/target",
                "*.db*",
                ".claude/**",
                "."
            ]
        );
        assert!(warnings[0].contains("always ignored"), "{}", warnings[0]);
        assert!(
            warnings[4].contains("git's ignore files"),
            "{}",
            warnings[4]
        );
        assert!(warnings[6].contains("project root"), "{}", warnings[6]);

        // Without git's files honoured, those entries do something.
        let plain = Ignore::new(&root, &[], vec![root.join("target")], None).unwrap();
        let watch = config::Watch {
            ignore: vec!["*.db*".into(), "target".into()],
            ..config::Watch::default()
        };
        assert_eq!(lint(&watch, &root, &plain).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gitignored_changes_are_skipped_unless_a_step_reads_them() {
        let dir = temp("git-skip");
        std::fs::create_dir(dir.join(".git")).unwrap();
        write(&dir.join(".gitignore"), "*.db\ngen/\n");
        write(&dir.join("gen/out.css"), "a");
        let handle = WatchHandle::default();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.clone()],
                ignore: Ignore::new(&dir, &[], vec![dir.join(".git")], None)
                    .unwrap()
                    .with_gitignore(&terrarium::Real::new().into(), true),
                debounce: Duration::from_millis(50),
                reporter: Reporter::default(),
                handle: handle.clone(),
                stop: Stop::default(),
            },
            move |changed: &[PathBuf]| {
                let _ = tx.send(changed.to_vec());
                Ok::<_, String>(true)
            },
            || {},
        )
        .unwrap();
        std::fs::write(dir.join("app.db"), "1").unwrap();
        std::fs::write(dir.join("gen/out.css"), "b").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());

        let mut inputs = Inputs::new();
        inputs.files.insert(dir.join("gen/out.css"));
        handle.add_inputs(&inputs);
        std::fs::write(dir.join("app.db"), "2").unwrap();
        std::fs::write(dir.join("gen/out.css"), "c").unwrap();
        let changed = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(changed, [PathBuf::from("gen/out.css")]);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn changes_of(paths: &[&str], read: bool) -> Changes {
        Changes {
            paths: paths.iter().map(PathBuf::from).collect(),
            read,
            ..Changes::default()
        }
    }

    #[test]
    fn many_changes_make_one_build_and_changes_during_a_build_queue_one() {
        let (tx, rx) = mpsc::channel();
        let builds = Arc::new(Mutex::new(0u32));
        let swaps = Arc::new(Mutex::new(0u32));
        let (started_tx, started_rx) = mpsc::channel::<()>();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let thread = {
            let builds = builds.clone();
            let swaps = swaps.clone();
            std::thread::spawn(move || {
                rebuild_loop(
                    rx,
                    Duration::from_millis(30),
                    &Stop::default(),
                    &Reporter::default(),
                    move |_| {
                        *builds.lock().unwrap() += 1;
                        started_tx.send(()).unwrap();
                        go_rx.recv().unwrap();
                        Ok::<_, String>(true)
                    },
                    move || *swaps.lock().unwrap() += 1,
                )
            })
        };
        for _ in 0..20 {
            tx.send(changes_of(&["a"], true)).unwrap();
        }
        started_rx.recv().unwrap();
        for _ in 0..20 {
            tx.send(changes_of(&["b"], true)).unwrap();
        }
        go_tx.send(()).unwrap();
        started_rx.recv().unwrap();
        go_tx.send(()).unwrap();
        drop(tx);
        thread.join().unwrap();
        assert_eq!(*builds.lock().unwrap(), 2);
        assert_eq!(*swaps.lock().unwrap(), 2);
    }

    #[test]
    fn changed_paths_are_merged_and_a_skipped_build_fires_no_hook() {
        let (tx, rx) = mpsc::channel();
        tx.send(changes_of(&["b.scss", "a.rs"], true)).unwrap();
        tx.send(changes_of(&["a.rs"], true)).unwrap();
        drop(tx);
        let mut seen = Vec::new();
        let mut swaps = 0;
        rebuild_loop(
            rx,
            Duration::from_millis(50),
            &Stop::default(),
            &Reporter::default(),
            |changed| {
                seen.push(Vec::from_iter(changed.paths));
                Ok::<_, String>(false)
            },
            || swaps += 1,
        );
        assert_eq!(seen, [[PathBuf::from("a.rs"), PathBuf::from("b.scss")]]);
        assert_eq!(swaps, 0);
    }

    #[test]
    fn failed_build_does_not_fire_the_hook() {
        let (tx, rx) = mpsc::channel();
        tx.send(Changes::default()).unwrap();
        drop(tx);
        let mut swaps = 0;
        let errors = Arc::new(Mutex::new(Vec::new()));
        let failed = errors.clone();
        rebuild_loop(
            rx,
            Duration::from_millis(1),
            &Stop::default(),
            &Reporter::new(move |event| {
                if let Event::BuildFailed(error) = event {
                    failed.lock().unwrap().push(error.to_string());
                }
            }),
            |_| Err::<bool, _>("boom"),
            || swaps += 1,
        );
        assert_eq!(swaps, 0);
        assert_eq!(*errors.lock().unwrap(), ["boom"]);
    }

    #[test]
    fn identical_rewrites_settle_and_changed_content_rebuilds() {
        let dir = std::env::temp_dir().join(format!("trug-watch-same-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        std::fs::write(dir.join("gen.scss"), "same").unwrap();
        let generated = dir.join("gen.scss");
        let counter = Arc::new(Mutex::new(0u32));
        let content = Arc::new(Mutex::new(String::from("same")));
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.clone()],
                ignore: Ignore::new(&dir, &[], vec![], None).unwrap(),
                debounce: Duration::from_millis(50),
                reporter: Reporter::default(),
                handle: WatchHandle::default(),
                stop: Stop::default(),
            },
            {
                let counter = counter.clone();
                let content = content.clone();
                move |_| {
                    *counter.lock().unwrap() += 1;
                    std::fs::write(&generated, &*content.lock().unwrap()).unwrap();
                    Ok::<_, String>(true)
                }
            },
            move || {
                let _ = tx.send(());
            },
        )
        .unwrap();
        std::fs::write(dir.join("a.scss"), "x").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        assert!(rx.recv_timeout(Duration::from_millis(800)).is_err());
        assert_eq!(*counter.lock().unwrap(), 1);

        *content.lock().unwrap() = "changed".into();
        std::fs::write(dir.join("a.scss"), "y").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        assert_eq!(*counter.lock().unwrap(), 3);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_expected_write_is_no_change() {
        let dir = std::env::temp_dir().join(format!("trug-watch-expect-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let generated = dir.join("style.rs");
        std::fs::write(&generated, "old").unwrap();
        let counter = Arc::new(Mutex::new(0u32));
        let handle = WatchHandle::default();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.clone()],
                ignore: Ignore::new(&dir, &[], vec![], None).unwrap(),
                debounce: Duration::from_millis(50),
                reporter: Reporter::default(),
                handle: handle.clone(),
                stop: Stop::default(),
            },
            {
                let counter = counter.clone();
                move |_| {
                    let mut counter = counter.lock().unwrap();
                    *counter += 1;
                    let text = format!("generated {counter}");
                    handle.expect_write(&generated, text.as_bytes());
                    std::fs::write(&generated, text).unwrap();
                    Ok::<_, String>(true)
                }
            },
            move || {
                let _ = tx.send(());
            },
        )
        .unwrap();
        std::fs::write(dir.join("a.scss"), "x").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        assert!(rx.recv_timeout(Duration::from_millis(800)).is_err());
        assert_eq!(*counter.lock().unwrap(), 1);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Watches `dir` and sends what each build gets.
    fn watch_dir(dir: &Path, debounce: u64) -> (Watcher, WatchHandle, Receiver<Vec<PathBuf>>) {
        let handle = WatchHandle::default();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.to_owned()],
                ignore: Ignore::new(dir, &[], vec![], None).unwrap(),
                debounce: Duration::from_millis(debounce),
                reporter: Reporter::default(),
                handle: handle.clone(),
                stop: Stop::default(),
            },
            move |changed: &[PathBuf]| {
                let _ = tx.send(changed.to_vec());
                Ok::<_, String>(true)
            },
            || {},
        )
        .unwrap();
        (watcher, handle, rx)
    }

    const SOON: Duration = Duration::from_secs(10);
    const PAUSE: Duration = Duration::from_millis(60);

    #[test]
    fn a_write_seen_half_done_is_judged_by_its_end() {
        let dir = temp("half");
        write(&dir.join("gen.scss"), "same");
        let (watcher, handle, rx) = watch_dir(&dir, 400);
        // Emptied, as `std::fs::write` does first, for long enough that the watcher sees it.
        write(&dir.join("gen.scss"), "");
        std::thread::sleep(PAUSE);
        write(&dir.join("gen.scss"), "same");
        assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());

        // The temporary file of a write trug makes itself is no change either.
        handle.expect_write(&dir.join("gen.scss"), b"new");
        write(&dir.join("gen.scss.trug-1"), "new");
        std::thread::sleep(PAUSE);
        std::fs::rename(dir.join("gen.scss.trug-1"), dir.join("gen.scss")).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(900)).is_err());

        write(&dir.join("gen.scss"), "newer");
        assert_eq!(rx.recv_timeout(SOON).unwrap(), [PathBuf::from("gen.scss")]);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_a_file_never_seen_changing_is_a_change() {
        let dir = temp("removed");
        for path in ["app/a.css", "read/file.css", "tree/sub/b.css", "list/c.css"] {
            write(&dir.join(path), "");
        }
        let (watcher, handle, rx) = watch_dir(&dir.join("app"), 50);
        let mut inputs = Inputs::new();
        inputs.files.insert(dir.join("read/file.css"));
        inputs.trees.insert(dir.join("tree"));
        inputs.dirs.insert(dir.join("list"));
        handle.add_inputs(&inputs);
        for path in ["read/file.css", "tree/sub/b.css", "list/c.css"] {
            std::fs::remove_file(dir.join(path)).unwrap();
            assert_eq!(rx.recv_timeout(SOON).unwrap(), [dir.join(path)]);
        }
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// How long the build after a change a step reads waits with a debounce of 100 ms, when
    /// other changes, which a step `read`s or not, go on for longer than it may wait.
    fn wait_with(read: bool) -> Duration {
        let (tx, rx) = mpsc::channel();
        let start = Instant::now();
        let writer = std::thread::spawn(move || {
            let _ = tx.send(changes_of(&["style.css"], true));
            for _ in 0..80 {
                std::thread::sleep(Duration::from_millis(20));
                if tx.send(changes_of(&["app.log"], read)).is_err() {
                    break;
                }
            }
        });
        let mut waited = None;
        rebuild_loop(
            rx,
            Duration::from_millis(100),
            &Stop::default(),
            &Reporter::default(),
            |changes| {
                if changes.paths.contains(Path::new("style.css")) {
                    waited = Some(start.elapsed());
                }
                Ok::<_, String>(true)
            },
            || {},
        );
        writer.join().unwrap();
        waited.unwrap()
    }

    #[test]
    fn constant_writes_do_not_hold_off_a_build() {
        // The writes go on for 1.6 s at least.
        let unread = wait_with(false);
        assert!(unread < Duration::from_millis(800), "{unread:?}");
        let read = wait_with(true);
        assert!(read >= Duration::from_millis(800), "{read:?}");
        assert!(read < Duration::from_millis(1500), "{read:?}");
    }

    #[test]
    fn a_replaced_directory_is_watched_again() {
        let dir = temp("replaced");
        write(&dir.join("src/a.css"), "a");
        write(&dir.join("dep/style/b.css"), "b");
        write(&dir.join("dep/one/c.css"), "c");
        let (watcher, handle, rx) = watch_dir(&dir.join("src"), 100);
        let mut inputs = Inputs::new();
        inputs.trees.insert(dir.join("dep/style"));
        inputs.files.insert(dir.join("dep/one/c.css"));
        handle.add_inputs(&inputs);
        let edited = |path: &str| {
            let path = dir.join(path);
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            write(&path, &format!("{text}."));
            let deadline = Instant::now() + SOON;
            while Instant::now() < deadline {
                let changed = rx.recv_timeout(SOON).unwrap();
                if changed.iter().any(|p| dir.join("src").join(p) == path) {
                    return;
                }
            }
            panic!("{} was not seen", path.display());
        };
        let settled = || while rx.recv_timeout(Duration::from_millis(250)).is_ok() {};
        for (path, file) in [
            ("src", "src/a.css"),
            ("dep/style", "dep/style/b.css"),
            ("dep/one", "dep/one/c.css"),
            ("dep", "dep/style/b.css"),
        ] {
            edited(file);
            // Removed for long enough to be seen, and replaced at once.
            std::fs::remove_dir_all(dir.join(path)).unwrap();
            settled();
            edited(file);
            settled();
            edited(file);
            settled();
            std::fs::remove_dir_all(dir.join(path)).unwrap();
            edited(file);
            settled();
            edited(file);
            settled();
            match std::fs::rename(dir.join(path), dir.join("aside")) {
                // Windows renames no directory while one below it is watched.
                Err(error) if cfg!(windows) && path == "dep" => {
                    assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
                    edited(file);
                    break;
                }
                renamed => renamed.unwrap(),
            }
            edited(file);
            settled();
            edited(file);
            settled();
            std::fs::remove_dir_all(dir.join("aside")).unwrap();
            settled();
        }
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_change_beside_what_is_watched_is_none() {
        let dir = temp("beside");
        write(&dir.join("app/a.css"), "a");
        write(&dir.join("dep/b.css"), "b");
        let (watcher, handle, rx) = watch_dir(&dir.join("app"), 50);
        let mut inputs = Inputs::new();
        inputs.files.insert(dir.join("dep/b.css"));
        inputs.files.insert(dir.join(".cargo/config.toml"));
        handle.add_inputs(&inputs);
        write(&dir.join("dep/notes.md"), "n");
        write(&dir.join("history"), "h");
        assert!(rx.recv_timeout(Duration::from_millis(500)).is_err());
        write(&dir.join(".cargo/config.toml"), "c");
        let changed = rx.recv_timeout(SOON).unwrap();
        assert!(
            changed.contains(&dir.join(".cargo/config.toml")),
            "{changed:?}"
        );
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changes_before_the_loop_runs_are_built() {
        let dir = temp("prepared");
        write(&dir.join("app/a.css"), "a");
        write(&dir.join("app/same.css"), "same");
        write(&dir.join("outside.css"), "o");
        let handle = WatchHandle::default();
        let prepared = Prepared::new(WatchRequest {
            paths: vec![dir.join("app")],
            ignore: Ignore::new(&dir.join("app"), &[], vec![], None).unwrap(),
            debounce: Duration::from_millis(50),
            reporter: Reporter::default(),
            handle: handle.clone(),
            stop: Stop::default(),
        })
        .unwrap();
        write(&dir.join("app/a.css"), "b");
        write(&dir.join("app/made-by-a-hook"), "");
        std::thread::sleep(PAUSE);
        let mut inputs = Inputs::new();
        inputs.files.insert(dir.join("outside.css"));
        handle.add_inputs(&inputs);
        prepared.built(
            &terrarium::Real::new().into(),
            ["app/a.css", "app/same.css", "outside.css"]
                .map(|p| dir.join(p))
                .into(),
        );
        write(&dir.join("app/after.txt"), "");
        let (tx, rx) = mpsc::channel();
        let watcher = prepared
            .run(
                move |changed: &[PathBuf]| {
                    let _ = tx.send(changed.to_vec());
                    Ok::<_, String>(true)
                },
                || {},
            )
            .unwrap();
        assert_eq!(
            rx.recv_timeout(SOON).unwrap(),
            [
                PathBuf::from("a.css"),
                PathBuf::from("after.txt"),
                dir.join("outside.css")
            ]
        );
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lost_events_build_without_naming_a_change() {
        let dir = temp("lost");
        write(&dir.join("a.css"), "a");
        let ignore = Ignore::new(&dir, &[], vec![], None).unwrap();
        let event = notify::Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        let lost = changes(event, &ignore, &Read::default()).unwrap();
        assert!(lost.lost);

        let handle = WatchHandle::default();
        lock(&handle.contents).scan(&dir, &ignore);
        handle.set_ignore(ignore);
        handle.add(std::slice::from_ref(&dir));
        write(&dir.join("a.css"), "b");
        assert_eq!(handle.settle(&lost), Some(Vec::new()));
        // The edit is known now, so going back on it is a change.
        write(&dir.join("a.css"), "a");
        let back = Changes {
            paths: [dir.join("a.css")].into(),
            ..Changes::default()
        };
        assert_eq!(handle.settle(&back), Some(vec![PathBuf::from("a.css")]));
        assert_eq!(handle.settle(&back), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_pipe_is_not_read() {
        let dir = temp("pipe");
        let pipe = dir.join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let (watcher, _, rx) = watch_dir(&dir, 50);
        std::fs::rename(&pipe, dir.join("renamed")).unwrap();
        assert!(rx.recv_timeout(SOON).is_ok());
        write(&dir.join("a.css"), "a");
        assert_eq!(rx.recv_timeout(SOON).unwrap(), [PathBuf::from("a.css")]);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_directory_which_cannot_be_watched_is_warned_of_once() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("denied");
        write(&dir.join("app/a.css"), "a");
        let closed = dir.join("closed");
        std::fs::create_dir(&closed).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read_dir(&closed).is_ok() {
            // Root may read anything.
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let warnings = Arc::new(Mutex::new(Vec::new()));
        let handle = WatchHandle::default();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.join("app")],
                ignore: Ignore::new(&dir.join("app"), &[], vec![], None).unwrap(),
                debounce: Duration::from_millis(50),
                reporter: Reporter::new({
                    let warnings = warnings.clone();
                    move |event| {
                        if let Event::Warning(text) = event {
                            warnings.lock().unwrap().push(text.to_string());
                        }
                    }
                }),
                handle: handle.clone(),
                stop: Stop::default(),
            },
            |_| Ok::<_, String>(true),
            || {},
        )
        .unwrap();
        handle.add(std::slice::from_ref(&closed));
        handle.add(&[closed.clone(), dir.join("missing")]);
        let warnings = warnings.lock().unwrap().clone();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].starts_with(&format!("cannot watch {}: ", closed.display())),
            "{warnings:?}"
        );
        drop(watcher);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ignored_directories_are_not_watched() {
        let dir = temp("each");
        for path in [
            ".git/objects/ab/c",
            "target/debug/deps/x",
            "node_modules/a/b/c.js",
            "node_modules/a/style/read.css",
            "src/deep/a.css",
        ] {
            write(&dir.join(path), "");
        }
        write(&dir.join(".gitignore"), "node_modules\n");
        std::os::unix::fs::symlink(&dir, dir.join("src/loop")).unwrap();
        let handle = WatchHandle::default();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.clone()],
                ignore: Ignore::new(&dir, &[], vec![dir.join("target"), dir.join(".git")], None)
                    .unwrap()
                    .with_gitignore(&terrarium::Real::new().into(), true),
                debounce: Duration::from_millis(50),
                reporter: Reporter::default(),
                handle: handle.clone(),
                stop: Stop::default(),
            },
            move |changed: &[PathBuf]| {
                let _ = tx.send(changed.to_vec());
                Ok::<_, String>(true)
            },
            || {},
        )
        .unwrap();
        let watched = || {
            let watched = handle.watched.lock().unwrap();
            let dirs = watched.placed.keys().map(|path| {
                let path = path.strip_prefix(&dir).unwrap();
                path.to_str().unwrap().to_owned()
            });
            dirs.collect::<Vec<_>>()
        };
        assert_eq!(watched(), ["", "src", "src/deep"]);

        // What a step reads is watched wherever it is.
        let mut inputs = Inputs::new();
        inputs
            .files
            .insert(dir.join("node_modules/a/style/read.css"));
        handle.add_inputs(&inputs);
        assert_eq!(watched(), ["", "node_modules/a/style", "src", "src/deep"]);

        // A new directory is watched, and what was put in it before that is a change.
        write(&dir.join("src/new/sub/b.css"), "b");
        let changed = rx.recv_timeout(SOON).unwrap();
        assert!(
            changed.contains(&PathBuf::from("src/new/sub/b.css")),
            "{changed:?}"
        );
        write(&dir.join("src/new/sub/b.css"), "bb");
        assert_eq!(
            rx.recv_timeout(SOON).unwrap(),
            [PathBuf::from("src/new/sub/b.css")]
        );

        // No longer ignored, a directory is watched.
        write(&dir.join(".gitignore"), "");
        assert!(rx.recv_timeout(SOON).is_ok());
        assert!(watched().contains(&"node_modules/a/b".to_owned()));
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_limit_on_watches_is_named() {
        let error = notify::Error::new(notify::ErrorKind::MaxFilesWatch);
        let error = Error::Path("/app/src".into(), error).to_string();
        assert!(
            error.starts_with("cannot watch /app/src: the limit"),
            "{error}"
        );
        assert!(error.contains("fs.inotify.max_user_watches"), "{error}");
    }

    #[test]
    fn nothing_is_built_once_dropped() {
        let dir = temp("dropped");
        let stop = Stop::default();
        let builds = Arc::new(Mutex::new(0u32));
        let (started_tx, started_rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.clone()],
                ignore: Ignore::new(&dir, &[], vec![], None).unwrap(),
                debounce: Duration::from_millis(20),
                reporter: Reporter::default(),
                handle: WatchHandle::default(),
                stop: stop.clone(),
            },
            {
                let builds = builds.clone();
                move |_| {
                    *builds.lock().unwrap() += 1;
                    let _ = started_tx.send(());
                    // Goes on until stopped, with a change queued.
                    let deadline = Instant::now() + SOON;
                    while !stop.is_stopped() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok::<_, String>(true)
                }
            },
            || {},
        )
        .unwrap();
        write(&dir.join("a.css"), "a");
        started_rx.recv_timeout(SOON).unwrap();
        write(&dir.join("b.css"), "b");
        std::thread::sleep(PAUSE);
        let start = Instant::now();
        drop(watcher);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert_eq!(*builds.lock().unwrap(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_path_is_seen_when_it_appears() {
        let dir = std::env::temp_dir().join(format!("trug-watch-missing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let file = dir.join("sub/name.txt");
        let handle = WatchHandle::default();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: Vec::new(),
                ignore: Ignore::new(&dir, &[], vec![], None).unwrap(),
                debounce: Duration::from_millis(50),
                reporter: Reporter::default(),
                handle: handle.clone(),
                stop: Stop::default(),
            },
            {
                let handle = handle.clone();
                let file = file.clone();
                move |_| {
                    // As `trug serve` does: the granted paths again on each rebuild.
                    handle.add(std::slice::from_ref(&file));
                    Ok::<_, String>(true)
                }
            },
            move || {
                let _ = tx.send(());
            },
        )
        .unwrap();
        assert_eq!(
            handle.add(std::slice::from_ref(&file)),
            std::slice::from_ref(&file)
        );
        assert!(handle.add(std::slice::from_ref(&file)).is_empty());

        std::fs::create_dir(dir.join("sub")).unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        std::fs::write(&file, "x").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_replaces_the_roots_and_the_ignore_rules() {
        let dir = std::env::temp_dir().join(format!("trug-watch-set-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        std::fs::create_dir_all(dir.join("b")).unwrap();
        let dir = dir.canonicalize().unwrap();
        let handle = WatchHandle::default();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.join("a")],
                ignore: Ignore::new(&dir, &[], vec![], None).unwrap(),
                debounce: Duration::from_millis(50),
                reporter: Reporter::default(),
                handle: handle.clone(),
                stop: Stop::default(),
            },
            move |changed: &[PathBuf]| {
                let _ = tx.send(changed.to_vec());
                Ok::<_, String>(true)
            },
            || {},
        )
        .unwrap();
        std::fs::write(dir.join("a/one.txt"), "1").unwrap();
        let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(first, [PathBuf::from("a/one.txt")]);

        let roots = [dir.join("b")];
        let ignore = Ignore::new(&dir, &["*.skip".into()], vec![], None).unwrap();
        assert_eq!(handle.set(&roots, ignore), roots);
        std::fs::write(dir.join("a/two.txt"), "2").unwrap();
        std::fs::write(dir.join("b/three.skip"), "3").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        std::fs::write(dir.join("b/four.txt"), "4").unwrap();
        let next = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(next, [PathBuf::from("b/four.txt")]);
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watcher_rebuilds_on_file_change() {
        let dir = std::env::temp_dir().join(format!("trug-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let (tx, rx) = mpsc::channel();
        let watcher = Watcher::start(
            WatchRequest {
                paths: vec![dir.clone()],
                ignore: Ignore::new(&dir, &["*.skip".into()], vec![], None).unwrap(),
                debounce: Duration::from_millis(50),
                reporter: Reporter::default(),
                handle: WatchHandle::default(),
                stop: Stop::default(),
            },
            |_| Ok::<_, String>(true),
            move || {
                let _ = tx.send(());
            },
        )
        .unwrap();
        std::fs::write(dir.join("a.skip"), "x").unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(600)).is_err());
        std::fs::write(dir.join("a.scss"), "x").unwrap();
        assert!(rx.recv_timeout(Duration::from_secs(10)).is_ok());
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
