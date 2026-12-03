# Sass: `pkg:` URLs and the features module

trug compiles Sass with [sasso](https://crates.io/crates/sasso), a pure-Rust
compiler, both for `rel="scss"` directives and for `trug css`. On top of the
file system it resolves `pkg:` URLs to the crates that
[ship styles](crate-metadata.md#styles).

## URL forms

| URL | Loads |
| --- | --- |
| `pkg:<crate>` | The crate's entry (`entry` in its metadata). |
| `pkg:<crate>/<path>` | A stylesheet in the crate's style directory. |
| `pkg:<crate>/features` | The generated [features module](#the-features-module). |
| anything else | Relative to the containing file, then each `-I` load path. |

```scss
@use "pkg:widgets" as w;
@use "pkg:widgets/buttons";
@use "pkg:widgets/features" as f;
@use "local/mixins";
```

- `<crate>` matches with `-` and `_` alike. A crate that ships no styles (or
  is not in the build) is an error that lists the crates that do.
- The bare `pkg:<crate>` form needs an explicit namespace in sasso: `as w` or
  `as *`.
- `<path>` resolves as Sass resolves files: partials (`_buttons.scss`), the
  `.scss` extension and index files (`buttons/_index.scss`). It must stay inside
  the crate: an absolute path or `..` is an error, as is a path that names no
  stylesheet.
- Relative URLs in a crate's stylesheets resolve against the file they are
  in, so they find the crate's own files.
- A file is loaded once however it is reached, so `pkg:widgets/buttons` and a
  relative `buttons` from inside `widgets` are the same module.
- A [gated](crate-metadata.md#gate) stylesheet whose feature is off loads as an
  empty stylesheet, by any route.

## The features module

`pkg:<crate>/features` is generated for every crate that ships styles. It
describes the crate as this build resolved it.

| Member | Type | Value |
| --- | --- | --- |
| `$features` | map | Each enabled feature of the crate, mapped to `true`. `()` when none is. |
| `enabled($feature)` | function | Whether `$feature` is enabled. |
| `$name` | string | The crate's name, with `_` written as `-`. |
| `$version` | string | The crate's version. |

```scss
@use "pkg:widgets/features" as f;

@if f.enabled("table") {
  .table { border-collapse: collapse; }
}

/* widgets #{f.$version} */
```

Enabled features come from Cargo's dependency resolution via `cargo metadata`,
run with the app's Cargo flags, so they match what `cargo tree -e features`
reports for that build (`default` is included when default features are on).

## Output

- Warnings and `@debug` lines are printed as `warning:` and `debug:` lines.
- Source maps, when asked for (dev builds of `rel="scss"`, or
  `trug css --embed-source-map`), are appended inline as a base64
  `sourceMappingURL` comment with the sources embedded.
- `trug css --style compressed` compresses. `rel="scss"` output is always
  expanded.
