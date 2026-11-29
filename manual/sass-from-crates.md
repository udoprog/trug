# Sass from crates

A component crate can keep its Sass next to its Rust code, and every app that
depends on it can `@use` that Sass by the crate's name. trug finds such crates
through `cargo metadata`, so styles follow your dependency graph, its versions
and its features, with no npm and no copied files.

## Shipping styles from a crate

Say a crate `widgets` has its Sass in `style/`, with `style/_index.scss` as the
entry. It opts in with one table in its `Cargo.toml`:

```toml
[package]
name = "widgets"
version = "0.3.0"
include = ["src/**", "style/**"]

[package.metadata.trug]
```

`dir = "style"` and `entry = "_index.scss"` are the defaults, so the empty table
is enough here. Set them when your layout differs:

```toml
[package.metadata.trug]
dir = "scss"
entry = "widgets.scss"
```

The style directory must be in the package's `include` (or not excluded), or
it is missing when the crate is published and apps that use it fail to build.

## Using them from the app

In the app's stylesheet:

```scss
@use "pkg:widgets" as w;
@use "pkg:widgets/buttons";

.toolbar {
  gap: w.$spacing;
}
```

- `pkg:widgets` loads the crate's entry. sasso, trug's Sass compiler, needs an
  explicit namespace for this form: `as w` or `as *`.
- `pkg:widgets/buttons` loads `buttons` from the crate's style directory, found
  the way Sass finds files (`_buttons.scss`, `buttons.scss`,
  `buttons/_index.scss` and so on).
- Any other URL is resolved relative to the file it appears in, as usual.

Crate names match with `-` and `_` alike: `pkg:my-widgets` and
`pkg:my_widgets` are the same crate.

A crate's styles are found when the app reaches the crate through normal
dependencies (not dev- or build-dependencies), for the target the app builds
for. `trug packages` lists what it finds:

```sh
$ trug packages
widgets 0.3.0 /home/me/.cargo/registry/src/.../widgets-0.3.0/style [default, table]
```

## Styles that follow Cargo features

A crate often has optional parts behind Cargo features. Its CSS can follow
them, in two ways.

**Gating a whole file.** Tie a stylesheet to the feature that owns it:

```toml
[package.metadata.trug.gate]
table = "table"
```

The key names a file in the style directory as `pkg:widgets/<key>` would
(`table` is `_table.scss` or `table.scss`); the value is a feature. When the
feature is off in the app's build, that file loads as an empty stylesheet,
whether it is reached through `pkg:` or relatively from inside the crate. The
crate's Sass needs no conditionals and still compiles on its own. A gated file
should only emit CSS: when it is off its variables, mixins and functions are
gone, and anything using them fails.

**Testing a feature in Sass.** Every crate that ships styles also has a
generated `features` module:

```scss
@use "pkg:widgets/features" as f;

@if f.enabled("table") {
  .table { border-collapse: collapse; }
}
```

It has `f.$features` (a map of the enabled features to `true`),
`f.enabled($name)`, and the crate's `f.$name` and `f.$version`.

Which features are enabled comes from cargo, run with the same flags as the
app's build, so it matches what `cargo tree -e features` says. Pass the app's
flags to trug (`-F`, `--no-default-features`, ...) and the CSS follows.

## Building just the stylesheet

`trug css` compiles one stylesheet with `pkg:` URLs, without building an app.
It is handy for checking a crate's styles, or for projects that only want the
Sass half of trug:

```sh
trug css style/app.scss -o dist/app.css --style compressed -F table
```

From Rust, `trug::build_css` does the same in-process.

The full rules are in
[Sass: `pkg:` URLs and the features module](reference/sass.md) and
[Crate metadata](reference/crate-metadata.md).

Next: [Building and releasing](building-and-releasing.md).
