# The trug manual

trug is a build tool and dev server for Rust web apps. Point it at an
`index.html` and it compiles your Rust crate to WebAssembly, generates the
JavaScript loader with `wasm-bindgen`, compiles your Sass stylesheets (including
Sass shipped by your crate dependencies), and writes a ready-to-serve `dist`
directory with content-hashed filenames.

A failed build never overwrites your last working `dist`, and `trug serve`
rebuilds and reloads open browser tabs as you edit. trug is a single binary:
Sass compiles in-process with no Node or dart-sass to install, and the
WebAssembly tools it needs are downloaded and cached automatically.

This manual introduces trug one task at a time. Each chapter explains what you
are building, walks through small examples, and links to the next step. Read the
guide in order the first time; later, jump directly to a chapter or look up
exact options in the reference.

## Getting started

1. [Installing](installing.md): install the `trug` binary, add the WebAssembly
   target, and keep trug up to date.
2. [A first app](first-app.md): create a crate, an `index.html`, and a
   stylesheet, then run it with live reload.

## Building apps

3. [Sass from crates](sass-from-crates.md): ship Sass from a component crate,
   `@use` it with `pkg:` URLs, and tie styles to Cargo features.
4. [Building and releasing](building-and-releasing.md): release builds,
   public URLs, copying assets, hooks and CI.
5. [Serving, live reload and proxies](serving.md): the dev server, what it
   watches, single-page apps, headers and backend proxies.

## Going further

6. [Wasm modules](modules.md): generate files during a build (such as
   `install.sh` or compiled-in assets) with sandboxed WebAssembly modules, and
   write your own.
7. [Icons](icons.md): bundle your SVG icons, and those you pick from your
   dependencies' sets, with the `trug-icons` module, and name them in Rust
   through a generated `Icon` enum.
8. [Moving from trunk](from-trunk.md): the three renames to start, what carries
   over, and how trug's output differs.

## Reference

* [Command line](reference/cli.md): every command and flag.
* [Machine-readable output](reference/messages.md): `--message-format json`
  and every message it writes.
* [Trug.toml](reference/trug-toml.md): every table and key, with types and
  defaults.
* [index.html directives](reference/directives.md): every `<link data-trug>`
  `rel` and its attributes, and the public URL.
* [Crate metadata](reference/crate-metadata.md): `[package.metadata.trug]` for
  crate styles, feature-gated stylesheets (`gate`), module crates, and icon
  sets (`icons`).
* [Sass: `pkg:` URLs and the features module](reference/sass.md): how URLs
  resolve and what the features module holds.
* [The build and dist](reference/dist.md): the build's steps, the staging swap
  and the files in `dist`.
* [The dev server](reference/serve.md): routing, watching, reload and proxies.
* [Modules: sandbox, ABI and cache](reference/modules.md): how modules are
  resolved, checked, run and cached.
* [Trug.lock](reference/trug-lock.md): the modules' lock file and the commands
  that move it.
* [Build tools and the cache](reference/tools.md): how wasm-bindgen and
  wasm-opt are found or fetched, and the cache directory.
* [Environment variables](reference/environment.md): what trug reads and
  sets.
