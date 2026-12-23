//! A staging directory beside dist that replaces it in one step once a build has succeeded.
//!
//! Replacing dist deletes what was there, so only a dist trug built, or an empty directory, is
//! ever replaced, and never one that is or contains what the build needs: see [`check`].

use std::io;
use std::path::{Path, PathBuf};

use crate::inputs::absolute;

pub struct Staging {
    path: PathBuf,
    /// As it was given.
    dist: PathBuf,
    /// Where it is, symbolic links resolved: what is replaced.
    real: PathBuf,
    done: bool,
}

/// The name prefix of every temporary directory made beside `dist`.
pub fn sibling_prefix(dist: &Path) -> String {
    let name = dist.file_name().unwrap_or_default().to_string_lossy();
    format!(".{name}.trug-")
}

fn sibling_name(dist: &Path, kind: &str) -> String {
    format!("{}{kind}-{}", sibling_prefix(dist), std::process::id())
}

/// Where `dist` is on disk, symbolic links resolved; as it is written when that can't be told.
pub fn real(dist: &Path) -> PathBuf {
    resolve(dist).unwrap_or_else(|_| absolute(dist))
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
    let real = resolve(dist)?;
    for (what, path) in keep {
        let path = absolute(path);
        let target = resolve(&path).unwrap_or_else(|_| path.clone());
        let relation = if same(&target, &real) {
            "is"
        } else if places(&path)
            .chain([target])
            .any(|place| place.ancestors().any(|dir| same(dir, &real)))
        {
            "contains"
        } else {
            continue;
        };
        return Err(refused(format!(
            "cannot be used as dist: it {relation} {what} ({})",
            path.display()
        )));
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

fn find(real: &Path) -> io::Result<Found> {
    match std::fs::symlink_metadata(real) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Empty),
        Err(error) => return Err(error),
        Ok(meta) if !meta.is_dir() => return Ok(Found::Other),
        Ok(_) => {}
    }
    if real.join(crate::manifest::PATH).is_file() {
        return Ok(Found::Built);
    }
    Ok(match std::fs::read_dir(real)?.next() {
        None => Found::Empty,
        Some(_) => Found::Other,
    })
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

/// Removes `dist` and the staging and old directories beside it; returns what was removed.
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
    let mut siblings = Vec::new();
    for parent in parents {
        match std::fs::read_dir(parent) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    if entry.file_name().to_string_lossy().starts_with(&prefix) {
                        siblings.push(entry.path());
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    siblings.sort();
    for path in siblings {
        if remove(&path)? {
            removed.push(path);
        }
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
    /// Removes staging directories left by earlier runs and makes a fresh one, beside the
    /// directory `dist` points at when it is a symbolic link. Fails when `dist` holds something
    /// trug did not build.
    pub fn create(dist: &Path) -> io::Result<Self> {
        let prefix = sibling_prefix(dist);
        let real = resolve(dist)?;
        replaceable(dist, &real)?;
        let parent = real.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        for entry in std::fs::read_dir(parent)? {
            let entry = entry?;
            if entry.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        let path = parent.join(sibling_name(dist, "staging"));
        std::fs::create_dir(&path)?;
        Ok(Self {
            path,
            dist: dist.to_owned(),
            real,
            done: false,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Makes the staging directory the dist. An existing dist is exchanged with it atomically where
    /// the platform allows, so there is no moment without a complete dist. Fails when something
    /// trug did not build has appeared there since [`Staging::create`].
    pub fn swap(mut self) -> io::Result<()> {
        replaceable(&self.dist, &self.real)?;
        if self.real.exists() {
            if exchange(&self.path, &self.real).is_err() {
                let old = self.real.with_file_name(sibling_name(&self.dist, "old"));
                std::fs::rename(&self.real, &old)?;
                if let Err(error) = std::fs::rename(&self.path, &self.real) {
                    let _ = std::fs::rename(&old, &self.real);
                    return Err(error);
                }
                let _ = std::fs::remove_dir_all(&old);
                self.done = true;
                return Ok(());
            }
            let _ = std::fs::remove_dir_all(&self.path);
        } else {
            std::fs::rename(&self.path, &self.real)?;
        }
        self.done = true;
        Ok(())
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
        let _staging = Staging::create(&dist).unwrap();
        assert!(!stale.exists());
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
