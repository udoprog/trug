//! Watches source files and rebuilds, one build at a time.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::config;
use crate::inputs::{Inputs, normalize};
use crate::report::{Event, Reporter};

pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(200);

#[derive(Debug)]
pub enum Error {
    Pattern(String, globset::Error),
    Notify(notify::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Pattern(pattern, error) => write!(f, "invalid ignore `{pattern}`: {error}"),
            Error::Notify(error) => write!(f, "cannot watch: {error}"),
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
    /// reads it.
    pub fn with_gitignore(mut self, on: bool) -> Self {
        self.git = on.then(GitIgnore::default);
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
#[derive(Debug, Default)]
pub struct GitIgnore {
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
    fn read(dir: &Path) -> Self {
        let git = dir.join(".git");
        let repo = git.exists().then(|| {
            let mut rules: Vec<Gitignore> = read_rules(dir, &git.join("info").join("exclude"))
                .into_iter()
                .collect();
            let (global, _) = GitignoreBuilder::new(dir).build_global();
            if !global.is_empty() {
                rules.push(global);
            }
            rules
        });
        Self {
            ignore: read_rules(dir, &dir.join(".ignore")),
            gitignore: read_rules(dir, &dir.join(".gitignore")),
            repo,
        }
    }
}

/// The rules of the ignore file `path`, relative to `dir`; none when it is missing or empty.
/// A line that is not a valid pattern is skipped, as git does.
fn read_rules(dir: &Path, path: &Path) -> Option<Gitignore> {
    if !path.is_file() {
        return None;
    }
    let mut builder = GitignoreBuilder::new(dir);
    let _ = builder.add(path);
    builder.build().ok().filter(|rules| !rules.is_empty())
}

impl GitIgnore {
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
                    .or_insert_with(|| Arc::new(DirRules::read(dir)))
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
            .chain(std::iter::once((path, path.is_dir())))
            .any(|(candidate, is_dir)| decide(&chain, candidate, is_dir, in_repo))
    }

    /// Reads the rules again when `path` is an ignore file.
    pub fn forget(&self, path: &Path) {
        let name = path.file_name().and_then(|n| n.to_str());
        let exclude = name == Some("exclude")
            && path
                .parent()
                .and_then(|p| p.file_name())
                .is_some_and(|n| n == "info");
        if exclude || matches!(name, Some(".gitignore" | ".ignore")) {
            self.dirs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
        }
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
struct Contents(HashMap<PathBuf, Seen>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    Dir,
    /// The hash of its content.
    File(u64),
    /// It is there; its content was not looked at, or can't be.
    Unread,
}

impl Seen {
    /// What is at `path` now, `None` when nothing is.
    fn at(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        if meta.is_dir() {
            return Some(Seen::Dir);
        }
        Some(std::fs::read(path).map_or(Seen::Unread, |bytes| Seen::File(hash_bytes(&bytes))))
    }
}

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

    /// Records that `path`, and with `deep` everything below it, is there if it is, so that its
    /// removal is a change.
    fn note(&mut self, path: &Path, deep: bool) {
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
            if deep && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                self.note(&path, deep);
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
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Runs `build` with the changed paths after changes: waits for `debounce` of quiet, builds,
/// and when changes arrived during the build builds once more. `build` reports the changes
/// itself ([`Event::Changed`] when it builds) and returns whether it built anything;
/// `on_built` fires after each build that returns `Ok(true)`, and a failed build goes to
/// `reporter`. Returns when `changes` is closed.
pub fn rebuild_loop<E: fmt::Display>(
    changes: Receiver<Vec<PathBuf>>,
    debounce: Duration,
    reporter: &Reporter,
    mut build: impl FnMut(&[PathBuf]) -> Result<bool, E>,
    mut on_built: impl FnMut(),
) {
    while let Ok(first) = changes.recv() {
        let mut changed: BTreeSet<PathBuf> = first.into_iter().collect();
        loop {
            match changes.recv_timeout(debounce) {
                Ok(paths) => changed.extend(paths),
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        let changed: Vec<_> = changed.into_iter().collect();
        match build(&changed) {
            Ok(true) => on_built(),
            Ok(false) => {}
            Err(error) => reporter.emit(&Event::BuildFailed(&error.to_string())),
        }
    }
}

/// Watches paths and runs a rebuild loop on its own thread; dropping it stops both.
pub struct Watcher {
    handle: WatchHandle,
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
}

/// Changes what a [`Watcher`] watches while it runs; clones share it.
#[derive(Clone, Default)]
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

#[derive(Default)]
struct Watched {
    watcher: Option<RecommendedWatcher>,
    /// Directories watched recursively.
    dirs: Vec<PathBuf>,
    /// Files watched through their directory, which is watched non-recursively.
    files: Vec<PathBuf>,
    /// Directories watched non-recursively, for their entries.
    listed: Vec<PathBuf>,
    /// Paths that do not exist yet, with the nearest existing ancestor they are watched
    /// through, non-recursively; added properly once they appear.
    missing: Vec<(PathBuf, PathBuf)>,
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

    /// Watches each path not already covered; a file is watched through its directory so
    /// editors that replace it are seen, and a missing path through its nearest existing
    /// ancestor so its creation is seen. Returns the paths that were added.
    /// The paths count as read, so git's ignore files do not hide them.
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
        let mut contents = self.contents.lock().unwrap_or_else(PoisonError::into_inner);
        for path in &shallow {
            contents.note(path, false);
        }
        for path in &trees {
            contents.note(path, true);
        }
    }

    /// Those of `paths` whose content differs from what was last seen of them, relative to the
    /// root. A file is written in steps, emptied first, so this is asked once writes have
    /// stopped rather than at each event: the steps in between are not changes.
    fn settle(&self, paths: &[PathBuf]) -> Vec<PathBuf> {
        let ignore = self.ignore.read().unwrap_or_else(PoisonError::into_inner);
        let mut contents = self.contents.lock().unwrap_or_else(PoisonError::into_inner);
        let changed = paths.iter().filter(|path| contents.changed(path));
        changed.map(|path| ignore.relative(path)).collect()
    }

    /// Watches what `inputs` names as [`WatchHandle::add`] does, except that a listed
    /// directory is watched for its own entries only.
    pub fn add_inputs(&self, inputs: &Inputs) -> Vec<PathBuf> {
        self.read(inputs);
        let deep = inputs.files.iter().chain(&inputs.trees).map(|p| (p, true));
        self.add_all(deep.chain(inputs.dirs.iter().map(|p| (p, false))))
    }

    /// Replaces the ignore rules with `ignore` and what is watched with `roots`, recursively;
    /// everything else stops being watched, and counting as read, until it is added again.
    /// Returns the roots watched.
    pub fn set(&self, roots: &[PathBuf], ignore: Ignore) -> Vec<PathBuf> {
        *self.ignore.write().unwrap_or_else(PoisonError::into_inner) = ignore;
        *self.read.write().unwrap_or_else(PoisonError::into_inner) = Read::default();
        {
            let Ok(mut watched) = self.watched.lock() else {
                return Vec::new();
            };
            let watched = &mut *watched;
            let mut targets: BTreeSet<&Path> = BTreeSet::new();
            targets.extend(watched.dirs.iter().map(PathBuf::as_path));
            targets.extend(watched.listed.iter().map(PathBuf::as_path));
            targets.extend(watched.files.iter().filter_map(|f| f.parent()));
            targets.extend(watched.missing.iter().map(|(_, a)| a.as_path()));
            if let Some(watcher) = &mut watched.watcher {
                for target in targets {
                    let _ = watcher.unwatch(target);
                }
            }
            watched.dirs.clear();
            watched.listed.clear();
            watched.files.clear();
            watched.missing.clear();
        }
        self.add_all(roots.iter().map(|path| (path, true)))
    }

    /// Each path with whether a directory is watched recursively.
    fn add_all<'a>(&self, paths: impl Iterator<Item = (&'a PathBuf, bool)>) -> Vec<PathBuf> {
        let Ok(mut watched) = self.watched.lock() else {
            return Vec::new();
        };
        let watched = &mut *watched;
        let mut added = Vec::new();
        for (path, recursive) in paths {
            let covered = watched.dirs.iter().any(|d| path.starts_with(d))
                || watched.files.iter().any(|f| f == path)
                || (!recursive && watched.listed.iter().any(|d| d == path));
            if covered {
                continue;
            }
            if !path.exists() {
                let Some(ancestor) = path.ancestors().skip(1).find(|a| a.is_dir()) else {
                    continue;
                };
                let known = watched.missing.iter_mut().find(|(m, _)| m == path);
                if known.as_ref().is_some_and(|(_, a)| a == ancestor) {
                    continue;
                }
                let ok = match &mut watched.watcher {
                    Some(watcher) => watcher.watch(ancestor, RecursiveMode::NonRecursive).is_ok(),
                    None => true,
                };
                if !ok {
                    continue;
                }
                match known {
                    Some((_, through)) => *through = ancestor.to_owned(),
                    None => {
                        watched.missing.push((path.clone(), ancestor.to_owned()));
                        added.push(path.clone());
                    }
                }
                continue;
            }
            watched.missing.retain(|(m, _)| m != path);
            let (target, mode) = if path.is_dir() {
                let mode = if recursive {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                };
                (path.as_path(), mode)
            } else {
                match path.parent() {
                    Some(parent) => (parent, RecursiveMode::NonRecursive),
                    None => continue,
                }
            };
            let ok = match &mut watched.watcher {
                Some(watcher) => watcher.watch(target, mode).is_ok(),
                None => true,
            };
            if !ok {
                continue;
            }
            if path.is_dir() && recursive {
                watched.dirs.push(path.clone());
            } else if path.is_dir() {
                watched.listed.push(path.clone());
            } else {
                watched.files.push(path.clone());
            }
            added.push(path.clone());
        }
        added
    }
}

impl Watcher {
    pub fn start<E: fmt::Display>(
        request: WatchRequest,
        mut build: impl FnMut(&[PathBuf]) -> Result<bool, E> + Send + 'static,
        on_built: impl FnMut() + Send + 'static,
    ) -> Result<Self, Error> {
        let (tx, rx): (Sender<Vec<PathBuf>>, Receiver<Vec<PathBuf>>) = mpsc::channel();
        let handle = request.handle;
        let reporter = request.reporter;
        let watch_reporter = reporter.clone();
        {
            let mut contents = handle.contents.lock().unwrap_or_else(PoisonError::into_inner);
            for path in &request.paths {
                contents.scan(path, &request.ignore);
            }
        }
        *handle
            .ignore
            .write()
            .unwrap_or_else(PoisonError::into_inner) = request.ignore;
        let ignore = handle.ignore.clone();
        let read = handle.read.clone();
        let watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
                Ok(event) => {
                    if event.kind.is_access() {
                        return;
                    }
                    let ignore = ignore.read().unwrap_or_else(PoisonError::into_inner);
                    for path in &event.paths {
                        ignore.forget(path);
                    }
                    let read = read.read().unwrap_or_else(PoisonError::into_inner);
                    let hidden = |path: &Path| {
                        ignore.is_ignored(path)
                            || (!read.covers(path) && ignore.is_gitignored(path))
                    };
                    let paths = event.paths.iter().filter(|path| !hidden(path));
                    let paths: Vec<_> = paths.cloned().collect();
                    if !paths.is_empty() {
                        let _ = tx.send(paths);
                    }
                }
                Err(error) => {
                    watch_reporter.emit(&Event::Warning(&format!("watch error: {error}")))
                }
            })?;
        {
            let mut watched = handle
                .watched
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut watcher = watcher;
            for path in &request.paths {
                watcher.watch(path, RecursiveMode::Recursive)?;
                watched.dirs.push(path.clone());
            }
            watched.watcher = Some(watcher);
        }
        let build = {
            let handle = handle.clone();
            move |paths: &[PathBuf]| match handle.settle(paths) {
                changed if changed.is_empty() => Ok(false),
                changed => build(&changed),
            }
        };
        let debounce = request.debounce;
        let thread =
            std::thread::spawn(move || rebuild_loop(rx, debounce, &reporter, build, on_built));
        Ok(Self {
            handle,
            thread: Some(thread),
        })
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Ok(mut watched) = self.handle.watched.lock() {
            watched.watcher.take();
        }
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
        inputs.add_package(&dep, &[]);
        let handle = WatchHandle::default();
        handle.add_inputs(&inputs);
        let watched = handle.watched.lock().unwrap();
        let read = handle.read.read().unwrap();
        let seen = |path: &Path| {
            watched.dirs.iter().any(|d| path.starts_with(d))
                || watched.listed.iter().any(|d| path.parent() == Some(d))
                || watched.files.iter().any(|f| path.parent() == f.parent())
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
        let repo = temp("git-rules");
        std::fs::create_dir(repo.join(".git")).unwrap();
        write(
            &repo.join(".gitignore"),
            "*.db*\n.claude/\nbuild\n!keep.db\n",
        );
        write(&repo.join("site/.gitignore"), "gen/\n!build\n");
        write(&repo.join("site/.ignore"), "notes.md\n");
        write(&repo.join(".git/info/exclude"), "local.txt\n");
        std::fs::create_dir_all(repo.join("site/gen")).unwrap();
        std::fs::create_dir_all(repo.join(".claude")).unwrap();
        std::fs::create_dir_all(repo.join("site/build")).unwrap();
        let git = GitIgnore::default();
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
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn outside_a_repository_only_ignore_files_count() {
        let dir = temp("no-git");
        write(&dir.join(".gitignore"), "a.txt\n");
        write(&dir.join(".ignore"), "b.txt\n");
        let git = GitIgnore::default();
        assert!(!git.is_ignored(&dir.join("a.txt")));
        assert!(git.is_ignored(&dir.join("b.txt")));
        let _ = std::fs::remove_dir_all(&dir);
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
        .with_gitignore(true);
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
                    .with_gitignore(true),
                debounce: Duration::from_millis(50),
                reporter: Reporter::default(),
                handle: handle.clone(),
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
            tx.send(vec![PathBuf::from("a")]).unwrap();
        }
        started_rx.recv().unwrap();
        for _ in 0..20 {
            tx.send(vec![PathBuf::from("b")]).unwrap();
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
        tx.send(vec![PathBuf::from("b.scss"), PathBuf::from("a.rs")])
            .unwrap();
        tx.send(vec![PathBuf::from("a.rs")]).unwrap();
        drop(tx);
        let mut seen = Vec::new();
        let mut swaps = 0;
        rebuild_loop(
            rx,
            Duration::from_millis(1),
            &Reporter::default(),
            |changed| {
                seen.push(changed.to_vec());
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
        tx.send(vec![]).unwrap();
        drop(tx);
        let mut swaps = 0;
        let errors = Arc::new(Mutex::new(Vec::new()));
        let failed = errors.clone();
        rebuild_loop(
            rx,
            Duration::from_millis(1),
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
