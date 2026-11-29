//! [<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
//! [<img alt="crates.io" src="https://img.shields.io/crates/v/trug-include.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-include)
//! [<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--include-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-include)
//! [<img alt="build status" src="https://img.shields.io/github/actions/workflow/status/udoprog/trug/ci.yml?branch=main&style=for-the-badge" height="20">](https://github.com/udoprog/trug/actions?query=branch%3Amain)
//!
//! Compile files that [trug] build modules include into an app.
//!
//! A module adds files to its *include set* with `Context::include` (module ABI
//! 1.1). trug writes the set to `<target>/trug/include/` before it runs cargo,
//! and passes that directory to the build as `TRUG_INCLUDE_DIR`. From the app's
//! `build.rs`, [`include`] copies one file from there into `OUT_DIR`, where the
//! app compiles it in:
//!
//! ```toml
//! [build-dependencies]
//! trug-include = "0.1"
//! ```
//!
//! ```rust,no_run
//! // build.rs
//! fn main() -> Result<(), trug_include::Error> {
//!     trug_include::include("manual.json", b"{}")?;
//!     Ok(())
//! }
//! ```
//!
//! ```rust,ignore
//! // src/lib.rs
//! static MANUAL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/manual.json"));
//! ```
//!
//! [`include`] tells cargo to rerun the build script when `TRUG_INCLUDE_DIR`
//! or the included file changes, so `trug build` and `trug serve` rebuild the
//! app when a module includes something new. Printing a `rerun-if` line also
//! turns off cargo's default of rerunning the script on any change in the
//! package; a build script that relies on that prints its own
//! `cargo::rerun-if-changed` lines.
//!
//! Outside trug (`cargo build`, `cargo test`, clippy, rust-analyzer)
//! `TRUG_INCLUDE_DIR` is unset. [`include`] then writes the `fallback` you give
//! and prints a `cargo::warning`, so those builds still compile. When it is set
//! but holds no such file, no module included it, and [`include`] fails with
//! an error that says so.
//!
//! [trug]: https://crates.io/crates/trug
//!

#![deny(missing_docs)]

use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

/// The environment variable trug names the include dir with.
pub const INCLUDE_DIR: &str = "TRUG_INCLUDE_DIR";

/// Why [`include`] failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The path is not relative, `/`-separated and without `..`.
    InvalidPath(String),
    /// `OUT_DIR` is unset: [`include`] runs only from a build script.
    NoOutDir,
    /// trug passed an include dir that does not hold the file: no module included it.
    Missing {
        /// The path asked for.
        path: String,
        /// The include dir.
        dir: PathBuf,
    },
    /// Reading or writing a file failed.
    Io(PathBuf, io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidPath(path) => write!(
                f,
                "invalid include path {path:?}: must be relative and `/`-separated, without `..`"
            ),
            Error::NoOutDir => f.write_str("OUT_DIR is not set; call trug_include from build.rs"),
            Error::Missing { path, dir } => write!(
                f,
                "no module included {path:?} (looked in {}); check the [[module]] entries in Trug.toml",
                dir.display()
            ),
            Error::Io(path, error) => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(_, error) => Some(error),
            _ => None,
        }
    }
}

/// Copies `path` from trug's include dir to `$OUT_DIR/<path>` and returns where it went, or
/// writes `fallback` there when the build does not run under trug. Prints the `cargo::`
/// lines that rerun the build script when either changes. See the [crate docs](crate).
pub fn include(path: &str, fallback: &[u8]) -> Result<PathBuf, Error> {
    let out_dir = std::env::var_os("OUT_DIR").ok_or(Error::NoOutDir)?;
    let include_dir = std::env::var_os(INCLUDE_DIR);
    include_with(
        include_dir.as_deref(),
        Path::new(&out_dir),
        path,
        fallback,
        &mut io::stdout().lock(),
    )
}

/// [`include`] with the environment and cargo's stdout given.
fn include_with(
    include_dir: Option<&OsStr>,
    out_dir: &Path,
    path: &str,
    fallback: &[u8],
    cargo: &mut impl Write,
) -> Result<PathBuf, Error> {
    let rel = relative(path).ok_or_else(|| Error::InvalidPath(path.to_owned()))?;
    let to = out_dir.join(&rel);
    let stdout = |e| Error::Io(PathBuf::from("<stdout>"), e);
    writeln!(cargo, "cargo::rerun-if-env-changed={INCLUDE_DIR}").map_err(stdout)?;
    let bytes = match include_dir.filter(|dir| !dir.is_empty()) {
        Some(dir) => {
            let dir = Path::new(dir);
            let from = dir.join(&rel);
            writeln!(cargo, "cargo::rerun-if-changed={}", from.display()).map_err(stdout)?;
            match std::fs::read(&from) {
                Ok(bytes) => bytes,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Err(Error::Missing {
                        path: path.to_owned(),
                        dir: dir.to_owned(),
                    });
                }
                Err(e) => return Err(Error::Io(from, e)),
            }
        }
        None => {
            writeln!(
                cargo,
                "cargo::warning={INCLUDE_DIR} is not set, so this is not a trug build; \
                 {path} is a fallback"
            )
            .map_err(stdout)?;
            fallback.to_vec()
        }
    };
    // An unchanged file keeps its modification time, so what compiles it in is not rebuilt.
    if std::fs::read(&to).is_ok_and(|old| old == bytes) {
        return Ok(to);
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::Io(parent.to_owned(), e))?;
    }
    std::fs::write(&to, &bytes).map_err(|e| Error::Io(to.clone(), e))?;
    Ok(to)
}

/// `path` as a relative path of normal components.
fn relative(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.starts_with('/') || path.contains(['\\', '\0', ':']) {
        return None;
    }
    let rel = Path::new(path);
    rel.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| rel.to_owned())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trug-include-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn copies_from_the_include_dir() {
        let root = temp("copy");
        let include = root.join("include");
        std::fs::create_dir_all(include.join("a")).unwrap();
        std::fs::write(include.join("a/m.json"), "real").unwrap();
        let out = root.join("out");
        let mut cargo = Vec::new();
        let to = include_with(
            Some(include.as_os_str()),
            &out,
            "a/m.json",
            b"{}",
            &mut cargo,
        )
        .unwrap();
        assert_eq!(to, out.join("a/m.json"));
        assert_eq!(std::fs::read(&to).unwrap(), b"real");
        let cargo = String::from_utf8(cargo).unwrap();
        assert_eq!(
            cargo,
            format!(
                "cargo::rerun-if-env-changed=TRUG_INCLUDE_DIR\ncargo::rerun-if-changed={}\n",
                include.join("a/m.json").display()
            )
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unset_writes_the_fallback_and_warns() {
        let root = temp("fallback");
        let mut cargo = Vec::new();
        let to = include_with(None, &root, "m.json", b"{}", &mut cargo).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"{}");
        let cargo = String::from_utf8(cargo).unwrap();
        assert!(cargo.starts_with("cargo::rerun-if-env-changed=TRUG_INCLUDE_DIR\n"));
        assert!(
            cargo.contains("cargo::warning=TRUG_INCLUDE_DIR is not set"),
            "{cargo}"
        );
        assert!(!cargo.contains("rerun-if-changed="), "{cargo}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_and_invalid() {
        let root = temp("missing");
        let error = include_with(
            Some(root.as_os_str()),
            &root,
            "m.json",
            b"",
            &mut Vec::new(),
        )
        .unwrap_err();
        assert!(matches!(error, Error::Missing { .. }), "{error}");
        assert!(
            error
                .to_string()
                .starts_with("no module included \"m.json\"")
        );
        for bad in ["", "/m", "../m", "a/../m", "a\\m", "./m"] {
            let error = include_with(None, &root, bad, b"", &mut Vec::new()).unwrap_err();
            assert!(matches!(error, Error::InvalidPath(_)), "{bad}: {error}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unchanged_files_keep_their_time() {
        let root = temp("unchanged");
        let first = include_with(None, &root, "m.json", b"{}", &mut Vec::new()).unwrap();
        let before = std::fs::metadata(&first).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        include_with(None, &root, "m.json", b"{}", &mut Vec::new()).unwrap();
        assert_eq!(
            std::fs::metadata(&first).unwrap().modified().unwrap(),
            before
        );
        include_with(None, &root, "m.json", b"[]", &mut Vec::new()).unwrap();
        assert_eq!(std::fs::read(&first).unwrap(), b"[]");
        let _ = std::fs::remove_dir_all(&root);
    }
}
