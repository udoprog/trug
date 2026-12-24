//! What trug needs of a [`Filesystem`] beyond its own methods.

use std::io;
use std::path::Path;

use terrarium_core::{DirBuilder, File, Filesystem, OpenOptions};

/// How often to look again at a lock file which others keep replacing.
const ATTEMPTS: usize = 16;

/// Creates the directory `path`, but none above it; fails when something is there.
pub(crate) fn create_dir(fs: &Filesystem, path: impl AsRef<Path>) -> io::Result<()> {
    fs.create_dir_with(path, &DirBuilder::new())
}

/// Copies the file `from` to `to`, over a file which is there; returns its size.
pub(crate) fn copy(
    fs: &Filesystem,
    from: impl AsRef<Path>,
    to: impl AsRef<Path>,
) -> io::Result<u64> {
    let (from, to) = (from.as_ref(), to.as_ref());
    match fs.copy(from, to) {
        // Not removed before it is known that `from` can be read.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            fs.open(from)?;
            fs.remove_file(to)?;
            fs.copy(from, to)?;
        }
        result => result?,
    }
    Ok(fs.metadata(to)?.len())
}

/// Opens the file at `path`, which has to be there, to tell with [`is_at`] whether a lock
/// taken on `path` afterwards is on it.
pub(crate) fn open_lock(fs: &Filesystem, path: &Path) -> io::Result<File> {
    fs.open_with(path, OpenOptions::new().write(true))
}

/// Whether `file` is still what is at `path`, not removed or replaced.
///
/// A [`terrarium_core::Lock`] is taken by path, and is on whatever was there then. While `file` is
/// open nothing else gets its identity, so when it was opened before the lock was taken, and is
/// still there after, the lock is on it.
pub(crate) fn is_at(fs: &Filesystem, file: &File, path: &Path) -> io::Result<bool> {
    // Opened, as Windows still tells of a file which is being removed, but opens it no more.
    let there = match open_lock(fs, path).and_then(|file| file.metadata()) {
        Ok(there) => there,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        // Windows keeps the name of a removed file, which can't be opened, until all have
        // closed it.
        Err(error) if cfg!(windows) && error.kind() == io::ErrorKind::PermissionDenied => {
            return Ok(false);
        }
        Err(error) => return Err(error),
    };
    Ok(file.metadata()?.id() == there.id())
}

/// Removes the lock file at `path` unless something holds it: taking a lock makes the file anew
/// when another build has just removed it.
pub(crate) fn discard_lock(fs: &Filesystem, path: &Path) {
    for _ in 0..ATTEMPTS {
        let Ok(file) = open_lock(fs, path) else {
            return;
        };
        let Ok(Some(_lock)) = fs.try_lock(path) else {
            return;
        };
        if is_at(fs, &file, path).unwrap_or(false) {
            let _ = fs.remove_file(path);
            return;
        }
    }
}
