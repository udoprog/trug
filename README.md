# trug

<img alt="trug" src="https://udoprog.github.io/trug/icon.svg" width="64" align="right">

[<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
[<img alt="crates.io" src="https://img.shields.io/crates/v/trug.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug)
[<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug)
[<img alt="build status" src="https://img.shields.io/github/actions/workflow/status/udoprog/trug/ci.yml?branch=main&style=for-the-badge" height="20">](https://github.com/udoprog/trug/actions?query=branch%3Amain)

trug builds Rust frontend apps for the browser. Point it at an `index.html`
and it compiles your crate to WebAssembly, runs wasm-bindgen, compiles your
Sass and writes a ready-to-serve `dist` with content-hashed files. `trug
serve` does the same, then rebuilds and reloads the page as you edit.

The [manual](https://udoprog.github.io/trug/#/manual/) teaches it one task at a time and documents every flag,
key and directive. Homepage and installer: <https://udoprog.github.io/trug/>.

If you have used [trunk](https://trunkrs.dev), trug will feel familiar:
moving over is three renames. What trug adds:

- **Crates ship their own styles.** A component crate keeps its Sass next to
  its Rust code, and the app pulls it in with `@use "pkg:<crate>"`. trug
  finds the crates through `cargo metadata`, so styles follow your
  dependency graph and its versions, with no npm, no copied files and no
  resolver of its own. A stylesheet can be tied to a Cargo feature, so
  turning the feature off drops its CSS too.
- **A broken build never breaks your page.** Every build goes to a staging
  directory that replaces `dist` in one rename, and only if it succeeded.
  While serving, a failed build keeps the last good page up and shows
  cargo's diagnostics in an overlay on it. The page reloads only after a
  build that worked.
- **No toolchain to assemble.** trug is a single binary. Sass compiles
  in-process with [sasso](https://crates.io/crates/sasso), a pure-Rust
  compiler, so you need neither Node nor dart-sass. trug fetches
  wasm-bindgen at the exact version in your `Cargo.lock`, and wasm-opt for
  release builds, and caches them so later builds work offline.
- **A dev server for real apps.** It proxies HTTP and WebSocket routes to
  your backend, adds custom headers, falls back to `index.html` for SPA
  routes and serves under a public URL prefix.
- **Sandboxed build modules.** Wasm modules generate files into `dist`, such
  as an `install.sh` or a site's manual, seeing only the files you grant
  them.

<br>

## Install

Prebuilt binaries for Linux (x86_64) and macOS (aarch64) install into
`~/.local/bin` (override with `TRUG_INSTALL_DIR`; pin a release with
`TRUG_VERSION`):

```sh
curl -fsSL https://udoprog.github.io/trug/install.sh | sh
```

Or `cargo install trug`. Apps build for `wasm32-unknown-unknown`, so add
that target with `rustup target add wasm32-unknown-unknown`. See
[Installing](https://udoprog.github.io/trug/#/manual/installing).

<br>

## Getting started

Put an `index.html` beside your app's `Cargo.toml`. Its `<link data-trug>`
elements are directives that trug replaces with what it builds:

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <link data-trug rel="rust" href="Cargo.toml">
  <link data-trug rel="scss" href="style/app.scss">
</head>
<body></body>
</html>
```

```sh
trug serve            # build, serve on 127.0.0.1:8080, rebuild on change
trug build --release  # optimized build into dist
```

An optional `Trug.toml` beside it configures the build, the dev server, its
proxies and modules. [A first app](https://udoprog.github.io/trug/#/manual/first-app) walks through it, and
[Building and releasing](https://udoprog.github.io/trug/#/manual/building-and-releasing) covers release builds,
public URLs and CI.

<br>

## Sass from crates

A crate that ships Sass says so in its `Cargo.toml`, and keeps its style
directory in the package's `include`:

```toml
[package.metadata.trug]
dir = "style"          # default; the style directory
entry = "_index.scss"  # default; inside dir
```

The app's Sass then loads it with a `pkg:` URL, and can ask which of the
crate's features this build enabled:

```scss
@use "pkg:sockel" as sockel;
@use "pkg:sockel/features" as f;

@if f.enabled("table") {
  .table { ... }
}
```

See [Sass from crates](https://udoprog.github.io/trug/#/manual/sass-from-crates), and the
[`pkg:` reference](https://udoprog.github.io/trug/#/manual/reference/sass) for every URL form. The Sass half also
works on its own: `trug css` on the command line, or [`build_css`] from
Rust.

<br>

## Moving from trunk

Three renames, and only these; trug does not read the `data-trunk` forms:

| trunk | trug |
| --- | --- |
| `Trunk.toml` | `Trug.toml` |
| `<link data-trunk rel="...">` | `<link data-trug rel="...">` |
| `<base data-trunk-public-url>` | `<base data-trug-public-url>` |

[Moving from trunk](https://udoprog.github.io/trug/#/manual/from-trunk) lists how trug's output differs.

<br>

## Reference

- [Command line](https://udoprog.github.io/trug/#/manual/reference/cli): every command and flag.
- [Trug.toml](https://udoprog.github.io/trug/#/manual/reference/trug-toml): every table and key, with types and
  defaults.
- [index.html directives](https://udoprog.github.io/trug/#/manual/reference/directives): every `<link data-trug>`
  `rel` and its attributes.
- [Crate metadata](https://udoprog.github.io/trug/#/manual/reference/crate-metadata): `[package.metadata.trug]`.
- [The dev server](https://udoprog.github.io/trug/#/manual/reference/serve): routing, watching, reload and
  proxies.
- [Modules](https://udoprog.github.io/trug/#/manual/reference/modules): how modules are resolved, sandboxed, run
  and cached.
- [Build tools and the cache](https://udoprog.github.io/trug/#/manual/reference/tools) and
  [environment variables](https://udoprog.github.io/trug/#/manual/reference/environment).

[`build_css`]: https://docs.rs/trug/latest/trug/fn.build_css.html
