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

A grant can also reach into a crate of the app's dependency graph:
`read = ["pkg:sockel/icons/*.svg"]` lets the module read
`pkg:sockel/icons/x-mark.svg`, relative to that crate's directory. A crate the
graph lacks, such as an optional dependency turned off, reads as a missing
folder rather than an error. This needs a module built for ABI 1.2.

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
  `input.dir` is the entry's `dir` inside `dist` (`"."` by default), and
  `input.packages` the crates of the app's graph with a
  `[package.metadata.trug]` table or a `pkg:` grant, each with that table.
- `ctx` is the module's interface to trug: `read`, `read_to_string`, `list`,
  `stat`, `env`, `write`, `include`, `style_section`, `info`, and `warn`. Reads fail with a
  `Denied` error when no grant covers them.
- `export!(run)` exports the newest ABI supported by the `trug-module` version
  you depend on, which must match `abi` in `Cargo.toml`. To stay compatible
  with older trug releases, declare the oldest ABI that has the features you
  use and pass it to `export!`: `export!(run, abi = (1, 0))` with
  `abi = "1.0"`. Calling `ctx.include` requires `1.1`; calling
  `ctx.style_section`, reading `pkg:` paths or using `input.dir` and
  `input.packages` requires `1.2`.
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

### Rust items in the app's style module

A module that writes files the app refers to—hashed file names, say—can hand
the app a typed API for them with `ctx.style_section(source)`. `source` is
Rust items, which trug adds to the app's generated style module, the file
[`[style] classes`](reference/trug-toml.md#style) names (`src/style.rs` by
default):

```rust
fn run(input: trug_module::Input, ctx: &mut trug_module::Context) -> Result<(), String> {
    let svg = ctx.read("logo.svg")?;
    let name = format!("logo-{}.svg", hash(&svg));
    ctx.write(&name, svg)?;
    let url = if input.dir == "." { name } else { format!("{}/{name}", input.dir) };
    ctx.style_section(&format!("pub(crate) const LOGO: &str = {url:?};\n"))?;
    Ok(())
}
```

```rust
// src/style.rs, as trug writes it
// @generated by trug from the app's stylesheets; do not edit.

/// `.app-side-bar`
pub const SIDE_BAR: &str = "app-side-bar";

// trug module `logo`
pub(crate) const LOGO: &str = "logo-3f9a1c0d.svg";
```

- **Where it goes.** trug writes the file after the modules run and before
  cargo: the header, the class constants, then each module's section under a
  line `// trug module `<package>``, in `[[module]]` order. A package listed
  twice is told apart by its `dir`: `// trug module `logo (dir img)``.
- **One section per run.** A second call fails. The section counts against the
  module's write quota. Leave out inner attributes and inner doc comments
  (`//!`); the items sit in the middle of a file.
- **With `[style] classes` off,** an app using such a module still gets
  `src/style.rs`, holding only the module sections. trug refuses to overwrite
  a file there it did not generate; set `[style] classes = "<path>"` to write
  elsewhere. With no module sending a section, nothing is written.
- **The usual rules hold.** The file is written only when it changes, is meant
  to be committed, and `--locked` fails the build when it is stale. `trug
  check` compares only the class constants, since it does not run modules.
- **Prefer `pub(crate)`.** rustc then warns about items the app never uses,
  which is how an app learns a generated variant is dead.

The module must declare `abi = "1.2"`. Without a Rust app, sections are
dropped, as includes are.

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
`cargo publish`. [kick](https://github.com/udoprog/kick)'s `kick publish` does
that for you: it builds the crate for `wasm32-unknown-unknown` the way trug
builds modules and copies the result to the `wasm` path, so keep the file out
of git with `.gitignore`. trug uses it for registry and git packages; a `path` package
still builds from source, so a crate you are working on never runs a stale
binary. `build = "source"` or `build = "prebuilt"` on the `[[module]]` entry
forces one or the other.

The full rules (the sandbox, the ABI and its versioning, limits, the cache)
are in [Modules: sandbox, ABI and cache](reference/modules.md); the design
and its reasoning are in [docs/wasm-modules.md](../docs/wasm-modules.md).

Next: [Icons](icons.md).
