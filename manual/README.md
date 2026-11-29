# The trug manual

trug builds Rust frontend apps for the browser. Point it at an `index.html`
and it compiles your crate to WebAssembly, runs wasm-bindgen, compiles your
Sass and the Sass your dependencies ship, and writes a ready-to-serve `dist`
with content-hashed files. A failed build never replaces the last good one,
and `trug serve` rebuilds and reloads the page as you edit. It is one binary:
no Node, no dart-sass, and the tools it needs are fetched and cached for you.

This manual teaches trug one task at a time. Each chapter says what you will
do, walks you through it with small examples, and points you to where to go
next. Read it in order the first time; later, jump to the chapter for the task
at hand, or look the detail up in the reference.

## Getting started

1. [Installing](installing.md): get the `trug` binary and the wasm target, and
   keep trug up to date.
2. [A first app](first-app.md): a crate, an `index.html` and a stylesheet,
   served with live reload.

## Building apps

3. [Sass from crates](sass-from-crates.md): ship Sass from a component crate,
   `@use` it with `pkg:` URLs, and tie styles to Cargo features.
4. [Building and releasing](building-and-releasing.md): release builds,
   public URLs, copying assets, hooks and CI.
5. [Serving, live reload and proxies](serving.md): the dev server, what it
   watches, single-page apps, headers and backend proxies.

## Going further

6. [Wasm modules](modules.md): generate files such as `install.sh` with
   sandboxed modules, and write your own.
7. [Moving from trunk](from-trunk.md): the three renames, and how trug's
   output differs.

## Reference

* [Command line](reference/cli.md): every command and flag.
* [Trug.toml](reference/trug-toml.md): every table and key, with types and
  defaults.
* [index.html directives](reference/directives.md): every `<link data-trug>`
  `rel` and its attributes, and the public URL.
* [Crate metadata](reference/crate-metadata.md): `[package.metadata.trug]` for
  styles, `gate` and module crates.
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
