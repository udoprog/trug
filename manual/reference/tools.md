# Build tools and the cache

trug needs two external tools for a Rust app, wasm-bindgen and wasm-opt, and
finds or fetches them itself. Downloads are checked against a sha256 and
cached, so later builds need no network. One that receives nothing for a minute
fails. `--debug` prints the path of each tool a build uses.

## wasm-bindgen

Always uses the exact version of the `wasm-bindgen` crate locked in the app's
`Cargo.lock`, since the CLI and crate versions must match. A build fails when
the app does not depend on `wasm-bindgen`. trug tries, in order:

1. `wasm-bindgen` on `PATH`, if `wasm-bindgen --version` prints exactly that
   version;
2. the cached one, `<cache>/wasm-bindgen/<version>/bin/wasm-bindgen`;
3. the prebuilt release from
   [wasm-bindgen's releases](https://github.com/wasm-bindgen/wasm-bindgen/releases),
   checked against its `.sha256sum`, extracted into the cache. Releases up to
   0.2.87 publish none, and get a warning instead;
4. `cargo install wasm-bindgen-cli --locked --version <version> --root <cache>/wasm-bindgen/<version>`.

Prebuilts exist for Linux (x86_64 and aarch64, musl builds), macOS (x86_64 and
aarch64) and Windows (x86_64). On other hosts, or when the download fails
(with a warning), trug goes straight to `cargo install`.

## wasm-opt

Run as `wasm-opt -Oz` on `--release` builds of an app, with the wasm features
current wasm-bindgen output uses enabled (bulk memory, non-trapping
float-to-int, reference types, sign extension, mutable globals, multivalue).
Dev builds and `[build] wasm_opt = false` skip it. trug uses the first of:

1. `wasm-opt` on `PATH`, whatever its version;
2. the cached one, `<cache>/binaryen/version_134.a/bin/wasm-opt`;
3. binaryen `version_134.a` from
   [binaryen's releases](https://github.com/WebAssembly/binaryen/releases),
   which must match the sha256 trug has for it, extracted into the cache with
   the libraries it needs.

Prebuilts exist for Linux and macOS (x86_64 and aarch64) and Windows (x86_64
and aarch64). If `wasm-opt` cannot be found or downloaded, trug prints a
warning and stages the unoptimized `.wasm`; the build still succeeds.

## The cache directory

`<cache>` is the first of:

1. `$TRUG_CACHE_DIR`;
2. `$XDG_CACHE_HOME/trug`;
3. `~/.cache/trug`.

An empty variable counts as unset, and a relative `XDG_CACHE_HOME` is ignored.
Without a home directory either, a build that needs a tool from the cache fails
and asks for `TRUG_CACHE_DIR`.

| Path | Holds |
| --- | --- |
| `wasm-bindgen/<version>/` | wasm-bindgen CLIs, one per version |
| `binaryen/version_134.a/` | wasm-opt and its libraries |
| `modules/compiled/` | compiled module code, by wasm sha256 |
| `modules/out/` | cached module outputs and their traces |

Each tool is installed into a temporary directory and renamed into place, so a
cached tool is always complete. Builds that need the same tool at once wait for
the first to install it. `trug clean --tools` removes the whole cache
directory; the next build fetches what it needs again. It refuses a cache
directory that is or contains the home directory or
[something the build needs](dist.md#which-directories-can-be-dist).

Per-project caches (wasm-bindgen and wasm-opt output, the modules' workspace)
live under the app's cargo target directory instead; see
[The build and dist](dist.md#build-caches).
