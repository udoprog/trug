//! `Trug.toml`: what to build and where it goes.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const FILE_NAME: &str = "Trug.toml";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub build: Build,
    #[serde(default)]
    pub serve: Serve,
    #[serde(default)]
    pub watch: Watch,
    #[serde(default)]
    pub hooks: Vec<Hook>,
    #[serde(default)]
    pub proxy: Vec<Proxy>,
    /// `[[module]]`: wasm modules whose output goes into dist.
    #[serde(default, rename = "module")]
    pub modules: Vec<Module>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Build {
    /// The index.html to build, relative to `Trug.toml`.
    pub target: Option<PathBuf>,
    /// The output directory, relative to `Trug.toml`; `dist` beside the target by default.
    pub dist: Option<PathBuf>,
    /// Run `wasm-opt -Oz` on `--release` builds; true by default.
    pub wasm_opt: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Serve {
    /// Addresses to listen on; `127.0.0.1` by default.
    pub addresses: Option<Vec<String>>,
    pub port: Option<u16>,
    /// Headers added to every response.
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Watch {
    /// Paths to watch, relative to `Trug.toml`; its directory by default.
    pub watch: Option<Vec<PathBuf>>,
    /// Glob patterns, relative to `Trug.toml`, of paths whose changes are ignored.
    #[serde(default)]
    pub ignore: Vec<String>,
    /// Quiet time before a rebuild starts, in milliseconds; 200 by default.
    pub debounce_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proxy {
    /// Backend URL; its path is the mount prefix unless `rewrite` is set.
    pub backend: String,
    /// Path prefix served by trug that is replaced by the backend's path.
    pub rewrite: Option<String>,
    /// Hand backend redirects to the client instead of following them.
    #[serde(default)]
    pub no_redirect: bool,
    /// Proxy WebSocket connections; `backend` is then a `ws://` URL.
    #[serde(default)]
    pub ws: bool,
    /// Rewrite a request's `Origin` header to the backend's origin.
    #[serde(default)]
    pub change_origin: bool,
}

/// A `[[module]]` entry; see `docs/wasm-modules.md` §4.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Module {
    /// The module crate's package name.
    pub package: String,
    /// A cargo version requirement, resolved against crates.io.
    pub version: Option<String>,
    /// The module crate's directory, relative to `Trug.toml`.
    pub path: Option<PathBuf>,
    #[serde(default)]
    pub build: ModuleBuild,
    /// The output directory inside dist; `.` by default.
    pub dir: Option<PathBuf>,
    /// The directory the module's guest paths and read grants are relative
    /// to, itself relative to `Trug.toml`'s directory; `.` by default.
    pub root: Option<PathBuf>,
    /// Read grants: globs relative to `root`.
    #[serde(default)]
    pub read: Vec<String>,
    /// Environment variables the module may read.
    #[serde(default)]
    pub env: Vec<String>,
    #[serde(default)]
    pub limits: ModuleLimits,
    /// Passed to the module as JSON, unread by trug.
    #[serde(default)]
    pub config: toml::Table,
}

/// Where a module's wasm comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleBuild {
    /// The package's prebuilt wasm when it is from a registry or git, else built from source.
    #[default]
    Auto,
    Source,
    Prebuilt,
}

/// Overrides of a module's default run limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleLimits {
    pub fuel: Option<u64>,
    pub memory: Option<usize>,
    pub read_bytes: Option<u64>,
    pub write_bytes: Option<u64>,
    pub write_files: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    PreBuild,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub stage: Stage,
    pub command: String,
    #[serde(default)]
    pub command_arguments: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    Io(PathBuf, std::io::Error),
    Parse(PathBuf, toml::de::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Error::Parse(path, error) => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for Error {}

impl Config {
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    pub fn load(path: &Path) -> Result<Self, Error> {
        let text = std::fs::read_to_string(path).map_err(|e| Error::Io(path.to_owned(), e))?;
        Self::parse(&text).map_err(|e| Error::Parse(path.to_owned(), e))
    }
}

/// The paths a build works with, all absolute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// Hooks run here.
    pub root: PathBuf,
    pub target: PathBuf,
    pub dist: PathBuf,
}

impl Config {
    pub fn paths(&self, root: &Path) -> Paths {
        let target = root.join(
            self.build
                .target
                .as_deref()
                .unwrap_or(Path::new("index.html")),
        );
        let dist = match &self.build.dist {
            Some(dist) => root.join(dist),
            None => target.parent().unwrap_or(root).join("dist"),
        };
        Paths {
            root: root.to_owned(),
            target,
            dist,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_build_and_hooks() {
        let config = Config::parse(
            r#"
[build]
target = "web/index.html"
dist = "out"

[[hooks]]
stage = "pre_build"
command = "cargo"
command_arguments = ["run", "-p", "tools"]

[[hooks]]
stage = "pre_build"
command = "true"
"#,
        )
        .unwrap();
        assert_eq!(
            config.build.target.as_deref(),
            Some(Path::new("web/index.html"))
        );
        assert_eq!(config.hooks.len(), 2);
        assert_eq!(config.hooks[0].command_arguments, ["run", "-p", "tools"]);
        assert!(config.hooks[1].command_arguments.is_empty());
        let paths = config.paths(Path::new("/app"));
        assert_eq!(paths.target, Path::new("/app/web/index.html"));
        assert_eq!(paths.dist, Path::new("/app/out"));
    }

    #[test]
    fn defaults_dist_beside_target() {
        let paths = Config::default().paths(Path::new("/app"));
        assert_eq!(paths.target, Path::new("/app/index.html"));
        assert_eq!(paths.dist, Path::new("/app/dist"));
        let config = Config::parse("[build]\ntarget = \"w/index.html\"").unwrap();
        assert_eq!(
            config.paths(Path::new("/app")).dist,
            Path::new("/app/w/dist")
        );
    }

    #[test]
    fn parses_wasm_opt() {
        assert_eq!(Config::default().build.wasm_opt, None);
        let config = Config::parse("[build]\nwasm_opt = false").unwrap();
        assert_eq!(config.build.wasm_opt, Some(false));
        assert!(Config::parse("[build]\nwasm_opt = \"no\"").is_err());
    }

    #[test]
    fn parses_modules() {
        let config = Config::parse(
            r#"
[[module]]
package = "reinstallme-trug"
version = "0.1"
read = ["Cargo.toml", "docs/**/*.md"]
env = ["HOME"]
limits = { fuel = 10, write_files = 2 }
config = { platforms = ["x86_64-linux"], windows = "zip" }

[[module]]
package = "local"
path = "../local"
build = "source"
dir = "gen"
root = ".."
"#,
        )
        .unwrap();
        let [first, second] = config.modules.as_slice() else {
            panic!("two modules");
        };
        assert_eq!(first.package, "reinstallme-trug");
        assert_eq!(first.version.as_deref(), Some("0.1"));
        assert_eq!(first.build, ModuleBuild::Auto);
        assert_eq!(first.read, ["Cargo.toml", "docs/**/*.md"]);
        assert_eq!(first.limits.fuel, Some(10));
        assert_eq!(first.limits.memory, None);
        assert_eq!(first.config["windows"].as_str(), Some("zip"));
        assert_eq!(second.path.as_deref(), Some(Path::new("../local")));
        assert_eq!(second.build, ModuleBuild::Source);
        assert_eq!(second.dir.as_deref(), Some(Path::new("gen")));
        assert_eq!(first.root, None);
        assert_eq!(second.root.as_deref(), Some(Path::new("..")));
        assert!(second.config.is_empty());
        assert!(Config::parse("[[module]]\npackage = \"a\"\nbuild = \"never\"").is_err());
        assert!(Config::parse("[[module]]\npackage = \"a\"\ninputs = []").is_err());
        assert!(Config::parse("[[module]]\npackage = \"a\"\nlimits = { time = 1 }").is_err());
    }

    #[test]
    fn rejects_unknown_keys_and_stages() {
        assert!(Config::parse("[serve]\nspeed = 1").is_err());
        assert!(Config::parse("[build]\nminify = true").is_err());
        assert!(Config::parse("[[hooks]]\nstage = \"post_build\"\ncommand = \"x\"").is_err());
    }
}
