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
- When more than one version of `<crate>` ships styles, the
  [containing file decides](#which-version) which one it names.
- The bare `pkg:<crate>` form needs an explicit namespace in sasso: `as w` or
  `as *`.
- `<path>` resolves as Sass resolves files: partials (`_buttons.scss`), the
  `.scss` extension and index files (`buttons/_index.scss`). It must stay inside
  the crate: an absolute path or `..` is an error, as is a path that names no
  stylesheet.
- Upper and lower case must match the file's name on every platform. Where the
  file system ignores case, as on Windows and macOS, `pkg:widgets/Buttons` is an
  error naming `_buttons.scss`, not a build that breaks on Linux.
- A URL that two files fit equally well, such as `buttons` beside both
  `_buttons.scss` and `buttons.scss`, is an error naming them.
- Relative URLs in a crate's stylesheets resolve against the file they are
  in, so they find the crate's own files.
- A file is loaded once however it is reached, so `pkg:widgets/buttons` and a
  relative `buttons` from inside `widgets` are the same module.
- A [gated](crate-metadata.md#gate) stylesheet whose feature is off loads as an
  empty stylesheet, by any route.

## Which version

A dependency graph can hold two versions of a crate that ships styles, for
example an app on `widgets` 0.4 using a crate that is still on `widgets` 0.3.
`pkg:widgets` then names the version the file that writes it depends on:

1. In a stylesheet inside crate P's style directory, `pkg:<P>` is P itself,
   and `pkg:<crate>` is the `<crate>` P depends on directly.
2. Anywhere else (the app's own stylesheets, load paths), or when P does not
   depend on `<crate>` directly, it is the `<crate>` nearest the app in a
   breadth-first walk of normal dependencies. A crate the app depends on
   directly is always the nearest.
3. Two versions at the same distance are an error naming both. Depend on the
   one you mean directly to settle it.

```text
app ─┬─ widgets 0.4 ─────────────── pkg:widgets in app.scss is 0.4
     └─ charts ── widgets 0.3 ───── pkg:widgets in charts' Sass is 0.3
```

Each version has its own [features module](#the-features-module) and
[gating](crate-metadata.md#gate), from the features enabled on that version.
`trug packages` lists every version.

## The features module

`pkg:<crate>/features` is generated for every crate that ships styles, one per
version. It describes the version `pkg:<crate>` names in the same file, as this
build resolved it.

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

Enabled features come from Cargo's dependency resolution, run with the app's
Cargo flags, so they match what `cargo tree -e normal -f "{p} {f}"` reports for
the app's package (`default` is included when default features are on). What
only another workspace member or a dev-dependency enables is left out. For a
virtual manifest, which names no one app, the features of every member count.

## Output

- Warnings are shown as warnings, and `@debug` lines as `debug:` log lines.
- Source maps, when asked for (dev builds of `rel="scss"`, or
  `trug css --embed-source-map`), are appended inline as a base64
  `sourceMappingURL` comment with the sources embedded.
- `trug css --style compressed` compresses. `rel="scss"` output is always
  expanded.
