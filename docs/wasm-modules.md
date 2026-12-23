# Wasm modules

Status: implemented. Sections 1 to 8 describe ABI 1.0, the runtime, discovery,
caching, Rust-less builds and the `install.sh` module. ABI 1.1 adds the
`include` import (section 4) and ABI 1.2 adds the `style` import, `pkg:` reads
and the input's `dir` and `packages` (sections 3 and 4), first used by the
`trug-icons` module. Still planned: the network import (section 3) and a
reproducible-build check for prebuilt modules (section 1). Each design call
below names the alternatives and why it went the way it did.

A *module* is a small program, distributed as a Rust crate, that trug runs in
wasmtime during a build to produce files for `dist`. The first one renders a
project's `install.sh` with the pure generator of the `reinstallme` library.
`Trug.toml` names the modules a project uses. trug resolves them with cargo
in a hidden workspace of its own, which has its own lock file, and runs them
in a sandbox. A module can only see the outside world through a *runtime
context* of host functions. The context enforces the grants in `Trug.toml` and
records what the module read, and that record is what the output cache is
checked against.

## Overview

```text
Trug.toml [[module]] ── hidden manifest (<target>/trug/modules/Cargo.toml)
                        + Trug.lock ── cargo metadata ── module crates
                                            │
                     prebuilt `wasm` in the package?  ── yes ── use it
                                            │ no
                          cargo build -p <module> --target wasm32-unknown-unknown --release
                                            │
                                 <module>.wasm ── wasmtime
                                                    │  trug_run(input)
                                                    │  ↕ runtime context (imports "trug")
                                                    │    reads checked against grants, recorded
                                                    ▼
                                         output files ── staging dir ── swap over dist
```

## 1. How a module crate becomes wasm

trug builds the module from source by default. A module crate may also ship
a prebuilt `.wasm` that trug uses in place of the build.

**From source.** For each module:

```sh
cargo build -p <module> --lib --target wasm32-unknown-unknown --release \
    --manifest-path <target>/trug/modules/Cargo.toml \
    --message-format json-render-diagnostics
```

- The command runs in trug's hidden workspace (section 6), so the build uses
  `Trug.lock` and the hidden workspace's own target dir. trug reads the
  artifact's `.wasm` path from cargo's JSON messages, the same way
  `cargo_build` in `src/build.rs` already does.
- The module crate declares `crate-type = ["cdylib", "rlib"]`.
- `wasm32-unknown-unknown` is the target every trug app already has. A site
  with no Rust app needs it only when one of its modules builds from source.
- The hidden manifest is the root, so trug sets the profile:
  `[profile.release] opt-level = "s"`, `lto = true`, `codegen-units = 1`.
  The module is run exactly as cargo built it. There is no wasm-bindgen or
  wasm-opt step.
- Cargo's incremental build is the build cache. When nothing has changed,
  the rebuild is a no-op.

**Prebuilt.** The module crate names a file inside its package:

```toml
[package.metadata.trug.module]
abi = "1.0"
wasm = "trug/module.wasm"   # relative to the crate root; must be in the package `include`
```

Which one is used:

1. `[[module]] build = "source"` in `Trug.toml` always builds from source.
   It is an escape hatch for when you distrust or are debugging a prebuilt
   file. `build = "prebuilt"` requires a `wasm` entry and fails if there is
   none.
2. If neither is set (`build = "auto"`, the default), the prebuilt file is
   used when the package comes from a registry or git and its metadata has a
   `wasm` entry. A **path** package always builds from source, even if it has
   a `wasm` entry, because a crate you are working on must not run a stale
   binary.
3. Otherwise trug builds from source.

What trug checks in a prebuilt file:

- **Integrity** comes from cargo. A registry `.crate` is checked against
  the checksum in `Trug.lock`, and a git dependency is pinned to a commit.
  The `.wasm` is part of that package, so trug adds no checksum of its own.
- **Shape**, which applies to both kinds before a module is run. It must be
  a core module (a component is rejected). It must export `memory`,
  `trug_abi`, `trug_alloc` and `trug_run`, and `trug_abi()` must equal the
  `abi` in the metadata, which this trug must speak (section 2). Every import must be in the `trug` namespace and
  known to the host (section 3). An unknown import fails with the import's
  name and the module's name.
- **Provenance is not checked.** Nothing proves the binary was built from the
  source next to it. To see the difference, build with `build = "source"`.
  A reproducible-build check (`trug module verify`) could be added later.

The build report says which way each module was obtained (`prebuilt` or
`built`).

Caching: built modules use cargo's incremental build. Prebuilt modules sit in
cargo's registry or git checkout, so trug makes no copy of them. In both
cases the compiled code is cached by the wasm's sha256 (section 5).

For module authors: a published crate with a `wasm` entry must rebuild the
file before each `cargo publish`. `kick publish` does this: it builds the
crate for `wasm32-unknown-unknown` with trug's release settings and copies
the output to the `wasm` path, which stays out of git. trug-icons is
published this way. Because path packages ignore the file, a stale file only
shows up once the crate is published.

**Why both.** Building only from source would make every site that uses a
module install the `wasm32-unknown-unknown` target and compile the module
and its dependencies, even a static site with no Rust of its own. Using only
prebuilt files would make a module under development need a manual rebuild
after every change, and would leave no way to run a module whose binary you
distrust. Supporting both, with source as the default for path packages,
keeps published modules cheap to use and local ones always current.

## 2. Opt-in metadata in the module crate

```toml
[package.metadata.trug.module]
abi = "1.0"                 # module ABI version, major.minor, required
wasm = "trug/module.wasm"   # optional prebuilt (section 1)
capabilities = ["read"]     # optional, advisory (section 3)
```

- `abi` is the module ABI version the module is built against, a
  `"major.minor"` string. A trug speaking `H.h` loads a module built for
  `M.m` when `M == H` and `m <= h`: the same major, and no newer minor.
  Otherwise it refuses the module, names both versions and says which side is
  newer: an older module is rebuilt against the current `trug-module`, a newer
  one needs a newer trug. The module's `trug_abi` export must return the same
  version; a disagreement is refused too.
- **What bumps which part.** A *minor* bump is additive: something an
  existing module neither sees nor misreads, such as a new optional import or
  a new optional field in the input JSON. A *major* bump is anything an
  existing module would misread or fail on: a changed import signature or
  error code, a removed or renamed field, a changed meaning, a new required
  export. A module declares the oldest minor that has everything it uses, so
  that older trugs of the same major still load it; one that uses a feature
  added in `1.1` declares `"1.1"`. `trug-module`'s `export!` exports the
  newest version the crate speaks, or with `abi = (major, minor)` an older
  minor of the same major, and must match the metadata either way.
- `capabilities` lists the context features the module may use (`read`,
  `env`). It grants nothing. It lets trug's error say "module X uses `read`
  but `Trug.toml` grants it nothing" before the first denied call, and lets
  the README for a module show what to grant.
- A module is addressed by its package name, normalized as for `pkg:` (`-`
  and `_` are treated alike).

**Change to the style opt-in rule.** Before modules, any
`[package.metadata.trug]` table made a crate a style package, and a missing
`style/` dir was an error. Now a crate ships styles when its `trug` table has
a style key (`dir`, `entry`, `gate`, `classes` or `unstyled`) or is empty. A
table with only other keys (`module`, or keys a module reads from
`Input::packages`, such as trug-icons' `icons`) ships none. A crate that ships
styles in the default location beside such a key writes `dir = "style"`.
Every existing opt-in either has a style key or is empty, so nothing that
works today changes. Style discovery is otherwise unchanged. It still walks the app's
`cargo metadata` over normal edges only, and modules never come from there
(section 6).

## 3. Host ABI and the runtime context

A module is a core wasm module for `wasm32-unknown-unknown`. It is not
WASI and not a component. All I/O goes through host functions that trug
links under the import namespace `trug`. Those functions are the *runtime
context*. Every call is checked against the grants for that module in
`Trug.toml` and recorded for the cache.

### Guest exports

| export | signature | |
|---|---|---|
| `memory` | memory | |
| `trug_abi` | `() -> i32` | ABI version as `(major << 16) \| minor`; `0x10000` for `1.0` |
| `trug_alloc` | `(len: i32) -> i32` | a guest buffer of `len` bytes; the host writes call results into it |
| `trug_run` | `(ptr: i32, len: i32) -> i32` | runs with the input JSON at `ptr..ptr+len`; `0` is success, anything else is failure (the message comes from `fail`) |

### Wire format

Structured data crosses the boundary as JSON: the input of `trug_run` and
the replies of `list` and `stat`. Both sides encode and decode it with
[musli](https://docs.rs/musli)'s `json` format (`musli::json`, `Encode` and
`Decode` derived in its `Text` mode, so fields go by name). JSON is a fixed
wire format, so a prebuilt module and the host need not share a musli
version, or use musli at all. File contents (`read`, `write`) and messages
(`log`, `fail`, `last_error`) are raw bytes, not JSON.

Input JSON, unchanged from the first draft except that `inputs` is gone,
because files are now read through the context:

```json
{
  "config": { "...": "the [[module]] entry's config table" },
  "package": { "name": "trug", "version": "0.1.3", "repository": "https://github.com/udoprog/trug" },
  "release": true,
  "dir": "static",
  "packages": { "sockel": { "version": "0.4.0", "metadata": { "icons": "icons", "...": "..." } } }
}
```

`dir` (1.2) is the entry's output dir, `/`-separated, `"."` by default: a
module that writes URLs into the app (trug-icons) prefixes them with it.
`packages` (1.2) holds every crate of the app's graph that has a
`[package.metadata.trug]` table, plus every crate a `pkg:` grant names, keyed
by normalized name, each with its `version` and that table (`null` without
one); a crate by one name at several versions is the one nearest the app.
A module finds a crate's files from it (trug-icons reads `icons`). A granted
crate the graph lacks, such as an optional dependency turned off, is absent.
A 1.0 or 1.1 module never sees either field; the guest crate defaults them.

`package` is the app's root package when the build has a Rust app, and
`null` when it does not (section 7). `config` is the `[[module]]` entry's
`config` table, `{}` without one. TOML maps onto JSON as tables to objects,
arrays to arrays, and strings, integers, floats and booleans to themselves;
datetimes become strings and non-finite floats `null`.

### Imports (the context)

Pointers and lengths refer to guest memory. If a call returns data, the
host calls `trug_alloc` for a buffer, copies the data in and returns
`ptr << 32 | len` as an `i64`. A negative value is an error code: `-1`
denied, `-2` not found, `-3` invalid path, `-4` quota exceeded. `-3` is also
the answer to a `list` of what is not a directory and a `read` of what is not
a regular file: opening a named pipe would block the build. Each error code
has a matching `last_error` message.

| import | signature | |
|---|---|---|
| `read` | `(path_ptr, path_len) -> i64` | the bytes of a file |
| `list` | `(path_ptr, path_len) -> i64` | the entries of a directory, as a JSON array of `{name, kind}` sorted by name |
| `stat` | `(path_ptr, path_len) -> i64` | `{kind, len}` as JSON, or `-2` |
| `env` | `(name_ptr, name_len) -> i64` | the value of a granted environment variable, or `-2` if it is unset |
| `write` | `(path_ptr, path_len, data_ptr, data_len) -> i32` | adds a file to the module's output set |
| `include` | `(path_ptr, path_len, data_ptr, data_len) -> i32` | **1.1.** adds a file to the module's include set, for the app's build (section 4) |
| `style` | `(ptr, len) -> i32` | **1.2.** sets the module's section of the app's generated `style.rs` (section 4): UTF-8 Rust items; a second call or a body that is not UTF-8 gets `-3` |
| `log` | `(level: i32, ptr, len)` | a warning or info line in the build report |
| `fail` | `(ptr, len)` | sets the failure message |
| `last_error` | `() -> i64` | the message for the last error code |

Deliberately missing: a clock, randomness, network, process spawning, and
any way to read `dist` or the module's own outputs. With these gone, a
module's output depends only on its wasm, its input and what it observed
through `read`, `list`, `stat` and `env`. Those observations are exactly
what the cache records (section 5).

### The sandbox

- **Paths** are relative and `/`-separated, and are resolved against the
  module's root: the directory of `Trug.toml`, or the entry's `root` (relative
  to it, e.g. `root = ".."`; section 4). A path that is
  absolute or contains `..` gets `-3`. The resolved path is canonicalized,
  so symlinks are followed. A target outside the root gets `-1`, even when
  a grant would match the link.
- **Reads** (`read`, `list`, `stat`) succeed only when the path matches a
  `read` grant. A glob grants the files it matches, and `list` or `stat` on
  any directory that leads to a match. `dist`, the target dir (and the
  hidden workspace under it), staging and the project's `Trug.lock` are
  never readable, whatever the grants say, however wide `root` is.
- **Packages** (1.2): a path `pkg:<crate>/<path>` is inside a crate of the
  app's dependency graph, the one by that name nearest the app over normal
  dependencies (names normalized as for styles). A grant `pkg:<crate>/<glob>`
  grants it as above, relative to the crate's directory; links out of the
  crate get `-1`, as do reads of a crate no grant names, and the build report
  names the grant to add. A granted crate the graph lacks reads as `-2`, so a
  feature that turns a dependency off reads as a missing folder, not an
  error. Two granted crates by one name equally near the app are a config
  error. Without a Rust app there is no graph and every `pkg:` read is `-2`.
- **Environment**: `env` succeeds only for the names listed in `env`.
- **Writes** only add to the output set. The paths are relative and are
  checked as `data-target-path` is today. They land in `dist/<dir>`
  through staging. Writing the same path twice is an error, as is two
  modules (or a module and another step) writing the same path.
- **Includes** (1.1) add to a separate include set under the same path
  rules, relative to the include dir; `dir` does not apply. Including a path
  twice is an error, as is two modules including the same path (or one a
  directory above the other's). They share the write quotas.
- **The style section** (1.2) is one string per run and counts against the
  write quotas like a file. trug does not read it beyond checking it is UTF-8.
- **Denials** fail the call, not the build. The module decides what to do
  with the error. trug also lists each denied path in the build report
  ("module X was denied: "docs/a.md" is not covered by a read grant; grant it
  with `read = [...]` in its [[module]]"), so a missing grant is easy to spot.
  The grant is named only where one would help, so not for a path which is
  never readable or leads outside the root. A denied path which doesn't exist
  is left out: a grant would not change what the module gets, and a module may
  look for an optional folder.
- **Limits**: wasmtime fuel (a run that takes too long fails the build with
  "out of fuel"), a memory limit through `StoreLimits` (256 MiB), and quotas
  on the context: 64 MiB read in total, 64 MiB written, 1000 files written.
  The quotas can be raised per module with `limits = { ... }` in `Trug.toml`.
- **Fixed limits** keep the rest of what a module makes the host hold small,
  and are far above what a module needs. A module defining more than one memory
  (the limit is on each) or more than 4 tables is refused at load, and a table
  holds at most 100,000 elements. The messages of `log` and `fail` and the
  paths and names given to calls share 4 MiB, with 64 bytes added for each
  call, since the host records it for the cache and the report even when its
  path is empty or denied. Past that a call gets `-4`; `log` and `fail` have no
  result to say so with, and end the run.

The trust boundary is the module's runtime behaviour. A module built from
source also runs its `build.rs` and proc macros when cargo builds it, and
those are not sandboxed. That is the same exposure as any Rust dependency.
A prebuilt module runs nothing outside the sandbox.

### Guest crate

**`trug-module`** wraps the ABI. It holds the input types, safe wrappers
(`ctx.read(path) -> Result<Vec<u8>, Error>`, `ctx.list`, `ctx.env`,
`ctx.write`, `ctx.warn`), and an `export!(run)` macro that defines the
exports. It depends on musli, not serde. `input.config::<T>()` decodes the
config table into the module's own type, any `T: musli::Decode`, so no
value type is forced on the module:

```rust
#[derive(trug_module::musli::Decode)]
#[musli(crate = trug_module::musli)]
struct Config {
    platforms: Vec<String>,
}

fn run(input: trug_module::Input, ctx: &mut trug_module::Context) -> Result<(), String> {
    let config: Config = input.config()?;
    let readme = ctx.read_to_string("README.md")?;
    ctx.write("install.sh", render(&config, &readme)?)?;
    Ok(())
}
trug_module::export!(run);
```

It lives in the trug repository, which becomes a workspace, and is published
before the first registry module needs it. `ctx.include` (1.1) wraps the
`include` import.

### Host side

The host uses `wasmtime` with `default-features = false` and the
`cranelift` and `runtime` features, plus a `Linker` that defines only the
`trug` imports. Compiled code is cached with `Module::serialize`, keyed by
the wasm's sha256. wasmtime adds noticeably to trug's own compile time and
binary size, on the order of tens of seconds and several MB. The `pulley`
interpreter feature is a fallback if that becomes a problem.

### Alternatives considered

- **Import-free JSON in and out**, with files passed in through a `Trug.toml`
  `inputs` list. This was the first draft. It is simpler to sandbox, but
  every file has to be named up front in `Trug.toml`. A context lets a module
  decide at run time what to read, while grants still bound what it may
  read and the recorded reads keep the cache exact.
- **WASI p1 with a preopened dir.** The standard API could be denied call by
  call, but WASI exposes clocks, randomness and more that would each have to
  be stubbed. Reads through `std::fs` would need a shim to be recorded.
- **Component model + WIT** (`wasm32-wasip2`). This gives typed interfaces,
  but every app would need the wasip2 target, modules would need wit-bindgen
  and the host would need the component runtime. The `trug_abi` export lets
  a later ABI version switch to it.

### Network (reserved)

Like file access, network access would be allowed only when granted. No
first module needs it, so ABI 1.0 has no network import. If it is added later:
a `net = ["https://api.github.com/"]` grant (URL prefixes, GET only) and a
`fetch` import. Any run that used `fetch` is never served from the output
cache, because a response cannot be re-validated the way a file can. Within
one `trug serve` session the result is reused until another observation
changes. This is additive, a minor bump.

## 4. How an app asks for a module's output

**A new `[[module]]` array in `Trug.toml`:**

```toml
[[module]]
package = "reinstallme-trug"
version = "0.1"            # or: path = "../reinstallme/trug" (relative to Trug.toml)
build = "auto"             # "auto" (default), "source", "prebuilt" (section 1)
dir = "."                  # output dir inside dist; "." by default
root = "."                 # the directory read grants and guest paths are relative to; "." (Trug.toml's) by default
read = ["Cargo.toml", "docs/**/*.md"]  # read grants, globs relative to root; none by default
env = []                   # environment variable names the module may read; none by default
config = { platforms = ["x86_64-linux", "aarch64-macos"], windows = "zip" }
```

- `package` is the crate name. Exactly one of `version` (a cargo version
  requirement, resolved against crates.io) or `path` is required. `git`,
  `rev` and `registry` are left for later. They are additive and map
  directly onto the hidden manifest's dependency entry.
- The same package may appear twice with different `config` or `dir`
  (two outputs from one module), but only with the same `version` or
  `path`. Otherwise it is an error, because the hidden manifest holds a
  single dependency per package.
- `root` widens (or moves) what the module can see: a path relative to
  `Trug.toml`'s directory, such as `".."` for a `site/Trug.toml` whose
  content lives beside it in `../manual`. The read grants and the module's
  guest paths are relative to it, the never-readable paths (section 3) stay
  so, and `trug serve` and the output cache (section 5) see files under it.
  A `root` that is missing or not a directory is a config error naming the
  module.
- `config` is any TOML table. It is passed through as JSON, and trug does
  not read it.
- Outputs keep the names the module gives them, unhashed, because files such
  as `install.sh` need stable URLs.
- Modules run in their own `modules` build step, after styles and before
  `output`. The step shows in the build report, and a failure names the
  module.

**Includes: output the app compiles in (ABI 1.1).** A file in `dist` reaches
the app only as a request after the wasm starts. For data the app needs on
first render (trug-manual's manual: the navigation, the window title)
that costs a request, a loading state and layout shift. Modules already run
before cargo, so trug hands their include sets to the app's build:

- After the modules step, trug merges every module's include set, failing on
  a collision, and makes `<target>/trug/include/<app>/` hold exactly that set, `<app>` a
  hash of the app's manifest path: apps sharing a target dir (a workspace,
  `CARGO_TARGET_DIR`) would otherwise remove each other's files. A
  file whose bytes are unchanged is not rewritten, so its modification time
  stays and cargo does not rerun a build script for it; stale files are
  removed. Without a Rust app the set is checked and written nowhere.
- trug runs cargo with `TRUG_INCLUDE_DIR=<target>/trug/include/<app>`. The path is
  stable, so cargo's `rerun-if-env-changed` does not fire between trug builds.
- The cargo step's key holds the include set's hash. cargo's dep-info, which
  the step's inputs come from, drops paths under the target dir, so without
  this a changed include would reuse a stale wasm and `trug serve` would not
  rebuild.
- The app's `build.rs` uses the `trug-include` crate (`crates/trug-include`):
  `trug_include::include(path, fallback)` copies the file into `OUT_DIR`,
  emits `cargo::rerun-if-env-changed=TRUG_INCLUDE_DIR` and
  `cargo::rerun-if-changed=<file>`, and returns where it went. With the
  variable unset (`cargo test`, clippy, rust-analyzer) it writes the caller's
  fallback; set but without the file, it fails, since no module included it.
  A separate crate rather than a feature of `trug-module`: build scripts are
  host code and need nothing of the guest crate or musli.

Alternatives: a `data-trug` directive inlining the file into index.html (the
app would still decode it at run time, and the html grows with every page);
having modules write into the app's source tree (breaks the sandbox's
write-only-to-dist rule and dirties the checkout); a `TRUG_INCLUDE_DIR` per
module (more variables, no gain once collisions are checked).

**Style sections: Rust the app compiles in (ABI 1.2).** A module that
generates a typed API for its outputs (trug-icons' `enum Icon`, whose
`url()` names the hashed files it wrote) hands it to the app through the
generated style module, the file `[style] classes` names:

- trug writes the file after the modules step and before cargo (it used to
  follow the styles step): the `@generated` header, the class constants when
  `[style] classes` is on, then each module's section in `[[module]]` order,
  each after a line `// trug module `<package>``. A package listed twice is
  labelled `<package> (dir <dir>)`, `.` when it has none; two entries of a
  package with the same dir are labelled `<package> ([[module]] <n>)`, by
  their place in `[[module]]` from 1.
- With `[style] classes` off, a module sending a section still gets one: trug
  writes only the sections, to `src/style.rs`, the default classes path. It
  refuses to overwrite a file there that does not start with the header,
  saying to set `[style] classes = "<path>"`. With classes off and no
  sections nothing is written, as before. Without a Rust app sections are
  dropped, like includes.
- The rules of the generated file hold: it is written only when its bytes
  change, `--locked` fails when it is stale, and `trug serve` does not take
  its own write for an edit.
- `trug check` does not run modules, so it compares only the class part, the
  file up to the first module marker.
- The section is part of the run's outputs: stored in the output cache entry
  and replayed with it (section 5).

Alternatives: an include plus `include!` in the app (works today, but the API
lands in `OUT_DIR`, out of sight of rust-analyzer and code review, and every
app needs a `build.rs` line); a separate generated file per module (one more
`mod` line and committed file per module, for no gain); modules writing into
the source tree (breaks the write-only-to-dist rule).

There is no `data-trug` directive in this phase, because nothing a module
emits yet needs a tag in index.html. A later `<link data-trug rel="module"
data-package=...>`, replaced by markup the module returns, can be added
without breaking anything.

**CLI, all additive:**

- `trug build --locked` and `trug serve --locked` pass `--locked` to cargo
  for the hidden workspace. They fail if `Trug.lock` would change, which is
  what CI wants. The versions of path packages are left out: they are built
  from source, so releasing a module in the repository does not make the lock
  stale. Cargo cannot skip them itself, so when it refuses the lock trug runs
  it again without `--locked` and compares the working lock with `Trug.lock`.
- `trug modules update [<package>]` runs `cargo update` in the hidden
  workspace and writes `Trug.lock`.
- `trug modules outdated` compares each crates.io module's version in
  `Trug.lock` with the crates.io index: the newest version its requirement
  allows, and the newest release.
- `trug clean` also removes `<target>/trug/modules`.

## 5. Caching and `trug serve`

- **Module build:** cargo's incremental build in the hidden workspace's
  target dir. Prebuilt modules need no build.
- **Compiled code:** `Module::serialize`, keyed by the wasm's sha256, under
  `$TRUG_CACHE_DIR/modules/compiled/`.
- **Outputs: a verified trace.** A run is keyed by the sha256 of the ABI
  version, the wasm's sha256, the ABI its metadata declares, the canonical
  input JSON (config, package, release), and the module's grants and limits.
  While the module runs, the context records every observation in order:

  | call | recorded |
  |---|---|
  | `read p` | sha256 of the bytes, or the error code |
  | `list p` | sha256 of the entry list, or the error code |
  | `stat p` | `{kind, len}`, or the error code |
  | `env n` | sha256 of the value, or unset |

  The entry under `$TRUG_CACHE_DIR/modules/out/<key>/` stores the trace,
  the output files and the includes. On a later build with the same key, trug replays the
  trace by repeating each observation against the file system and
  environment, without running wasm. If every one matches, it copies the
  stored files into staging. On the first mismatch, the module runs again
  and the entry is replaced. This is sound because a module has no other
  source of nondeterminism. Given the same inputs, it makes the same calls
  in the same order and gets the same answers.

  Denied calls are recorded too. Their answer only changes if the grants
  change, and the grants are part of the key.
- **Watch:** the grants are the declaration of a module's inputs. At
  startup, before anything runs, `trug serve` watches the fixed prefix of
  each `read` grant glob (for example `docs/` for `docs/**/*.md`) under the
  module's `root`, so a new file matching a grant triggers a rebuild. After
  each run, failed ones included, the paths the module observed are added
  too; a failed run returns its trace with the error. A prefix that does not
  exist yet is watched through its nearest existing directory. A failed first
  build does not stop `trug serve`: it shows the error and rebuilds when an
  input changes. When a watched change touches only paths a module
  observed, the rebuild re-checks that module's trace. Any other change that
  rebuilds hits the module cache. A path module's source is watched when it
  is under a watched path. No step reads it, so a change under the module's
  directory reruns every step, and cargo decides whether its wasm changed.
  Other changes no step reads build nothing unless they are under an explicit
  `[watch] watch` path or there is a hook without `inputs`. A `pkg:` grant is
  watched in the crate's directory, so a set a module reads from another
  crate (a path dependency, or a vendored one) rebuilds like a project file. A registry module only
  changes when `Trug.lock` or `Trug.toml` does. Both are watched, and each
  rebuild reads `Trug.toml` again, so an edited or added `[[module]]` entry
  runs on the next build and its grants are watched from then on.
- Outputs go to the staging dir like every other file. A failing module
  therefore leaves the served `dist` as it was and nothing is reloaded.

## 6. Discovery: a hidden manifest

Modules are not dependencies of the app's crate. `Trug.toml` names them
(section 4), and trug turns that list into a cargo package of its own.

The alternative, from the first draft, was to search the app crate's
dependency graph for crates carrying module metadata. That ties a module's
version to the app's `Cargo.lock`, adds a build-time-only crate to the app's
dependencies, and cannot work for a site with no Rust app (section 7).
Naming modules in `Trug.toml` keeps them out of the app's build, at the cost
of a second dependency list with its own lock file:

```toml
# <target>/trug/modules/Cargo.toml, written by trug; do not edit
[package]
name = "trug-modules"
version = "0.0.0"
edition = "2024"
publish = false

[lib]
path = "lib.rs"            # empty, written by trug

[workspace]                # its own workspace root, never a member of the app's

[dependencies]
reinstallme-trug = { version = "0.1" }
# path modules get an absolute path

[profile.release]
opt-level = "s"
lto = true
codegen-units = 1
```

**Where things live.**

- `<target>` is the app's cargo target dir (the `target_directory` from the
  app's `cargo metadata`) when there is a Rust app. With no Rust app it is
  `target/` beside `Trug.toml`. The hidden manifest, its working
  `Cargo.lock` and its own build dir (`<target>/trug/modules/target`) all
  live there. `target/` is already ignored by git, and everything in it can
  be regenerated.
- The `[workspace]` table makes the hidden manifest its own workspace root.
  Without it, a hidden manifest under the app's target dir would be taken
  for an unlisted member of the app's workspace, and cargo refuses that.
- The hidden workspace builds into its own target dir rather than the app's.
  That avoids blocking on the build lock against the app's build or
  rust-analyzer, and `trug clean` can drop it on its own. The cost is that
  dependencies shared with the app (serde and so on) compile once more for
  wasm32. They would mostly not be shared anyway, because the two lock files
  and feature sets differ.

**`Trug.lock`.** The lock file lives beside `Trug.toml` as `Trug.lock`, in
cargo's `Cargo.lock` format, and **is meant to be committed**. It pins the
versions of the programs that generate the files you publish, for the same
reason an application commits its `Cargo.lock`. Cargo has no stable way to
put a lock file anywhere but beside the workspace root, so trug copies it:

1. It writes the hidden manifest, regenerated whenever `Trug.toml`'s
   `[[module]]` list changes.
2. It copies `Trug.lock` to `<target>/trug/modules/Cargo.lock`, if there is
   one.
3. It runs `cargo metadata --format-version 1 --manifest-path ...`, adding
   `--locked` when asked (section 4). This resolves the modules, downloads
   them, updates the working lock if `Trug.toml` asked for something new,
   and gives each module's `manifest_path`, source kind and
   `[package.metadata.trug.module]`.
4. It copies the working lock back to `Trug.lock` if the lock changed.
   Nothing is written when nothing changed, or under `--locked`.

A project with no `[[module]]` entries writes no hidden manifest and no
`Trug.lock`, and runs no extra cargo.

**Interaction with the app's workspace.** The app's `Cargo.toml` and
`Cargo.lock` are untouched, and the app's own build is unchanged. A module
that is a crate in the app's own workspace is named with `path = "..."`. It
builds in the hidden workspace against `Trug.lock`, so its dependencies can
resolve to versions other than the app's `Cargo.lock`. This is the "second
dependency list" this design accepts. Workspace inheritance in a path module's
manifest (`version.workspace = true` and so on) still resolves against that
module's own workspace, as cargo does for any path dependency.

## 7. Sites without a Rust app

trug's own `site/` and the sites of jpv, kick, livemix and the rest were
static pages deployed as checked in. Before modules, `trug build` always
built a crate. Rather than keep generated files like `install.sh` checked in
by hand, or give each static site a placeholder crate, trug builds a page
with no Rust app and runs only its modules.

- If index.html has no `rel="rust"` link and there is no `Cargo.toml`
  beside it, the cargo, wasm-bindgen and wasm-opt steps are skipped and no
  loader is inserted. That case used to be an error, so nothing that worked
  before changes.
- **`[build] manifest` is dropped** from the first draft. It existed only to
  name a crate whose dependency graph would be searched for modules, and the
  hidden manifest (section 6) replaced that search. As a result, a Rust-less
  site has `package = null` in its module input. A module that needs a name
  or repository takes it from `config`. A module that wants more can read
  `Cargo.toml` through a grant.
- A Rust-less build emits only `index.html`, what its directives name and the
  modules' outputs. A hook writes anything else into the staging dir.

## 8. The first module: install.sh

The crate is `reinstallme-trug`. It lives in the reinstallme repository,
beside the library it wraps, so it is versioned and released with the
generator it calls. It is a `cdylib` that depends on `reinstallme` (default
features, the pure generator) and on `trug-module`. It uses no context capabilities: the
generator needs only its config.

- `config` holds what the generator needs: `platforms`, the version format
  (`semver` or `dated`), the Windows note, `name` and `repo`. `name` and
  `repo` default to `package.name` and to `owner/name` parsed from a GitHub
  `package.repository` when `package` is not null. Otherwise they are
  required, and the error names the missing key.
- It writes one file, `install.sh`, through `ctx.write`.
- It is published with a prebuilt `wasm`, so sites using it need no wasm32
  target. Building it from a `path` checkout still works.
- Check for phase 3: building trug's site with the module produces a
  `dist/install.sh` byte-identical to today's `site/install.sh`.

For trug, in `site/Trug.toml`:

```toml
[[module]]
package = "reinstallme-trug"
version = "0.1"
config = { name = "trug", repo = "udoprog/trug", platforms = ["x86_64-linux", "aarch64-macos"], version = "semver", windows = "zip" }
```

## 9. Phases

All three phases are done.

1. **This design.**
2. **Runtime and discovery**, in three steps:
   - **2a. Host runtime and guest crate.** Make the repo a workspace. Add
     `trug-module` (types, `Context`, `export!`). Add `src/module.rs`: load
     a module, run the shape checks, link the `trug` context with path
     resolution, grants, quotas, fuel and memory limits, record the trace,
     and cache compiled code. Test against tiny modules written in WAT (via
     the `wat` crate), so the unit tests need no cargo build. Cover
     allowed, denied, escaping and symlinked reads, the env grant, write
     collisions, quotas and unknown imports. One integration test builds a
     tiny module crate under `tests/` with `trug-module`.
   - **2b. Hidden manifest and module builds.** Parse `[[module]]` in
     `Trug.toml`. Generate the hidden manifest, round-trip `Trug.lock`, add
     `--locked` and `trug modules update`, and extend `trug clean`. Read
     `[package.metadata.trug.module]`, with prebuilt-or-source precedence
     and the build from source. Apply the style opt-in rule change. Test
     config parsing, the hidden manifest against path modules in a fixture
     (no network), lock round-trip and `--locked` failure, and precedence.
   - **2c. Build step, cache and Rust-less builds.** Add the `modules`
     build step into staging and the verified-trace output cache. Watch
     observed paths and grant prefixes. Support Rust-less builds, and
     update the README sections. Test a cache hit, a miss after an observed
     file changes, a miss after a grant changes, and a static page built
     with the tiny module.
3. **install.sh module.** Covers `reinstallme-trug` with a
   prebuilt `wasm`, `site/Trug.toml` and `Trug.lock`, `pages.yml`, deleting
   `site/install.sh`, and the byte-identical check. It needed phase 2 and
   the pure generator in the `reinstallme` library.

## Breaking changes, summarized

No existing `Trug.toml` key, `data-trug` directive, `pkg:` form, CLI flag or
style opt-in that works today changes. New surface:

- `Trug.toml`: `[[module]]`, with `package`, `version`/`path`, `build`,
  `dir`, `root`, `read`, `env`, `limits` and `config`.
- A new committed file beside `Trug.toml`: `Trug.lock`.
- Module crate metadata: `[package.metadata.trug.module]`, with `abi`,
  `wasm` and `capabilities`.
- CLI: `--locked` on build and serve, and `trug modules update`.
- Rust-less builds, which are an error today.
- ABI 1.1, additive: the `include` import (`ctx.include` in `trug-module`),
  `TRUG_INCLUDE_DIR` in the app's cargo environment, and the `trug-include`
  build-script crate. 1.0 modules load and run unchanged. A module importing
  `include` must declare `abi = "1.1"`. `export!(run)` exports `trug-module`'s
  newest ABI: a module whose metadata still says `"1.0"` and that calls
  `export!(run)` without `abi = (1, 0)` is refused after it upgrades
  `trug-module`, until it declares one or the other. The same goes for 1.2.
- ABI 1.2, additive: the `style` import (`ctx.style_section`), `pkg:<crate>/...`
  read paths and grants, and the input's `dir` and `packages`. Older modules
  load and run unchanged. A module importing `style` must declare
  `abi = "1.2"`. The generated style module may now be written with
  `[style] classes` off, when a module sends a section. The style opt-in rule
  narrows to tables with a style key or none at all (section 2).

`Trug.toml` is parsed with `deny_unknown_fields`, so older trug releases
reject a `Trug.toml` that uses `[[module]]`. `[build] manifest` from the
first draft is not added.
