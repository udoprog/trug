//! Watches source files and rebuilds, one build at a time.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use globset::{Glob, GlobSet, GlobSetBuilder};
use notify::{RecommendedWatcher, RecursiveMode, Watcher as _};

use crate::inputs::Inputs;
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
        })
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

/// Content hashes of watched files, so a write that leaves a file as it was
/// (a hook regenerating identical output) is not a change.
#[derive(Debug, Default)]
struct Contents(HashMap<PathBuf, Option<u64>>);

impl Contents {
    fn scan(&mut self, dir: &Path, ignore: &Ignore) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if ignore.is_ignored(&path) {
                continue;
            }
            match entry.file_type() {
                Ok(t) if t.is_dir() => self.scan(&path, ignore),
                Ok(t) if t.is_file() => {
                    self.0.insert(path.clone(), hash_file(&path));
                }
                _ => {}
            }
        }
    }

    /// Records the path's current content; true when it differs from the last
    /// recorded one. Directories and unreadable paths count as changed.
    fn changed(&mut self, path: &Path) -> bool {
        if path.is_dir() {
            return true;
        }
        let hash = hash_file(path);
        self.0.insert(path.to_owned(), hash) != Some(hash)
    }
}

fn hash_file(path: &Path) -> Option<u64> {
    let bytes = std::fs::read(path).ok()?;
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    Some(hasher.finish())
}

/// Runs `build` with the changed paths after changes: waits for `debounce` of quiet, reports
/// the changed paths, builds, and when changes arrived during the build builds once more. `on_built` fires after each build
/// that returns `Ok`; a failed build goes to `reporter`. Returns when `changes` is closed.
pub fn rebuild_loop<E: fmt::Display>(
    changes: Receiver<Vec<PathBuf>>,
    debounce: Duration,
    reporter: &Reporter,
    mut build: impl FnMut(&[PathBuf]) -> Result<(), E>,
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
        reporter.emit(&Event::Changed(&changed));
        match build(&changed) {
            Ok(()) => on_built(),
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
    /// Watches each path not already covered; a file is watched through its directory so
    /// editors that replace it are seen, and a missing path through its nearest existing
    /// ancestor so its creation is seen. Returns the paths that were added.
    pub fn add(&self, paths: &[PathBuf]) -> Vec<PathBuf> {
        self.add_all(paths.iter().map(|path| (path, true)))
    }

    /// Watches what `inputs` names as [`WatchHandle::add`] does, except that a listed
    /// directory is watched for its own entries only.
    pub fn add_inputs(&self, inputs: &Inputs) -> Vec<PathBuf> {
        let deep = inputs.files.iter().chain(&inputs.trees).map(|p| (p, true));
        self.add_all(deep.chain(inputs.dirs.iter().map(|p| (p, false))))
    }

    /// Replaces the ignore rules with `ignore` and what is watched with `roots`, recursively;
    /// everything else stops being watched until it is added again. Returns the roots watched.
    pub fn set(&self, roots: &[PathBuf], ignore: Ignore) -> Vec<PathBuf> {
        *self.ignore.write().unwrap_or_else(PoisonError::into_inner) = ignore;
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
        self.add(roots)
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
        build: impl FnMut(&[PathBuf]) -> Result<(), E> + Send + 'static,
        on_built: impl FnMut() + Send + 'static,
    ) -> Result<Self, Error> {
        let (tx, rx): (Sender<Vec<PathBuf>>, Receiver<Vec<PathBuf>>) = mpsc::channel();
        let handle = request.handle;
        let reporter = request.reporter;
        let watch_reporter = reporter.clone();
        let mut contents = Contents::default();
        for path in &request.paths {
            contents.scan(path, &request.ignore);
        }
        *handle
            .ignore
            .write()
            .unwrap_or_else(PoisonError::into_inner) = request.ignore;
        let ignore = handle.ignore.clone();
        let watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
                Ok(event) => {
                    if event.kind.is_access() {
                        return;
                    }
                    let ignore = ignore.read().unwrap_or_else(PoisonError::into_inner);
                    // Every path is checked, so each content is recorded.
                    let changed: Vec<_> = event
                        .paths
                        .iter()
                        .filter(|path| !ignore.is_ignored(path) && contents.changed(path))
                        .map(|path| ignore.relative(path))
                        .collect();
                    if !changed.is_empty() {
                        let _ = tx.send(changed);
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
                        Ok::<_, String>(())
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
    fn changed_paths_are_merged_and_reported_before_the_build() {
        let (tx, rx) = mpsc::channel();
        tx.send(vec![PathBuf::from("b.scss"), PathBuf::from("a.rs")])
            .unwrap();
        tx.send(vec![PathBuf::from("a.rs")]).unwrap();
        drop(tx);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let events = seen.clone();
        let built = seen.clone();
        rebuild_loop(
            rx,
            Duration::from_millis(1),
            &Reporter::new(move |event| {
                if let Event::Changed(paths) = event {
                    events.lock().unwrap().push(format!("{paths:?}"));
                }
            }),
            move |changed| {
                assert_eq!(changed.len(), 2);
                built.lock().unwrap().push("build".into());
                Ok::<_, String>(())
            },
            || {},
        );
        assert_eq!(*seen.lock().unwrap(), [r#"["a.rs", "b.scss"]"#, "build"]);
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
            |_| Err::<(), _>("boom"),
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
                    Ok::<_, String>(())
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
                    Ok::<_, String>(())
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
                Ok::<_, String>(())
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
            |_| Ok::<_, String>(()),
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
