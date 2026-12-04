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
version = "0.1"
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
version = "0.1"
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

## Configuration

Everything is optional:

```toml
[module.config]
dir = "icons"         # the project's icon folder
out = "icons"         # where the files go in dist
dynamic = ["flag-*"]  # the icons Icon::from_name knows
```

| Key | Default | Meaning |
|-----|---------|---------|
| `dir` | `"icons"` | The folder the SVGs are read from, relative to `Trug.toml`. Only `.svg` files directly in it are read; grant them with `read = ["<dir>/*.svg"]`. |
| `out` | `"icons"` | The folder in `dist` the files are written to, below the `[[module]]` entry's `dir`. `"."` writes them beside it. |
| `dynamic` | none | Patterns of the stems `Icon::from_name` returns. Without `dynamic` there is no `from_name`. |

With `dir = "app"` on the `[[module]]` entry, the files go to
`dist/app/icons/` and each URL starts with `app/icons/`.

The module reads only the icon folder, so a build reruns it only when an icon
changes, and `trug serve` picks up icons you add or remove without any
`[watch]` setting.

Next: [Moving from trunk](from-trunk.md).
