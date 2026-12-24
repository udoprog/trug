# The build and dist

What `trug build` (and each rebuild of `trug serve`) does, in order, and what
it leaves in `dist`.

## Steps

| Step | Runs when | Does |
| --- | --- | --- |
| `hooks` | `Trug.toml` has `[[hooks]]` | Each hook, in order, in the project root. A hook with `inputs` is skipped when they and its outputs are unchanged. |
| `styles` | the page has `scss` or `css` directives | Compiles or copies each stylesheet into staging. |
| `modules` | `Trug.toml` has `[[module]]` | Resolves, obtains and runs each module; writes their files. See [Modules](modules.md). |
| classes | `[style] classes` is on, or a module sends a [style section](../modules.md#rust-items-in-the-apps-style-module) | Writes the app's class constants and the modules' sections when they changed (fails under `--locked` instead). See [`[style]`](trug-toml.md#style). |
| `cargo` | the page is an app | `cargo build --target wasm32-unknown-unknown` with the app's flags (`--release`, `--jobs`, features, `--locked`, `--offline`). |
| `wasm-bindgen` | the page is an app | `wasm-bindgen --target web --no-typescript` on the wasm cargo built. |
| `wasm-opt` | an app, `--release`, and `[build] wasm_opt` is not `false` | Runs `wasm-opt -Oz` on `wasm-bindgen`'s output. If `wasm-opt` is unavailable, trug prints a warning and stages the unoptimized `.wasm`. |
| `output` | always | Copies the app's wasm and JS, the static files and icons into staging, reads the stylesheets `data-cargo-out` links name from the build scripts' `OUT_DIR`, writes `index.html` (and its `[build] not_found` copy), and writes the [manifest](#the-manifest). |
| `swap` | always | Replaces `dist` with staging. |

The page is an app when it has a `rel="rust"` directive or a `Cargo.toml`
beside it. Before any step runs, trug reads the page and checks its
directives and `[build] not_found`, so a bad one fails before the hooks. The
files and directories the directives copy may be written by a hook; a missing
one fails before cargo runs.

The terminal shows the step that is running, and keeps a line with the time of
those that took a while (every step with `-v`); a failed step is named, with
the command that failed. The build ends with a table of the files written, with
their sizes plain and gzipped and the wasm's before wasm-opt, one of the
stylesheets and one of each module's run.

## Staging and the swap

Each build writes into a fresh hidden directory beside `dist`, named
`.<dist>.trug-*`. When every step has succeeded, it takes `dist`'s place:
where the platform supports an atomic exchange (Linux), the two swap in one
step, so there is never a moment without a complete `dist`; elsewhere, the old
`dist` is moved aside and staging renamed over it. Windows does not move a
directory while a file in it is open, so there the build tries again for half a
second, and then fails. A failed build removes its staging directory and leaves
`dist` untouched. Leftovers from a killed build are removed by the next build and
by `trug clean`.

Builds into the same `dist` may overlap, such as a `trug build` while
`trug serve` rebuilds. Each has staging of its own, and `dist` is the output of
the one that finished last. A running build holds a lock on a file beside its
staging directory, which is how another build or `trug clean` knows to leave
both alone.

### Which directories can be dist

Replacing `dist` deletes everything that was in it, so before any step runs,
the build fails, and deletes nothing, when `dist`:

- is or contains the project root, the current directory, the page, the source
  of one of its directives, the app's `Cargo.toml`, `src` or `build.rs`, the
  crate of a [path module](modules.md) or a `[style] sources` path;
- is or contains `<target>/trug`, or is one of the directories trug keeps
  [its caches](#build-caches) in there (`bindgen`, `include` and `modules`) or
  inside one. Set `dist` to another directory: any other one below
  `<target>/trug`, such as `<target>/trug/dist`, is fine;
- is a directory that is not empty and has no `.trug/manifest.json`, so trug did
  not build it: another tool's output, a trug's too old to write
  [the manifest](#the-manifest), or something else altogether. Delete it if
  nothing in it matters, or run `trug clean`, which deletes it whole;
- is a file.

The first two rules hold for `trug clean` as well, and the second for
`trug check`.

`dist` may be a symbolic link to a directory, such as a web root. The link stays
as it is, and the directory it points at is what is replaced, with staging
beside that directory. `trug clean` empties it, but only when trug built what is
in it.

## What dist holds

| File | Name | From |
| --- | --- | --- |
| The page | `index.html` | the page with its directives replaced |
| App JS | `<name>-<hash>.js` | wasm-bindgen |
| App wasm | `<name>_bg-<hash>.wasm` | wasm-bindgen, optimized by wasm-opt on release builds |
| JS snippets | `snippets/` | wasm-bindgen's `snippets` directory, when the app has inline JS |
| Stylesheets | `<stem>-<hash>.css` | `scss` and `css` directives, `data-cargo-out` ones included |
| Icons | `<stem>-<hash>.<ext>` | `icon` directives |
| Directories | their `data-target-path` | `copy-dir` directives |
| Files | their `href` or `data-target-path` | `copy-file` directives |
| Module files | `<dir>/<path>` as the module names them | `[[module]]` entries |
| Not-found page | `[build] not_found` | a copy of `index.html`, when it is set |
| Manifest | `.trug/manifest.json` | what the build wrote; see below |

- `<name>` is the stem of the wasm cargo built: for a `cdylib`, the library
  name with `-` written as `_`.
- `<hash>` is the first 16 hex digits of the file's SHA-256 hash, so a filename
  changes whenever its contents change. In the page's URLs, what is special in a
  URL is percent-encoded: `a b.css` is linked as `a%20b-<hash>.css`.
- A module writing a file another step also writes is an error, and so is
  any step writing the `not_found` path or anything under `.trug`.

## The manifest

`dist/.trug/manifest.json` describes the build for tools that put its output
into something larger, such as a site generator that wraps its own pages
around the app, so they need not parse `index.html` or guess at file names:

```json
{
  "version": 1,
  "public_url": "/",
  "index": "index.html",
  "not_found": "404.html",
  "head": "<title>App</title>\n<link rel=\"modulepreload\" href=\"/app-1f2e….js\" crossorigin>…",
  "app": { "js": "app-1f2e….js", "wasm": "app_bg-9a8b….wasm" },
  "files": [
    { "path": "404.html", "kind": "html", "size": 512, "sha256": "…" },
    { "path": "app-1f2e….js", "kind": "js", "size": 20480, "sha256": "…" },
    …
  ]
}
```

| Field | Holds |
| --- | --- |
| `version` | The manifest's format, `1`. It goes up when a field changes meaning or goes away; new fields may be added without it. |
| `public_url` | The prefix of every URL in the page. |
| `index` | The page, relative to `dist`: `index.html`. |
| `not_found` | The `[build] not_found` copy, or `null`. |
| `head` | What is between the page's `<head>` and `</head>`, trimmed: the stylesheets, the app's loader and the page's own head content, ready to put into another page's `<head>`. |
| `app` | The app's `js` and `wasm`, relative to `dist`, or `null` when the page has no Rust app. |
| `files` | Every file in `dist` but the manifest, by `path` (relative, `/`-separated): its `kind` (`html`, `js`, `wasm`, `style`, `icon`, `asset` for a file in a copied directory, `file` for a copied file or a hook's, `module`), its `size` in bytes, and the hex SHA-256 of its contents. |

## Build caches

- wasm-bindgen's output is cached under `<target>/trug/bindgen/`, keyed by the
  app, the wasm and the wasm-bindgen version, and so is wasm-opt's, keyed by its
  arguments and the version trug downloads as well. A rebuild whose wasm did not change runs
  neither. Each app keeps the three outputs it used last.
- The modules' workspace lives under `<target>/trug/modules/`.

`trug clean` removes both, but for the output of an app which another trug is
building.

`<target>` is the app's cargo target directory, or `target` beside
`Trug.toml` without an app. The tools themselves are cached elsewhere; see
[Build tools and the cache](tools.md).
