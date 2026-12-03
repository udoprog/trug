# trug-manual

[<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
[<img alt="crates.io" src="https://img.shields.io/crates/v/trug-manual.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-manual)
[<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--manual-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-manual)
[<img alt="build status" src="https://img.shields.io/github/actions/workflow/status/udoprog/trug/ci.yml?branch=main&style=for-the-badge" height="20">](https://github.com/udoprog/trug/actions?query=branch%3Amain)

Turn a directory of markdown into a site's manual.

`trug-manual` is a [trug](https://crates.io/crates/trug) build module. It
reads a manual written for GitHub, a `README.md` contents page and the
chapters it links to, and renders every page to HTML and the navigation
from the contents. The app compiles the result in, with nothing to decode at
startup, or fetches it as JSON, and renders it however it likes.

- **Reads as it does on GitHub.** Links between pages become site routes,
  headings get GitHub's anchors, and links to the rest of the repository go
  to its blob URL, so the same markdown works in both places.
- **Ships its images.** A file an image embeds is copied into the site at
  its path in the repository and sized from its header, so the page doesn't
  shift as it loads.
- **Checked.** A link to a page that doesn't exist, to a heading a page
  doesn't have, or an image that can't be read, fails the build and names
  the page and the link.
- **One schema.** The module and the app share the [`Manual`] types.

<br>

## The module

In `Trug.toml`, for a site in a subdirectory of the repository it
documents:

```toml
[[module]]
package = "trug-manual"
version = "0.3"
root = ".."
read = ["manual/**/*.md", "images/**"]
config = { source = "manual" }
```

`root` is the repository, so that paths in the manual are paths in it and
the default `blob` URL is right. `read` grants the manual's markdown and
every file its images embed; an image outside it fails the build and names
the grant to add. `source` is the manual's directory under `root`.

| key | default | |
|---|---|---|
| `source` | `"manual"` | the manual's directory, relative to the module's root |
| `route` | `"#/manual/"` | the prefix of every page's route |
| `blob` | `<repository>/blob/HEAD/` | the URL of the module's root; links leaving the manual are made relative to it. The default takes the app package's `repository`; without either, such links fail the build |
| `deliver` | `"include"` | `"include"` hands the manual to the app's build as Rust to compile in; `"dist"` writes it to `dist` as JSON to fetch |
| `out` | `"manual.rs"`, `"manual.json"` with `dist` | the file's path in the include set or in `dist` |
| `more` | `"More pages"` | the title of the navigation group holding pages the contents don't reach |

A key not in the table fails the build, so a misspelt one is not ignored.

`source/README.md` is the contents page. Each of its second-level headings
starts a navigation group of the pages it links to. A page another listed
page links to goes under it, so a reference split into
`reference/config.md` and `reference/config/*.md` nests by itself. Any
page still unplaced goes into the `more` group. A `README.md` is its
directory's page: `reference/README.md` has the route `reference/`.

An image, `![WSL](../images/wsl.png)`, is resolved from its page like a
link. The file is written to `dist` at its path relative to the module's
root (`images/wsl.png`), once however many pages embed it, and the `<img>`
gets that site-relative `src`. An image that is missing, ungranted or
outside the root fails the build. PNG, GIF, JPEG, WebP and SVG images also
get `width` and `height` from their header; other formats go without.
Images with a URL scheme are left alone, and a plain link to an image goes
to its blob URL like any other file.

<br>

## The app

By default the module includes the manual in the app's build (module ABI
1.1) as `manual.rs`, Rust statics built from literals, so the manual is
there on the first render with no request and no decoder in the wasm. The
app's `build.rs` picks it up with
[trug-include](https://docs.rs/trug-include):

```toml
[dependencies]
trug-manual = { version = "0.3", default-features = false }

[build-dependencies]
trug-include = "0.2"
```

```rust
// build.rs
fn main() -> Result<(), trug_include::Error> {
    trug_include::include("manual.rs", b"")?;
    Ok(())
}
```

[`include!`] then gives the manual as a `&'static Manual`, built on first
use:

```rust
let manual: &'static trug_manual::Manual = trug_manual::include!();
```

An empty file, as the fallback above writes under plain `cargo test` or
clippy, is an empty manual.

With `deliver = "dist"`, the `client` feature's `trug_manual::fetch(url)`
requests and decodes `manual.json` in the browser instead:

```toml
trug-manual = { version = "0.3", default-features = false, features = ["client"] }
```

Elsewhere, [`Manual::from_json`] decodes it, with the `json` feature
(which `client` turns on):

```rust
let manual = trug_manual::Manual::from_json(json)?;

if let Some(page) = manual.page("installing") {
    assert_eq!(manual.href(&page.route), "#/manual/installing");
}
```

The default `module` feature exports the module's wasm entry points, so an
app turns default features off. With them off and no `client` or `json`,
the crate has no dependencies.

[`Manual`]: https://docs.rs/trug-manual/latest/trug_manual/struct.Manual.html
[`include!`]: https://docs.rs/trug-manual/latest/trug_manual/macro.include.html
[`Manual::from_json`]: https://docs.rs/trug-manual/latest/trug_manual/struct.Manual.html#method.from_json
