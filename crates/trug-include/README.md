# trug-include

[<img alt="github" src="https://img.shields.io/badge/github-udoprog/trug-8da0cb?style=for-the-badge&logo=github" height="20">](https://github.com/udoprog/trug)
[<img alt="crates.io" src="https://img.shields.io/crates/v/trug-include.svg?style=for-the-badge&color=fc8d62&logo=rust" height="20">](https://crates.io/crates/trug-include)
[<img alt="site" src="https://img.shields.io/badge/site-trug--include-e78ac3?style=for-the-badge" height="20">](https://udoprog.github.io/trug/)
[<img alt="docs.rs" src="https://img.shields.io/badge/docs.rs-trug--include-66c2a5?style=for-the-badge&logoColor=white&logo=data:image/svg+xml;base64,PHN2ZyByb2xlPSJpbWciIHhtbG5zPSJodHRwOi8vd3d3LnczLm9yZy8yMDAwL3N2ZyIgdmlld0JveD0iMCAwIDUxMiA1MTIiPjxwYXRoIGZpbGw9IiNmNWY1ZjUiIGQ9Ik00ODguNiAyNTAuMkwzOTIgMjE0VjEwNS41YzAtMTUtOS4zLTI4LjQtMjMuNC0zMy43bC0xMDAtMzcuNWMtOC4xLTMuMS0xNy4xLTMuMS0yNS4zIDBsLTEwMCAzNy41Yy0xNC4xIDUuMy0yMy40IDE4LjctMjMuNCAzMy43VjIxNGwtOTYuNiAzNi4yQzkuMyAyNTUuNSAwIDI2OC45IDAgMjgzLjlWMzk0YzAgMTMuNiA3LjcgMjYuMSAxOS45IDMyLjJsMTAwIDUwYzEwLjEgNS4xIDIyLjEgNS4xIDMyLjIgMGwxMDMuOS01MiAxMDMuOSA1MmMxMC4xIDUuMSAyMi4xIDUuMSAzMi4yIDBsMTAwLTUwYzEyLjItNi4xIDE5LjktMTguNiAxOS45LTMyLjJWMjgzLjljMC0xNS05LjMtMjguNC0yMy40LTMzLjd6TTM1OCAyMTQuOGwtODUgMzEuOXYtNjguMmw4NS0zN3Y3My4zek0xNTQgMTA0LjFsMTAyLTM4LjIgMTAyIDM4LjJ2LjZsLTEwMiA0MS40LTEwMi00MS40di0uNnptODQgMjkxLjFsLTg1IDQyLjV2LTc5LjFsODUtMzguOHY3NS40em0wLTExMmwtMTAyIDQxLjQtMTAyLTQxLjR2LS42bDEwMi0zOC4yIDEwMiAzOC4ydi42em0yNDAgMTEybC04NSA0Mi41di03OS4xbDg1LTM4Ljh2NzUuNHptMC0xMTJsLTEwMiA0MS40LTEwMi00MS40di0uNmwxMDItMzguMiAxMDIgMzguMnYuNnoiPjwvcGF0aD48L3N2Zz4K" height="20">](https://docs.rs/trug-include)
[<img alt="build status" src="https://img.shields.io/github/actions/workflow/status/udoprog/trug/ci.yml?branch=main&style=for-the-badge" height="20">](https://github.com/udoprog/trug/actions?query=branch%3Amain)

Compile files that [trug] build modules include into an app.

A module adds files to its *include set* with `Context::include` (module ABI
1.1). trug writes the set to `<target>/trug/include/<app>/` before it runs cargo,
and passes that directory to the build as `TRUG_INCLUDE_DIR`. From the app's
`build.rs`, [`include()`] copies one file from there into `OUT_DIR`, where the
app compiles it in:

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
static MANUAL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/manual.json"));
```

[`include()`] tells cargo to rerun the build script when `TRUG_INCLUDE_DIR`
or the included file changes, so `trug build` and `trug serve` rebuild the
app when a module includes something new. Printing a `rerun-if` line also
turns off cargo's default of rerunning the script on any change in the
package; a build script that relies on that prints its own
`cargo::rerun-if-changed` lines.

Outside trug (`cargo build`, `cargo test`, clippy, rust-analyzer)
`TRUG_INCLUDE_DIR` is unset. [`include()`] then quietly writes the `fallback`
you give, so those builds still compile. When it is set
but holds no such file, no module included it, and [`include()`] fails with
an error that says so.

[`include()`]: https://docs.rs/trug-include/latest/trug_include/fn.include.html
[trug]: https://crates.io/crates/trug
