# Installing

trug is a single binary. Alongside a standard Rust toolchain, you do not need
to install Node, dart-sass, or `wasm-bindgen` yourself.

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

On Windows, download the zip archive from the
[releases page](https://github.com/udoprog/trug/releases) and put `trug.exe` on
your `PATH`.

## From source

trug is also on crates.io:

```sh
cargo install trug
```

## The wasm target

Rust compiles browser apps to the `wasm32-unknown-unknown` WebAssembly target.
Add it once with `rustup`:

```sh
rustup target add wasm32-unknown-unknown
```

trug automatically downloads and caches the remaining WebAssembly tools on the
first build that needs them: `wasm-bindgen` (which generates the JavaScript
loader for your WebAssembly) and `wasm-opt` (which shrinks release builds).
Once cached, later builds work offline. See
[Build tools and the cache](reference/tools.md).

## Staying up to date

```sh
trug update
```

Running `trug update` replaces the active binary with the latest release for
your platform, or prints that it is already up to date. It refuses to replace a
binary installed under `/usr` (other than `/usr/local`), or under
`Program Files` on Windows, where a system package manager owns it; update it
through that package manager instead.

Next: [A first app](first-app.md).
