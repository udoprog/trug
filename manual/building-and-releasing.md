# Building and releasing

`trug serve` is for working on an app; `trug build` produces the `dist` you
deploy.

## A release build

```sh
trug build --release
```

A release build differs from a development build in three ways:

- Cargo compiles with `--release`.
- `wasm-opt` shrinks the WebAssembly binary (`wasm-opt -Oz`), unless you set
  `[build] wasm_opt = false`.
- Sass stylesheets omit source maps to keep the output small. Development
  builds embed inline source maps so the browser inspector can point back to
  your original `.scss` lines.

While it builds, trug shows the step that is running, and keeps a line with the
time of those that took a while. It ends with tables of the files written
(with their plain and gzipped sizes, and the wasm's size before `wasm-opt`),
the stylesheets and the modules. Pass `-q` to leave out the progress, `-v` to
see every step, or `--debug` to also see every command trug runs and the path
of each tool it uses.

## dist is replaced, not patched

Every build writes into a fresh staging directory beside `dist` and swaps it
into place only after every step succeeds. If a build fails at any point, the
previous `dist` stays untouched, so a web server pointing at `dist` never
serves a partial build.

`dist` is beside `index.html` unless `[build] dist` in `Trug.toml` or `-d` on
the command line names another directory. Whatever else is in that directory is
deleted, so trug refuses one that holds your project, or files it did not build.

## Serving under a path

When your app is hosted under a sub-path rather than the site root—such as
GitHub Pages at `https://example.com/app/`—add a `<base>` element with
`data-trug-public-url` to `index.html`:

```html
<base data-trug-public-url href="/app/">
```

Every URL trug writes into `index.html` then starts with `/app/`, and the
attribute is dropped from the output. `--public-url /app/` does the same from
the command line and wins over the page.

## Publishing to a static host

`trug build` prints the absolute path of `dist` as its last line on stdout,
after the summary, so a CI job can upload whatever `Trug.toml` names without
repeating it:

```sh
dist=$(trug build --release | tail -n 1)
```

GitHub Pages and similar hosts have no single-page app fallback: a path with
no file is a 404. Set `not_found` and trug writes a copy of `index.html` there,
which those hosts serve for every unknown path, so the app can route on the
path instead of the `#` fragment:

```toml
[build]
not_found = "404.html"
```

The copy needs an absolute public URL, as above, since it is served at every
path. Tools that build around the app read `dist/.trug/manifest.json` for its
`<head>` content and files; see [The build and dist](reference/dist.md#the-manifest).

## Copying files and assets

Only what the directives name ends up in `dist`. Everything else beside
`index.html` is left behind, so name what the page needs:

```html
<link data-trug rel="icon" href="favicon.png">
<link data-trug rel="copy-dir" href="assets">
<link data-trug rel="copy-file" href="robots.txt">
```

- `icon` copies the icon under a hashed name and links it.
- `copy-dir` copies a directory (here to `dist/assets`).
- `copy-file` copies one file unchanged at its own path (here `dist/robots.txt`).

All directives are in [index.html directives](reference/directives.md).

## Running a step before the build

A `pre_build` hook runs an external command before styles, modules, or Cargo
run—for example, to generate code or data files your app needs:

```toml
[[hooks]]
stage = "pre_build"
command = ["cargo", "run", "-p", "codegen"]
inputs = ["codegen/src/**", "schema/*.json"]
outputs = ["src/generated.rs"]
```

Hooks run in order in the directory of `Trug.toml`, and a failing hook stops
the build. trug sets `TRUG_STAGING_DIR` to the build's staging directory, so a
hook can also write files straight into the coming `dist`.

`inputs` and `outputs` are optional, but worth giving: a hook with `inputs`
runs only when those files change or an output is missing, and `trug serve`
neither watches its outputs nor rebuilds everything on unrelated changes. A
hook without them runs on every build. See
[hooks](reference/trug-toml.md#hooks).

## Features and other cargo flags

`trug build` takes the cargo flags you would give `cargo build`: `-F`,
`--all-features`, `--no-default-features`, `--manifest-path`, `--locked`,
`--offline`, and `-j` for `--jobs`. The same flags decide which features the
Sass sees, so the CSS always matches the wasm.

## In CI

```sh
rustup target add wasm32-unknown-unknown
trug build --release --locked
```

`--locked` fails the build if `Cargo.lock` or `Trug.lock` would need to change,
or if the [`[style] classes`](sass-from-crates.md#class-constants) file is
stale.
The first build downloads `wasm-bindgen` and `wasm-opt` into trug's cache;
caching `~/.cache/trug` between CI runs (or pointing `TRUG_CACHE_DIR` at a
cached directory) avoids downloading them again.

Then publish `dist`.

## Cleaning up

```sh
trug clean            # dist, leftover staging directories, what trug keeps in target
trug clean --cargo    # also cargo clean
trug clean --tools    # also trug's cache of downloaded tools
```

The whole pipeline is in [The build and dist](reference/dist.md).

Next: [Serving, live reload and proxies](serving.md).
