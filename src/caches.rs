//! What trug keeps under the cargo target directory: `<target>/trug/<name>`.

use std::path::{Path, PathBuf};

/// wasm-bindgen's and wasm-opt's output: see [`crate::bindgen`].
pub(crate) const BINDGEN: &str = "bindgen";
/// What modules hand the app's build.
pub(crate) const INCLUDE: &str = "include";
/// The modules' workspace: see [`crate::modules::Workspace`].
pub(crate) const MODULES: &str = "modules";

/// Every one of them, which dist may not be in: see [`crate::dist::check_caches`].
pub(crate) const ALL: [&str; 3] = [BINDGEN, INCLUDE, MODULES];

/// Where they all are.
pub(crate) fn root(target: &Path) -> PathBuf {
    target.join("trug")
}

pub(crate) fn dir(target: &Path, name: &str) -> PathBuf {
    root(target).join(name)
}
