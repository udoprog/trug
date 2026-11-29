# Installing

trug is a single binary. It needs a Rust toolchain to build your app, and
nothing else: no Node, no dart-sass, no wasm-bindgen install of your own.

## The installer

On Linux (x86_64) and macOS (aarch64), the installer downloads the latest
release into `~/.local/bin`:

```sh
curl -fsSL https://udoprog.github.io/trug/install.sh | sh
```

Two environment variables change what it does:

- `TRUG_INSTALL_DIR` installs somewhere else.
- `TRUG_VERSION` installs a given release instead of the latest.

```sh
curl -fsSL https://udoprog.github.io/trug/install.sh | TRUG_INSTALL_DIR=/opt/bin TRUG_VERSION=0.1.6 sh
```

On Windows, download the zip from the
[releases](https://github.com/udoprog/trug/releases) and put `trug.exe` on your
`PATH`.

## From source

trug is also on crates.io:

```sh
cargo install trug
```

## The wasm target

Apps are built for `wasm32-unknown-unknown`. Add the target once:

```sh
rustup target add wasm32-unknown-unknown
```

trug fetches the other tools it needs (wasm-bindgen and wasm-opt) on the first
build that needs them and caches them, so later builds work offline. See
[Build tools and the cache](reference/tools.md).

## Staying up to date

```sh
trug update
```

replaces the running binary with the latest release for your platform, or says
it is already up to date. It refuses to replace a binary under `/usr` (other
than `/usr/local`), since a package manager owns those; update it through that
instead.

Next: [A first app](first-app.md).
