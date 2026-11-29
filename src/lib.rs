//! <img alt="trug" src="https://udoprog.github.io/trug/icon.svg" width="64" align="right">
//!
//! [<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
//! [<img alt="crates.io" src="https://img.shields.io/crates/v/trug.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug)
//! [<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug)
//!
//! trug builds Rust frontend apps for the browser. Point it at an `index.html`
//! and it compiles your crate to WebAssembly, runs wasm-bindgen, compiles your
//! Sass and writes a ready-to-serve `dist` with content-hashed files. `trug
//! serve` does the same, then rebuilds and reloads the page as you edit.
//!
//! The [manual](https://udoprog.github.io/trug/#/manual/) teaches it one task at a time and documents every flag,
//! key and directive. Homepage and installer: <https://udoprog.github.io/trug/>.
//!
//! If you have used [trunk](https://trunkrs.dev), trug will feel familiar:
//! moving over is three renames. What trug adds:
//!
//! - **Crates ship their own styles.** A component crate keeps its Sass next to
//!   its Rust code, and the app pulls it in with `@use "pkg:<crate>"`. trug
//!   finds the crates through `cargo metadata`, so styles follow your
//!   dependency graph and its versions, with no npm, no copied files and no
//!   resolver of its own. A stylesheet can be tied to a Cargo feature, so
//!   turning the feature off drops its CSS too.
//! - **A broken build never breaks your page.** Every build goes to a staging
//!   directory that replaces `dist` in one rename, and only if it succeeded.
//!   While serving, a failed build keeps the last good page up and shows
//!   cargo's diagnostics in an overlay on it. The page reloads only after a
//!   build that worked.
//! - **No toolchain to assemble.** trug is a single binary. Sass compiles
//!   in-process with [sasso](https://crates.io/crates/sasso), a pure-Rust
//!   compiler, so you need neither Node nor dart-sass. trug fetches
//!   wasm-bindgen at the exact version in your `Cargo.lock`, and wasm-opt for
//!   release builds, and caches them so later builds work offline.
//! - **A dev server for real apps.** It proxies HTTP and WebSocket routes to
//!   your backend, adds custom headers, falls back to `index.html` for SPA
//!   routes and serves under a public URL prefix.
//! - **Sandboxed build modules.** Wasm modules generate files into `dist`, such
//!   as an `install.sh` or a site's manual, seeing only the files you grant
//!   them.
//!
//! <br>
//!
//! ## Install
//!
//! Prebuilt binaries for Linux (x86_64) and macOS (aarch64) install into
//! `~/.local/bin` (override with `TRUG_INSTALL_DIR`; pin a release with
//! `TRUG_VERSION`):
//!
//! ```sh
//! curl -fsSL https://udoprog.github.io/trug/install.sh | sh
//! ```
//!
//! Or `cargo install trug`. Apps build for `wasm32-unknown-unknown`, so add
//! that target with `rustup target add wasm32-unknown-unknown`. See
//! [Installing](https://udoprog.github.io/trug/#/manual/installing).
//!
//! <br>
//!
//! ## Getting started
//!
//! Put an `index.html` beside your app's `Cargo.toml`. Its `<link data-trug>`
//! elements are directives that trug replaces with what it builds:
//!
//! ```html
//! <!doctype html>
//! <html>
//! <head>
//!   <meta charset="utf-8">
//!   <link data-trug rel="rust" href="Cargo.toml">
//!   <link data-trug rel="scss" href="style/app.scss">
//! </head>
//! <body></body>
//! </html>
//! ```
//!
//! ```sh
//! trug serve            # build, serve on 127.0.0.1:8080, rebuild on change
//! trug build --release  # optimized build into dist
//! ```
//!
//! An optional `Trug.toml` beside it configures the build, the dev server, its
//! proxies and modules. [A first app](https://udoprog.github.io/trug/#/manual/first-app) walks through it, and
//! [Building and releasing](https://udoprog.github.io/trug/#/manual/building-and-releasing) covers release builds,
//! public URLs and CI.
//!
//! <br>
//!
//! ## Sass from crates
//!
//! A crate that ships Sass says so in its `Cargo.toml`, and keeps its style
//! directory in the package's `include`:
//!
//! ```toml
//! [package.metadata.trug]
//! dir = "style"          # default; the style directory
//! entry = "_index.scss"  # default; inside dir
//! ```
//!
//! The app's Sass then loads it with a `pkg:` URL, and can ask which of the
//! crate's features this build enabled:
//!
//! ```scss
//! @use "pkg:sockel" as sockel;
//! @use "pkg:sockel/features" as f;
//!
//! @if f.enabled("table") {
//!   .table { ... }
//! }
//! ```
//!
//! See [Sass from crates](https://udoprog.github.io/trug/#/manual/sass-from-crates), and the
//! [`pkg:` reference](https://udoprog.github.io/trug/#/manual/reference/sass) for every URL form. The Sass half also
//! works on its own: `trug css` on the command line, or [`build_css`] from
//! Rust.
//!
//! <br>
//!
//! ## Moving from trunk
//!
//! Three renames, and only these; trug does not read the `data-trunk` forms:
//!
//! | trunk | trug |
//! | --- | --- |
//! | `Trunk.toml` | `Trug.toml` |
//! | `<link data-trunk rel="...">` | `<link data-trug rel="...">` |
//! | `<base data-trunk-public-url>` | `<base data-trug-public-url>` |
//!
//! [Moving from trunk](https://udoprog.github.io/trug/#/manual/from-trunk) lists how trug's output differs.
//!
//! <br>
//!
//! ## Reference
//!
//! - [Command line](https://udoprog.github.io/trug/#/manual/reference/cli): every command and flag.
//! - [Trug.toml](https://udoprog.github.io/trug/#/manual/reference/trug-toml): every table and key, with types and
//!   defaults.
//! - [index.html directives](https://udoprog.github.io/trug/#/manual/reference/directives): every `<link data-trug>`
//!   `rel` and its attributes.
//! - [Crate metadata](https://udoprog.github.io/trug/#/manual/reference/crate-metadata): `[package.metadata.trug]`.
//! - [The dev server](https://udoprog.github.io/trug/#/manual/reference/serve): routing, watching, reload and
//!   proxies.
//! - [Modules](https://udoprog.github.io/trug/#/manual/reference/modules): how modules are resolved, sandboxed, run
//!   and cached.
//! - [Build tools and the cache](https://udoprog.github.io/trug/#/manual/reference/tools) and
//!   [environment variables](https://udoprog.github.io/trug/#/manual/reference/environment).

#![doc(html_logo_url = "https://udoprog.github.io/trug/icon.svg")]
#![doc(html_favicon_url = "https://udoprog.github.io/trug/icon.svg")]

pub mod build;
pub mod config;
mod depinfo;
pub mod dist;
pub mod html;
pub mod importer;
pub mod inputs;
pub mod module;
pub mod modules;
pub mod packages;
pub mod proxy;
pub mod report;
pub mod serve;
mod stage;
mod stamp;
mod tools;
pub mod update;
pub mod watch;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;

pub use importer::PackageImporter;
pub use inputs::Inputs;
pub use packages::{Query, StylePackage};
pub use report::{Event, Reporter};
pub use sasso::OutputStyle;

#[derive(Debug)]
pub enum Error {
    Packages(packages::Error),
    Sass(sasso::Error),
    Io(PathBuf, io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Packages(error) => error.fmt(f),
            Error::Sass(error) => {
                let text = error.to_string();
                f.write_str(text.strip_prefix("Error: ").unwrap_or(&text))
            }
            Error::Io(path, error) => write!(f, "{}: {error}", path.display()),
        }
    }
}

impl std::error::Error for Error {}

impl From<packages::Error> for Error {
    fn from(error: packages::Error) -> Self {
        Error::Packages(error)
    }
}

/// Everything the CSS step needs: the cargo flags the app is built with, the
/// app's stylesheet, extra load paths and the output style.
#[derive(Clone, Debug)]
pub struct CssRequest {
    pub query: Query,
    pub entry: PathBuf,
    pub load_paths: Vec<PathBuf>,
    pub style: OutputStyle,
    /// Append an inline source map, with the sources embedded.
    pub source_map: bool,
    /// Gets Sass warnings and `@debug` output; silent by default.
    pub reporter: Reporter,
}

impl CssRequest {
    pub fn new(entry: impl Into<PathBuf>) -> Self {
        Self {
            query: Query::default(),
            entry: entry.into(),
            load_paths: Vec::new(),
            style: OutputStyle::Expanded,
            source_map: false,
            reporter: Reporter::default(),
        }
    }
}

/// Discovers the packages that ship styles and compiles the request's
/// stylesheet with them available as `pkg:` URLs.
pub fn build_css(request: &CssRequest) -> Result<String, Error> {
    let packages = request.query.packages()?;
    compile(
        &request.entry,
        packages,
        request.load_paths.clone(),
        request.style,
        request.source_map,
        &request.reporter,
    )
}

/// Compiles the stylesheet at `entry` with `packages` available as `pkg:` URLs; warnings and
/// `@debug` output go to `reporter`.
pub fn compile(
    entry: &Path,
    packages: Vec<StylePackage>,
    load_paths: Vec<PathBuf>,
    style: OutputStyle,
    source_map: bool,
    reporter: &Reporter,
) -> Result<String, Error> {
    let mut inputs = Inputs::new();
    compile_with_inputs(
        entry,
        Some(packages),
        load_paths,
        style,
        source_map,
        reporter,
        &mut inputs,
    )
}

/// [`compile`], adding to `inputs` what the compile read, the entry included, and the
/// directories it resolved URLs in. A failed compile still adds what it read before failing.
/// `packages` is `None` without a Cargo project, where `pkg:` URLs fail.
pub fn compile_with_inputs(
    entry: &Path,
    packages: Option<Vec<StylePackage>>,
    load_paths: Vec<PathBuf>,
    style: OutputStyle,
    source_map: bool,
    reporter: &Reporter,
    inputs: &mut Inputs,
) -> Result<String, Error> {
    let entry = std::path::absolute(entry).map_err(|e| Error::Io(entry.to_owned(), e))?;
    inputs.files.insert(inputs::normalize(&entry));
    let importer = match packages {
        Some(packages) => PackageImporter::new(packages, load_paths),
        None => PackageImporter::without_cargo(load_paths),
    };
    let result = compile_entry(&entry, &importer, style, source_map, reporter);
    inputs.extend(importer.inputs());
    result
}

fn compile_entry(
    entry: &Path,
    importer: &PackageImporter,
    style: OutputStyle,
    source_map: bool,
    reporter: &Reporter,
) -> Result<String, Error> {
    let source = std::fs::read_to_string(entry).map_err(|e| Error::Io(entry.to_owned(), e))?;
    let url = entry.to_string_lossy();
    let options = sasso::Options::new()
        .with_importer(importer)
        .with_url(&url)
        .with_style(style)
        .with_warn_handler(warn_handler(reporter.clone()));
    if !source_map {
        return sasso::compile(&source, &options).map_err(Error::Sass);
    }
    let options = options.with_source_map_include_sources(true);
    let result = sasso::compile_with_source_map(&source, &options).map_err(Error::Sass)?;
    let map = base64::engine::general_purpose::STANDARD.encode(result.source_map.to_json());
    let mut css = result.css;
    if !css.is_empty() && !css.ends_with('\n') {
        css.push('\n');
    }
    css.push_str(&format!(
        "/*# sourceMappingURL=data:application/json;charset=utf-8;base64,{map} */\n"
    ));
    Ok(css)
}

fn warn_handler(reporter: Reporter) -> sasso::WarnHandler {
    std::rc::Rc::new(move |event: &sasso::WarnEvent<'_>| {
        let text = event.formatted.trim_end();
        reporter.emit(&match event.kind {
            sasso::WarnKind::Warn => Event::Warning(text),
            sasso::WarnKind::Debug => Event::Debug(text),
        });
    })
}

/// Writes `contents` to `path` through a temporary file beside it, so a reader
/// never sees a partial file and a failed write leaves the old one.
pub fn write_atomic(path: &Path, contents: &str) -> Result<(), Error> {
    let io = |e| Error::Io(path.to_owned(), e);
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(io)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".trug-{}", std::process::id()));
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, contents).map_err(|e| Error::Io(tmp.clone(), e))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io(e)
    })
}
