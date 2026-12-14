# trug-module

[<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
[<img alt="crates.io" src="https://img.shields.io/crates/v/trug-module.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-module)
[<img alt="site" src="https://img.shields.io/badge/site-trug--module-e78ac3?style=for-the-badge" height="20">](https://udoprog.github.io/trug/)
[<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--module-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-module)
[<img alt="build status" src="https://img.shields.io/github/actions/workflow/status/udoprog/trug/ci.yml?branch=main&style=for-the-badge" height="20">](https://github.com/udoprog/trug/actions?query=branch%3Amain)

Write [trug](https://crates.io/crates/trug) build modules.

A module is a `cdylib` built for `wasm32-unknown-unknown` that trug runs in
a sandbox during a build. It sees the project only through a [`Context`],
which checks every call against the grants in `Trug.toml`, adds files to
`dist` with [`Context::write`], and hands files to the app's own build with
[`Context::include`].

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

Structured data crosses the ABI as JSON, encoded and decoded with
[`musli::json`]. A module's own types derive [`musli::Decode`]; the
re-exported [`musli`] needs `#[musli(crate = trug_module::musli)]`, or the
module can depend on `musli` itself. Fields are matched by name, and an
optional field needs `#[musli(default)]`. A config key the struct has no
field for fails [`Input::config`], so a misspelt key is not ignored;
[`Input::config_lenient`] skips it instead.

The module crate opts in with `crate-type = ["cdylib", "rlib"]` and:

```toml
[package.metadata.trug.module]
abi = "1.1"
```

The `abi` is the module ABI version, `major.minor`, and must equal what the
module's `trug_abi` export returns. [`export!`] exports [`ABI`], the newest
version this crate speaks; a module that needs no newer minor than an older
trug speaks may declare that one instead, with `export!(run, abi = (1, 0))`,
so that trug loads it too. A trug speaking `H.h` loads a module built for
`M.m` when `M == H` and `m <= h`.

| ABI | adds |
|---|---|
| `1.0` | `read`, `list`, `stat`, `env`, `write`, `info`, `warn` |
| `1.1` | [`Context::include`]; a module that calls it declares `abi = "1.1"` |
| `1.2` | [`Context::style_section`], [`Input::dir`], and `pkg:<crate>/<path>` reads with [`Input::packages`]; a module that calls `style_section` declares `abi = "1.2"` |

[`Context`]: https://docs.rs/trug-module/latest/trug_module/struct.Context.html
[`Context::write`]: https://docs.rs/trug-module/latest/trug_module/struct.Context.html#method.write
[`Context::include`]: https://docs.rs/trug-module/latest/trug_module/struct.Context.html#method.include
[`musli::json`]: https://docs.rs/musli/latest/musli/json/index.html
[`musli::Decode`]: https://docs.rs/musli/latest/musli/trait.Decode.html
[`musli`]: https://docs.rs/musli/latest/musli/index.html
[`Input::config`]: https://docs.rs/trug-module/latest/trug_module/struct.Input.html#method.config
[`Input::config_lenient`]: https://docs.rs/trug-module/latest/trug_module/struct.Input.html#method.config_lenient
[`export!`]: https://docs.rs/trug-module/latest/trug_module/macro.export.html
[`ABI`]: https://docs.rs/trug-module/latest/trug_module/constant.ABI.html
[`Context::style_section`]: https://docs.rs/trug-module/latest/trug_module/struct.Context.html#method.style_section
[`Input::dir`]: https://docs.rs/trug-module/latest/trug_module/struct.Input.html#structfield.dir
[`Input::packages`]: https://docs.rs/trug-module/latest/trug_module/struct.Input.html#structfield.packages
