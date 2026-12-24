//! The wasm-bindgen output kept under `<target>/trug/bindgen/<app>/<key>`, for a wasm built
//! again to need neither wasm-bindgen nor wasm-opt.
//!
//! Apps may share a target directory, and several trugs may build one app. Each build holds a
//! shared lock on a file in the app's directory for as long as it needs anything there, and
//! nothing is removed without holding it alone.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use terrarium_core::{Filesystem, Lock, OpenOptions};

use crate::dist::is_passing;
use crate::files::{is_at, open_lock};

/// How many outputs of an app are kept: going back to a recent build, or between a debug and a
/// release one, is fast.
const KEPT: usize = 3;

/// In an app's directory, what each build locks.
const LOCK: &str = "lock";

/// In an output's directory, a file written each time it is used.
const USED: &str = "used";

/// How often to try again to lock a file another trug removed meanwhile.
const ATTEMPTS: u64 = 16;

/// Where the outputs of every app are.
pub fn dir(target: &Path) -> PathBuf {
    crate::caches::dir(target, crate::caches::BINDGEN)
}

/// One app's outputs, none of which is removed until this is dropped.
pub(crate) struct Cache {
    fs: Filesystem,
    /// The cargo target directory.
    target: PathBuf,
    dir: PathBuf,
    /// `None` where files can't be locked: then nothing is ever removed.
    lock: Option<Lock>,
}

impl Cache {
    /// `app` is the app's own name, one [`is_key`] takes.
    pub fn open(fs: &Filesystem, target: &Path, app: &str) -> io::Result<Self> {
        let dir = dir(target).join(app);
        let path = dir.join(LOCK);
        let mut lock = None;
        for n in 1..=ATTEMPTS {
            // `trug clean` may remove any of it between two steps. Windows denies access to what
            // is being removed until all have closed it, so that gets a moment.
            let again = |error: &io::Error| {
                let again = n < ATTEMPTS && is_passing(error);
                if again {
                    std::thread::sleep(Duration::from_millis(n));
                }
                again
            };
            match fs.create_dir_all(&dir) {
                Ok(()) => {}
                Err(error) if again(&error) => continue,
                Err(error) => return Err(error),
            }
            let mut options = OpenOptions::new();
            options.write(true).create(true);
            let file = match fs.open_with(&path, &options) {
                Ok(file) => file,
                Err(error) if again(&error) => continue,
                Err(error) => return Err(error),
            };
            let shared = match fs.lock_shared(&path) {
                Ok(shared) => shared,
                Err(error) if again(&error) => continue,
                Err(_) => break,
            };
            if is_at(fs, &file, &path)? {
                lock = Some(shared);
                break;
            }
        }
        Ok(Self {
            fs: fs.clone(),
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
    pub fn used(&self, dir: &Path) {
        // Only what is kept depends on it. The time is set, as writing nothing to an empty file
        // leaves it alone on Windows.
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        let _ = self
            .fs
            .open_with(dir.join(USED), &options)
            .and_then(|file| file.set_modified(SystemTime::now()));
    }

    /// Removes all but `current` and the outputs used last, and what killed builds left, unless
    /// another build uses any. Returns how many it removed.
    pub fn prune(self, current: &Path) -> usize {
        let Cache {
            fs,
            target,
            dir,
            lock,
        } = self;
        let fs = &fs;
        // Not made exclusive in place, which some systems do by letting go of it first.
        let Some(lock) = lock else {
            return 0;
        };
        drop(lock);
        let path = dir.join(LOCK);
        let Ok(Some(_lock)) = lock_alone(fs, &path) else {
            return 0;
        };
        if !is_own(fs, &target, &dir) {
            return 0;
        }
        let mut outputs = Vec::new();
        let mut removed = 0usize;
        for (path, name) in directories(fs, &dir) {
            if is_key(&name) {
                if path != current {
                    outputs.push((used_at(fs, &path), path));
                }
            } else if is_left(&name) && fs.remove_dir_all(&path).is_ok() {
                removed = removed.saturating_add(1);
            }
        }
        outputs.sort();
        // The current one is another.
        let old = outputs.len().saturating_sub(KEPT.saturating_sub(1));
        for (_, path) in outputs.into_iter().take(old) {
            if remove_output(fs, &path).is_ok() {
                removed = removed.saturating_add(1);
            }
        }
        removed
    }
}

/// Removes the outputs of every app under `target`, but those of running builds. Returns
/// whether there were any.
pub fn clean(fs: &Filesystem, target: &Path) -> io::Result<bool> {
    let dir = dir(target);
    if !is_own(fs, target, &dir) {
        return Ok(false);
    }
    let mut removed = false;
    for (path, name) in directories(fs, &dir) {
        if !is_key(&name) {
            continue;
        }
        let file = path.join(LOCK);
        match lock_alone(fs, &file) {
            Ok(Some(lock)) => {
                for (path, name) in directories(fs, &path) {
                    if is_key(&name) {
                        remove_output(fs, &path)?;
                    } else if is_left(&name) {
                        fs.remove_dir_all(&path)?;
                    }
                }
                fs.remove_file(&file)?;
                drop(lock);
                // Unless another build has made it anew, or something else is in it.
                let _ = fs.remove_dir(&path);
            }
            Ok(None) => continue,
            // An output, by a trug which kept them without the app.
            Err(error) if error.kind() == io::ErrorKind::NotFound && is_output(fs, &path) => {
                remove_output(fs, &path)?;
            }
            // Another build has only just made it.
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
        removed = true;
    }
    let _ = fs.remove_dir(&dir);
    Ok(removed)
}

/// The file at `path`, locked, or `None` when a build holds it or that can't be told.
fn lock_alone(fs: &Filesystem, path: &Path) -> io::Result<Option<Lock>> {
    for _ in 0..ATTEMPTS {
        let file = open_lock(fs, path)?;
        let Ok(Some(lock)) = fs.try_lock(path) else {
            return Ok(None);
        };
        if is_at(fs, &file, path)? {
            return Ok(Some(lock));
        }
        // Removed meanwhile, and locking it may have made it again. That one is not removed
        // here: outputs without a lock are not found to be any trug's.
    }
    Ok(None)
}

/// Whether each directory from `target` down to `dir` is there, and no symbolic link: what one
/// leads to isn't trug's to remove.
fn is_own(fs: &Filesystem, target: &Path, dir: &Path) -> bool {
    dir.ancestors()
        .take_while(|dir| *dir != target)
        .all(|dir| fs.symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()))
}

/// The directories in `dir` with their names, without symbolic links to any.
fn directories(fs: &Filesystem, dir: &Path) -> impl Iterator<Item = (PathBuf, String)> + use<> {
    let entries = fs.read_dir(dir).into_iter().flatten().flatten();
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
fn is_output(fs: &Filesystem, dir: &Path) -> bool {
    let entries = fs.read_dir(dir).into_iter().flatten().flatten();
    let mut names = entries.map(|entry| entry.file_name());
    names.any(|name| name.as_encoded_bytes().ends_with(b"_bg.wasm"))
}

/// The name for the output in `dir` while it is made or removed.
pub(crate) fn temporary(dir: &Path) -> PathBuf {
    dir.with_extension(format!("tmp{}", std::process::id()))
}

/// Removes the output in `dir`, which is never seen with only some of its files.
fn remove_output(fs: &Filesystem, dir: &Path) -> io::Result<()> {
    let old = temporary(dir);
    crate::dist::remove(fs, &old)?;
    fs.rename(dir, &old)?;
    fs.remove_dir_all(&old)
}

fn used_at(fs: &Filesystem, dir: &Path) -> Option<SystemTime> {
    let meta = fs.metadata(dir.join(USED)).or_else(|_| fs.metadata(dir));
    meta.and_then(|meta| meta.modified())
        .ok()
        .map(SystemTime::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "00000000000000aa";

    fn temp(fs: &Filesystem, name: &str) -> PathBuf {
        let dir = crate::testing::temp(fs, name);
        fs.canonicalize(&dir).unwrap()
    }

    fn key(n: u32) -> String {
        format!("{n:016x}")
    }

    /// Outputs 0 to `count`, each used a minute after the one before, long ago.
    fn fill(cache: &Cache, count: u32) {
        let fs = &cache.fs;
        for n in 0..count {
            let dir = cache.output(&key(n));
            fs.create_dir_all(dir.join("snippets")).unwrap();
            fs.write(dir.join("snippets/a.js"), "").unwrap();
            cache.used(&dir);
            let mut options = OpenOptions::new();
            let file = fs.open_with(dir.join(USED), options.write(true)).unwrap();
            let used = std::time::Duration::from_secs(60).saturating_mul(n);
            file.set_modified(SystemTime::UNIX_EPOCH.checked_add(used).unwrap())
                .unwrap();
        }
    }

    fn names(fs: &Filesystem, dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs
            .read_dir(dir)
            .into_iter()
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_outputs_used_last_are_kept() {
        let fs = &crate::testing::memory();
        let target = temp(fs, "kept");
        let cache = Cache::open(fs, &target, APP).unwrap();
        fill(&cache, 6);
        let app = dir(&target).join(APP);
        crate::files::create_dir(fs, app.join(format!("{}.tmp12", key(9)))).unwrap();
        crate::files::create_dir(fs, app.join("notes")).unwrap();
        cache.used(&cache.output(&key(1)));
        let other = Cache::open(fs, &target, "00000000000000bb").unwrap();
        fill(&other, 4);
        // The current one is kept however old it is.
        assert_eq!(cache.prune(&app.join(key(0))), 4);
        assert_eq!(names(fs, &app), [&key(0), &key(1), &key(5), LOCK, "notes"]);
        assert_eq!(names(fs, &other.dir).len(), 5);
        drop(other);
    }

    #[test]
    fn what_another_build_may_use_stays() {
        let fs = &crate::testing::memory();
        let target = temp(fs, "used");
        let cache = Cache::open(fs, &target, APP).unwrap();
        fill(&cache, 6);
        let current = cache.output(&key(5));
        let other = Cache::open(fs, &target, APP).unwrap();
        assert_eq!(cache.prune(&current), 0);
        assert!(!clean(fs, &target).unwrap());
        assert_eq!(names(fs, &other.dir).len(), 7);

        drop(other);
        assert!(clean(fs, &target).unwrap());
        assert!(!fs.exists(dir(&target)));
        assert!(!clean(fs, &target).unwrap());
    }

    #[test]
    fn cleaning_leaves_what_trug_did_not_make() {
        let fs = &crate::testing::memory();
        let target = temp(fs, "clean");
        let cache = Cache::open(fs, &target, APP).unwrap();
        fill(&cache, 2);
        drop(cache);
        let dir = dir(&target);
        // An output of a trug which did not keep them by app.
        crate::files::create_dir(fs, dir.join(key(7))).unwrap();
        fs.write(dir.join(key(7)).join("app_bg.wasm"), "").unwrap();
        crate::files::create_dir(fs, dir.join("mine")).unwrap();
        fs.write(dir.join(APP).join("notes"), "").unwrap();
        assert!(clean(fs, &target).unwrap());
        assert_eq!(names(fs, &dir), [APP, "mine"]);
        assert_eq!(names(fs, &dir.join(APP)), ["notes"]);
    }

    #[cfg(unix)]
    #[test]
    fn nothing_is_removed_through_a_symbolic_link() {
        let fs = &crate::testing::memory();
        let top = temp(fs, "links");
        let outside = top.join("outside");
        fs.create_dir_all(outside.join(key(8))).unwrap();
        fs.write(outside.join(key(8)).join("file"), "").unwrap();
        let kept = || fs.is_file(outside.join(key(8)).join("file"));

        // An output, and an app, which are links.
        let target = top.join("target");
        let cache = Cache::open(fs, &target, APP).unwrap();
        fill(&cache, 5);
        fs.symlink(outside.join(key(8)), cache.output(&key(8)))
            .unwrap();
        fs.symlink(&outside, dir(&target).join(key(6))).unwrap();
        let current = cache.output(&key(4));
        assert_eq!(cache.prune(&current), 2);
        clean(fs, &target).unwrap();
        assert!(kept());

        // The directory of all apps is one.
        let target = top.join("linked");
        fs.create_dir_all(target.join("trug")).unwrap();
        fs.symlink(&outside, dir(&target)).unwrap();
        let cache = Cache::open(fs, &target, APP).unwrap();
        fill(&cache, 5);
        let current = cache.output(&key(4));
        assert_eq!(cache.prune(&current), 0);
        assert!(!clean(fs, &target).unwrap());
        assert!(kept());
        assert_eq!(names(fs, &outside.join(APP)).len(), 6);
    }

    #[test]
    fn many_builds_at_once_share_an_app() {
        crate::testing::on_each("bindgen-many", |fs, target| {
            std::thread::scope(|scope| {
                for n in 0..8 {
                    let target = &target;
                    scope.spawn(move || {
                        for _ in 0..20 {
                            let cache = Cache::open(fs, target, APP).unwrap();
                            let dir = cache.output(&key(n));
                            fs.create_dir_all(&dir).unwrap();
                            fs.write(dir.join("app_bg.wasm"), "").unwrap();
                            cache.used(&dir);
                            // Held, so nothing another build removes is this one's.
                            assert!(fs.is_file(dir.join("app_bg.wasm")));
                            drop(cache);
                            let _ = clean(fs, target);
                        }
                    });
                }
            });
            // Where a file is only gone once all have closed it, the lock may go after a build has
            // taken it, and the outputs beside it stay until one makes it again.
            drop(Cache::open(fs, &target, APP).unwrap());
            clean(fs, &target).unwrap();
            let left: Vec<_> = fs
                .read_dir(dir(&target).join(APP))
                .into_iter()
                .flatten()
                .map(|entry| entry.unwrap().path())
                .collect();
            assert!(left.is_empty(), "{left:?}");
        });
    }
}
