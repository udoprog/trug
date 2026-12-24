//! The wasm-bindgen output kept under `<target>/trug/bindgen/<app>/<key>`, for a wasm built
//! again to need neither wasm-bindgen nor wasm-opt.
//!
//! Apps may share a target directory, and several trugs may build one app. Each build holds a
//! shared lock on a file in the app's directory for as long as it needs anything there, and
//! nothing is removed without holding it alone.

use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// How many outputs of an app are kept: going back to a recent build, or between a debug and a
/// release one, is fast.
const KEPT: usize = 3;

/// In an app's directory, what each build locks.
const LOCK: &str = "lock";

/// In an output's directory, a file written each time it is used.
const USED: &str = "used";

/// How often to try again to lock a file another trug removed meanwhile.
const ATTEMPTS: usize = 16;

/// Where the outputs of every app are.
pub fn dir(target: &Path) -> PathBuf {
    crate::caches::dir(target, crate::caches::BINDGEN)
}

/// One app's outputs, none of which is removed until this is dropped.
pub(crate) struct Cache {
    /// The cargo target directory.
    target: PathBuf,
    dir: PathBuf,
    /// `None` where files can't be locked: then nothing is ever removed.
    lock: Option<File>,
}

impl Cache {
    /// `app` is the app's own name, one [`is_key`] takes.
    pub fn open(target: &Path, app: &str) -> io::Result<Self> {
        let dir = dir(target).join(app);
        let path = dir.join(LOCK);
        let mut lock = None;
        for n in 1..=ATTEMPTS {
            match std::fs::create_dir_all(&dir) {
                Ok(()) => {}
                // One of them was removed since it was made, or found there.
                Err(error)
                    if n < ATTEMPTS
                        && matches!(
                            error.kind(),
                            io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
                        ) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            }
            // Some file systems, NFS among them, share a lock only on a file open for reading.
            let file = match File::options()
                .read(true)
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)
            {
                Ok(file) => file,
                // Removed since it was made.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            if file.lock_shared().is_err() {
                break;
            }
            if crate::dist::is_at(&file, &path)? {
                lock = Some(file);
                break;
            }
        }
        Ok(Self {
            target: target.to_owned(),
            dir,
            lock,
        })
    }

    /// Where the output of what `key` stands for is, or goes.
    pub fn output(&self, key: &str) -> PathBuf {
        self.dir.join(key)
    }

    /// Notes that the output in `dir` was used now.
    pub fn used(dir: &Path) {
        // Only what is kept depends on it. The time is set, as writing nothing to an empty file
        // leaves it alone on Windows.
        let _ = File::create(dir.join(USED)).and_then(|file| file.set_modified(SystemTime::now()));
    }

    /// Removes all but `current` and the outputs used last, and what killed builds left, unless
    /// another build uses any. Returns how many it removed.
    pub fn prune(self, current: &Path) -> usize {
        let Cache { target, dir, lock } = self;
        // Not made exclusive in place, which some systems do by letting go of it first.
        let Some(file) = lock else {
            return 0;
        };
        drop(file);
        let path = dir.join(LOCK);
        let Ok(Some(_lock)) = lock_alone(&path) else {
            return 0;
        };
        if !is_own(&target, &dir) {
            return 0;
        }
        let mut outputs = Vec::new();
        let mut removed = 0usize;
        for (path, name) in directories(&dir) {
            if is_key(&name) {
                if path != current {
                    outputs.push((used_at(&path), path));
                }
            } else if is_left(&name) && std::fs::remove_dir_all(&path).is_ok() {
                removed = removed.saturating_add(1);
            }
        }
        outputs.sort();
        // The current one is another.
        let old = outputs.len().saturating_sub(KEPT.saturating_sub(1));
        for (_, path) in outputs.into_iter().take(old) {
            if remove_output(&path).is_ok() {
                removed = removed.saturating_add(1);
            }
        }
        removed
    }
}

/// Removes the outputs of every app under `target`, but those of running builds. Returns
/// whether there were any.
pub fn clean(target: &Path) -> io::Result<bool> {
    let dir = dir(target);
    if !is_own(target, &dir) {
        return Ok(false);
    }
    let mut removed = false;
    for (path, name) in directories(&dir) {
        if !is_key(&name) {
            continue;
        }
        let file = path.join(LOCK);
        match lock_alone(&file) {
            Ok(Some(lock)) => {
                for (path, name) in directories(&path) {
                    if is_key(&name) {
                        remove_output(&path)?;
                    } else if is_left(&name) {
                        std::fs::remove_dir_all(&path)?;
                    }
                }
                std::fs::remove_file(&file)?;
                drop(lock);
                // Unless another build has made it anew, or something else is in it.
                let _ = std::fs::remove_dir(&path);
            }
            Ok(None) => continue,
            // An output, by a trug which kept them without the app.
            Err(error) if error.kind() == io::ErrorKind::NotFound && is_output(&path) => {
                remove_output(&path)?;
            }
            // Another build has only just made it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
        removed = true;
    }
    let _ = std::fs::remove_dir(&dir);
    Ok(removed)
}

/// The file at `path`, locked, or `None` when a build holds it or that can't be told.
fn lock_alone(path: &Path) -> io::Result<Option<File>> {
    let file = File::options().write(true).open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(crate::dist::is_at(&file, path)?.then_some(file)),
        Err(TryLockError::WouldBlock | TryLockError::Error(_)) => Ok(None),
    }
}

/// Whether each directory from `target` down to `dir` is there, and no symbolic link: what one
/// leads to isn't trug's to remove.
fn is_own(target: &Path, dir: &Path) -> bool {
    dir.ancestors()
        .take_while(|dir| *dir != target)
        .all(|dir| std::fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()))
}

/// The directories in `dir` with their names, without symbolic links to any.
fn directories(dir: &Path) -> impl Iterator<Item = (PathBuf, String)> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.filter_map(|entry| {
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let name = entry.file_name().into_string().ok()?;
        is_dir.then(|| (entry.path(), name))
    })
}

/// Whether `name` is one trug gives an app or an output: 16 digits of a hash.
fn is_key(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Whether `name` is an output's while it is made or removed.
fn is_left(name: &str) -> bool {
    name.split_once(".tmp").is_some_and(|(key, process)| {
        is_key(key) && !process.is_empty() && process.bytes().all(|b| b.is_ascii_digit())
    })
}

/// Whether wasm-bindgen's output is in `dir` itself.
fn is_output(dir: &Path) -> bool {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut names = entries.map(|entry| entry.file_name());
    names.any(|name| name.as_encoded_bytes().ends_with(b"_bg.wasm"))
}

/// The name for the output in `dir` while it is made or removed.
pub(crate) fn temporary(dir: &Path) -> PathBuf {
    dir.with_extension(format!("tmp{}", std::process::id()))
}

/// Removes the output in `dir`, which is never seen with only some of its files.
fn remove_output(dir: &Path) -> io::Result<()> {
    let old = temporary(dir);
    crate::dist::remove(&old)?;
    std::fs::rename(dir, &old)?;
    std::fs::remove_dir_all(&old)
}

fn used_at(dir: &Path) -> Option<SystemTime> {
    let meta = std::fs::metadata(dir.join(USED)).or_else(|_| std::fs::metadata(dir));
    meta.and_then(|meta| meta.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "00000000000000aa";

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trug-bindgen-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn key(n: u32) -> String {
        format!("{n:016x}")
    }

    /// Outputs 0 to `count`, each used a minute after the one before, long ago.
    fn fill(cache: &Cache, count: u32) {
        for n in 0..count {
            let dir = cache.output(&key(n));
            std::fs::create_dir_all(dir.join("snippets")).unwrap();
            std::fs::write(dir.join("snippets/a.js"), "").unwrap();
            Cache::used(&dir);
            let file = File::options().write(true).open(dir.join(USED)).unwrap();
            let used = std::time::Duration::from_secs(60).saturating_mul(n);
            file.set_modified(SystemTime::UNIX_EPOCH.checked_add(used).unwrap())
                .unwrap();
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_outputs_used_last_are_kept() {
        let target = temp("kept");
        let cache = Cache::open(&target, APP).unwrap();
        fill(&cache, 6);
        let app = dir(&target).join(APP);
        std::fs::create_dir(app.join(format!("{}.tmp12", key(9)))).unwrap();
        std::fs::create_dir(app.join("notes")).unwrap();
        Cache::used(&cache.output(&key(1)));
        let other = Cache::open(&target, "00000000000000bb").unwrap();
        fill(&other, 4);
        // The current one is kept however old it is.
        assert_eq!(cache.prune(&app.join(key(0))), 4);
        assert_eq!(names(&app), [&key(0), &key(1), &key(5), LOCK, "notes"]);
        assert_eq!(names(&other.dir).len(), 5);
        drop(other);
        std::fs::remove_dir_all(&target).unwrap();
    }

    #[test]
    fn what_another_build_may_use_stays() {
        let target = temp("used");
        let cache = Cache::open(&target, APP).unwrap();
        fill(&cache, 6);
        let current = cache.output(&key(5));
        let other = Cache::open(&target, APP).unwrap();
        assert_eq!(cache.prune(&current), 0);
        assert!(!clean(&target).unwrap());
        assert_eq!(names(&other.dir).len(), 7);

        drop(other);
        assert!(clean(&target).unwrap());
        assert!(!dir(&target).exists());
        assert!(!clean(&target).unwrap());
        std::fs::remove_dir_all(&target).unwrap();
    }

    #[test]
    fn cleaning_leaves_what_trug_did_not_make() {
        let target = temp("clean");
        let cache = Cache::open(&target, APP).unwrap();
        fill(&cache, 2);
        drop(cache);
        let dir = dir(&target);
        // An output of a trug which did not keep them by app.
        std::fs::create_dir(dir.join(key(7))).unwrap();
        std::fs::write(dir.join(key(7)).join("app_bg.wasm"), "").unwrap();
        std::fs::create_dir(dir.join("mine")).unwrap();
        std::fs::write(dir.join(APP).join("notes"), "").unwrap();
        assert!(clean(&target).unwrap());
        assert_eq!(names(&dir), [APP, "mine"]);
        assert_eq!(names(&dir.join(APP)), ["notes"]);
        std::fs::remove_dir_all(&target).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_removed_through_a_symbolic_link() {
        use std::os::unix::fs::symlink;
        let top = temp("links");
        let outside = top.join("outside");
        std::fs::create_dir_all(outside.join(key(8))).unwrap();
        std::fs::write(outside.join(key(8)).join("file"), "").unwrap();
        let kept = || outside.join(key(8)).join("file").is_file();

        // An output, and an app, which are links.
        let target = top.join("target");
        let cache = Cache::open(&target, APP).unwrap();
        fill(&cache, 5);
        symlink(outside.join(key(8)), cache.output(&key(8))).unwrap();
        symlink(&outside, dir(&target).join(key(6))).unwrap();
        let current = cache.output(&key(4));
        assert_eq!(cache.prune(&current), 2);
        clean(&target).unwrap();
        assert!(kept());

        // The directory of all apps is one.
        let target = top.join("linked");
        std::fs::create_dir_all(target.join("trug")).unwrap();
        symlink(&outside, dir(&target)).unwrap();
        let cache = Cache::open(&target, APP).unwrap();
        fill(&cache, 5);
        let current = cache.output(&key(4));
        assert_eq!(cache.prune(&current), 0);
        assert!(!clean(&target).unwrap());
        assert!(kept());
        assert_eq!(names(&outside.join(APP)).len(), 6);
        std::fs::remove_dir_all(&top).unwrap();
    }
}
