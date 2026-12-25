//! Filesystems for tests.
#![allow(
    dead_code,
    clippy::unwrap_used,
    reason = "the library and the program each use some of these, in tests"
)]

use std::path::PathBuf;

use terrarium::{Filesystem, Memory, Real};

/// An empty filesystem in memory.
pub(crate) fn memory() -> Filesystem {
    Memory::new().into()
}

/// An empty directory called after `name` in the filesystem in memory `fs`.
pub(crate) fn temp(fs: &Filesystem, name: &str) -> PathBuf {
    let dir = PathBuf::from(if cfg!(windows) { r"C:\" } else { "/" }).join(name);
    let _ = fs.remove_dir_all(&dir);
    fs.create_dir_all(&dir).unwrap();
    dir
}

/// Runs `test` in an empty directory in memory, and in one of this machine's own filesystem:
/// for what rests on how that one locks files, or whether it ignores case.
pub(crate) fn on_each(name: &str, test: impl Fn(&Filesystem, PathBuf)) {
    let fs = memory();
    test(&fs, temp(&fs, name));
    let fs = Filesystem::from(Real::new());
    let dir = std::env::temp_dir().join(format!("trug-{name}-{}", std::process::id()));
    let _ = fs.remove_dir_all(&dir);
    fs.create_dir_all(&dir).unwrap();
    test(&fs, fs.canonicalize(&dir).unwrap());
    fs.remove_dir_all(&dir).unwrap();
}
