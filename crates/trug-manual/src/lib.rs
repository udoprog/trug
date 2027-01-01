//! [<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
//! [<img alt="crates.io" src="https://img.shields.io/crates/v/trug-manual.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-manual)
//! [<img alt="site" src="https://img.shields.io/badge/site-trug--manual-e78ac3?style=for-the-badge" height="20">](https://udoprog.github.io/trug/)
//! [<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--manual-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-manual)
//!
//! Turn a directory of markdown into a site's manual.
//!
//! `trug-manual` is a [trug](https://crates.io/crates/trug) build module. It
//! reads a manual written for GitHub, a `README.md` contents page and the
//! chapters it links to, and renders every page to HTML and the navigation
//! from the contents. The app compiles the result in, with nothing to decode at
//! startup, or fetches it as JSON, and renders it however it likes.
//!
//! - **Reads as it does on GitHub.** Links between pages become site routes,
//!   headings get GitHub's anchors, and links to the rest of the repository go
//!   to its blob URL, so the same markdown works in both places.
//! - **Ships its images.** A file an image embeds is copied into the site at
//!   its path in the repository and sized from its header, so the page doesn't
//!   shift as it loads.
//! - **Highlighted code.** Fenced blocks are marked up at build time, with colours
//!   in Sass the crate ships, so the page needs no script for it.
//! - **Checked.** A link to a page that doesn't exist, to a heading a page
//!   doesn't have, or an image that can't be read, fails the build and names
//!   the page and the link.
//! - **One schema.** The module and the app share the [`Manual`] types.
//!
//! <br>
//!
//! ## The module
//!
//! In `Trug.toml`, for a site in a subdirectory of the repository it
//! documents:
//!
//! ```toml
//! [[module]]
//! package = "trug-manual"
//! version = "0.4"
//! root = ".."
//! read = ["manual/**/*.md", "images/**"]
//! config = { source = "manual" }
//! ```
//!
//! `root` is the repository, so that paths in the manual are paths in it and
//! the default `blob` URL is right. `read` grants the manual's markdown and
//! every file its images embed; an image outside it fails the build and names
//! the grant to add. `source` is the manual's directory under `root`.
//!
//! | key | default | |
//! |---|---|---|
//! | `source` | `"manual"` | the manual's directory, relative to the module's root |
//! | `route` | `"#/manual/"` | the prefix of every page's route |
//! | `blob` | `<repository>/blob/HEAD/` | the URL of the module's root; links leaving the manual are made relative to it. The default takes the app package's `repository`; without either, such links fail the build |
//! | `deliver` | `"include"` | `"include"` hands the manual to the app's build as Rust to compile in; `"dist"` writes it to `dist` as JSON to fetch |
//! | `out` | `"manual.rs"`, `"manual.json"` with `dist` | the file's path in the include set or in `dist` |
//! | `more` | `"More pages"` | the title of the navigation group holding pages the contents don't reach |
//! | `highlight` | `true` | marks up [code blocks](#code-blocks) in a known language |
//!
//! A key not in the table fails the build, so a misspelt one is not ignored.
//!
//! `source/README.md` is the contents page. Each of its second-level headings
//! starts a navigation group of the pages it links to. A page another listed
//! page links to goes under it, so a reference split into
//! `reference/config.md` and `reference/config/*.md` nests by itself. Any
//! page still unplaced goes into the `more` group. A `README.md` is its
//! directory's page: `reference/README.md` has the route `reference/`.
//!
//! An image, `![WSL](../images/wsl.png)`, is resolved from its page like a
//! link. The file is written to `dist` at its path relative to the module's
//! root (`images/wsl.png`), once however many pages embed it, and the `<img>`
//! gets that site-relative `src`. An image that is missing, ungranted or
//! outside the root fails the build. PNG, GIF, JPEG, WebP and SVG images also
//! get `width` and `height` from their header; other formats go without.
//! Images with a URL scheme are left alone, and a plain link to an image goes
//! to its blob URL like any other file.
//!
//! A path with a leading `/`, in a link or an image, starts at the module's root, as
//! it starts at the repository on GitHub. Footnotes link to their note on the page,
//! at the anchor `fn:1` and so on, which no heading has.
//!
//! Raw HTML in a page is passed through as it is. A relative `href` or `src` in it
//! is not checked, rewritten or shipped, so the build warns, naming the page. Use
//! a markdown link or image instead.
//!
//! <br>
//!
//! ## Code blocks
//!
//! A fenced block whose language is known, such as `rust`, `toml` or `sh`, is
//! highlighted at build time. The language is the block's first word, up to a
//! comma, so `rust,no_run` is Rust. A block without a language or with an unknown
//! one stays plain, a `fences` template wins, and `highlight = false` turns it
//! off.
//!
//! Each token is a `<span>` with one of these classes, and each class has its
//! colour from a custom property:
//!
//! | class | property |
//! |---|---|
//! | `trug-code-keyword` | `--code-keyword` |
//! | `trug-code-name` | `--code-name` |
//! | `trug-code-member` | `--code-member` |
//! | `trug-code-type` | `--code-type` |
//! | `trug-code-function` | `--code-function` |
//! | `trug-code-number` | `--code-number` |
//! | `trug-code-string` | `--code-string` |
//! | `trug-code-comment` | `--code-comment` |
//! | `trug-code-operator` | `--code-operator` |
//! | `trug-code-punctuation` | `--code-punctuation` |
//!
//! The crate ships the rules as Sass. An app that depends on it loads them in its
//! stylesheet:
//!
//! ```scss
//! @use "pkg:trug-manual" as *;
//! ```
//!
//! They set only the colours; the block itself is the app's to style. A property
//! that is not set has a default mixed toward the block's text colour, so it reads
//! on a light or a dark ground. Without the stylesheet the code looks plain.
//!
//! sockel's code editor uses the same properties, so an app that sets them for one
//! has them in the manual too. Its values follow the page's text colour; where the
//! manual's blocks have a ground of their own, set the properties for that ground,
//! or to `initial` for the defaults.
//!
//! <br>
//!
//! ## Pages with headers
//!
//! An app's built-in help often keeps its pages as files that start with
//! their own `key: value` lines, up to the first blank line, with no contents
//! page:
//!
//! ```text
//! id: mixer
//! title: The mixer
//! kind: reference
//!
//! The mixer has a strip for each input. See [concepts](concepts).
//! ```
//!
//! `header` reads such pages as they are:
//!
//! ```toml
//! [[module]]
//! package = "trug-manual"
//! version = "0.4"
//! root = ".."
//! read = ["app/help/**", "app/icons/**"]
//!
//! [module.config]
//! source = "app/help"
//! header = { group = "kind" }
//! groups = [
//!     { value = "tutorial", title = "Getting started" },
//!     { value = "reference", title = "Reference" },
//! ]
//! fences = { demo = { html = "<aside data-demo=\"{name}\">Try it in the app.</aside>" } }
//! schemes = { icon = { html = "<span role=\"img\" aria-label=\"{alt}\">{file}</span>", file = "app/icons/{name}.svg" } }
//! ```
//!
//! | key | default | |
//! |---|---|---|
//! | `header.route` | `"id"` | the field holding the page's route, which every page must have |
//! | `header.title` | `"title"` | the field holding its title, else its first top-level heading |
//! | `header.group` | none | the field naming its navigation group |
//! | `groups` | each value in the order pages have it | the navigation's groups: their `value` and `title`, in order. A value not listed fails the build |
//! | `fences` | none | the HTML put in place of a fenced block, by its language |
//! | `schemes` | none | the HTML put in place of an image, by the scheme of its URL |
//!
//! Every other field is left for the app. The header is not part of the
//! page's HTML, and there is no `README.md` contents page: the navigation has
//! a group for each value of the group field, with its pages in the order of
//! their paths, so `00-intro.md`, `10-mixer.md` keeps the app's order. Pages
//! without one go last, under `more`. A page whose first top-level heading is
//! not its title has `heading` off.
//!
//! A link may name a page by its route, `[concepts](concepts#flow)`, as well
//! as by its file. A link that is neither, with no `/` or `.` in it, is taken
//! for a misspelt route and fails the build.
//!
//! A `fences` or `schemes` entry is a template. Its `html` replaces the
//! block or the image, where `{name}` is the block's text, or the URL after
//! its scheme (`check` in `![Save](icon:check)`), `{alt}` the image's text,
//! both escaped, and `{file}` the contents of `file` below the module's root,
//! with `{name}` in its path. A name with characters other than letters,
//! digits, `-`, `_` and `.` can't name a file, and a missing file fails the
//! build. These two work with or without `header`.
//!
//! <br>
//!
//! ## The app
//!
//! By default the module includes the manual in the app's build (module ABI
//! 1.1) as `manual.rs`, Rust statics built from literals, so the manual is
//! there on the first render with no request and no decoder in the wasm. The
//! app's `build.rs` picks it up with
//! [trug-include](https://docs.rs/trug-include):
//!
//! ```toml
//! [dependencies]
//! trug-manual = { version = "0.4", default-features = false }
//!
//! [build-dependencies]
//! trug-include = "0.2"
//! ```
//!
//! ```rust,no_run
//! // build.rs
//! fn main() -> Result<(), trug_include::Error> {
//!     trug_include::include("manual.rs", b"")?;
//!     Ok(())
//! }
//! ```
//!
//! [`include!`] then gives the manual as a `&'static Manual`, built on first
//! use:
//!
//! ```rust,ignore
//! let manual: &'static trug_manual::Manual = trug_manual::include!();
//! ```
//!
//! An empty file, as the fallback above writes under plain `cargo test` or
//! clippy, is an empty manual.
//!
//! With `deliver = "dist"`, the `client` feature's `trug_manual::fetch(url)`
//! requests and decodes `manual.json` in the browser instead:
//!
//! ```toml
//! trug-manual = { version = "0.4", default-features = false, features = ["client"] }
//! ```
//!
//! Elsewhere, [`Manual::from_json`] decodes it, with the `json` feature
//! (which `client` turns on):
//!
//! ```
//! # #[cfg(not(feature = "json"))]
//! # fn main() {}
//! # #[cfg(feature = "json")]
//! # fn main() -> Result<(), trug_manual::Error> {
//! # let json = r##"{"prefix":"#/manual/","pages":[{"route":"installing","path":"installing.md","title":"Installing","heading":true,"html":"<h1>Installing</h1>","blob":null}],"navigation":[]}"##;
//! let manual = trug_manual::Manual::from_json(json)?;
//!
//! if let Some(page) = manual.page("installing") {
//!     assert_eq!(manual.href(&page.route), "#/manual/installing");
//! }
//! # Ok(()) }
//! ```
//!
//! The default `module` feature exports the module's wasm entry points, so an
//! app turns default features off. With them off and no other features, the
//! crate has no dependencies.
//!
//! <br>
//!
//! ## With sockel
//!
//! The `sockel` feature makes a [`Manual`] a manual for the `Manual` component of
//! [sockel](https://udoprog.github.io/sockel/), by implementing sockel-core's
//! `ManualSource`. With [sockel-yew023](https://docs.rs/sockel-yew023), turn on
//! `yew023` as well, and the included manual goes straight into the component:
//!
//! ```toml
//! trug-manual = { version = "0.4", default-features = false, features = ["sockel", "yew023"] }
//! ```
//!
//! ```rust,ignore
//! html! { <sockel_yew023::Manual manual={trug_manual::include!()} {route} /> }
//! ```
//!
//! The `manual` prop also takes an owned `Manual`, such as one from
//! `fetch`, an `Arc<Manual>`, or an `Option` of an `Arc` or a `&'static` one
//! for a manual still loading.
//!
//! [sockel-leptos08](https://docs.rs/sockel-leptos08) needs the `sockel` feature
//! alone, and takes the same manuals as a `ManualRef`:
//!
//! ```rust,ignore
//! let manual = sockel_leptos08::ManualRef::from(trug_manual::include!());
//! view! { <sockel_leptos08::Manual manual=manual route=route /> }
//! ```

use std::fmt;

#[cfg(feature = "json")]
use musli::{Decode, Encode};

#[doc(hidden)]
#[path = "include.rs"]
pub mod __include;

#[cfg(feature = "module")]
mod module;
#[cfg(feature = "module")]
mod render;

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
pub use self::client::fetch;

#[cfg(feature = "sockel")]
mod sockel;

/// The manual the module included in the app's build, as a `&'static`
/// [`Manual`] built on first use. `include!()` reads `manual.rs`, and
/// `include!("path")` another `out`; the app's `build.rs` must copy the file
/// into `OUT_DIR` with `trug_include::include` (see the [crate docs](crate)).
///
/// The file is Rust the module generates, so nothing is decoded at runtime. An
/// empty file is an empty manual.
#[macro_export]
macro_rules! include {
    () => {
        $crate::include!("manual.rs")
    };
    ($path:literal) => {
        $crate::__include_file!(::core::concat!(::core::env!("OUT_DIR"), "/", $path))
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __include_file {
    ($($file:tt)*) => {{
        mod __trug_manual {
            // The file's `MANUAL` shadows the empty one; an empty file keeps it.
            #[allow(unused_imports)]
            pub(super) use $crate::__include::*;
            ::core::include!($($file)*);
        }
        static MANUAL: ::std::sync::OnceLock<$crate::Manual> = ::std::sync::OnceLock::new();
        MANUAL.get_or_init(|| $crate::__include::manual(&__trug_manual::MANUAL))
    }};
}

/// The rendered manual, as the module writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(Encode, Decode))]
pub struct Manual {
    /// The prefix of every route, `#/manual/` by default.
    pub prefix: String,
    /// Every page, by path.
    pub pages: Vec<Page>,
    pub navigation: Vec<Group>,
}

impl Manual {
    /// A manual with no pages, under the default prefix.
    pub fn empty() -> Self {
        Self {
            prefix: String::from("#/manual/"),
            pages: Vec::new(),
            navigation: Vec::new(),
        }
    }

    /// The page with `route`, which has no prefix.
    pub fn page(&self, route: &str) -> Option<&Page> {
        self.pages.iter().find(|page| page.route == route)
    }

    /// The link to `route`: the prefix followed by it.
    pub fn href(&self, route: &str) -> String {
        format!("{}{route}", self.prefix)
    }

    #[cfg(feature = "json")]
    pub fn from_json(json: &str) -> Result<Self, Error> {
        musli::json::from_str(json).map_err(|e| Error(format!("bad manual: {e}")))
    }

    #[cfg(feature = "json")]
    pub fn to_json(&self) -> Result<String, Error> {
        musli::json::to_string(self).map_err(|e| Error(e.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(Encode, Decode))]
pub struct Page {
    /// The route, without the prefix: `installing`, or `reference/` for
    /// `reference/README.md`.
    pub route: String,
    /// The markdown file, relative to the manual's directory.
    pub path: String,
    /// The title in the page's header, else its first top-level heading, else
    /// the text of a link to it.
    pub title: String,
    /// Whether `html` has the title as its own heading.
    pub heading: bool,
    pub html: String,
    /// The markdown file at `blob`, when the module has one.
    pub blob: Option<String>,
}

/// A group of the navigation: a heading of the contents page and the pages it
/// lists, or one of the header's groups.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(Encode, Decode))]
pub struct Group {
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "json", derive(Encode, Decode))]
pub struct Item {
    pub route: String,
    pub label: String,
    /// The pages listed under this one.
    pub children: Vec<Item>,
}

/// A manual that couldn't be fetched or decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "tests may use the disk")]
mod tests;
