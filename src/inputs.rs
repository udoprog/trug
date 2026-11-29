//! What build steps read: the paths `trug serve` watches.

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

/// What one or more build steps read, as absolute paths.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inputs {
    /// Files read.
    pub files: BTreeSet<PathBuf>,
    /// Directories listed (names only), where a new or removed entry can change the result,
    /// such as each directory a Sass URL was resolved in.
    pub dirs: BTreeSet<PathBuf>,
    /// Paths where anything below them counts: copy-dir sources, packages with a build script,
    /// what a module observed and its grants' prefixes.
    pub trees: BTreeSet<PathBuf>,
}

impl Inputs {
    pub const fn new() -> Self {
        Self {
            files: BTreeSet::new(),
            dirs: BTreeSet::new(),
            trees: BTreeSet::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.dirs.is_empty() && self.trees.is_empty()
    }

    pub fn extend(&mut self, other: Inputs) {
        self.files.extend(other.files);
        self.dirs.extend(other.dirs);
        self.trees.extend(other.trees);
    }
}

/// `path` made absolute against the current directory and normalized; as it was when there is
/// no current directory.
pub(crate) fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).map_or_else(|_| path.to_owned(), |path| normalize(&path))
}

/// `path` with `.` dropped and `..` applied lexically, without touching the file system.
pub(crate) fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_lexically() {
        assert_eq!(normalize(Path::new("/a/./b/../c")), Path::new("/a/c"));
        assert_eq!(normalize(Path::new("a/../../b")), Path::new("../b"));
    }
}
