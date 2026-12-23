# Trug.toml

`Trug.toml` configures a build. It is optional: without one, trug builds
`index.html` in the current directory into `dist` beside it.

- trug reads `Trug.toml` from the current directory, or the file `-c` names.
  Its directory is the *project root*, with symbolic links in its path
  resolved.
- Without a `Trug.toml`, trug reads trunk's `Trunk.toml` from the same
  directory, with a warning to rename it. When both exist, `Trug.toml` is used
  and trug warns that `Trunk.toml` is ignored. A file named `Trunk.toml` given
  with `-c` is read the same way, with the same warning.
- Every key is optional. In `Trug.toml`, unknown keys and tables are errors,
  so a typo or a trunk-only key is reported rather than ignored.
- A `Trunk.toml` is read more leniently: each key or table trug does not
  support, such as `build.public_url` or `[tools]`, is skipped with a warning
  that names it, and so is a `[[hooks]]` entry whose `stage` is not
  `pre_build`. The keys trug supports mean what they do in `Trug.toml`.
- Paths are relative to the project root.

A complete example:

```toml
[trug]
version = ">=0.2"

[build]
target = "web/index.html"
dist = "web/dist"
wasm_opt = true
not_found = "404.html"

[[hooks]]
stage = "pre_build"
command = ["cargo", "run", "-p", "codegen"]
inputs = ["codegen/src/**", "schema/*.json"]
outputs = ["src/generated.rs"]

[serve]
addresses = ["127.0.0.1"]
port = 8080
headers = { "Cross-Origin-Opener-Policy" = "same-origin" }

[style]
classes = true
prefix = "app-"

[watch]
watch = ["../shared/style"]
ignore = ["generated/**"]
gitignore = true
debounce_ms = 200

[[proxy]]
backend = "http://127.0.0.1:3000/api"

[[module]]
package = "reinstallme-trug"
version = "0.1"
config = { name = "app", repo = "me/app", platforms = ["x86_64-linux"] }
```

## trug

`[trug]`: what the project needs of trug itself.

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `version` | string | none | A cargo version requirement, such as `">=0.3"`, that the running trug must meet. |

trug checks `version` before anything else in the file, so a project that uses
a key added in a newer trug tells an older one which trug it needs:

```text
error: Trug.toml: this project needs trug >=0.3 ([trug] version), but this is trug 0.2.1; upgrade it with `trug update`
```

rather than reporting the new key as unknown. A trug released before `[trug]`
existed does not know it either, and reports `trug` as an unknown field.

## build

`[build]`: what to build and where it goes.

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `target` | path | `"index.html"` | The page to build. Its directives' `href`s are relative to it. |
| `dist` | path | `dist` beside `target` | The output directory. `-d` on the command line overrides it. Every build replaces it whole, so it must be [a directory trug may delete](dist.md#which-directories-can-be-dist). |
| `wasm_opt` | bool | `true` | Run `wasm-opt -Oz` on `--release` builds. `false` stages the wasm as wasm-bindgen wrote it. Dev builds never run wasm-opt. |
| `not_found` | path | none | A path inside `dist`, such as `"404.html"`, that gets a copy of the built `index.html`. See below. |

Static hosts such as GitHub Pages serve `404.html` for a path that has no file,
so with `not_found = "404.html"` the app loads at every path and can route on
the path rather than on `location.hash`. The copy is the same page, so its
URLs must not depend on where it is served from: give it an absolute public
URL (`/`, or `/repo/` for a Pages project site; see `--public-url` and
`<base data-trug-public-url>`). `not_found` must be a relative path inside
`dist`; it cannot be `index.html` or anything under `.trug`, and a build step
that writes the same path is an error. `trug serve` already answers such
paths with `index.html` itself, so this only matters for the host.

## hooks

`[[hooks]]`: commands run before the build, in order. Repeatable.

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `stage` | string | required | When to run. `"pre_build"` is the only stage: before styles, modules and cargo. |
| `command` | string or array of strings | required | The program to run, found on `PATH`, or a list of the program and its arguments. It is not run through a shell. |
| `command_arguments` | array of strings | `[]` | The arguments, when `command` is a string. With `command` as a list it is an error. |
| `inputs` | array of globs | none | The files the hook reads, relative to the project root. With `inputs` the hook runs only when it has to; without, on every build. See below. |
| `outputs` | array of paths | `[]` | Files or directories the hook writes outside `dist`, relative to the project root. The watcher ignores them, and a missing one runs the hook again. |

A hook runs in the project root, with stdin closed and `TRUG_STAGING_DIR` set
to the staging directory that becomes `dist`. A hook that cannot start or exits
unsuccessfully fails the build.

```toml
[[hooks]]
stage = "pre_build"
command = ["sh", "-c", "date > \"$TRUG_STAGING_DIR/built.txt\""]
```

### Declared inputs and outputs

A hook without `inputs` runs on every build. trug can't tell what it reads or
writes, so it also stops cargo's step being reused, and under `trug serve` any
change that no step reads rebuilds everything.

A hook with `inputs` runs only when one of these holds:

- a file its globs match changed, appeared or went away;
- one of its `outputs` is missing;
- the hook's entry in `Trug.toml` changed;
- it failed last time, or no build has run it yet.

Otherwise it is skipped, and the files it wrote into `TRUG_STAGING_DIR` the last
time it ran are written there again. Its inputs are watched like any step's,
and its outputs are never watched or taken as its inputs. A step that reads an
output, such as a stylesheet `@use`-ing a generated partial, reruns when the
hook changes its contents. A declared hook does not keep cargo from being
reused: what the crate reads, generated files included, is in cargo's own
dependency info. `inputs = []` runs the hook only when an output is missing.

Globs follow the usual syntax (`*`, `?`, `**`, `[abc]`, `{a,b}`). Unlike
`[watch] ignore`, `*` does not match across `/`: use `**` for that. A path
without glob syntax matches that file, or everything below that directory.
Files under `dist`, its staging directories, `target` and `.git` are never
matched.

```toml
[[hooks]]
stage = "pre_build"
command = ["cargo", "run", "-p", "tools", "--", "scss"]
inputs = ["tools/src/**", "style/**/*.scss"]
outputs = ["style/_generated.scss"]
```

## serve

`[serve]`: the dev server of `trug serve`. See [The dev server](serve.md).

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `addresses` | array of strings | `["127.0.0.1"]` | IP addresses to listen on, or `localhost` for `127.0.0.1`. `--address` replaces the list. |
| `port` | integer | `8080` | The port. `--port` overrides it. |
| `headers` | table of strings | `{}` | Headers added to every response trug serves itself (files, the single-page app fallback, 404s); not applied to proxied responses. A `Cache-Control` here replaces trug's own ([caching](serve.md#caching)). An invalid name or value is an error at startup. |
| `allowed_hosts` | array of strings | `[]` | Host names trug answers to, beside `localhost`, names below it and IP addresses: `dev.example.com`, or `*.example.com` for every name below one, without scheme or port. See [Hosts](serve.md#hosts). |

## style

`[style]`: what trug derives from the app's stylesheets.

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `classes` | bool or path | `false` | Generate a Rust constant for each of the app's own CSS classes. `true` writes `src/style.rs`; a path, such as `"src/ui/style.rs"`, writes there. Relative to the app's package directory (the one holding the `Cargo.toml` the `rel="rust"` link names), not the project root, and inside it. |
| `prefix` | string | none | Stripped from each constant's name: with `"app-"`, `.app-side-bar` is `SIDE_BAR`. An app class without the prefix is an error. |
| `budget` | integer (bytes) | none | The largest each compiled `rel="scss"` stylesheet may be: plain CSS, uncompressed, without the source map dev builds inline, after [`prune`](#pruning). One over it fails `trug build`, `trug serve`'s rebuild and `trug check`, naming the file, its size and the budget. `rel="css"` and `data-cargo-out` stylesheets are not checked. |
| `foreign` | array of patterns | `[]` | The app's classes that something else writes, such as a dependency's markup (`["auth-*"]`): they get no constant, need no prefix, and are never dead in `trug check`. `*` matches any run of characters, here and in the lists below. A class or property is matched by its name, without the escapes of a selector (`sm:p-4` for `.sm\:p-4`). |
| `dynamic` | array of patterns | `[]` | Classes the app builds at runtime (`["app-tone-*"]`), which `trug check` cannot see written: never dead. A crate's class matches too, and is never [pruned](#pruning). |
| `unprefixed` | array of patterns | `[]` | Words `trug check` should not report as a class written without its prefix: `"button"` beside `.app-button`, when the word is no class. |
| `properties` | array of patterns | `[]` | Custom properties something else sets, such as a dependency's JavaScript (`["--popover-*"]`): `trug check` never reports them undefined. A pattern no bare `var()` uses is stale. |
| `sources` | array of paths | `[]` | Rust files or directories, relative to the project root, that `trug check` reads besides the app's own. |
| `crates` | array of crate names | `[]` | Crates whose library sources `trug check` (and `prune`) also reads, such as one that renders the app's markup. Each must be in the app's dependency graph. |
| `prune` | bool | `false` | Drop the rules a crate's stylesheets ship for classes no code the app reaches writes; see [Pruning](#pruning). Only crates declaring a [class module](crate-metadata.md#classes) are pruned. |

With `classes` on, the build turns the classes in its `scss` and `css`
stylesheets' selectors into constants in the file, before cargo runs:

```rust
// @generated by trug from the app's stylesheets; do not edit.

/// `.app-side-bar`
pub const SIDE_BAR: &str = "app-side-bar";
```

- **The app's own classes only.** A class that a crate's stylesheet the build
  loads (through `pkg:`) writes out, as `.name` or by nesting (`.lib-card {
  &-header { .. } }`), is that crate's, even when the app's Sass also styles
  it (`.app-bar .lib-button`) or the crate's feature gate leaves the file out.
  Its constant belongs in the crate. A class the crate builds by
  interpolation (`.#{$p}-button`), or as `&-suffix` in a mixin or in the
  indented syntax (`.sass`), is not recognized as the crate's; leave it out
  with `foreign`.
- **Names.** `kebab-case` becomes `SCREAMING_SNAKE_CASE`, sorted by name. A
  class that gives no Rust identifier (such as `.sm\:p-4`), or two classes
  with the same name (`.a-b` and `.a_b`), fail the build, naming the class.
- **Written only on change.** The file is rewritten only when its contents
  change, so cargo and `trug serve` see no change otherwise. `trug serve` does
  not count its own write as an edit.
- **Committed.** The file is meant to be committed, so `cargo check`, clippy,
  tests and rust-analyzer work without trug. `--locked` fails the build when it
  is stale, for CI. See [Class constants](../sass-from-crates.md#class-constants).

- **Never over your code.** The build fails, and leaves the file as it is, when
  it is not empty and does not start with trug's `@generated` line. An app with
  its own `src/style.rs` sets `classes` to another path.

`classes` needs a Rust app: a page without one fails the build.

A [module](modules.md#style-sections) can add its own items to the same file,
after the constants. With `classes` off, such a module still gets
`src/style.rs`, holding only the module sections, unless the app has a file of
its own there.

`trug check` uses the same table: see [trug check](cli.md#trug-check) and
[Checking classes in CI](../sass-from-crates.md#checking-classes-in-ci).

### Pruning

With `prune = true`, a `scss` stylesheet loses the rules of crates that
declare a [class module](crate-metadata.md#classes) for the classes that no
code the app reaches writes. It is meant for a component library whose
stylesheet styles every component, of which an app renders a few.

- **Reach.** Each `.rs` file under the crate's library directory is one
  module. A module is reached when one of its `pub` items (`pub fn`,
  `pub(super) struct`, the `Card` of `#[function_component(Card)]`, ..., in
  its inline modules too), or a type of the crate it has an `impl` for, is
  named by the app or by a reached module. The app here is its sources (its
  package's library and binary directories, `sources` and `crates`, as `trug
  check` reads them), every crate through which it depends on the declaring
  one, and the `class` attributes of its page.
- **Always reached.** The crate root (`lib.rs`), the functions of the class
  module, and a module with no `pub` item to name. A `mod` item or a plain
  `pub use` reaches nothing by itself.
- **Kept.** A crate's class is kept when the app's sources or a reached
  module write it, by one of its constants or in a string (a string ending in
  `-` that starts the class counts, for `format!("lib-tone-{tone}")`, unless
  it is just the crate's common prefix); when no module writes it at all;
  when it matches `dynamic` or `foreign`; or when the app's own Sass spells
  it out as `.name` or by nesting (`&-suffix`), so the app's own rules are
  never pruned. A class the app's Sass builds by interpolation, or as
  `&-suffix` in a mixin or in the indented syntax, is not seen as spelled
  out.
- **Dropped.** A selector naming only dropped classes, at least one outside
  parentheses (`:not(.x)` alone is kept), leaves its rule's list; a rule left
  without selectors goes, and so does a group at-rule (`@media`, `@supports`,
  `@layer`, ...) left empty. A named `@layer` whose emptied block is the
  first to name it stays as `@layer name;`, so the layers keep their order.
  Nothing else changes.

`trug build` prints what it dropped beside each stylesheet:

```text
STYLESHEET          SIZE  PRUNED
style/app.scss  14.2 KiB  31 classes, 58 rules, 9.6 KiB
```

`budget` measures the pruned stylesheet. `trug check` checks the pruned CSS:
an app source writing a pruned class gets the **omitted** finding, and
`trug -v check` lists the pruned classes. A pruned stylesheet gets no source
map, since the rules it would point at have moved.

**The reading is lexical**, like `trug check`'s. Not seen are an item whose
name only a macro writes, in a module with other `pub` items, and what a
module's private items are to the modules below it (`super::helper()`). List
the classes such code writes in `dynamic` (`["lib-dialog*"]`) to keep them.

## watch

`[watch]`: what `trug serve` watches.

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `watch` | array of paths | the project root | Paths to watch recursively (non-existent paths are skipped). Files that a build step reads outside these paths are watched automatically too. |
| `ignore` | array of globs | `[]` | Paths whose changes are ignored, relative to the project root. A path is ignored when it or any parent directory matches. `--ignore` adds to the list. |
| `gitignore` | bool | `true` | Also ignore changes to what git ignores, unless a build step reads it. `false` watches git-ignored paths too. |
| `debounce_ms` | integer | `200` | Milliseconds of quiet after a change before a rebuild starts. |

When `watch` is omitted, only edits to files that a build step actually read
trigger a rebuild. When `watch` is set, an edit under a listed path that no
step read triggers a full rebuild—useful for inputs trug cannot track
automatically, such as files read by a hook without `inputs`; see
[Watching and rebuilding](serve.md#watching-and-rebuilding).

Leave the project root out of `watch`: trug already watches what the build
reads, and listing the root makes every unread change rebuild everything.

Globs follow the usual syntax (`*`, `?`, `**`, `[abc]`, `{a,b}`); `*` also
matches across `/`. `dist`, its staging directories, `target`, `.git` and the
app's cargo target directory are always ignored.

With `gitignore` on, trug reads git's ignore files the way git does: the
`.gitignore` files from the repository's root down to each path (so a
`.gitignore` above the project root counts), `.git/info/exclude`, git's global
excludes file, and `.ignore` files, which count outside a git repository too.
A change to a path they ignore is skipped unless a build step read the path or a
module is granted it, so a git-ignored file that the build reads, such as
generated CSS, still rebuilds.

`trug serve` warns at start about `[watch]` entries that do nothing or slow
the dev loop: an `ignore` entry for a path that is always ignored (such as
`"target"` or `"dist"`) or that git's ignore files appear to cover (such as
`"*.db*"` when `.gitignore` lists it), and a `watch` entry naming the project
root (such as `"."`).

## proxy

`[[proxy]]`: forwards requests under a path prefix to a backend. Repeatable;
the first entry whose prefix matches a request wins. See
[The dev server](serve.md#proxies).

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `backend` | URL | required | The backend: `http://`, `https://`, `ws://` or `wss://`. `ws://` and `wss://` mean the same as `http://` and `https://`: every proxy forwards both HTTP requests and WebSocket upgrades. Its path is the prefix trug serves, unless `path` or `paths` is set. |
| `path` | string | the backend's path | The prefix trug serves, starting with `/`. A request's path under it is appended to the backend's path. |
| `paths` | array of strings | `[]` | Prefixes trug serves, each starting with `/`, forwarded as they are: a request's whole path is appended to the backend's path. Not with `path`. |
| `follow_redirects` | bool | `false` | Follow up to 10 backend redirects instead of handing them to the browser. Cookies set on them are lost. See [Proxies](serve.md#proxies). |
| `change_origin` | bool | `false` | Replace the `Origin` header of requests from the pages trug serves with the backend's origin. Requests from other sites keep theirs. |

A prefix must not be empty: a backend without a path needs a `path` or
`paths`. trug's earlier `rewrite` key is now `path`, and `ws` and `no_redirect`
are gone: redirects go to the browser unless `follow_redirects` is set. All three
are errors that say so.

```toml
[[proxy]]
path = "/api"
backend = "http://127.0.0.1:3000/v2"   # /api/users -> http://127.0.0.1:3000/v2/users

[[proxy]]
backend = "http://127.0.0.1:4000"      # /files/a -> http://127.0.0.1:4000/files/a
paths = ["/files/", "/opensearch.xml", "/ws"]
```

## module

`[[module]]`: a [wasm module](../modules.md) whose files go into `dist`.
Repeatable. See [Modules: sandbox, ABI and cache](modules.md).

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `package` | string | required | The module crate's package name. `-` and `_` match alike. |
| `version` | string | | A cargo version requirement, resolved against crates.io. |
| `path` | path | | The module crate's directory. |
| `build` | `"auto"`, `"source"` or `"prebuilt"` | `"auto"` | Where its wasm comes from. `auto` uses the crate's prebuilt wasm when it is a registry or git package that ships one, else builds from source; `source` always builds; `prebuilt` requires the prebuilt wasm. |
| `dir` | path | `"."` | The directory inside `dist` its files are written to. Must stay inside `dist`. |
| `root` | path | `"."` | The directory the module's paths and `read` globs are relative to, itself relative to the project root, such as `".."` for content beside a `site/` directory. Must be an existing directory. See [the sandbox](modules.md#the-sandbox). |
| `read` | array of globs | `[]` | Read grants: the files the module may read, relative to `root`. |
| `env` | array of strings | `[]` | Environment variables the module may read. |
| `limits` | table | see below | Overrides of the run's limits. |
| `config` | table | `{}` | Passed to the module as JSON; trug does not read it. |

Exactly one of `version` and `path` is required. The same package may be
listed more than once, with other `config`, `dir` or grants, but each listing
must give the same `version` or `path` and spell the name the same way.

In `read` globs `*` and `?` stay within one path segment and `**` crosses
them. A glob must be relative and contain no `..`.

`limits` keys, each optional:

| Key | Type | Default | Limits |
| --- | --- | --- | --- |
| `fuel` | integer | `20000000000` | `wasmtime` fuel: a rough cap on instructions a single run may execute (guards against infinite loops). |
| `memory` | integer (bytes) | `268435456` (256 MiB) | The module's linear memory. |
| `read_bytes` | integer (bytes) | `67108864` (64 MiB) | Bytes read through the context in total. |
| `write_bytes` | integer (bytes) | `67108864` (64 MiB) | Bytes written in total. |
| `write_files` | integer | `1000` | Files written. |

Tables, log messages and paths have [fixed limits](modules.md#the-sandbox).

```toml
[[module]]
package = "my-sitemap"
path = "../sitemap"
dir = "meta"
read = ["pages/**/*.md", "Cargo.toml"]
env = ["SITE_URL"]
limits = { fuel = 50000000000 }
config = { base = "https://example.com/" }
```
