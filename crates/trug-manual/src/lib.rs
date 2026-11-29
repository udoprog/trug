//! [<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
//! [<img alt="crates.io" src="https://img.shields.io/crates/v/trug-manual.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-manual)
//! [<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--manual-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-manual)
//!
//! Turn a directory of markdown into a site's manual.
//!
//! `trug-manual` is a [trug](https://crates.io/crates/trug) build module. It
//! reads a manual written for GitHub, a `README.md` contents page and the
//! chapters it links to, and writes one JSON file with every page rendered to
//! HTML and the navigation built from the contents. The app compiles that file
//! in, or fetches it at startup, and renders it however it likes.
//!
//! - **Reads as it does on GitHub.** Links between pages become site routes,
//!   headings get GitHub's anchors, and links to the rest of the repository go
//!   to its blob URL, so the same markdown works in both places.
//! - **Ships its images.** A file an image embeds is copied into the site at
//!   its path in the repository and sized from its header, so the page doesn't
//!   shift as it loads.
//! - **Checked.** A link to a page that doesn't exist, to a heading a page
//!   doesn't have, or an image that can't be read, fails the build and names
//!   the page and the link.
//! - **One schema.** The module and the app share the [`Manual`] types.
//!
//! <br>
//!
//! ## The module
//!
//! In `Trug.toml`:
//!
//! ```toml
//! [[module]]
//! package = "trug-manual"
//! version = "0.1"
//! read = ["manual/**/*.md", "images/**"]
//! config = { source = "manual", blob = "https://github.com/udoprog/trug/blob/main/" }
//! ```
//!
//! | key | default | |
//! |---|---|---|
//! | `source` | `"manual"` | the manual's directory, relative to the module's root |
//! | `route` | `"#/manual/"` | the prefix of every page's route |
//! | `blob` | none | the URL of the module's root; links leaving the manual are made relative to it, and fail the build without it |
//! | `deliver` | `"include"` | `"include"` hands the JSON to the app's build to compile in; `"dist"` writes it to `dist` to fetch |
//! | `out` | `"manual.json"` | the JSON's path in the include set or in `dist` |
//! | `more` | `"More pages"` | the title of the navigation group holding pages the contents don't reach |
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
//! gets that site-relative `src`. The `read` grant must cover the files images
//! embed, as `images/**` does above, and one that is missing, ungranted or
//! outside the root fails the build. PNG, GIF, JPEG, WebP and SVG images also
//! get `width` and `height` from their header; other formats go without.
//! Images with a URL scheme are left alone, and a plain link to an image goes
//! to its blob URL like any other file.
//!
//! <br>
//!
//! ## The app
//!
//! By default the module includes the JSON in the app's build (module ABI
//! 1.1), so the manual is there on the first render with no request. The
//! app's `build.rs` picks it up with
//! [trug-include](https://docs.rs/trug-include):
//!
//! ```toml
//! [dependencies]
//! trug-manual = { version = "0.1", default-features = false }
//!
//! [build-dependencies]
//! trug-include = "0.1"
//! ```
//!
//! ```rust,no_run
//! // build.rs
//! fn main() -> Result<(), trug_include::Error> {
//!     trug_include::include("manual.json", b"")?;
//!     Ok(())
//! }
//! ```
//!
//! [`include!`] then gives the manual as a `&'static Manual`, decoded on first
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
//! requests and decodes the file in the browser instead:
//!
//! ```toml
//! trug-manual = { version = "0.1", default-features = false, features = ["client"] }
//! ```
//!
//! Elsewhere, [`Manual::from_json`] decodes it:
//!
//! ```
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
//! app turns default features off.

use std::fmt;

use musli::{Decode, Encode};

#[cfg(feature = "module")]
mod module;
#[cfg(feature = "module")]
mod render;

#[cfg(feature = "client")]
mod client;
#[cfg(feature = "client")]
pub use self::client::fetch;

/// The manual the module included in the app's build, as a `&'static`
/// [`Manual`] decoded on first use. `include!()` reads `manual.json`, and
/// `include!("path")` another `out`; the app's `build.rs` must copy the file
/// into `OUT_DIR` with `trug_include::include` (see the [crate docs](crate)).
///
/// An empty file is an empty manual. A file that doesn't decode, from a module
/// newer than this crate, is one too, and with the `client` feature the error
/// goes to the browser's console.
#[macro_export]
macro_rules! include {
    () => {
        $crate::include!("manual.json")
    };
    ($path:literal) => {{
        static MANUAL: ::std::sync::OnceLock<$crate::Manual> = ::std::sync::OnceLock::new();
        MANUAL.get_or_init(|| {
            $crate::__included(::core::include_str!(::core::concat!(
                ::core::env!("OUT_DIR"),
                "/",
                $path
            )))
        })
    }};
}

#[doc(hidden)]
pub fn __included(json: &str) -> Manual {
    if json.trim().is_empty() {
        return Manual::empty();
    }

    match Manual::from_json(json) {
        Ok(manual) => manual,
        Err(error) => {
            #[cfg(feature = "client")]
            client::report(&error);
            let _ = error;
            Manual::empty()
        }
    }
}

/// The rendered manual, as the module writes it.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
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

    pub fn from_json(json: &str) -> Result<Self, Error> {
        musli::json::from_str(json).map_err(|e| Error(format!("bad manual: {e}")))
    }

    pub fn to_json(&self) -> Result<String, Error> {
        musli::json::to_string(self).map_err(|e| Error(e.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Page {
    /// The route, without the prefix: `installing`, or `reference/` for
    /// `reference/README.md`.
    pub route: String,
    /// The markdown file, relative to the manual's directory.
    pub path: String,
    /// The page's first top-level heading, else the text of a link to it.
    pub title: String,
    /// Whether `html` has the title as its own heading.
    pub heading: bool,
    pub html: String,
    /// The markdown file at `blob`, when the module has one.
    pub blob: Option<String>,
}

/// A heading of the contents page and the pages it lists.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
pub struct Group {
    pub title: String,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode)]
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
mod tests {
    use super::{__included, Manual};

    #[test]
    fn included() {
        assert_eq!(__included(""), Manual::empty());
        assert_eq!(__included("not json"), Manual::empty());
        let json = r##"{"prefix":"#/docs/","pages":[],"navigation":[]}"##;
        assert_eq!(__included(json).prefix, "#/docs/");
    }
}
