//! What build steps read: the paths `trug serve` watches.

use terrarium_core::Filesystem;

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
    /// Paths where anything below them counts: copy-dir sources, what cargo lists of a path
    /// package with a build script, what a module observed and its grants' prefixes.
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

    /// Adds the files of the cargo package in `dir` that a change to can rerun its build
    /// script, as cargo lists them: everything below `dir` but its `target`, the paths under
    /// `skip` (cargo's target directory), `.git`, what git's ignore files ignore and nested
    /// packages (directories with their own `Cargo.toml`). A directory none of that prunes is
    /// one tree; the rest is listed down to what is pruned, so build output, worktrees and
    /// other ignored paths inside a path dependency are neither watched nor stamped. A new
    /// entry beside a pruned one counts from the next build, which lists the package again.
    pub fn add_package(&mut self, fs: &Filesystem, dir: &Path, skip: &[&Path]) {
        let git = crate::watch::GitIgnore::new(fs.clone());
        let target = dir.join("target");
        let pruned = |path: &Path, is_dir: bool| {
            path == target
                || skip.contains(&path)
                || path.file_name().is_some_and(|n| n == ".git")
                || (is_dir && fs.is_file(path.join("Cargo.toml")))
                || git.is_ignored(path)
        };
        if package_entries(fs, dir, &pruned, self) {
            self.trees.insert(dir.to_owned());
        }
    }
}

/// Adds what of `dir` `pruned` leaves to `inputs`; when it prunes nothing, adds nothing and
/// returns true, so the caller takes `dir` whole.
fn package_entries(
    fs: &Filesystem,
    dir: &Path,
    pruned: &impl Fn(&Path, bool) -> bool,
    inputs: &mut Inputs,
) -> bool {
    let Ok(entries) = fs.read_dir(dir) else {
        return true;
    };
    let mut kept = Inputs::new();
    let mut whole = true;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if pruned(&path, is_dir) {
            whole = false;
        } else if !is_dir {
            kept.files.insert(path);
        } else if package_entries(fs, &path, pruned, &mut kept) {
            kept.trees.insert(path);
        } else {
            whole = false;
        }
    }
    if !whole {
        inputs.extend(kept);
    }
    whole
}

/// `path` made absolute against the current directory and normalized; as it was when there is
/// no current directory.
pub(crate) fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).map_or_else(|_| path.to_owned(), |path| normalize(&path))
}

/// `path` with `.` dropped and `..` applied lexically, without touching the file system.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                // The root is its own parent.
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_leaves_out_build_output_ignored_paths_and_nested_packages() {
        let fs = &crate::testing::memory();
        let dir = crate::testing::temp(fs, "inputs-package");
        let write = |path: &str| {
            let path = dir.join(path);
            fs.create_dir_all(path.parent().unwrap()).unwrap();
            fs.write(path, "").unwrap();
        };
        for path in [
            ".git/HEAD",
            ".git/info/exclude",
            ".gitignore",
            "Cargo.toml",
            "build.rs",
            "src/lib.rs",
            "src/a/b.rs",
            "target/debug/out",
            "build/out",
            "style/main.scss",
            "style/gen.css",
            ".kanban/board.toml",
            ".kanban/slots/slot-1/target/debug/out",
            "crates/inner/Cargo.toml",
            "crates/inner/src/lib.rs",
            "crates/README.md",
        ] {
            write(path);
        }
        fs.write(dir.join(".gitignore"), "/build\nstyle/gen.css\n")
            .unwrap();
        fs.write(dir.join(".git/info/exclude"), "/.kanban/slots/\n")
            .unwrap();
        let mut inputs = Inputs::new();
        inputs.add_package(fs, &dir, &[&dir.join("build")]);
        let set = |list: &[&str]| list.iter().map(|p| dir.join(p)).collect::<BTreeSet<_>>();
        assert_eq!(
            inputs.files,
            set(&[
                ".gitignore",
                "Cargo.toml",
                "build.rs",
                "crates/README.md",
                "style/main.scss",
                ".kanban/board.toml",
            ])
        );
        assert_eq!(inputs.trees, set(&["src"]));
        assert!(inputs.dirs.is_empty());

        // Nothing pruned: the package is one tree.
        let mut whole = Inputs::new();
        whole.add_package(fs, &dir.join("src"), &[]);
        assert_eq!(whole.trees, set(&["src"]));
        assert!(whole.files.is_empty());
    }

    #[test]
    fn normalizes_lexically() {
        assert_eq!(normalize(Path::new("/a/./b/../c")), Path::new("/a/c"));
        assert_eq!(normalize(Path::new("a/../../b")), Path::new("../b"));
        assert_eq!(normalize(Path::new("../../b")), Path::new("../../b"));
        assert_eq!(normalize(Path::new("/../b")), Path::new("/b"));
    }
}
