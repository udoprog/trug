//! A staging directory beside dist that replaces it in one step once a build has succeeded.
//!
//! Replacing dist deletes what was there, so only a dist trug built, or an empty directory, is
//! ever replaced, and never one that is or contains what the build needs: see [`check`].
//!
//! Several builds may share a dist. Each has staging of its own and holds a lock on a file
//! beside it while it runs, which tells its directories from those a killed build left. A lock
//! rather than a process id: ids are reused, and containers sharing a directory each have their
//! own.

use std::collections::BTreeMap;
use std::fs::{File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::inputs::absolute;

pub struct Staging {
    path: PathBuf,
    /// As it was given.
    dist: PathBuf,
    /// Where it is, symbolic links resolved: what is replaced.
    real: PathBuf,
    done: bool,
    /// Released once the directories are gone.
    lock: Lock,
}

/// The locked file of a running build, `<prefix>lock-<id>` beside its `<prefix>staging-<id>`
/// and `<prefix>old-<id>`. Removed on drop.
struct Lock {
    path: PathBuf,
    /// Names this build's directories.
    id: String,
    _file: File,
}

impl Lock {
    /// Takes the lock of this process's id number `n`, or `None` when that is in use, or when
    /// another build took the file for a leftover and removed it before it was locked.
    fn take(parent: &Path, prefix: &str, n: usize) -> io::Result<Option<Self>> {
        let id = format!("{}-{n}", std::process::id());
        let path = parent.join(format!("{prefix}lock-{id}"));
        let file = match File::options().write(true).create_new(true).open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
            Err(error) => return Err(error),
        };
        // Where files can't be locked, trying to fails for the other builds too, and they
        // leave these directories alone.
        let _ = file.lock();
        // Not made before it is known to be this build's: dropping it removes the file.
        Ok(is_at(&file, &path)?.then(|| Self {
            path,
            id,
            _file: file,
        }))
    }
}

/// Whether `file` is still what is at `path`, not removed or replaced.
#[cfg(unix)]
pub(crate) fn is_at(file: &File, path: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    let there = match path.metadata() {
        Ok(there) => there,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let ours = file.metadata()?;
    Ok((ours.dev(), ours.ino()) == (there.dev(), there.ino()))
}

/// Whether `file` is still what is at `path`, not removed or replaced.
#[cfg(windows)]
pub(crate) fn is_at(file: &File, path: &Path) -> io::Result<bool> {
    use same_file::Handle;
    let there = match Handle::from_path(path) {
        Ok(there) => there,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        // Some file systems keep the name of a removed file, which can't be opened, until all
        // have closed it.
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Ok(false),
        Err(error) => return Err(error),
    };
    Ok(Handle::from_file(file.try_clone()?)? == there)
}

/// Whether `file` is still what is at `path`, which can't be told but by the name.
#[cfg(not(any(unix, windows)))]
pub(crate) fn is_at(_: &File, path: &Path) -> io::Result<bool> {
    path.try_exists()
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Removes the directories in `parent` that builds which no longer run left; returns what was
/// removed. One without a lock file is from a trug that made none.
fn sweep(parent: &Path, prefix: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut builds: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some((kind, id)) = name
            .strip_prefix(prefix)
            .and_then(|rest| rest.split_once('-'))
        else {
            continue;
        };
        match kind {
            "staging" | "old" => builds.entry(id.to_owned()).or_default().push(entry.path()),
            "lock" => {
                builds.entry(id.to_owned()).or_default();
            }
            _ => {}
        }
    }
    let mut removed = Vec::new();
    for (id, dirs) in builds {
        let path = parent.join(format!("{prefix}lock-{id}"));
        // Held while removing, so that a build which has made the file but not yet locked it
        // waits, and then sees it gone.
        let lock = match File::options().write(true).open(&path) {
            // Another build may have removed it, and a new one taken its place, meanwhile.
            Ok(file) if file.try_lock().is_ok() && is_at(&file, &path)? => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound && dirs.is_empty() => continue,
            // Made here, so that no new build takes the id, and makes its directories, meanwhile.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match File::options().write(true).create_new(true).open(&path) {
                    Ok(file) if !matches!(file.try_lock(), Err(TryLockError::WouldBlock)) => file,
                    _ => continue,
                }
            }
            // In use, or no telling.
            _ => continue,
        };
        for dir in dirs {
            if remove(&dir)? {
                removed.push(dir);
            }
        }
        remove(&path)?;
        drop(lock);
    }
    Ok(removed)
}

/// How often to try again what another build got in the way of, each time after waiting a
/// millisecond longer: for half a second in all.
const ATTEMPTS: u64 = 32;

/// How often to look again at a directory which seems not to be a build's.
const LOOKS: u64 = 4;

/// How many builds of one process may share a dist.
const MAX_BUILDS: usize = 1000;

/// The name prefix of every temporary directory made beside `dist`.
pub fn sibling_prefix(dist: &Path) -> String {
    let name = dist.file_name().unwrap_or_default().to_string_lossy();
    format!(".{name}.trug-")
}

/// Where `dist` is on disk, symbolic links resolved; as it is written when that can't be told.
pub fn real(dist: &Path) -> PathBuf {
    resolve(dist).unwrap_or_else(|_| absolute(dist))
}

/// Where dist and its builds' staging are, for a step that reads a directory around them.
pub(crate) struct Place {
    real: PathBuf,
    prefix: String,
}

impl Place {
    pub fn new(dist: &Path) -> Self {
        Self {
            real: real(dist),
            prefix: sibling_prefix(dist),
        }
    }

    /// Whether `path` is dist, or something builds keep beside it.
    pub fn is(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let sibling = name.starts_with(&self.prefix);
        if !sibling && !path.is_dir() {
            return false;
        }
        let path = real(path);
        path == self.real || (sibling && path.parent() == self.real.parent())
    }
}

/// `path` made absolute with `..` applied as written, then with the symbolic links of the part
/// that exists resolved. A link to something that does not exist is an error.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let path = absolute(path);
    let mut missing = Vec::new();
    for at in path.ancestors() {
        match at.canonicalize() {
            Ok(real) => {
                let names = missing.iter().rev();
                return Ok(names.fold(plain(real), |path, name| path.join(name)));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if let Ok(target) = std::fs::read_link(at) {
                    return Err(refused(format!(
                        "{} is a symbolic link to {}, which does not exist; create that \
                         directory or remove the link",
                        at.display(),
                        target.display()
                    )));
                }
                missing.extend(at.file_name());
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// Windows' canonical paths without their verbatim prefix, which programs a hook runs may not take.
#[cfg(windows)]
fn plain(path: PathBuf) -> PathBuf {
    path.to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.get(1..3) == Some(r":\"))
        .map_or_else(|| path.clone(), PathBuf::from)
}

#[cfg(not(windows))]
fn plain(path: PathBuf) -> PathBuf {
    path
}

fn refused(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

/// Whether both name one directory, by its identity too where the platform has one, since a
/// mount or a case-insensitive file system gives a directory several names.
fn same(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) {
            return (a.dev(), a.ino()) == (b.dev(), b.ino());
        }
    }
    false
}

/// Fails when `dist` is or contains one of `keep`, each with what to call it: replacing or
/// removing `dist` would delete it.
pub fn check(dist: &Path, keep: &[(&str, PathBuf)]) -> io::Result<()> {
    check_as("dist", dist, keep)
}

/// [`check`] for a directory used as `role`.
pub(crate) fn check_as(role: &str, dist: &Path, keep: &[(&str, PathBuf)]) -> io::Result<()> {
    let real = resolve(dist)?;
    for (what, path) in keep {
        let path = absolute(path);
        let Some(relation) = holds(&real, &path) else {
            continue;
        };
        return Err(refused(format!(
            "cannot be used as {role}: it {relation} {what} ({})",
            path.display()
        )));
    }
    Ok(())
}

/// How the resolved `real` holds the absolute `path`, if it does: it "is" or "contains" it.
fn holds(real: &Path, path: &Path) -> Option<&'static str> {
    let target = resolve(path).unwrap_or_else(|_| path.to_owned());
    if same(&target, real) {
        return Some("is");
    }
    places(path)
        .chain([target])
        .any(|place| place.ancestors().any(|dir| same(dir, real)))
        .then_some("contains")
}

/// Fails when `dist` is or contains the directory trug keeps its caches in under the cargo
/// target directory `target`, or is in one of them: a build fills them before it replaces
/// `dist`. Any other directory beside them is fine.
pub fn check_caches(dist: &Path, target: &Path) -> io::Result<()> {
    let real = resolve(dist)?;
    let refuse = |relation: &str, path: &Path| {
        Err(refused(format!(
            "cannot be used as dist: it {relation} {}, where trug keeps its caches; set `dist` \
             to another directory",
            path.display()
        )))
    };
    let root = absolute(&crate::caches::root(target));
    if let Some(relation) = holds(&real, &root) {
        return refuse(relation, &root);
    }
    let given = absolute(dist);
    for name in crate::caches::ALL {
        let cache = root.join(name);
        if let Some(relation) = holds(&real, &cache) {
            return refuse(relation, &cache);
        }
        let at = resolve(&cache).unwrap_or_else(|_| cache.clone());
        if places(&given)
            .chain([real.clone()])
            .any(|place| place.ancestors().any(|dir| same(dir, &at)))
        {
            return refuse("is in", &cache);
        }
    }
    Ok(())
}

/// Where each component of the absolute `path` is, so that a symbolic link counts as being in
/// the directory holding it, wherever it points.
fn places(path: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    path.ancestors().filter_map(|at| {
        let parent = resolve(at.parent()?).ok()?;
        Some(parent.join(at.file_name()?))
    })
}

/// What is at a resolved dist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Found {
    /// Nothing, or an empty directory.
    Empty,
    /// A directory with trug's manifest.
    Built,
    /// Anything else.
    Other,
}

/// What is at `real`. Another build may move its dist there or away between any two steps, and
/// then it looks like something else for a moment.
fn find(real: &Path) -> io::Result<Found> {
    for n in 1..LOOKS {
        let found = look(real)?;
        if found != Found::Other {
            return Ok(found);
        }
        std::thread::sleep(Duration::from_millis(n));
    }
    look(real)
}

fn look(real: &Path) -> io::Result<Found> {
    match std::fs::symlink_metadata(real) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Empty),
        Err(error) => return Err(error),
        Ok(meta) if !meta.is_dir() => return Ok(Found::Other),
        Ok(_) => {}
    }
    if real.join(crate::manifest::PATH).is_file() {
        return Ok(Found::Built);
    }
    match std::fs::read_dir(real) {
        Ok(mut entries) => Ok(match entries.next() {
            None => Found::Empty,
            Some(_) => Found::Other,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Found::Empty),
        Err(error) => Err(error),
    }
}

/// Whether a directory could not be renamed for what another build, or program, is doing with
/// it now.
fn is_passing(error: &io::Error) -> bool {
    use io::ErrorKind::{AlreadyExists, DirectoryNotEmpty, NotFound, PermissionDenied};
    /// `ERROR_SHARING_VIOLATION`
    const SHARED: i32 = 32;
    match error.kind() {
        AlreadyExists | DirectoryNotEmpty | NotFound => true,
        // Windows renames no directory while a file in it is open.
        PermissionDenied => cfg!(windows),
        _ => cfg!(windows) && error.raw_os_error() == Some(SHARED),
    }
}

fn is_link(path: &Path) -> bool {
    absolute(path).is_symlink()
}

/// Fails when what is at `real`, the resolved `dist`, is not a build's to replace.
fn replaceable(dist: &Path, real: &Path) -> io::Result<()> {
    if find(real)? != Found::Other {
        return Ok(());
    }
    let why = format!(
        "is not empty and has no {}, so trug did not build it and will not replace it",
        crate::manifest::PATH
    );
    Err(refused(if !real.is_dir() {
        "is not a directory".to_owned()
    } else if is_link(dist) {
        format!(
            "links to {}, which {why}; empty that directory and build again",
            real.display()
        )
    } else {
        format!(
            "{why}; delete it, or run `trug clean` to delete it with everything in it, and \
             build again"
        )
    }))
}

/// Fails when `dist` holds something trug did not build, which a build would not replace.
pub fn check_replaceable(dist: &Path) -> io::Result<()> {
    replaceable(dist, &resolve(dist)?)
}

/// Removes `dist` and the staging and old directories beside it, but those of running builds;
/// returns what was removed.
///
/// A `dist` which is a symbolic link stays, and the directory it points at is emptied, but only
/// when trug built what is there. Does not check what `dist` contains: see [`check`].
pub fn clean(dist: &Path) -> io::Result<Vec<PathBuf>> {
    let prefix = sibling_prefix(dist);
    let real = resolve(dist)?;
    let mut removed = Vec::new();
    if is_link(dist) {
        match find(&real)? {
            Found::Empty => {}
            Found::Built => {
                empty(&real)?;
                removed.push(dist.to_owned());
            }
            Found::Other => {
                return Err(refused(format!(
                    "links to {}, which trug did not build; empty it yourself",
                    real.display()
                )));
            }
        }
    } else if remove(&real)? {
        removed.push(dist.to_owned());
    }
    // Beside a link too, where trug kept its staging before it followed links.
    let given = absolute(dist);
    let mut parents: Vec<&Path> = given.parent().into_iter().chain(real.parent()).collect();
    parents.dedup();
    for parent in parents {
        removed.extend(sweep(parent, &prefix)?);
    }
    Ok(removed)
}

/// Removes everything in `dist`, the manifest last: until then it is still known as trug's.
fn empty(dist: &Path) -> io::Result<()> {
    let manifest = dist.join(crate::manifest::DIR);
    for entry in std::fs::read_dir(dist)? {
        let path = entry?.path();
        if path != manifest {
            remove(&path)?;
        }
    }
    remove(&manifest).map(drop)
}

/// Removes a directory (or a file or symlink) if it exists.
pub fn remove(path: &Path) -> io::Result<bool> {
    let result = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    result.map(|()| true)
}

impl Staging {
    /// Removes staging directories left by killed builds and makes a fresh one, beside the
    /// directory `dist` points at when it is a symbolic link. Fails when `dist` holds something
    /// trug did not build.
    pub fn create(dist: &Path) -> io::Result<Self> {
        let prefix = sibling_prefix(dist);
        let real = resolve(dist)?;
        replaceable(dist, &real)?;
        let parent = real.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let _ = sweep(parent, &prefix);
        // The first free id, so that the builds of one process, which run one after another, all
        // use the same: a step that listed the directory sees no change between them.
        for n in 0..MAX_BUILDS {
            let Some(lock) = Lock::take(parent, &prefix, n)? else {
                continue;
            };
            let path = parent.join(format!("{prefix}staging-{}", lock.id));
            match std::fs::create_dir(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
            return Ok(Self {
                path,
                dist: dist.to_owned(),
                real,
                done: false,
                lock,
            });
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The directory it and dist are in, symbolic links resolved.
    pub fn parent(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// Makes the staging directory the dist. An existing dist is exchanged with it atomically where
    /// the platform allows, so there is no moment without a complete dist. Fails when something
    /// trug did not build has appeared there since [`Staging::create`].
    pub fn swap(mut self) -> io::Result<()> {
        let old = self.real.with_file_name(format!(
            "{}old-{}",
            sibling_prefix(&self.dist),
            self.lock.id
        ));
        // Another build may put its dist there, or move one away, between any two steps.
        let mut last = None;
        for n in 0..ATTEMPTS {
            std::thread::sleep(Duration::from_millis(n));
            replaceable(&self.dist, &self.real)?;
            if !self.path.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the staging directory was removed while the build ran",
                ));
            }
            if self.real.exists() {
                if exchange(&self.path, &self.real).is_ok() {
                    let _ = std::fs::remove_dir_all(&self.path);
                    self.done = true;
                    return Ok(());
                }
                // One moved away before, whose place another build's took.
                let _ = remove(&old);
                match std::fs::rename(&self.real, &old) {
                    Ok(()) => {}
                    Err(error) if is_passing(&error) => {
                        last = Some(error);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            match std::fs::rename(&self.path, &self.real) {
                Ok(()) => {
                    let _ = std::fs::remove_dir_all(&old);
                    self.done = true;
                    return Ok(());
                }
                Err(error) => {
                    // Unless another build's took its place.
                    if error.kind() != io::ErrorKind::DirectoryNotEmpty {
                        let _ = std::fs::rename(&old, &self.real);
                    }
                    if !is_passing(&error) {
                        return Err(error);
                    }
                    last = Some(error);
                }
            }
        }
        // Fails when a dist is there.
        let _ = std::fs::rename(&old, &self.real);
        Err(match last {
            Some(error) if error.kind() != io::ErrorKind::DirectoryNotEmpty => io::Error::new(
                error.kind(),
                format!("{error}; another program may have a file in it open"),
            ),
            _ => io::Error::other("other builds keep replacing it"),
        })
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(target_os = "linux")]
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    const RENAME_EXCHANGE: libc::c_uint = 2;
    let a = CString::new(a.as_os_str().as_bytes())?;
    let b = CString::new(b.as_os_str().as_bytes())?;
    // SAFETY: both pointers are valid NUL-terminated strings for the duration of the call.
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            a.as_ptr(),
            libc::AT_FDCWD,
            b.as_ptr(),
            RENAME_EXCHANGE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "linux"))]
fn exchange(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trug-dist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Makes `dir` look like a dist trug built.
    fn built(dir: &Path) {
        std::fs::create_dir_all(dir.join(crate::manifest::DIR)).unwrap();
        std::fs::write(dir.join(crate::manifest::PATH), "{}").unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn swap_replaces_dist() {
        let root = temp("swap");
        let dist = root.join("dist");
        built(&dist);
        std::fs::write(dist.join("old.txt"), "old").unwrap();
        let staging = Staging::create(&dist).unwrap();
        std::fs::write(staging.path().join("new.txt"), "new").unwrap();
        staging.swap().unwrap();
        assert!(dist.join("new.txt").exists());
        assert!(!dist.join("old.txt").exists());
        let leftovers: Vec<_> = std::fs::read_dir(&root).unwrap().collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[test]
    fn clean_removes_dist_and_trug_siblings_only() {
        let root = temp("clean");
        let dist = root.join("dist");
        for name in [
            "dist",
            ".dist.trug-staging-1",
            ".dist.trug-old-2",
            "other",
            ".other.trug-staging-1",
        ] {
            std::fs::create_dir(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("f"), "x").unwrap();
        }
        let removed = clean(&dist).unwrap();
        assert_eq!(removed.len(), 3);
        assert!(!dist.exists());
        assert!(root.join("other").exists());
        assert!(root.join(".other.trug-staging-1").exists());
        assert!(clean(&dist).unwrap().is_empty());
    }

    #[test]
    fn clean_of_missing_parent_is_empty() {
        let root = temp("clean-missing");
        assert!(clean(&root.join("nope/dist")).unwrap().is_empty());
    }

    #[test]
    fn a_dist_colliding_with_the_caches_is_refused() {
        let root = temp("caches");
        let target = root.join("target");
        let refused = |dist: &str| {
            let error = check_caches(&root.join(dist), &target).unwrap_err();
            let error = error.to_string();
            assert!(error.contains("trug keeps its caches"), "{dist}: {error}");
            assert!(error.contains("to another directory"), "{dist}: {error}");
            assert!(!error.contains("trug clean"), "{dist}: {error}");
            error
        };
        // Whether or not a build has made them yet.
        for made in [false, true] {
            if made {
                for name in crate::caches::ALL {
                    std::fs::create_dir_all(crate::caches::dir(&target, name)).unwrap();
                }
            }
            assert!(refused("target/trug").contains("it is "));
            assert!(refused("target/x/../trug").contains("it is "));
            assert!(refused("target").contains("it contains "));
            assert!(refused(".").contains("it contains "));
            for name in crate::caches::ALL {
                assert!(refused(&format!("target/trug/{name}")).contains("it is "));
                assert!(refused(&format!("target/trug/{name}/a/b")).contains("it is in "));
            }
            for dist in [
                "dist",
                "target/dist",
                "target/trug/dist",
                "target/trug/bindgen-dist",
                "target/trugs",
            ] {
                check_caches(&root.join(dist), &target).unwrap();
            }
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_dist_colliding_with_the_caches_through_a_link_is_refused() {
        use std::os::unix::fs::symlink;
        let root = temp("caches-linked");
        let target = root.join("target");
        for dir in ["target/trug/bindgen", "www", "elsewhere"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let check = |dist: &str| check_caches(&root.join(dist), &target);
        // A dist which links to the caches, and one below a link to the target directory.
        symlink(target.join("trug"), root.join("dist")).unwrap();
        assert!(check("dist").is_err());
        symlink(&target, root.join("linked")).unwrap();
        assert!(check("linked/trug").is_err());
        assert!(check("linked/trug/modules/x").is_err());
        check("linked/trug/dist").unwrap();
        // A link kept in a cache goes with it, wherever it points.
        symlink(root.join("www"), target.join("trug/bindgen/out")).unwrap();
        assert!(check("target/trug/bindgen/out").is_err());
        check("www").unwrap();
        // A cache which is a link itself.
        symlink(root.join("elsewhere"), target.join("trug/include")).unwrap();
        assert!(check("elsewhere").is_err());
        assert!(check("elsewhere/x").is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn swap_creates_missing_dist() {
        let root = temp("create");
        let dist = root.join("dist");
        let staging = Staging::create(&dist).unwrap();
        std::fs::write(staging.path().join("a"), "a").unwrap();
        staging.swap().unwrap();
        assert!(dist.join("a").exists());
    }

    #[test]
    fn dropped_staging_leaves_dist_untouched() {
        let root = temp("fail");
        let dist = root.join("dist");
        built(&dist);
        std::fs::write(dist.join("old.txt"), "old").unwrap();
        let staging = Staging::create(&dist).unwrap();
        std::fs::write(staging.path().join("partial"), "x").unwrap();
        drop(staging);
        assert_eq!(
            std::fs::read_to_string(dist.join("old.txt")).unwrap(),
            "old"
        );
        assert!(!dist.join("partial").exists());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    }

    #[test]
    fn stale_staging_is_cleaned() {
        let root = temp("stale");
        let dist = root.join("dist");
        let stale = root.join(".dist.trug-staging-1");
        std::fs::create_dir(&stale).unwrap();
        std::fs::write(stale.join("x"), "x").unwrap();
        // One whose build made a lock file, which nothing holds any more.
        std::fs::create_dir(root.join(".dist.trug-old-1-0")).unwrap();
        std::fs::write(root.join(".dist.trug-lock-1-0"), "").unwrap();
        std::fs::write(root.join(".dist.trug-lock-2-0"), "").unwrap();
        let staging = Staging::create(&dist).unwrap();
        assert!(!stale.exists());
        assert_eq!(names(&root).len(), 2, "{:?}", names(&root));
        drop(staging);
        assert!(names(&root).is_empty());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn overlapping_builds_leave_each_others_staging() {
        let root = temp("overlap");
        let dist = root.join("dist");
        let fill = |staging: &Staging, text: &str| {
            built(staging.path());
            std::fs::write(staging.path().join("page"), text).unwrap();
        };
        let page = || std::fs::read_to_string(dist.join("page")).unwrap();
        let first = Staging::create(&dist).unwrap();
        fill(&first, "first");
        let second = Staging::create(&dist).unwrap();
        fill(&second, "second");
        assert_ne!(first.path(), second.path());
        // Nor does cleaning take what a running build is writing.
        assert!(clean(&dist).unwrap().is_empty());
        assert!(first.path().join("page").exists());

        second.swap().unwrap();
        assert_eq!(page(), "second");
        let third = Staging::create(&dist).unwrap();
        assert!(first.path().join("page").exists());
        first.swap().unwrap();
        assert_eq!(page(), "first");
        drop(third);
        assert_eq!(names(&root), ["dist"]);
        // One after another, they use the same name.
        let path = |staging: Staging| staging.path().to_owned();
        assert_eq!(
            path(Staging::create(&dist).unwrap()),
            path(Staging::create(&dist).unwrap())
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn many_builds_at_once_all_finish() {
        let root = temp("many");
        let dist = root.join("dist");
        std::thread::scope(|scope| {
            for n in 0..8 {
                let dist = &dist;
                scope.spawn(move || {
                    for _ in 0..10 {
                        let staging = Staging::create(dist).unwrap();
                        built(staging.path());
                        std::fs::write(staging.path().join("page"), n.to_string()).unwrap();
                        staging.swap().unwrap();
                    }
                });
            }
        });
        assert_eq!(names(&dist), [".trug", "page"]);
        assert_eq!(names(&root), ["dist"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_dist_being_read_is_replaced_once_closed() {
        let root = temp("read");
        let dist = root.join("dist");
        built(&dist);
        std::fs::write(dist.join("page"), "old").unwrap();
        let staging = Staging::create(&dist).unwrap();
        built(staging.path());
        std::fs::write(staging.path().join("page"), "new").unwrap();
        let read = File::open(dist.join("page")).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                drop(read);
            });
            staging.swap().unwrap();
        });
        assert_eq!(std::fs::read_to_string(dist.join("page")).unwrap(), "new");
        assert_eq!(names(&root), ["dist"]);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_file_whose_name_another_took_is_not_there() {
        let root = temp("taken");
        let path = root.join("lock");
        let file = File::create(&path).unwrap();
        assert!(is_at(&file, &path).unwrap());
        std::fs::remove_file(&path).unwrap();
        // Where the name is not free before the file is closed, nothing can take it.
        if let Ok(other) = File::create_new(&path) {
            assert!(!is_at(&file, &path).unwrap());
            assert!(is_at(&other, &path).unwrap());
        }
        drop(file);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_an_empty_directory_or_a_built_dist_is_replaced() {
        let root = temp("foreign");
        let dist = root.join("dist");
        std::fs::create_dir(&dist).unwrap();
        // Empty when the build starts, but no longer when it ends.
        let staging = Staging::create(&dist).unwrap();
        std::fs::write(dist.join("mine.txt"), "mine").unwrap();
        for error in [
            staging.swap().unwrap_err(),
            Staging::create(&dist).err().unwrap(),
        ] {
            let error = error.to_string();
            assert!(
                error.contains(".trug/manifest.json") && error.contains("trug clean"),
                "{error}"
            );
        }
        assert_eq!(names(&root), ["dist"]);
        assert_eq!(names(&dist), ["mine.txt"]);

        let file = root.join("file");
        std::fs::write(&file, "x").unwrap();
        let error = Staging::create(&file).err().unwrap().to_string();
        assert_eq!(error, "is not a directory");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "x");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn dist_must_not_be_or_contain_what_is_kept() {
        let root = temp("keep");
        std::fs::create_dir_all(root.join("app/src")).unwrap();
        std::fs::write(root.join("app/src/main.rs"), "").unwrap();
        let keep = [
            ("the project root", root.join("app")),
            ("the source", root.join("app/src/main.rs")),
        ];
        let refusal = |dist: &str| {
            check(&root.join(dist), &keep)
                .err()
                .map(|e| e.to_string().split(" (").next().unwrap().to_owned())
        };
        let is = "cannot be used as dist: it is the project root";
        let contains = "cannot be used as dist: it contains";
        assert_eq!(refusal("app").as_deref(), Some(is));
        assert_eq!(refusal("app/").as_deref(), Some(is));
        assert_eq!(refusal("app/src/..").as_deref(), Some(is));
        assert_eq!(
            refusal(".").unwrap(),
            format!("{contains} the project root")
        );
        assert_eq!(
            refusal("app/src").unwrap(),
            format!("{contains} the source")
        );
        for fine in ["app/dist", "app/src/dist", "out", "app-dist", "a/b/c"] {
            assert_eq!(refusal(fine), None, "{fine}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_do_not_hide_what_dist_contains() {
        use std::os::unix::fs::symlink;
        let root = temp("keep-links");
        std::fs::create_dir_all(root.join("app")).unwrap();
        std::fs::create_dir_all(root.join("shared")).unwrap();
        std::fs::write(root.join("shared/index.html"), "").unwrap();
        symlink(root.join("app"), root.join("to-app")).unwrap();
        symlink(root.join("shared"), root.join("app/pages")).unwrap();
        let refused =
            |dist: &str, kept: &str| check(&root.join(dist), &[("it", root.join(kept))]).is_err();
        // Either side reached through a link.
        assert!(refused("to-app", "app"));
        assert!(refused("app", "to-app"));
        assert!(refused("shared", "app/pages/index.html"));
        // The link is in dist, what it points at is not.
        assert!(refused("app", "app/pages/index.html"));
        assert!(!refused("app/dist", "app/pages/index.html"));

        symlink(root.join("gone"), root.join("dangling")).unwrap();
        let error = check(&root.join("dangling"), &[]).unwrap_err().to_string();
        assert!(error.contains("does not exist"), "{error}");
        assert!(root.join("dangling").is_symlink());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_dist_is_replaced_and_cleaned_at_its_target() {
        let root = temp("linked");
        let www = root.join("www/public");
        built(&www);
        std::fs::write(www.join("old.txt"), "old").unwrap();
        std::fs::create_dir(root.join("app")).unwrap();
        let dist = root.join("app/dist");
        std::os::unix::fs::symlink(&www, &dist).unwrap();

        let staging = Staging::create(&dist).unwrap();
        assert_eq!(
            staging.path().parent(),
            www.canonicalize().unwrap().parent()
        );
        built(staging.path());
        std::fs::write(staging.path().join("new.txt"), "new").unwrap();
        staging.swap().unwrap();
        assert!(dist.is_symlink());
        assert_eq!(names(&www), [".trug", "new.txt"]);
        assert_eq!(names(&root.join("www")), ["public"]);

        for leftover in ["www", "app"] {
            std::fs::create_dir(root.join(leftover).join(".dist.trug-staging-1")).unwrap();
        }
        assert_eq!(clean(&dist).unwrap().len(), 3);
        assert!(dist.is_symlink());
        assert!(names(&www).is_empty());
        assert_eq!(names(&root.join("www")), ["public"]);
        assert_eq!(names(&root.join("app")), ["dist"]);
        assert!(clean(&dist).unwrap().is_empty());

        // What trug did not build is neither replaced nor cleaned through a link.
        std::fs::write(www.join("mine.txt"), "mine").unwrap();
        let error = Staging::create(&dist).err().unwrap().to_string();
        assert!(error.contains("links to"), "{error}");
        assert!(!error.contains("trug clean"), "{error}");
        assert!(clean(&dist).is_err());
        assert_eq!(names(&www), ["mine.txt"]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
