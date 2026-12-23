# Modules: sandbox, ABI and cache

How trug obtains, runs and caches the [`[[module]]`](trug-toml.md#module)
entries of `Trug.toml`. The guide chapter is [Wasm modules](../modules.md);
the design and its alternatives are in
[docs/wasm-modules.md](../../docs/wasm-modules.md).

## Resolving

trug turns the `[[module]]` list into a cargo package of its own, the
*modules' workspace*, at `<target>/trug/modules/Cargo.toml` (`<target>` is
the app's cargo target directory, or `target` beside `Trug.toml` without an
app). Each module is a dependency, by `version` or by absolute `path`. The
package is its own workspace root, so it never joins the app's workspace, and
it builds into its own `<target>/trug/modules/target`. Its release profile is
`opt-level = "s"`, `lto = true`, `codegen-units = 1`.

trug resolves it with `cargo metadata --filter-platform wasm32-unknown-unknown`
(plus `--locked` and `--offline` when given), against [Trug.lock](trug-lock.md).
The app's own `Cargo.toml` and `Cargo.lock` are not touched, so a module's
dependencies may resolve to other versions than the app's.

A resolved package must have
[`[package.metadata.trug.module]`](crate-metadata.md#module) with an `abi`
this trug speaks.

## Obtaining the wasm

| `build` | registry or git package | path package |
| --- | --- | --- |
| `"auto"` | the prebuilt `wasm` if the crate has one, else built | built |
| `"source"` | built | built |
| `"prebuilt"` | the prebuilt `wasm`; an error without one | the prebuilt `wasm`; an error without one |

*Built* is

```sh
cargo build -p <module>@<version> --lib --release --target wasm32-unknown-unknown \
    --manifest-path <target>/trug/modules/Cargo.toml --target-dir <target>/trug/modules/target
```

with `--jobs`, `--locked`, `--offline` and `--quiet` passed on. The crate must
be `crate-type = ["cdylib", "rlib"]`. A prebuilt file's integrity comes from
cargo (the registry checksum in `Trug.lock`, or the git commit); nothing proves
it was built from the source beside it. The build report says `prebuilt` or
`built` for each module.

## Shape checks

Before it runs, a module must be a core WebAssembly module (not a WebAssembly
Component Model binary) that:

- exports `memory`, and `trug_abi`, `trug_alloc` and `trug_run` with the
  signatures below;
- imports only the functions below, from the `trug` namespace, with their
  signatures;
- defines no memory besides the one it exports, and at most 4 tables;
- returns from `trug_abi` the same version as its metadata's `abi`.

Anything else is refused with the module's name and what is wrong.

## ABI versions

The ABI version is `major.minor`; this trug speaks `1.2`. A trug speaking
`H.h` loads a module built for `M.m` when `M == H` and `m <= h`. Otherwise the
error says which side is newer: an older module needs rebuilding against the
current `trug-module`, a newer one needs a newer trug.

A minor bump is additive (a new optional import or input field); a major bump
is anything an existing module would misread. A module declares the oldest
minor that has everything it uses, so older trugs of the same major still load
it: `trug_module::export!(run, abi = (1, 0))`.

| ABI | Adds |
| --- | --- |
| `1.0` | The exports, the input and the imports `read`, `list`, `stat`, `env`, `write`, `log`, `fail` and `last_error`. |
| `1.1` | The `include` import. A module that imports it must declare `1.1` or newer; one declaring `1.0` is refused. |
| `1.2` | The `style` import, `pkg:<crate>/<path>` reads and grants, and the input fields `dir` and `packages`. A module that imports `style` must declare `1.2` or newer. |

## Guest exports

| Export | Signature | |
| --- | --- | --- |
| `memory` | memory | |
| `trug_abi` | `() -> i32` | The ABI version encoded as `(major << 16) \| minor` (for example, `0x10000` for `1.0` and `0x10001` for `1.1`). |
| `trug_alloc` | `(len: i32) -> i32` | A guest buffer of `len` bytes, for the host to write call results into. |
| `trug_run` | `(ptr: i32, len: i32) -> i32` | Runs with the input JSON at `ptr..ptr+len`. `0` is success; anything else fails the build with the message given to `fail`. |

## Input

`trug_run` gets a JSON object:

```json
{
  "config": { "platforms": ["x86_64-linux"] },
  "package": { "name": "app", "version": "0.1.0", "repository": "https://github.com/me/app" },
  "release": true,
  "dir": "static",
  "packages": { "sockel": { "version": "0.4.0", "metadata": { "icons": "icons" } } }
}
```

| Field | Value |
| --- | --- |
| `config` | The entry's `config` table, `{}` without one. TOML tables become objects, arrays arrays; strings, integers, floats and booleans stay as they are; datetimes become strings and non-finite floats `null`. |
| `package` | The app's package (`name`, `version`, `repository` or `null`), or `null` for a build without a Rust app. |
| `release` | Whether this is a `--release` build. |
| `dir` | ABI 1.2. The entry's [`dir`](trug-toml.md#module) inside `dist`, `/`-separated, `"."` by default: what `write` paths are relative to, for a module that hands out URLs of its files. |
| `packages` | ABI 1.2. Every crate of the app's graph with a `[package.metadata.trug]` table, plus every crate a `pkg:` grant names, keyed by name with `_` written `-`: its `version` and that table (`null` without one). A crate the graph lacks is absent. `{}` without a Rust app. |

## The context (imports)

Pointers and lengths refer to guest memory. A call that returns data has the
host call `trug_alloc`, copy the data in and return `ptr << 32 | len`. A
negative result is an error code, and `last_error` returns its message.

| Import | Signature | Does |
| --- | --- | --- |
| `read` | `(path_ptr, path_len) -> i64` | The bytes of a file. |
| `list` | `(path_ptr, path_len) -> i64` | A directory's entries as a JSON array of `{"name", "kind"}`, sorted by name. Only entries the grants cover are listed. `""` is the module's root directory. |
| `stat` | `(path_ptr, path_len) -> i64` | `{"kind", "len"}` as JSON; `kind` is `"file"`, `"dir"` or `"other"`. |
| `env` | `(name_ptr, name_len) -> i64` | The value of a granted environment variable; `-2` when it is unset. |
| `write` | `(path_ptr, path_len, data_ptr, data_len) -> i32` | Adds a file to the module's output. `0` on success. |
| `include` | `(path_ptr, path_len, data_ptr, data_len) -> i32` | ABI 1.1. Adds a file to the module's [include set](#includes), for the app's build. `0` on success. |
| `style` | `(ptr, len) -> i32` | ABI 1.2. Sets the module's [style section](#style-sections): UTF-8 Rust items. A second call, or a body that is not UTF-8, gets `-3`. `0` on success. |
| `log` | `(level: i32, ptr, len)` | A line in the build output: level `0` info, `1` warning. |
| `fail` | `(ptr, len)` | Sets the message the build fails with when `trug_run` returns non-zero. |
| `last_error` | `() -> i64` | The message of the last error code. |

| Code | Meaning |
| --- | --- |
| `-1` | Denied: no grant covers it, or it is never readable. |
| `-2` | Not found. |
| `-3` | Invalid path, or not what the call takes: `read` of anything but a regular file, `list` of anything but a directory. |
| `-4` | A quota is used up. |

There is no clock, randomness, network or process spawning, and no way to read
`dist` or the module's own output.

## The sandbox

- **Paths** are relative and `/`-separated, resolved against the module's
  root: the project root (the directory of `Trug.toml`), or the entry's
  [`root`](trug-toml.md#module) relative to it. With `root = ".."` a
  `site/Trug.toml` module reads `../manual/intro.md` as `manual/intro.md`. An absolute path, an empty segment, `.`,
  `..`, `\` or `:` is invalid (`-3`).
- **Reads** (`read`, `list`, `stat`) need a `read` grant. A glob grants the
  files it matches, and `list` and `stat` on every directory leading to a
  match. Symlinks are followed: a target outside the root is denied, and so is
  one inside it that no grant covers.
- **Never readable**, whatever the grants and however wide `root` is:
  `dist`, the app's cargo target directory (with trug's hidden module
  workspace), the staging directory and the project's `Trug.lock`.
- **Packages** (ABI 1.2): a path `pkg:<crate>/<path>` is inside a crate of the
  app's dependency graph, the one by that name nearest the app over normal
  dependencies (`-` and `_` alike). A grant `pkg:<crate>/<glob>` grants it as
  above, relative to the crate's directory; a symlink out of the crate is
  denied. A granted crate the graph lacks reads as not found (`-2`), so an
  optional dependency turned off reads as a missing folder; without a Rust app
  every `pkg:` read is `-2`. Two versions of a granted crate equally near the
  app fail the build as ambiguous.
- **Environment:** `env` succeeds only for names listed in the entry's `env`.
- **Writes** go to `dist/<dir>/<path>` through staging. A path must be
  relative and inside `dist`; writing the same path twice fails the run. Two
  modules, or a module and another build step, writing the same file fails the
  build.
- **Includes** follow the same path rules, relative to the include dir (the
  entry's `dir` does not apply). Including the same path twice fails the run;
  two modules including the same path, or one a directory above the other's,
  fails the build. A module's includes and its writes are apart: both may use
  `manual.json`.
- **Denied calls** fail the call, not the build. Each is also printed as a
  warning, which names the grant to add when one would allow it. A path which
  does not exist gets no warning, since a grant would change nothing.
- **Limits:** fuel (a run that uses it up fails with "out of fuel"), memory,
  and quotas on bytes read, bytes written and files written. Writes,
  includes and the style section count against the same write quotas. Defaults and keys are in
  [Trug.toml](trug-toml.md#module).
- **Fixed limits:** a table holds at most 100,000 elements. The messages of
  `log` and `fail` and the paths and names given to calls share a quota of
  4 MiB, each call counting 64 bytes besides its text. Past it a call gets
  `-4`, and `log` and `fail` fail the run.

A module built from source also runs its build scripts and proc macros when
cargo builds it, outside the sandbox, like any Rust dependency. A prebuilt
module runs nothing outside it.

## Includes

A module's include set is files for the app's own build to compile in,
rather than files in `dist`. When the build has a Rust app, trug writes the
include sets of every module to `<target>/trug/include/<app>/` (`<app>` a
hash of the app's manifest path, so apps sharing a target dir each have
their own) after the modules run and before cargo, and runs cargo with `TRUG_INCLUDE_DIR` set to that
directory. The directory then holds exactly the current set: a file whose
bytes did not change is not rewritten, so its modification time stays, and a
file no module includes any more is removed. Without a Rust app the include
sets are checked but written nowhere.

Cargo's own dependency tracking omits paths inside the target directory, so
trug folds a hash of the include set into the cargo step's cache key. Because
of that, `trug serve` rebuilds the app whenever any included file changes.

The app reads a file from its `build.rs` with the
[trug-include](https://docs.rs/trug-include) crate:
`trug_include::include("manual.json", fallback)` copies
`$TRUG_INCLUDE_DIR/manual.json` to `$OUT_DIR/manual.json` and prints
`cargo::rerun-if-env-changed=TRUG_INCLUDE_DIR` and
`cargo::rerun-if-changed=<the file>`. A build script that prints a `rerun-if`
line no longer reruns on every change in its package, so one that relies on
that prints its own `rerun-if-changed` lines.

| `TRUG_INCLUDE_DIR` | `include` |
| --- | --- |
| set, file present | copies it |
| set, file missing | fails: no module included it |
| unset (`cargo build`, `cargo test`, clippy, rust-analyzer) | writes `fallback` |

[`trug-manual`](https://docs.rs/trug-manual) delivers its manual this way by
default (`deliver = "include"`), emitting a `manual.rs` of Rust statics so the
app needs no runtime JSON decoding: the app's `build.rs` calls
`trug_include::include("manual.rs", b"")` and the app reads the manual with
`trug_manual::include!()`. With `deliver = "dist"`, it writes `manual.json` to
`dist` for the app to fetch at runtime instead.

## Style sections

A module's style section (ABI 1.2, `ctx.style_section` in `trug-module`) is
Rust items for the app's generated style module, the file
[`[style] classes`](trug-toml.md#style) names. When the build has a Rust app,
trug writes that file after the modules run and before cargo:

1. the `@generated` header;
2. the class constants, when `classes` is on;
3. each module's section, in `[[module]]` order, after a line
   `// trug module `<label>``. The label is the package name. A package
   listed twice is labelled `<package> (dir <dir>)` (`.` without one), or
   `<package> ([[module]] <n>)`, its place from 1, when its entries share a
   dir.

- With `classes` off and at least one section, the file holds the header and
  the sections and goes to `src/style.rs`. A file there that does not start
  with the header is never overwritten: the build fails, saying to set
  `classes = "<path>"`. With `classes` off and no sections, nothing is
  written, and a file left from an earlier build stays as it is.
- The file is written only when its bytes change; `--locked` fails the build
  when it is stale; `trug serve` does not count its own write as an edit.
- `trug check` does not run modules, so it compares only the class part: the
  file up to the first `// trug module` line.
- Without a Rust app, sections are dropped, as include sets are.
- trug does not parse the section beyond checking it is UTF-8: a section that
  does not compile fails cargo, not trug.

## Caching

- **Compiled code** is cached under `$TRUG_CACHE_DIR/modules/compiled/`,
  keyed by the wasm's sha256.
- **Outputs** are cached under `$TRUG_CACHE_DIR/modules/out/<key>/`. The key
  is the sha256 of the ABI version, the wasm, the ABI its metadata declares,
  the input JSON, the grants and the limits. While a module runs, every `read`, `list`, `stat` and `env` call
  is recorded with a hash of its answer. On a later build with the same key,
  trug repeats those calls against the file system and environment without
  running wasm; when every answer matches, the stored files, includes and
  style section are used. On the
  first mismatch the module runs again and the entry is replaced.
- **Watching:** a module's `read` grants are what `trug serve` watches for
  it, so there is nothing else to declare. It watches the literal leading path
  of each `read` glob (`docs` for `docs/**/*.md`) from the start, under the
  module's `root`, so a new matching file also rebuilds. It also watches the
  files each run observed, failed runs included. A module that fails on the
  first build rebuilds once its input is fixed.

The cache directory is described in [Build tools and the cache](tools.md).
