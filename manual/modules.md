# Wasm modules

A *module* is a small WebAssembly program, shipped as a Rust crate, that trug
runs during a build to generate files—either static files in `dist` (such as an
`install.sh`, a sitemap, or a search index) or generated files that your Rust
app compiles in directly.

Modules run inside a sandbox. They can read only the files and environment
variables you explicitly grant them, have no clock, network, or randomness, and
their outputs are cached against the exact inputs they read.

## Using a module

Name it in `Trug.toml`:

```toml
[[module]]
package = "reinstallme-trug"
version = "0.1"
config = { name = "trug", repo = "udoprog/trug", platforms = ["x86_64-linux", "aarch64-macos"], version = "semver", windows = "zip" }
```

- `package` and `version` pick the crate from crates.io, as a cargo
  dependency would. `path = "../my-module"` uses a local crate instead.
- `config` is passed to the module as is. What it takes is up to the module;
  see its documentation.

The next `trug build` resolves the module, fetches or builds its wasm, runs it
and writes its files into `dist` (here `dist/install.sh`). The build report
lists each module, whether it was prebuilt or built from source, and what it
wrote.

trug resolves modules in a separate hidden Cargo workspace so their
dependencies never conflict with your app's, and writes their lock file to
`Trug.lock` beside `Trug.toml`. Commit `Trug.lock`: it pins the exact versions
of the modules that generate files you publish. `trug modules update` moves it
to the newest versions `Trug.toml` allows, `trug modules outdated` lists the
modules behind the newest release on crates.io, and `--locked` fails a build
that would change it.

### Granting access

By default, a module cannot read any files or environment variables. Grant
access explicitly in `Trug.toml`, using globs relative to `Trug.toml` (or to
`root`, if your `Trug.toml` lives in a subdirectory such as `site/` and the
module needs files beside it via `root = ".."`):

```toml
[[module]]
package = "my-sitemap"
version = "1"
read = ["pages/**/*.md"]
env = ["SITE_URL"]
```

A read or environment lookup that no grant covers fails inside the module
(which may choose to continue without it) and prints a warning naming the grant
that would allow it. `dist`, the target directory, and `Trug.lock` are never
readable, even with a grant.

### Where the output goes

Files land in `dist` under the names the module gives them, unhashed, since
files like `install.sh` need stable URLs. `dir = "downloads"` puts them under
`dist/downloads/` instead. Two modules, or a module and another build step,
writing the same file is an error.

### Caching

A module's run is cached in trug's cache with what it read. The next build
checks those files and variables again and, when none changed, reuses the
output without running the module. `trug serve` also watches the files a
module read and the directories its grants name, so editing a granted file
rebuilds.

## Writing a module

A module is a `cdylib` library crate compiled to `wasm32-unknown-unknown` using
the [`trug-module`](https://docs.rs/trug-module) crate. It declares the module
*ABI* (Application Binary Interface—the versioned contract between trug and the
module) in `[package.metadata.trug.module]`:

```toml
[package]
name = "readme-copy"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
trug-module = "0.2"

[package.metadata.trug.module]
abi = "1.1"
```

```rust
use trug_module::musli::Decode;

#[derive(Decode)]
#[musli(crate = trug_module::musli)]
struct Config {
    #[musli(default)]
    out: Option<String>,
}

fn run(input: trug_module::Input, ctx: &mut trug_module::Context) -> Result<(), String> {
    let config: Config = input.config()?;
    let readme = ctx.read_to_string("README.md")?;
    ctx.write(config.out.as_deref().unwrap_or("readme.txt"), readme)?;
    Ok(())
}

trug_module::export!(run);
```

- `input.config()` decodes the `[[module]]` entry's `config` table into your
  struct using `musli`, and fails on a key the struct has no field for, so a
  misspelt key is reported rather than ignored. `input.config_lenient()` skips
  such keys. `input.package` gives the app's package metadata (name,
  version, repository), or `None` for a static site without a Rust app;
  `input.release` tells you whether this is a `--release` build.
- `ctx` is the module's interface to trug: `read`, `read_to_string`, `list`,
  `stat`, `env`, `write`, `include`, `info`, and `warn`. Reads fail with a
  `Denied` error when no grant covers them.
- `export!(run)` exports the newest ABI supported by the `trug-module` version
  you depend on, which must match `abi` in `Cargo.toml`. To stay compatible
  with older trug releases, declare the oldest ABI that has the features you
  use and pass it to `export!`: `export!(run, abi = (1, 0))` with
  `abi = "1.0"`. Calling `ctx.include` requires `1.1`.
- Returning `Err` fails the build with your error message.

Try it from an app with a path dependency, which always builds from source:

```toml
[[module]]
package = "readme-copy"
path = "../readme-copy"
read = ["README.md"]
```

### Files the app compiles in

Files written with `ctx.write` go into `dist` and are fetched over HTTP after
the app starts. When you want the app to have generated data immediately on
first render—with no network request—a module can call `ctx.include(path, bytes)`
instead.

trug writes every module's included files into `<target>/trug/include/<app>/`
(`<app>` a hash of the app's manifest path) before running Cargo, and passes that path in `TRUG_INCLUDE_DIR`. Your app's `build.rs`
copies the file into Cargo's `OUT_DIR` using the
[`trug-include`](https://docs.rs/trug-include) crate, and your Rust code embeds
it with `include_str!` or `include!`:

```toml
[build-dependencies]
trug-include = "0.2"
```

```rust
// build.rs
fn main() -> Result<(), trug_include::Error> {
    trug_include::include("manual.json", b"{}")?;
    Ok(())
}
```

```rust
// src/lib.rs
static MANUAL: &str = include_str!(concat!(env!("OUT_DIR"), "/manual.json"));
```

When an include changes, `trug build` and `trug serve` rebuild the app. Under
plain `cargo build`, `cargo test` or rust-analyzer `TRUG_INCLUDE_DIR` is unset;
the build script then uses the fallback you gave and prints a warning.

### Publishing a prebuilt wasm

Building a module from source needs the `wasm32-unknown-unknown` target and a
compile on every machine that uses it. A published module can ship its wasm
instead:

```toml
[package.metadata.trug.module]
abi = "1.1"
wasm = "trug/module.wasm"
```

The file must be in the package's `include`, and rebuilt before every
`cargo publish`. trug uses it for registry and git packages; a `path` package
still builds from source, so a crate you are working on never runs a stale
binary. `build = "source"` or `build = "prebuilt"` on the `[[module]]` entry
forces one or the other.

The full rules (the sandbox, the ABI and its versioning, limits, the cache)
are in [Modules: sandbox, ABI and cache](reference/modules.md); the design
and its reasoning are in [docs/wasm-modules.md](../docs/wasm-modules.md).

Next: [Moving from trunk](from-trunk.md).
