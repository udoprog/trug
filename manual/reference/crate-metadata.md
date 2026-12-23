# Crate metadata

A crate tells trug what it ships in its `Cargo.toml`, under
`[package.metadata.trug]`: Sass for apps that depend on it, a wasm module, an
icon set, or several of these.

## Styles

```toml
[package.metadata.trug]
dir = "style"
entry = "_index.scss"
```

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `dir` | string | `"style"` | The style directory, relative to the crate root. `pkg:<crate>/<path>` resolves inside it. |
| `entry` | string | `"_index.scss"` | The stylesheet `pkg:<crate>` loads, relative to `dir`. |

A crate is treated as shipping styles when its `[package.metadata.trug]` table
sets a style key (`dir`, `entry`, `gate`, `classes` or `unstyled`) or is empty.
An empty table opts in with the defaults. A table with only other keys ships
no styles: a `module` table, or keys a module reads through `Input::packages`,
such as trug-icons' `icons`. A crate with such a key that also ships styles in
the default directory sets `dir = "style"` explicitly.

- The style directory and the entry must exist, or every app depending on the
  crate fails to build. Keep the directory in the package's `include`.
- `pkg:` names match with `-` and `_` alike.
- Two versions of the same crate in one dependency graph can both ship styles.
  `pkg:<crate>` names the one the importing crate depends on; see
  [which version](sass.md#which-version).

### Which crates are found

trug runs `cargo metadata --filter-platform <target>` with the app's cargo
flags. Starting from the app's package (or every member of a virtual
workspace), it follows normal dependencies (not dev- or build-dependencies)
and collects each package with a style opt-in, the app itself included, every
version of it. `trug packages` lists them.

## gate

`[package.metadata.trug.gate]` ties stylesheets to the Cargo features that own
them.

```toml
[package.metadata.trug.gate]
table = "table"
"forms/inputs" = "forms"
```

| Key | Value | Does |
| --- | --- | --- |
| a stylesheet path inside `dir`, as `pkg:<crate>/<key>` would name it | a feature of this crate | When the feature is off in the app's build, the stylesheet loads as empty. |

- The key resolves as Sass resolves a file: `table` is `_table.scss`,
  `table.scss`, `table/_index.scss` and so on.
- The empty stylesheet applies however the file is reached: through `pkg:`, or
  relatively from another file in the crate.
- A gated file should only emit CSS. When it is off, its variables, mixins and
  functions do not exist.
- An unknown feature, a key that names no stylesheet, or a key that is
  absolute or contains `..` is an error.

## classes

A crate whose Rust names its classes with hand-written constants declares the
file they are in, its *class module*:

```toml
[package.metadata.trug]
classes = "src/class.rs"
unstyled = ["lib-crumb"]
```

```rust
// src/class.rs, `pub mod class;` in lib.rs
/// `.lib-button`
pub const BUTTON: &str = "lib-button";
/// A hook for the app's own rules: no rule of the crate styles it.
pub const CRUMB: &str = "lib-crumb";
```

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `classes` | string | none | The class module, relative to the crate root. |
| `unstyled` | array of strings | `[]` | Classes the module names that no rule styles, such as hooks. Needs `classes`. |

The file is read for `pub const NAME: &str = "class";` items (also
`pub(crate)` and `&'static str`), wherever they sit. Comments, doc comments and
attributes, `#[cfg]` included, are skipped; a `#[cfg(test)]` item is left out;
anything else in the file is ignored. Keep every constant whatever the
features: [`trug check`](cli.md#trug-check) catches the ones a build leaves
out. A missing file is an error for every app depending on the crate.

Its constants are named as `<crate>::<module>::NAME`, the module being where
the file sits under the library's root directory: `src/class.rs` is
`lib::class`, `src/ui/class/mod.rs` is `lib::ui::class`.

**In the crate,** with no page, `trug check` compiles the entry stylesheet
with every feature on and fails when:

- a class that CSS styles has no constant (**unnamed**);
- a constant names a class neither styled nor in `unstyled` (**unstyled**);
- two constants have the same value (**shared**);
- an `unstyled` class is styled, or has no constant (**stale**).

Classes of other crates' stylesheets it loads are theirs, not checked here.

**In an app,** the class module is the set of the crate's classes: they are
never the app's own (for [`[style] classes`](trug-toml.md#style) and `trug
check`), even ones its Sass builds by interpolation. A crate without a class
module counts the classes its stylesheets spell out, as `.name` or by
nesting (`&-suffix`), instead.
`trug check` reports **omitted** when an app source writes a crate's constant
(`lib::class::NAME`, also through `use lib::class;` or `use lib::class::{..}`)
or its class in a string, and that class is not in the build's CSS and not
`unstyled`: its stylesheet is [gated](#gate) on a feature that is off, the
crate's Sass leaves it out, or [`[style] prune`](trug-toml.md#pruning) drops
it. With `prune`, an app drops the crate's rules for the classes no code it
reaches writes. The reading is lexical: a renamed dependency or a
glob import is not followed.

## module

`[package.metadata.trug.module]` makes the crate a [wasm module](../modules.md).

```toml
[package.metadata.trug.module]
abi = "1.2"
wasm = "trug/module.wasm"
capabilities = ["read"]
```

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `abi` | string | required | The module ABI version the crate is built for, `"major.minor"`. It must equal what the wasm's `trug_abi` export returns. See [ABI versions](modules.md#abi-versions). |
| `wasm` | string | none | A prebuilt `.wasm`, relative to the crate root, used instead of building from source for registry and git packages. Must be in the package's `include`. |
| `capabilities` | array of `"read"`, `"env"` | `[]` | Advisory list of context features the module expects to use. Grants no permissions on its own (the app's `Trug.toml` controls grants). Any other value is an error. |

The crate also needs `crate-type = ["cdylib", "rlib"]` in its `[lib]`.

## icons

A crate ships an icon set for [trug-icons](../icons.md#icons-from-other-crates)
by naming the folder its SVGs are in, and more sets by name:

```toml
[package.metadata.trug]
icons = "icons"

[package.metadata.trug.icon-sets]
github = "brands/github"
```

| Key | Type | Default | Does |
| --- | --- | --- | --- |
| `icons` | string | none | The folder of the crate's icons, relative to the crate root. trug-icons reads the `.svg` files directly in it as `pkg:<crate>/<icons>/<name>.svg`. An app takes it under `sets` keyed by the crate's name. |
| `icon-sets` | table of strings | none | [Named sets](../icons.md#named-sets): each a folder relative to the crate root, read the same way. An app takes one under `sets` keyed `"<crate>:<set>"`. |

- trug itself does not read the keys: they reach trug-icons through
  [`Input::packages`](modules.md#input). So `icons` alone doesn't make the crate
  ship styles; with styles in the default directory as well, set
  `dir = "style"` (see [Styles](#styles)).
- Each folder must exist and be in the package's `include`. An app that takes a
  set whose folder is missing fails to build, naming the folder.
- Draw the icons in `currentColor`, or any single color: trug-icons renders
  them as a mask, so only their shape counts.
