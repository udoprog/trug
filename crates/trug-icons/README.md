# trug-icons

[<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
[<img alt="crates.io" src="https://img.shields.io/crates/v/trug-icons.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-icons)
[<img alt="site" src="https://img.shields.io/badge/site-trug--icons-e78ac3?style=for-the-badge" height="20">](https://udoprog.github.io/trug/)
[<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--icons-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-icons)
[<img alt="build status" src="https://img.shields.io/github/actions/workflow/status/udoprog/trug/ci.yml?branch=main&style=for-the-badge" height="20">](https://github.com/udoprog/trug/actions?query=branch%3Amain)

Name your SVG icons in Rust and ship them as hashed files.

`trug-icons` is a [trug](https://crates.io/crates/trug) build module that
bundles a project's SVG icons into `dist` under content-hashed names and
adds a typed `Icon` enum to the app's generated style module
(`src/style.rs`), so an icon is named in Rust and fetched by the browser.
It ships a prebuilt wasm, so an app needs no `wasm32-unknown-unknown`
target to use it. The trug manual's
[Icons](https://udoprog.github.io/trug/#/manual/icons) chapter is the
guide.

```toml
[[module]]
package = "trug-icons"
version = "0.2"
read = ["icons/*.svg", "pkg:sockel-style/icons/*.svg"]

[module.config]
dir = "icons"           # the project's icon folder; "icons" by default
out = "icons"           # where they go in dist, below the entry's `dir`
dynamic = ["flag-*"]    # icons the app looks up by name at runtime
sets = { sockel-style = ["x-mark", "chevron-*"] }  # icons taken from other crates
```

A crate ships a set by naming its icon folder in its `Cargo.toml`, and
more sets, such as brand logos kept apart from its icons, by name:

```toml
[package.metadata.trug]
icons = "icons"

[package.metadata.trug.icon-sets]
github = "brands/github"
```

The app keys `sets` by the crate's name for its `icons` set, and by
`"<crate>:<set>"` for a named one, such as
`sets = { sockel-style = ["x-mark"], "sockel-style:github" = ["github-*"] }`. A set is
read through a `pkg:<crate>/<folder>/*.svg` read grant on the crate as the
app's dependency graph has it, only the `.svg` files directly in its folder,
and only the stems its filter matches are bundled. A crate the graph lacks
(an optional dependency turned off) drops its set with an info line, while
a set the crate does not ship fails the build listing those it does, and a
set whose folder does not exist fails naming it; a filter or `dynamic`
pattern that matches nothing is a warning.

Each `<name>.svg` in `dir` becomes `<out>/<name>-<hash>.svg` in `dist` and
one variant of

```text
pub(crate) enum Icon { XMark, .. }

impl Icon {
    /// The icon's URL, relative to the app's public URL.
    pub(crate) const fn url(self) -> &'static str;
    /// Only when `dynamic` is set: the icons it matches, by file stem.
    pub(crate) fn from_name(name: &str) -> Option<Self>;
}
```

Every icon in `dir` is bundled; the enum is `pub(crate)` so rustc warns of
the variants the app never constructs. The app renders an icon as an
element whose `--icon` custom property is `url(<url>)`, styled by a rule it
owns, such as:

```scss
.icon {
    display: inline-block;
    height: 1em;
    aspect-ratio: 1;
    mask: var(--icon) center / contain no-repeat;
    background-color: currentColor;
}
```

The URL is relative, so the public URL never ends up in the committed
`style.rs`. Browsers resolve a relative `url()` held in a custom property
against the stylesheet whose `var(--icon)` uses it (Chrome 155 and Firefox
161, measured on a nested route under a public URL prefix, with and without
`<base>`), so the rule belongs in a stylesheet trug compiles into the root
of `dist`. An app that sets `mask-image: url(..)` inline instead resolves
against the document and needs `<base data-trug-public-url href="/">`.

Variant names are the file stem in UpperCamelCase, split at `-` and `_`:
`x-mark.svg` is `XMark`. A stem that gives no Rust identifier, or two files
giving the same variant (within the project's folder, or between it and a
set), fail the build naming the files.
