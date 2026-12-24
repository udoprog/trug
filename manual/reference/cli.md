# Command line

```text
trug [OUTPUT FLAGS] <COMMAND>

trug build    [-c FILE] [-d DIR] [--release] [-j N] [--public-url URL] [--message-format FMT] [CARGO FLAGS]
trug serve    [--no-watch] [--ignore GLOB]... [--address ADDR]... [--port N] [--open] [BUILD FLAGS]
trug check    [-c FILE] [--inventory FILE] [--message-format FMT] [CARGO FLAGS]
trug clean    [-c FILE] [-d DIR] [--cargo [--manifest-path FILE]] [--tools]
trug css      ENTRY [-o FILE] [-I DIR]... [--style STYLE] [--embed-source-map] [CARGO FLAGS]
trug packages [CARGO FLAGS]
trug modules update [PACKAGE] [-c FILE] [--manifest-path FILE] [--offline]
trug modules outdated [-c FILE]
trug update
```

`trug --help` and `trug <COMMAND> --help` print a summary, and `trug --version`
the version.

## Output flags

Every command takes these, before or after the command name.

| Flag | Default | Does |
| --- | --- | --- |
| `--color auto\|always\|never` | `auto` | When to colour output. `auto` colours what goes to a terminal. Without the flag, [the environment](environment.md#read-by-trug) is asked first. Also controls whether Cargo's diagnostics are coloured. |
| `--plain` | off | Print only lines that stay, without redrawing what is running. This is the default when stderr is not a terminal. |
| `-q`, `--quiet` | off | Print only what is wrong, and results. cargo runs with `--quiet`. |
| `-v`, `--verbose` | off | Also show every step, even those which are quick and have nothing to say. |
| `--debug` | off | As `--verbose`, plus debug logs: every command trug runs and the path of each tool it uses. |
| `--trace` | off | As `--debug`, plus trace logs. |

trug writes its progress, warnings and errors to stderr, and results to stdout
once the command is done: `trug build`'s summary and `dist` line, `trug css`
(without `-o`), `trug packages`, `trug check -v`'s class table, `trug clean`'s
removed paths and the tables of `trug modules`. Tables are for people; only
the last line of `trug build` and the output of `trug css` are meant for
scripts. `trug serve` writes nothing to stdout; what it shows is described in
[The dev server](serve.md#what-it-shows).

`build`, `check` and `serve` also take `--message-format human|json`
(default `human`): `json` replaces all of the above with one JSON message per
line on stdout, for tools that run trug. See
[Machine-readable output](messages.md).

## Cargo flags

`build`, `serve`, `check`, `css` and `packages` take the flags the app is built with,
so the Sass sees the same features as the wasm.

| Flag | Default | Does |
| --- | --- | --- |
| `--manifest-path FILE` | cargo's own lookup from the current directory | The app's `Cargo.toml`. For `build` and `serve`, the `rel="rust"` link (or the `Cargo.toml` beside `index.html`) takes its place. |
| `--target TRIPLE` | `wasm32-unknown-unknown` | The platform `cargo metadata` filters dependencies for, which decides the crates whose styles are found. `build` and `serve` always build the app for `wasm32-unknown-unknown`. |
| `-F`, `--features A,B` | none | Features to enable; comma-separated, repeatable. |
| `--all-features` | off | As in cargo. |
| `--no-default-features` | off | As in cargo. |
| `--locked` | off | As in cargo. For `build` and `serve` it also fails when `Trug.lock` would change ([path versions aside](trug-lock.md#--locked-and-path-modules)), or when the [`[style] classes`](trug-toml.md#style) file is stale. |
| `--offline` | off | As in cargo, for the app and the modules' workspace. |

## trug build

Runs the hooks, compiles the styles, runs the modules, builds the crate, runs
wasm-bindgen (and wasm-opt for `--release`), writes `index.html`, and swaps the
result in for `dist`. A failure at any step leaves `dist` as it was. See
[The build and dist](dist.md). The summary lists the compiled size of each
`scss` stylesheet, which [`[style] budget`](trug-toml.md#style) limits.

Progress goes to stderr. On success, the summary goes to stdout: a table of
the files in `dist` with their sizes gzipped, one of the stylesheets and one of
the modules. The last line on stdout is the absolute path of `dist`, so a
script or CI job need not repeat `[build] dist`:

```sh
dist=$(trug build --release | tail -n 1)
```

| Flag | Default | Does |
| --- | --- | --- |
| `-c`, `--config FILE` | `Trug.toml` | The `Trug.toml` to build with. Without `-c`, a missing `Trug.toml` falls back to a `Trunk.toml` in the current directory (see [Trug.toml](trug-toml.md)); without either, the defaults are used, with the current directory as the project root. A file named with `-c` that does not exist is an error. |
| `-d`, `--dist DIR` | `[build] dist` | The output directory, relative to the current directory. Overrides `[build] dist`. |
| `--release` | off | cargo's release profile, wasm-opt, and no Sass source maps. |
| `-j`, `--jobs N` | cargo's | Passed to cargo as `--jobs`, for the app and for modules built from source. |
| `--public-url URL` | the page's `<base data-trug-public-url>`, else `/` | The prefix of every URL trug writes into `index.html`. A missing trailing `/` is added. |
| `--message-format human\|json` | `human` | `json`: [JSON messages](messages.md) on stdout instead of the progress, summary and `dist` line. |

Plus the [cargo flags](#cargo-flags).

## trug serve

Builds as `trug build` does, then serves `dist` and rebuilds on changes. If the
first build fails, the server still starts (unless `--no-watch` is set), shows
the error overlay on open pages, and waits for a fix. See
[The dev server](serve.md).

| Flag | Default | Does |
| --- | --- | --- |
| `--no-watch` | off | Serve the first build only: no watching, no reload script, no `/_trug/reload`. |
| `--ignore GLOB` | none | Repeatable. Paths whose changes are ignored, relative to `Trug.toml`; adds to `[watch] ignore` for this run. |
| `--address ADDR` | `[serve] addresses`, else `127.0.0.1` | Repeatable. An IP address to listen on, or `localhost` for `127.0.0.1` (no other host name). |
| `--port N` | `[serve] port`, else `8080` | The port to listen on. |
| `--open` | off | Open the page in the default browser once the server is listening. See [Opening a browser](serve.md#opening-a-browser). |

Plus every `trug build` flag and the [cargo flags](#cargo-flags).

```sh
trug serve --ignore 'src/shaders/**' --address 127.0.0.1 --address ::1
```

## trug check

Checks the app's classes against its Rust and its page. It compiles the page's `scss` and
`css` stylesheets as `trug build` does, with the same `pkg:` crates and
features, but runs no hooks, cargo, wasm-bindgen or modules, and writes
nothing but `--inventory`. It exits non-zero on any finding: a class no
source writes (dead), a prefixed class-like string that names no class
(unknown), a class's name written without its prefix (unprefixed), a class
without `[style] prefix`, a `[style]` pattern that matches nothing, a stale
`[style] classes` file, a library class this build leaves out (its feature
is off, or [`[style] prune`](trug-toml.md#pruning) drops it) that a source
writes (omitted), a custom property a `var()` uses without a fallback that
no compiled rule declares and no Rust source writes as `--name`, the
libraries of crates shipping styles included (undefined),
or a `scss` stylesheet over
[`[style] budget`](trug-toml.md#style). See [Checking classes in
CI](../sass-from-crates.md#checking-classes-in-ci) and
[`[style]`](trug-toml.md#style). It also fails when `dist` collides with [the
caches trug keeps in the target
directory](dist.md#which-directories-can-be-dist), which no build could
replace.

Run in a library crate with no page (no `index.html`, or `[build] target`)
that declares a [class module](crate-metadata.md#classes), it checks the
module instead: it compiles the crate's entry stylesheet with every feature on
and fails on a styled class no constant names, a constant whose class is not
styled and not in `unstyled`, two constants with the same class, and a stale
`unstyled` entry. The `Cargo.toml` is `--manifest-path`, else the one beside
`Trug.toml` (or the current directory).

| Flag | Default | Does |
| --- | --- | --- |
| `-c`, `--config FILE` | `Trug.toml` | As for `build`. |
| `--inventory FILE` | none | Write `class<TAB>uses` lines, one per class, sorted. |
| `--message-format human\|json` | `human` | As for `build`; findings become `finding` messages. |

Plus the [cargo flags](#cargo-flags). With `-v` it prints each class's use
count and the classes used once. Findings go to stderr.

## trug clean

Removes `dist` (found as `trug build` finds it), the staging directories
killed builds left beside it, the modules' workspace (`<target>/trug/modules`)
and the kept output of wasm-bindgen and wasm-opt (`<target>/trug/bindgen`), but
not what a running build uses of it.
A missing `dist` is not an error. A `dist` trug did not build is removed too,
but not one that is or contains
[something the build needs](dist.md#which-directories-can-be-dist), nor one
that collides with trug's own caches. When `dist`
is a symbolic link, the link stays and the directory it points at is emptied,
if trug built what is in it. Nothing else is removed unless asked.

| Flag | Default | Does |
| --- | --- | --- |
| `-c`, `--config FILE` | `Trug.toml` | As for `build`. |
| `-d`, `--dist DIR` | `[build] dist` | As for `build`. |
| `--cargo` | off | Also run `cargo clean`. |
| `--manifest-path FILE` | `Cargo.toml` | Requires `--cargo`. The app's `Cargo.toml`, used for `cargo clean` and to locate the target directory holding `trug/modules` and `trug/bindgen`. |
| `--tools` | off | Also remove trug's cache: downloaded tools and the module caches. See [Build tools and the cache](tools.md). |

## trug css

Compiles one stylesheet with [`pkg:` URLs](sass.md) for every crate in the
app's dependency graph that ships styles.

| Argument or flag | Default | Does |
| --- | --- | --- |
| `ENTRY` | required | The stylesheet to compile. |
| `-o`, `--out FILE` | stdout | Where to write the CSS. Written through a temporary file and renamed, so a failed build leaves the old file. |
| `-I`, `--load-path DIR` | none | Repeatable. Directories that plain (non-`pkg:`) URLs also resolve against. |
| `--style expanded\|compressed` | `expanded` | The output style. |
| `--embed-source-map` | off | Append an inline source map with the sources embedded. |

Plus the [cargo flags](#cargo-flags).

```sh
trug css style/app.scss -o dist/app.css -I vendor --style compressed -F table
```

## trug packages

Lists the crates in the app's dependency graph that ship styles, a row for
each version: its name, version, enabled features and style directory.

```text
$ trug packages
PACKAGE  VERSION  FEATURES        DIRECTORY
widgets  0.3.0    default, table  /home/me/.cargo/registry/src/.../widgets-0.3.0/style
```

Takes the [cargo flags](#cargo-flags).

## trug modules update

Updates the `[[module]]` crates to the newest versions `Trug.toml` allows, and
writes `Trug.lock`. See [Trug.lock](trug-lock.md).

| Argument or flag | Default | Does |
| --- | --- | --- |
| `PACKAGE` | all modules | Update only this module package (`cargo update --package`). |
| `-c`, `--config FILE` | `Trug.toml` | The `Trug.toml` whose modules to update. |
| `--manifest-path FILE` | `Cargo.toml` beside `Trug.toml` | The app's `Cargo.toml`, whose target directory holds the modules' workspace. |
| `--offline` | off | Passed to `cargo update`. |

It fails when `Trug.toml` has no modules.

## trug modules outdated

Lists the `[[module]]` crates taken from crates.io (path modules are left
out), asking the crates.io index for each. Prints a table to stdout, and to
stderr what to do about it: run `trug modules update` when a module can move
to a newer version its `version` allows, or raise `version` in `Trug.toml` when
the newest release is outside it.

```text
$ trug modules outdated
!   warn 1 module(s) can move to a newer compatible version
Hint: run `trug modules update`
PACKAGE           REQUIREMENT  LOCKED  COMPATIBLE  LATEST
reinstallme-trug  0.1          0.1.0   0.1.3       0.1.3
```

| Column | Is |
| --- | --- |
| `Locked` | The version `Trug.lock` pins; `-` before the first build or update. |
| `Compatible` | The newest unyanked version the module's `version` allows. |
| `Latest` | The newest unyanked release, prereleases left out. |

| Flag | Default | Does |
| --- | --- | --- |
| `-c`, `--config FILE` | `Trug.toml` | The `Trug.toml` whose modules to check. |

It exits successfully whether or not modules are behind; it fails when the
index cannot be reached.

## trug update

Replaces the running binary with the latest GitHub release of trug for this
platform, or prints that it is already up to date. Refuses to replace a binary
under `/usr` (other than `/usr/local`), or under `Program Files` on Windows,
where a package manager owns it.
