# Building and releasing

`trug serve` is for working on an app; `trug build` produces the `dist` you
deploy.

## A release build

```sh
trug build --release
```

A release build differs from a dev build in three ways:

- cargo builds with `--release`;
- wasm-opt shrinks the wasm (`wasm-opt -Oz`), unless `[build] wasm_opt = false`;
- Sass stylesheets get no source map. Dev builds embed one, with the sources in
  it, so the browser's inspector shows your `.scss` lines.

The build prints each step with its time as it finishes, then the files it
wrote with their sizes, plain and gzipped, whether wasm-opt ran and the total
time. `-q` prints only warnings and errors; `-v` also prints every command trug runs
and the path of each tool it uses.

## dist is replaced, not patched

Every build writes to a fresh staging directory beside `dist` and, once every
step has succeeded, swaps it in for `dist` in one rename. A build that fails
at any point leaves the previous `dist` exactly as it was, so a web server
pointed at `dist` never serves half a build.

`dist` is beside `index.html` unless `[build] dist` in `Trug.toml` or `-d` on
the command line names another directory.

## Serving under a path

When the app is served from a sub-path, such as `https://example.com/app/`,
put a `<base>` with `data-trug-public-url` in the page:

```html
<base data-trug-public-url href="/app/">
```

Every URL trug writes into `index.html` then starts with `/app/`, and the
attribute is dropped from the output. `--public-url /app/` does the same from
the command line and wins over the page.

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

A `pre_build` hook runs a command before anything is built, for example to
generate code or data the build needs:

```toml
[[hooks]]
stage = "pre_build"
command = "cargo"
command_arguments = ["run", "-p", "codegen"]
```

Hooks run in the directory of `Trug.toml`, in order. A hook that fails fails
the build. `TRUG_STAGING_DIR` names the staging directory, so a hook can also
put files straight into the coming `dist`.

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

`--locked` fails the build when `Cargo.lock` or `Trug.lock` would change. The
first build downloads wasm-bindgen and wasm-opt into trug's cache; cache
`~/.cache/trug` between runs (or point `TRUG_CACHE_DIR` somewhere cached) to
skip that.

Then publish `dist`.

## Cleaning up

```sh
trug clean            # dist, leftover staging directories, the modules' workspace
trug clean --cargo    # also cargo clean
trug clean --tools    # also trug's cache of downloaded tools
```

The whole pipeline is in [The build and dist](reference/dist.md).

Next: [Serving, live reload and proxies](serving.md).
