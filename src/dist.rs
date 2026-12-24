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
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use terrarium_core::Filesystem;

use crate::files::{create_dir, discard_lock, is_at, open_lock};
use crate::inputs::absolute;

pub struct Staging {
    fs: Filesystem,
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
    fs: Filesystem,
    path: PathBuf,
    /// Names this build's directories.
    id: String,
    /// `None` where files can't be locked: trying to fails for the other builds too, and they
    /// leave these directories alone.
    _lock: Option<terrarium_core::Lock>,
}

impl Lock {
    /// Takes the lock of this process's id number `n`, or `None` when that is in use, or when
    /// another build took the file for a leftover and removed it before it was locked.
    fn take(fs: &Filesystem, parent: &Path, prefix: &str, n: usize) -> io::Result<Option<Self>> {
        let id = format!("{}-{n}", std::process::id());
        let path = parent.join(format!("{prefix}lock-{id}"));
        let file = match fs.create_new(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
            Err(error) => return Err(error),
        };
        let lock = fs.lock(&path).ok();
        if !is_at(fs, &file, &path)? {
            // Locking it may have made it again.
            drop(lock);
            discard_lock(fs, &path);
            return Ok(None);
        }
        // Not made before it is known to be this build's: dropping it removes the file.
        Ok(Some(Self {
            fs: fs.clone(),
            path,
            id,
            _lock: lock,
        }))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.fs.remove_file(&self.path);
    }
}

/// Removes the directories in `parent` that builds which no longer run left; returns what was
/// removed. One without a lock file is from a trug that made none.
fn sweep(fs: &Filesystem, parent: &Path, prefix: &str) -> io::Result<Vec<PathBuf>> {
    let entries = match fs.read_dir(parent) {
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
        let Some(lock) = lock_left(fs, &path, !dirs.is_empty()) else {
            continue;
        };
        for dir in dirs {
            if remove(fs, &dir)? {
                removed.push(dir);
            }
        }
        remove(fs, &path)?;
        drop(lock);
    }
    Ok(removed)
}

/// Locks the file at `path` of a build which no longer runs. With `make` it is made when it is
/// missing, so that no new build takes the id, and makes its directories, meanwhile. `None` when
/// there is nothing to lock, it is in use, or there is no telling; `Some(None)` when it was made
/// here where files can't be locked.
fn lock_left(fs: &Filesystem, path: &Path, make: bool) -> Option<Option<terrarium_core::Lock>> {
    // Another build may remove it, and a new one take its place, between any two steps.
    for _ in 0..LOOKS {
        let (file, made) = match open_lock(fs, path) {
            Ok(file) => (file, false),
            Err(error) if error.kind() == io::ErrorKind::NotFound && make => {
                (fs.create_new(path).ok()?, true)
            }
            Err(_) => return None,
        };
        let lock = match fs.try_lock(path) {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => return None,
            Err(_) if made => None,
            Err(_) => return None,
        };
        if is_at(fs, &file, path).ok()? {
            return Some(lock);
        }
    }
    None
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
pub fn real(fs: &Filesystem, dist: &Path) -> PathBuf {
    resolve(fs, dist).unwrap_or_else(|_| absolute(dist))
}

/// Where dist and its builds' staging are, for a step that reads a directory around them.
pub(crate) struct Place {
    fs: Filesystem,
    real: PathBuf,
    prefix: String,
}

impl Place {
    pub fn new(fs: &Filesystem, dist: &Path) -> Self {
        Self {
            fs: fs.clone(),
            real: real(fs, dist),
            prefix: sibling_prefix(dist),
        }
    }

    /// Whether `path` is dist, or something builds keep beside it.
    pub fn is(&self, path: &Path) -> bool {
        let fs = &self.fs;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let sibling = name.starts_with(&self.prefix);
        if !sibling && !fs.is_dir(path) {
            return false;
        }
        let path = real(fs, path);
        path == self.real || (sibling && path.parent() == self.real.parent())
    }
}

/// `path` made absolute with `..` applied as written, then with the symbolic links of the part
/// that exists resolved. A link to something that does not exist is an error.
fn resolve(fs: &Filesystem, path: &Path) -> io::Result<PathBuf> {
    let path = absolute(path);
    let mut missing = Vec::new();
    for at in path.ancestors() {
        match fs.canonicalize(at) {
            Ok(real) => {
                let names = missing.iter().rev();
                return Ok(names.fold(plain(real), |path, name| path.join(name)));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if let Ok(target) = fs.read_link(at) {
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
fn same(fs: &Filesystem, a: &Path, b: &Path) -> bool {
    match (fs.metadata(a), fs.metadata(b)) {
        (Ok(a), Ok(b)) => a.id() == b.id(),
        _ => a == b,
    }
}

/// Fails when `dist` is or contains one of `keep`, each with what to call it: replacing or
/// removing `dist` would delete it.
pub fn check(fs: &Filesystem, dist: &Path, keep: &[(&str, PathBuf)]) -> io::Result<()> {
    check_as(fs, "dist", dist, keep)
}

/// [`check`] for a directory used as `role`.
pub(crate) fn check_as(
    fs: &Filesystem,
    role: &str,
    dist: &Path,
    keep: &[(&str, PathBuf)],
) -> io::Result<()> {
    let real = resolve(fs, dist)?;
    for (what, path) in keep {
        let path = absolute(path);
        let Some(relation) = holds(fs, &real, &path) else {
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
fn holds(fs: &Filesystem, real: &Path, path: &Path) -> Option<&'static str> {
    let target = resolve(fs, path).unwrap_or_else(|_| path.to_owned());
    if same(fs, &target, real) {
        return Some("is");
    }
    places(fs, path)
        .chain([target])
        .any(|place| place.ancestors().any(|dir| same(fs, dir, real)))
        .then_some("contains")
}

/// Fails when `dist` is or contains the directory trug keeps its caches in under the cargo
/// target directory `target`, or is in one of them: a build fills them before it replaces
/// `dist`. Any other directory beside them is fine.
pub fn check_caches(fs: &Filesystem, dist: &Path, target: &Path) -> io::Result<()> {
    let real = resolve(fs, dist)?;
    let refuse = |relation: &str, path: &Path| {
        Err(refused(format!(
            "cannot be used as dist: it {relation} {}, where trug keeps its caches; set `dist` \
             to another directory",
            path.display()
        )))
    };
    let root = absolute(&crate::caches::root(target));
    if let Some(relation) = holds(fs, &real, &root) {
        return refuse(relation, &root);
    }
    let given = absolute(dist);
    for name in crate::caches::ALL {
        let cache = root.join(name);
        if let Some(relation) = holds(fs, &real, &cache) {
            return refuse(relation, &cache);
        }
        let at = resolve(fs, &cache).unwrap_or_else(|_| cache.clone());
        if places(fs, &given)
            .chain([real.clone()])
            .any(|place| place.ancestors().any(|dir| same(fs, dir, &at)))
        {
            return refuse("is in", &cache);
        }
    }
    Ok(())
}

/// Where each component of the absolute `path` is, so that a symbolic link counts as being in
/// the directory holding it, wherever it points.
fn places(fs: &Filesystem, path: &Path) -> impl Iterator<Item = PathBuf> {
    path.ancestors().filter_map(|at| {
        let parent = resolve(fs, at.parent()?).ok()?;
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
fn find(fs: &Filesystem, real: &Path) -> io::Result<Found> {
    for n in 1..LOOKS {
        let found = look(fs, real)?;
        if found != Found::Other {
            return Ok(found);
        }
        std::thread::sleep(Duration::from_millis(n));
    }
    look(fs, real)
}

fn look(fs: &Filesystem, real: &Path) -> io::Result<Found> {
    match fs.symlink_metadata(real) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Empty),
        Err(error) => return Err(error),
        Ok(meta) if !meta.is_dir() => return Ok(Found::Other),
        Ok(_) => {}
    }
    if fs.is_file(real.join(crate::manifest::PATH)) {
        return Ok(Found::Built);
    }
    match fs.read_dir(real) {
        Ok(mut entries) => Ok(match entries.next() {
            None => Found::Empty,
            Some(_) => Found::Other,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Found::Empty),
        Err(error) => Err(error),
    }
}

/// Whether a file or directory could not be renamed, made or opened for what another build, or
/// program, is doing with it now.
pub(crate) fn is_passing(error: &io::Error) -> bool {
    use io::ErrorKind::{AlreadyExists, DirectoryNotEmpty, NotFound, PermissionDenied};
    /// `ERROR_SHARING_VIOLATION`
    const SHARED: i32 = 32;
    match error.kind() {
        AlreadyExists | DirectoryNotEmpty | NotFound => true,
        // Windows renames no directory while a file in it is open, and opens nothing which is
        // being removed.
        PermissionDenied => cfg!(windows),
        _ => cfg!(windows) && error.raw_os_error() == Some(SHARED),
    }
}

fn is_link(fs: &Filesystem, path: &Path) -> bool {
    fs.is_symlink(absolute(path))
}

/// Fails when what is at `real`, the resolved `dist`, is not a build's to replace.
fn replaceable(fs: &Filesystem, dist: &Path, real: &Path) -> io::Result<()> {
    if find(fs, real)? != Found::Other {
        return Ok(());
    }
    let why = format!(
        "is not empty and has no {}, so trug did not build it and will not replace it",
        crate::manifest::PATH
    );
    Err(refused(if !fs.is_dir(real) {
        "is not a directory".to_owned()
    } else if is_link(fs, dist) {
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
pub fn check_replaceable(fs: &Filesystem, dist: &Path) -> io::Result<()> {
    replaceable(fs, dist, &resolve(fs, dist)?)
}

/// Removes `dist` and the staging and old directories beside it, but those of running builds;
/// returns what was removed.
///
/// A `dist` which is a symbolic link stays, and the directory it points at is emptied, but only
/// when trug built what is there. Does not check what `dist` contains: see [`check`].
pub fn clean(fs: &Filesystem, dist: &Path) -> io::Result<Vec<PathBuf>> {
    let prefix = sibling_prefix(dist);
    let real = resolve(fs, dist)?;
    let mut removed = Vec::new();
    if is_link(fs, dist) {
        match find(fs, &real)? {
            Found::Empty => {}
            Found::Built => {
                empty(fs, &real)?;
                removed.push(dist.to_owned());
            }
            Found::Other => {
                return Err(refused(format!(
                    "links to {}, which trug did not build; empty it yourself",
                    real.display()
                )));
            }
        }
    } else if remove(fs, &real)? {
        removed.push(dist.to_owned());
    }
    // Beside a link too, where trug kept its staging before it followed links.
    let given = absolute(dist);
    let mut parents: Vec<&Path> = given.parent().into_iter().chain(real.parent()).collect();
    parents.dedup();
    for parent in parents {
        removed.extend(sweep(fs, parent, &prefix)?);
    }
    Ok(removed)
}

/// Removes everything in `dist`, the manifest last: until then it is still known as trug's.
fn empty(fs: &Filesystem, dist: &Path) -> io::Result<()> {
    let manifest = dist.join(crate::manifest::DIR);
    for entry in fs.read_dir(dist)? {
        let path = entry?.path();
        if path != manifest {
            remove(fs, &path)?;
        }
    }
    remove(fs, &manifest).map(drop)
}

/// Removes a directory (or a file or symlink) if it exists.
pub fn remove(fs: &Filesystem, path: &Path) -> io::Result<bool> {
    let result = match fs.symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fs.remove_dir_all(path),
        Ok(_) => fs.remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    result.map(|()| true)
}

impl Staging {
    /// Removes staging directories left by killed builds and makes a fresh one, beside the
    /// directory `dist` points at when it is a symbolic link. Fails when `dist` holds something
    /// trug did not build.
    pub fn create(fs: &Filesystem, dist: &Path) -> io::Result<Self> {
        let prefix = sibling_prefix(dist);
        let real = resolve(fs, dist)?;
        replaceable(fs, dist, &real)?;
        let parent = real.parent().unwrap_or(Path::new("."));
        fs.create_dir_all(parent)?;
        let _ = sweep(fs, parent, &prefix);
        // The first free id, so that the builds of one process, which run one after another, all
        // use the same: a step that listed the directory sees no change between them.
        for n in 0..MAX_BUILDS {
            let Some(lock) = Lock::take(fs, parent, &prefix, n)? else {
                continue;
            };
            let path = parent.join(format!("{prefix}staging-{}", lock.id));
            match create_dir(fs, &path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
            return Ok(Self {
                fs: fs.clone(),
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
        let fs = &self.fs.clone();
        let old = self.real.with_file_name(format!(
            "{}old-{}",
            sibling_prefix(&self.dist),
            self.lock.id
        ));
        // Another build may put its dist there, or move one away, between any two steps.
        let mut last = None;
        for n in 0..ATTEMPTS {
            std::thread::sleep(Duration::from_millis(n));
            replaceable(fs, &self.dist, &self.real)?;
            if !fs.is_dir(&self.path) {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "the staging directory was removed while the build ran",
                ));
            }
            if fs.exists(&self.real) {
                if fs.exchange(&self.path, &self.real).is_ok() {
                    let _ = fs.remove_dir_all(&self.path);
                    self.done = true;
                    return Ok(());
                }
                // One moved away before, whose place another build's took.
                let _ = remove(fs, &old);
                match fs.rename(&self.real, &old) {
                    Ok(()) => {}
                    Err(error) if is_passing(&error) => {
                        last = Some(error);
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            }
            match fs.rename(&self.path, &self.real) {
                Ok(()) => {
                    let _ = fs.remove_dir_all(&old);
                    self.done = true;
                    return Ok(());
                }
                Err(error) => {
                    // Unless another build's took its place.
                    if error.kind() != io::ErrorKind::DirectoryNotEmpty {
                        let _ = fs.rename(&old, &self.real);
                    }
                    if !is_passing(&error) {
                        return Err(error);
                    }
                    last = Some(error);
                }
            }
        }
        // Fails when a dist is there.
        let _ = fs.rename(&old, &self.real);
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
            let _ = self.fs.remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(fs: &Filesystem, name: &str) -> PathBuf {
        crate::testing::temp(fs, name)
    }

    /// Makes `dir` look like a dist trug built.
    fn built(fs: &Filesystem, dir: &Path) {
        fs.create_dir_all(dir.join(crate::manifest::DIR)).unwrap();
        fs.write(dir.join(crate::manifest::PATH), "{}").unwrap();
    }

    fn names(fs: &Filesystem, dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs
            .read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn swap_replaces_dist() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "swap");
        let dist = root.join("dist");
        built(fs, &dist);
        fs.write(dist.join("old.txt"), "old").unwrap();
        let staging = Staging::create(fs, &dist).unwrap();
        fs.write(staging.path().join("new.txt"), "new").unwrap();
        staging.swap().unwrap();
        assert!(fs.exists(dist.join("new.txt")));
        assert!(!fs.exists(dist.join("old.txt")));
        let leftovers: Vec<_> = fs.read_dir(&root).unwrap().collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[test]
    fn clean_removes_dist_and_trug_siblings_only() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "clean");
        let dist = root.join("dist");
        for name in [
            "dist",
            ".dist.trug-staging-1",
            ".dist.trug-old-2",
            "other",
            ".other.trug-staging-1",
        ] {
            create_dir(fs, root.join(name)).unwrap();
            fs.write(root.join(name).join("f"), "x").unwrap();
        }
        let removed = clean(fs, &dist).unwrap();
        assert_eq!(removed.len(), 3);
        assert!(!fs.exists(&dist));
        assert!(fs.exists(root.join("other")));
        assert!(fs.exists(root.join(".other.trug-staging-1")));
        assert!(clean(fs, &dist).unwrap().is_empty());
    }

    #[test]
    fn clean_of_missing_parent_is_empty() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "clean-missing");
        assert!(clean(fs, &root.join("nope/dist")).unwrap().is_empty());
    }

    #[test]
    fn a_dist_colliding_with_the_caches_is_refused() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "caches");
        let target = root.join("target");
        let refused = |dist: &str| {
            let error = check_caches(fs, &root.join(dist), &target).unwrap_err();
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
                    fs.create_dir_all(crate::caches::dir(&target, name))
                        .unwrap();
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
                check_caches(fs, &root.join(dist), &target).unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_dist_colliding_with_the_caches_through_a_link_is_refused() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "caches-linked");
        let target = root.join("target");
        for dir in ["target/trug/bindgen", "www", "elsewhere"] {
            fs.create_dir_all(root.join(dir)).unwrap();
        }
        let check = |dist: &str| check_caches(fs, &root.join(dist), &target);
        // A dist which links to the caches, and one below a link to the target directory.
        fs.symlink(target.join("trug"), root.join("dist")).unwrap();
        assert!(check("dist").is_err());
        fs.symlink(&target, root.join("linked")).unwrap();
        assert!(check("linked/trug").is_err());
        assert!(check("linked/trug/modules/x").is_err());
        check("linked/trug/dist").unwrap();
        // A link kept in a cache goes with it, wherever it points.
        fs.symlink(root.join("www"), target.join("trug/bindgen/out"))
            .unwrap();
        assert!(check("target/trug/bindgen/out").is_err());
        check("www").unwrap();
        // A cache which is a link itself.
        fs.symlink(root.join("elsewhere"), target.join("trug/include"))
            .unwrap();
        assert!(check("elsewhere").is_err());
        assert!(check("elsewhere/x").is_err());
    }

    #[test]
    fn swap_creates_missing_dist() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "create");
        let dist = root.join("dist");
        let staging = Staging::create(fs, &dist).unwrap();
        fs.write(staging.path().join("a"), "a").unwrap();
        staging.swap().unwrap();
        assert!(fs.exists(dist.join("a")));
    }

    #[test]
    fn dropped_staging_leaves_dist_untouched() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "fail");
        let dist = root.join("dist");
        built(fs, &dist);
        fs.write(dist.join("old.txt"), "old").unwrap();
        let staging = Staging::create(fs, &dist).unwrap();
        fs.write(staging.path().join("partial"), "x").unwrap();
        drop(staging);
        assert_eq!(fs.read_to_string(dist.join("old.txt")).unwrap(), "old");
        assert!(!fs.exists(dist.join("partial")));
        assert_eq!(fs.read_dir(&root).unwrap().count(), 1);
    }

    #[test]
    fn stale_staging_is_cleaned() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "stale");
        let dist = root.join("dist");
        let stale = root.join(".dist.trug-staging-1");
        create_dir(fs, &stale).unwrap();
        fs.write(stale.join("x"), "x").unwrap();
        // One whose build made a lock file, which nothing holds any more.
        create_dir(fs, root.join(".dist.trug-old-1-0")).unwrap();
        fs.write(root.join(".dist.trug-lock-1-0"), "").unwrap();
        fs.write(root.join(".dist.trug-lock-2-0"), "").unwrap();
        let staging = Staging::create(fs, &dist).unwrap();
        assert!(!fs.exists(&stale));
        assert_eq!(names(fs, &root).len(), 2, "{:?}", names(fs, &root));
        drop(staging);
        assert!(names(fs, &root).is_empty());
    }

    #[test]
    fn overlapping_builds_leave_each_others_staging() {
        crate::testing::on_each("overlap", overlap);
    }

    fn overlap(fs: &Filesystem, root: PathBuf) {
        let dist = root.join("dist");
        let fill = |staging: &Staging, text: &str| {
            built(fs, staging.path());
            fs.write(staging.path().join("page"), text).unwrap();
        };
        let page = || fs.read_to_string(dist.join("page")).unwrap();
        let first = Staging::create(fs, &dist).unwrap();
        fill(&first, "first");
        let second = Staging::create(fs, &dist).unwrap();
        fill(&second, "second");
        assert_ne!(first.path(), second.path());
        // Nor does cleaning take what a running build is writing.
        assert!(clean(fs, &dist).unwrap().is_empty());
        assert!(fs.exists(first.path().join("page")));

        second.swap().unwrap();
        assert_eq!(page(), "second");
        let third = Staging::create(fs, &dist).unwrap();
        assert!(fs.exists(first.path().join("page")));
        first.swap().unwrap();
        assert_eq!(page(), "first");
        drop(third);
        assert_eq!(names(fs, &root), ["dist"]);
        // One after another, they use the same name.
        let path = |staging: Staging| staging.path().to_owned();
        assert_eq!(
            path(Staging::create(fs, &dist).unwrap()),
            path(Staging::create(fs, &dist).unwrap())
        );
    }

    #[test]
    fn many_builds_at_once_all_finish() {
        crate::testing::on_each("many", many_at_once);
    }

    fn many_at_once(fs: &Filesystem, root: PathBuf) {
        let dist = root.join("dist");
        std::thread::scope(|scope| {
            for n in 0..8 {
                let dist = &dist;
                scope.spawn(move || {
                    for _ in 0..10 {
                        let staging = Staging::create(fs, dist).unwrap();
                        built(fs, staging.path());
                        fs.write(staging.path().join("page"), n.to_string())
                            .unwrap();
                        staging.swap().unwrap();
                    }
                });
            }
        });
        assert_eq!(names(fs, &dist), [".trug", "page"]);
        assert_eq!(names(fs, &root), ["dist"]);
    }

    #[test]
    fn a_dist_being_read_is_replaced_once_closed() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "read");
        let dist = root.join("dist");
        built(fs, &dist);
        fs.write(dist.join("page"), "old").unwrap();
        let staging = Staging::create(fs, &dist).unwrap();
        built(fs, staging.path());
        fs.write(staging.path().join("page"), "new").unwrap();
        let read = fs.open(dist.join("page")).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                drop(read);
            });
            staging.swap().unwrap();
        });
        assert_eq!(fs.read_to_string(dist.join("page")).unwrap(), "new");
        assert_eq!(names(fs, &root), ["dist"]);
    }

    #[test]
    fn a_file_whose_name_another_took_is_not_there() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "taken");
        let path = root.join("lock");
        let file = fs.create_new(&path).unwrap();
        assert!(is_at(fs, &file, &path).unwrap());
        fs.remove_file(&path).unwrap();
        // Where the name is not free before the file is closed, nothing can take it.
        if let Ok(other) = fs.create_new(&path) {
            assert!(!is_at(fs, &file, &path).unwrap());
            assert!(is_at(fs, &other, &path).unwrap());
        }
        drop(file);
    }

    #[test]
    fn only_an_empty_directory_or_a_built_dist_is_replaced() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "foreign");
        let dist = root.join("dist");
        create_dir(fs, &dist).unwrap();
        // Empty when the build starts, but no longer when it ends.
        let staging = Staging::create(fs, &dist).unwrap();
        fs.write(dist.join("mine.txt"), "mine").unwrap();
        for error in [
            staging.swap().unwrap_err(),
            Staging::create(fs, &dist).err().unwrap(),
        ] {
            let error = error.to_string();
            assert!(
                error.contains(".trug/manifest.json") && error.contains("trug clean"),
                "{error}"
            );
        }
        assert_eq!(names(fs, &root), ["dist"]);
        assert_eq!(names(fs, &dist), ["mine.txt"]);

        let file = root.join("file");
        fs.write(&file, "x").unwrap();
        let error = Staging::create(fs, &file).err().unwrap().to_string();
        assert_eq!(error, "is not a directory");
        assert_eq!(fs.read_to_string(&file).unwrap(), "x");
    }

    #[test]
    fn dist_must_not_be_or_contain_what_is_kept() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "keep");
        fs.create_dir_all(root.join("app/src")).unwrap();
        fs.write(root.join("app/src/main.rs"), "").unwrap();
        let keep = [
            ("the project root", root.join("app")),
            ("the source", root.join("app/src/main.rs")),
        ];
        let refusal = |dist: &str| {
            check(fs, &root.join(dist), &keep)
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
    }

    #[cfg(unix)]
    #[test]
    fn links_do_not_hide_what_dist_contains() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "keep-links");
        fs.create_dir_all(root.join("app")).unwrap();
        fs.create_dir_all(root.join("shared")).unwrap();
        fs.write(root.join("shared/index.html"), "").unwrap();
        fs.symlink(root.join("app"), root.join("to-app")).unwrap();
        fs.symlink(root.join("shared"), root.join("app/pages"))
            .unwrap();
        let refused = |dist: &str, kept: &str| {
            check(fs, &root.join(dist), &[("it", root.join(kept))]).is_err()
        };
        // Either side reached through a link.
        assert!(refused("to-app", "app"));
        assert!(refused("app", "to-app"));
        assert!(refused("shared", "app/pages/index.html"));
        // The link is in dist, what it points at is not.
        assert!(refused("app", "app/pages/index.html"));
        assert!(!refused("app/dist", "app/pages/index.html"));

        fs.symlink(root.join("gone"), root.join("dangling"))
            .unwrap();
        let error = check(fs, &root.join("dangling"), &[])
            .unwrap_err()
            .to_string();
        assert!(error.contains("does not exist"), "{error}");
        assert!(fs.is_symlink(root.join("dangling")));
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_dist_is_replaced_and_cleaned_at_its_target() {
        let fs = &crate::testing::memory();
        let root = temp(fs, "linked");
        let www = root.join("www/public");
        built(fs, &www);
        fs.write(www.join("old.txt"), "old").unwrap();
        create_dir(fs, root.join("app")).unwrap();
        let dist = root.join("app/dist");
        fs.symlink(&www, &dist).unwrap();

        let staging = Staging::create(fs, &dist).unwrap();
        assert_eq!(
            staging.path().parent(),
            fs.canonicalize(&www).unwrap().parent()
        );
        built(fs, staging.path());
        fs.write(staging.path().join("new.txt"), "new").unwrap();
        staging.swap().unwrap();
        assert!(fs.is_symlink(&dist));
        assert_eq!(names(fs, &www), [".trug", "new.txt"]);
        assert_eq!(names(fs, &root.join("www")), ["public"]);

        for leftover in ["www", "app"] {
            create_dir(fs, root.join(leftover).join(".dist.trug-staging-1")).unwrap();
        }
        assert_eq!(clean(fs, &dist).unwrap().len(), 3);
        assert!(fs.is_symlink(&dist));
        assert!(names(fs, &www).is_empty());
        assert_eq!(names(fs, &root.join("www")), ["public"]);
        assert_eq!(names(fs, &root.join("app")), ["dist"]);
        assert!(clean(fs, &dist).unwrap().is_empty());

        // What trug did not build is neither replaced nor cleaned through a link.
        fs.write(www.join("mine.txt"), "mine").unwrap();
        let error = Staging::create(fs, &dist).err().unwrap().to_string();
        assert!(error.contains("links to"), "{error}");
        assert!(!error.contains("trug clean"), "{error}");
        assert!(clean(fs, &dist).is_err());
        assert_eq!(names(fs, &www), ["mine.txt"]);
    }
}
