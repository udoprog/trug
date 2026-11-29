# Wasm modules

A *module* is a small program, shipped as a Rust crate, that trug runs during
the build to write files into `dist`: an `install.sh` rendered from your
release settings, a sitemap, a search index. Modules run in a sandbox. They
see only the files and environment variables you grant them, have no clock,
network or randomness, and their output is cached against exactly what they
read.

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

trug resolves modules in a cargo workspace of its own, separate from your
app's, and writes its lock file to `Trug.lock` beside `Trug.toml`. Commit
`Trug.lock`: it pins the exact versions of the programs that generate files
you publish. `trug modules update` moves it to the newest versions `Trug.toml`
allows, and `--locked` fails a build that would change it.

### Granting access

A module that reads project files needs a grant. Globs are relative to
`Trug.toml`:

```toml
[[module]]
package = "my-sitemap"
version = "1"
read = ["pages/**/*.md"]
env = ["SITE_URL"]
```

A call the grants do not cover fails inside the module (which may carry on
without it) and shows up as a warning naming the grant that would allow it.
`dist`, the target directory and `Trug.lock` are never readable.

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

A module is a `cdylib` built for `wasm32-unknown-unknown` on top of the
[`trug-module`](https://docs.rs/trug-module) crate:

```toml
[package]
name = "readme-copy"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib", "rlib"]

[dependencies]
trug-module = "0.1"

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
  own type. `input.package` is the app's package (name, version, repository),
  or `None` for a site without a Rust app; `input.release` says whether this is
  a `--release` build.
- `ctx` is everything the module can do: `read`, `read_to_string`, `list`,
  `stat`, `env`, `write`, `include`, `info` and `warn`. The reads fail with a
  `Denied` error when the grants do not cover them.
- `export!(run)` exports the newest ABI the `trug-module` you build against
  speaks, which must equal `abi`. To be loadable by older trugs, declare the
  oldest ABI with everything you use and pass it on:
  `export!(run, abi = (1, 0))` with `abi = "1.0"`. `include` needs `1.1`.
- Returning `Err` fails the build with your message.

Try it from an app with a path dependency, which always builds from source:

```toml
[[module]]
package = "readme-copy"
path = "../readme-copy"
read = ["README.md"]
```

### Files the app compiles in

A file in `dist` is fetched by the app after it starts. A module can instead
hand a file to the app's own build with `ctx.include(path, bytes)`, so the app
compiles it in and has it on first render, with no request. trug writes the
module's includes to `<target>/trug/include/` before it runs cargo, and names
that directory in `TRUG_INCLUDE_DIR`. The app's `build.rs` copies the file
into `OUT_DIR` with the [trug-include](https://docs.rs/trug-include) crate:

```toml
[build-dependencies]
trug-include = "0.1"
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
