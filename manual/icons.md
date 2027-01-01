# Icons

[`trug-icons`](https://docs.rs/trug-icons) is a module that bundles your
project's SVG icons into `dist` under content-hashed names and generates a typed
`Icon` enum in your app's `src/style.rs`. You name an icon in Rust, and the
browser fetches only the icons the page shows. A misspelled icon is a compile
error, and rustc warns about any icon the app never uses.

## Adding the module

Put your icons in an `icons` folder beside `Trug.toml`, then add the module:

```toml
[[module]]
package = "trug-icons"
version = "0.2"
read = ["icons/*.svg"]
```

`read` grants the module access to the folder; without it, the build fails
and names the grant to add. The module ships a prebuilt wasm, so you don't
need the `wasm32-unknown-unknown` target to build it.

The next `trug build` copies each `icons/<name>.svg` to
`dist/icons/<name>-<hash>.svg` and adds the enum to `src/style.rs`, after the
class constants:

```rust
// trug module `trug-icons`
/// The project's icons, each a file in `dist`: render one as an element whose
/// `--icon` custom property is `url(<url>)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Icon {
    /// `icons/check.svg`
    Check,
    /// `icons/x-mark.svg`
    XMark,
}

impl Icon {
    /// The icon's URL, relative to the app's public URL.
    pub(crate) const fn url(self) -> &'static str {
        match self {
            Self::Check => "icons/check-3f2a9c1d0b7e4a65.svg",
            Self::XMark => "icons/x-mark-91c0e2d4b5a8f317.svg",
        }
    }
}
```

`src/style.rs` is written even if `[style] classes` is off; it then holds only
the module's section. Commit it as you would the class constants: it changes
only when an icon is added, removed or edited, and `--locked` fails a build
that would change it.

The whole file is laid out the way `cargo fmt` (rustfmt's default config)
would lay it out, long names included, so formatting never changes it and it
needs no `#[rustfmt::skip]`.

Every SVG in the folder gets bundled and becomes a variant. Since the enum is
`pub(crate)`, rustc warns `variant ... is never constructed` for each icon
your app doesn't use. Delete the file or start using it.

## Naming

A variant is named after the file's stem in UpperCamelCase, split at `-` and
`_`: `x-mark.svg` gives `Icon::XMark` and `arrow_up_2.svg` gives
`Icon::ArrowUp2`. A stem made of anything but ASCII letters, digits, `-` and
`_`, or one that starts with a digit, fails the build, naming the file. So do
two files that give the same variant (`x-mark.svg` and `x_mark.svg`). There is
one enum, with no prefixes and no rename map: the file name is the name.

## Rendering an icon

The module writes no markup or CSS. Render an icon as an element whose
`--icon` custom property holds its URL:

```rust
fn icon(icon: style::Icon) -> String {
    format!("<span class=\"icon\" style=\"--icon: url({})\"></span>", icon.url())
}
```

Then style it with one rule in your stylesheet (or your UI library's):

```scss
.icon {
    display: inline-block;
    height: 1em;
    aspect-ratio: 1;
    mask: var(--icon) center / contain no-repeat;
    background-color: currentColor;
}
```

The icon is drawn as a mask, so it takes the text's color and scales with the
font size.

### Where the rule goes

The URLs are relative, so the public URL never ends up in the committed
`style.rs`. A browser resolves a relative `url()` held in a custom property
against the stylesheet whose `var(--icon)` uses it. That held in Chrome 155
and Firefox 161 on a nested route under a public URL prefix, with and without
a `<base>` element. So put the `.icon` rule in a stylesheet that trug compiles
into the root of `dist`, such as one linked with `<link data-trug rel="scss">`,
and the URLs resolve below the public URL on every route.

If you set `mask-image: url(...)` inline instead of going through
`var(--icon)`, the URL resolves against the document, so a nested route
breaks it. That needs `<base data-trug-public-url href="/">` in `index.html`
(see [the public URL](reference/directives.md#the-public-url)).

## Icons looked up by name

When the app gets an icon's name at runtime (from data or a URL), list the
names in `dynamic`:

```toml
[[module]]
package = "trug-icons"
version = "0.2"
read = ["icons/*.svg"]
config = { dynamic = ["flag-*"] }
```

This adds `Icon::from_name`, which knows only the icons the patterns match
(`*` matches any run of characters):

```rust
let flag = style::Icon::from_name("flag-red");
```

An icon reached only through `from_name` doesn't get a "never constructed"
warning. A pattern that matches no icon is a warning in the build report, so a
typo doesn't silently match nothing.

## Icons from other crates

A crate, such as your UI library, can ship a set of icons for apps to take
from. It names its icon folder in its `Cargo.toml` (see
[crate metadata](reference/crate-metadata.md#icons)):

```toml
[package.metadata.trug]
icons = "icons"
```

The app picks the icons it wants under `sets`, keyed by the crate's name, and
grants the module the crate's folder with a `pkg:` read grant:

```toml
[[module]]
package = "trug-icons"
version = "0.2"
read = ["icons/*.svg", "pkg:sockel-style/icons/*.svg"]
config = { sets = { sockel-style = ["x-mark", "chevron-*"] } }
```

Only the icons a pattern matches are bundled and become variants, so the app
ships just what it names rather than the whole set. They join the project's
own icons in the one `Icon` enum, and their doc comments name where they came
from:

```rust
    /// `pkg:sockel-style/icons/chevron-down.svg`
    ChevronDown,
```

- The crate is the one by that name in the app's dependency graph, nearest
  the app, with the app's features applied. `-` and `_` in its name match
  alike.
- If the graph lacks the crate, such as an optional dependency whose feature
  is off, its set is left out and the build report says so.
- Without the `pkg:` grant, the build fails and names the grant to add.
- If the crate has no `icons` key, or its folder doesn't exist, the build
  fails naming it.
- A pattern that matches no icon in the set is a warning.
- A set's icon that gives the same variant as another icon (yours or another
  set's) fails the build, naming both files. Rename yours, or narrow the set's
  pattern so it leaves that icon out.
- With sets, the project's own `icons` folder may be absent, and needs no
  grant. A `dir` you set yourself still does.
- `dynamic` patterns cover a set's icons like your own.
- `trug serve` picks up icons added to or removed from a set's folder, such as
  a path dependency you are editing.

### Named sets

A crate can ship more than one set, such as brand logos it keeps apart from
its icons under their owners' terms. It names each extra set's folder under
`icon-sets` (see [crate metadata](reference/crate-metadata.md#icons)):

```toml
[package.metadata.trug]
icons = "icons"

[package.metadata.trug.icon-sets]
github = "brands/github"
```

The app takes a named set as `"<crate>:<set>"`, with a grant on its folder,
beside or instead of the crate's `icons` set, which the bare crate name keeps
naming. An app that takes only sets, like this one, has no icons of its own
and grants nothing for an `icons` folder. If it does have one, grant it with
`"icons/*.svg"`, or its icons are left out:

```toml
[[module]]
package = "trug-icons"
version = "0.2"
read = ["pkg:sockel-style/icons/*.svg", "pkg:sockel-style/brands/github/*.svg"]
config = { sets = { sockel-style = ["x-mark"], "sockel-style:github" = ["github-*"] } }
```

- A named set follows the same rules as the `icons` set: only `.svg` files
  directly in its folder are read, so a README can sit beside them.
- A set the crate does not ship fails the build, listing the sets it does.
- Errors and warnings name the set as it is keyed (`set sockel-style:github: ...`).

## Configuration

Everything is optional:

```toml
[module.config]
dir = "icons"         # the project's icon folder
out = "icons"         # where the files go in dist
dynamic = ["flag-*"]  # the icons Icon::from_name knows
sets = { sockel-style = ["x-mark", "chevron-*"] }  # icons taken from other crates
```

| Key | Default | Meaning |
|-----|---------|---------|
| `dir` | `"icons"` | The folder the SVGs are read from, relative to `Trug.toml`. Only `.svg` files directly in it are read; grant them with `read = ["<dir>/*.svg"]`, or `["*.svg"]` for `"."`. |
| `out` | `"icons"` | The folder in `dist` the files are written to, below the `[[module]]` entry's `dir`. `"."` writes them beside it. |
| `dynamic` | none | Patterns of the stems `Icon::from_name` returns. Without `dynamic` there is no `from_name`. |
| `sets` | none | For each set taken from a crate, keyed `"<crate>"` for its `icons` set or `"<crate>:<set>"` for a [named set](#named-sets), the patterns of the stems to take from it. Each needs a `read = ["pkg:<crate>/<folder>/*.svg"]` grant. |

With `dir = "app"` on the `[[module]]` entry, the files go to
`dist/app/icons/` and each URL starts with `app/icons/`.

The module reads only the icon folders, so a build reruns it only when an icon
changes, and `trug serve` picks up icons you add or remove without any
`[watch]` setting.

Next: [Moving from trunk](from-trunk.md).
