# Environment variables

## Read by trug

| Variable | Used by | Does |
| --- | --- | --- |
| `TRUG_CACHE_DIR` | every build, `trug clean --tools` | The cache of downloaded tools and module runs. See [the cache directory](tools.md#the-cache-directory). |
| `XDG_CACHE_HOME` | the same | Without `TRUG_CACHE_DIR`, the cache is `$XDG_CACHE_HOME/trug`. |
| `HOME` | the same | Without either, the cache is `$HOME/.cache/trug`. |
| `NO_COLOR` | output | Set and not empty: no colour without `--color`. |
| `TRUG_COLOR` | output | `auto`, `always` or `never`: as `--color`, when it is not given. |
| `TRUG_PLAIN` | output | `1`: as `--plain`. |
| `RUST_LOG` | output | Which logs to show, such as `debug`. |
| `PATH` | builds | Where `cargo`, hook commands, `wasm-bindgen` and `wasm-opt` are looked up. |

cargo itself reads its own variables (`CARGO_TARGET_DIR`, `RUSTFLAGS`,
`CARGO_BUILD_JOBS` and the rest) as usual, for the app and the modules'
workspace alike.

## Set by trug

| Variable | Set for | Value |
| --- | --- | --- |
| `TRUG_STAGING_DIR` | `[[hooks]]` commands | The staging directory that becomes `dist` if the build succeeds. A hook may write files into it. |
| `TRUG_INCLUDE_DIR` | the app's `cargo build` | Directory (`<target>/trug/include/<app>`, `<app>` a hash of the app's manifest path) holding files emitted via `ctx.include` by build modules, read from `build.rs` with [`trug-include`](https://docs.rs/trug-include). See [Includes](modules.md#includes). |
| `CARGO_TERM_PROGRESS_WHEN`, `CARGO_TERM_PROGRESS_WIDTH` | the app's `cargo build`, when stderr is a terminal | `always` and the terminal's width, so Cargo's progress bar shows through trug. |

## Read by modules

A module sees only the variables its `[[module]]` entry lists in `env`. See
[the sandbox](modules.md#the-sandbox).

## Read by the installer

The `install.sh` at <https://udoprog.github.io/trug/install.sh> reads:

| Variable | Default | Does |
| --- | --- | --- |
| `TRUG_INSTALL_DIR` | `$HOME/.local/bin` | Where to install `trug`. |
| `TRUG_VERSION` | the latest release | A release to install instead, such as `0.1.6`. |
