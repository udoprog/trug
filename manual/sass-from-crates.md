# Sass from crates

When a Rust UI crate has its own stylesheets, apps normally have to copy those
files by hand or pull them in through npm. With trug, a crate can keep its Sass
files right next to its Rust code, and any app depending on that crate can
`@use` them by crate name.

trug discovers style-bearing crates through `cargo metadata`, so styles follow
your Cargo dependency graph, versions, and features automatically.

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

- `pkg:widgets` loads the crate's entry stylesheet. `sasso` (trug's built-in
  Sass compiler) requires an explicit namespace for this form, such as `as w`
  or `as *`.
- `pkg:widgets/buttons` loads `buttons` from the crate's style directory using
  standard Sass file resolution (`_buttons.scss`, `buttons.scss`,
  `buttons/_index.scss`, and so on).
- Any URL without `pkg:` resolves relative to the file it appears in, as usual.

Crate names match with `-` and `_` alike: `pkg:my-widgets` and
`pkg:my_widgets` are the same crate.

A crate's styles are found when the app reaches the crate through normal
dependencies (not dev- or build-dependencies), for the target the app builds
for. `trug packages` lists what it finds:

```sh
$ trug packages
PACKAGE  VERSION  FEATURES        DIRECTORY
widgets  0.3.0    default, table  /home/me/.cargo/registry/src/.../widgets-0.3.0/style
```

## Styles that follow Cargo features

A crate often has optional parts behind Cargo features. Its CSS can follow
them, in two ways.

**Gating a whole file.** Tie a stylesheet to the feature that owns it:

```toml
[package.metadata.trug.gate]
table = "table"
```

The key names a stylesheet in the style directory the same way
`pkg:widgets/<key>` does (`table` matches `_table.scss`, `table.scss`, or
`table/_index.scss`), and the value is a feature of the crate. When that feature
is off in the app's build, the file loads as an empty stylesheet—whether imported
through `pkg:` or relatively from inside the crate—so the crate's Sass needs no
conditionals and still compiles on its own.

A gated file should only emit CSS rules. When the feature is off, any variables,
mixins, or functions defined inside it disappear, and anything referencing them
fails to compile.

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

Enabled features come from Cargo, resolved with the same flags as your app
build (matching `cargo tree -e normal -f "{p} {f}"`). Pass your Cargo feature flags to trug
(`-F`, `--no-default-features`, `--all-features`) and the compiled CSS stays in
sync with the compiled Rust.

## Class constants

Rust code that names CSS classes as strings drifts from the stylesheet. With
`[style] classes` trug writes a constant for each of the app's own classes:

```toml
[style]
classes = true
prefix = "app-"
```

```rust
mod style;

html! { <nav class={style::SIDE_BAR}>...</nav> }
```

Each build compiles the stylesheets, then rewrites `src/style.rs` when the
app's classes changed, before cargo runs. A class that a crate's stylesheet
writes out, or that its [class module](reference/crate-metadata.md#classes)
names, is the crate's and gets no constant here; the crate keeps its own.

**Commit `src/style.rs`.** It is an ordinary source file, so `cargo check`,
clippy, `cargo test` and rust-analyzer work in a fresh checkout without trug.
In CI, build with `--locked`: it fails, naming the file, when the stylesheets
changed and `src/style.rs` was not regenerated and committed with them.

```sh
trug build --release --locked
```

A class with no Rust name (`.sm\:p-4`) or without the prefix fails the build;
`foreign = ["pattern-*"]` leaves such classes out. All keys are in
[Trug.toml](reference/trug-toml.md#style).

## Checking classes in CI

Constants catch a renamed class, but not a class nothing uses any more, nor a
string literal that names a class no stylesheet has. `trug check` compiles the
stylesheets as `trug build` does, without cargo or wasm, and reads the app's
Rust and its page (`index.html`) for each of its classes:

```sh
trug check
```

It fails on:

- **dead**: a class no source writes, as its constant (`style::SIDE_BAR`), in
  a string literal or in a `class` attribute of the page;
- **unknown**: with a `prefix`, a string written as a class, or a class in the
  page, that starts with the prefix and names no class, of the app, of a crate or
  of the page's own `<style>` (`"app-sidebar"` for `.app-side-bar`);
- **unprefixed**: a class's name without its prefix written as a class
  (`"side-bar"`);
- **prefix**: one of the app's classes without the prefix;
- **undefined**: a custom property used in a `var()` without a fallback
  (`var(--muted-text)`) that no rule of the compiled stylesheets, the crates'
  included, declares, nor a `<style>` or `style` attribute of the page, and
  that no Rust source writes as `--muted-text` (a `style` attribute's
  `--muted-text: ..`, `set_property("--muted-text", ..)`);
  besides the app's sources, this reads the libraries of every crate shipping
  styles, whether from a path, a registry or git, so a crate setting its own
  properties inline needs nothing listed (their classes are not checked);
  the finding names each Sass line using it. List ones set elsewhere, as by a
  dependency's JavaScript, in `[style] properties`;
- **stale**: a `foreign`, `dynamic`, `unprefixed` or `properties` pattern that
  matches nothing (the first two match the crates' classes too), or a `src/style.rs` out of date with the stylesheets;
- **budget**: a `scss` stylesheet over
  [`[style] budget`](reference/trug-toml.md#style) bytes;
- **omitted**: a crate's class written as its constant (`lib::class::BUSY`)
  or in a string, when the crate declares a [class
  module](reference/crate-metadata.md#classes) and this build's CSS leaves the
  class out, as when its feature is off or
  [`[style] prune`](reference/trug-toml.md#pruning) drops it.

```toml
[style]
classes = true
prefix = "app-"
dynamic = ["app-tone-*"]   # built at runtime: format!("app-tone-{tone}")
foreign = ["auth-*"]       # written by a dependency's markup
unprefixed = ["button"]    # type="button" style words that are no class
crates = ["app-widgets"]   # read this crate's Rust too
```

A class with escapes in its selector is written by its name: `"w-1/2"` for
`.w-1\/2`.

The app's sources are its package's library and binary directories. Comments
and items under `#[cfg(test)]` (or another `cfg` which requires `test`, such
as `all(test, ..)`) do not count, and neither does the file of a
`#[cfg(test)] mod tests;`. The generated `src/style.rs` does
not count either. A string counts as written as a class when it is assigned
to, or passed as, something named for a class (`class=`, `let class`,
`classes!(..)`, a parameter `class: &str` of the app's own `fn`), so
`type="button"` is not one, nor is a `match` pattern, a comparison or what the
condition of an `if` or `match` holds. The reading is lexical, not a parse: rename a
binding to say `class`, or use `unprefixed`, when it guesses wrong.

`trug -v check` prints each class's use count and the classes used once;
`--inventory FILE` writes `class<TAB>uses` lines. Run it beside
`trug build --locked` in CI:

```sh
trug check --locked
trug build --release --locked
```

### Checking a crate's classes

A crate shipping styles names its classes with constants of its own, written
by hand in a class module it declares:

```toml
[package.metadata.trug]
classes = "src/class.rs"
unstyled = ["lib-crumb"]   # constants no rule styles (hooks)
```

Run in the crate, `trug check` compiles its entry stylesheet with every
feature on and checks the module against it both ways: every styled class has
a constant, every constant's class is styled or `unstyled`, and no two
constants share a class. Run it in the crate's CI. Apps depending on it then
get the **omitted** finding above, and can drop the rules of the components
they never render with [`[style] prune`](reference/trug-toml.md#pruning). See
[classes](reference/crate-metadata.md#classes).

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
