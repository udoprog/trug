# The build and dist

What `trug build` (and each rebuild of `trug serve`) does, in order, and what
it leaves in `dist`.

## Steps

| Step | Runs when | Does |
| --- | --- | --- |
| `hooks` | `Trug.toml` has `[[hooks]]` | Each hook, in order, in the project root. A hook with `inputs` is skipped when they and its outputs are unchanged. |
| `styles` | the page has `scss` or `css` directives | Compiles or copies each stylesheet into staging. |
| `modules` | `Trug.toml` has `[[module]]` | Resolves, obtains and runs each module; writes their files. See [Modules](modules.md). |
| `cargo` | the page is an app | `cargo build --target wasm32-unknown-unknown` with the app's flags (`--release`, `--jobs`, features, `--locked`, `--offline`). |
| `wasm-bindgen` | the page is an app | `wasm-bindgen --target web --no-typescript` on the wasm cargo built. |
| `wasm-opt` | an app, `--release`, and `[build] wasm_opt` is not `false` | Runs `wasm-opt -Oz` on `wasm-bindgen`'s output. If `wasm-opt` is unavailable, trug prints a warning and stages the unoptimized `.wasm`. |
| `output` | always | Copies the app's wasm and JS, the static files and icons into staging, and writes `index.html`. |
| `swap` | always | Replaces `dist` with staging. |

The page is an app when it has a `rel="rust"` directive or a `Cargo.toml`
beside it. Before any step runs, trug reads the page and checks its
directives, so a bad directive fails before the hooks.

The terminal shows each step with its time as it finishes; a failed step is
named, with the command that failed. The build ends with a list of the files
written, with sizes plain and gzipped, whether wasm-opt ran (and the sizes
before and after), each module's run, and the total time.

## Staging and the swap

Each build writes into a fresh hidden directory beside `dist`, named
`.<dist>.trug-*`. When every step has succeeded, it takes `dist`'s place:
where the platform supports an atomic exchange (Linux), the two swap in one
step, so there is never a moment without a complete `dist`; elsewhere, the old
`dist` is moved aside and staging renamed over it. A failed build removes its
staging directory and leaves `dist` untouched. Leftovers from a killed build
are removed by the next build and by `trug clean`.

## What dist holds

| File | Name | From |
| --- | --- | --- |
| The page | `index.html` | the page with its directives replaced |
| App JS | `<name>-<hash>.js` | wasm-bindgen |
| App wasm | `<name>_bg-<hash>.wasm` | wasm-bindgen, optimized by wasm-opt on release builds |
| JS snippets | `snippets/` | wasm-bindgen's `snippets` directory, when the app has inline JS |
| Stylesheets | `<stem>-<hash>.css` | `scss` and `css` directives |
| Icons | `<stem>-<hash>.<ext>` | `icon` directives |
| Directories | their `data-target-path` | `copy-dir` directives |
| Files | their `href` or `data-target-path` | `copy-file` directives |
| Module files | `<dir>/<path>` as the module names them | `[[module]]` entries |

- `<name>` is the stem of the wasm cargo built: for a `cdylib`, the library
  name with `-` written as `_`.
- `<hash>` is the first 16 hex digits of the file's SHA-256 hash, so a filename
  changes whenever its contents change.
- A module writing a file another step also writes is an error.

## Build caches

- wasm-bindgen's output is cached under `<target>/trug/bindgen/`, keyed by the
  wasm and the wasm-bindgen version, and so is wasm-opt's. A rebuild whose wasm
  did not change runs neither.
- The modules' workspace lives under `<target>/trug/modules/`.

`<target>` is the app's cargo target directory, or `target` beside
`Trug.toml` without an app. The tools themselves are cached elsewhere; see
[Build tools and the cache](tools.md).
