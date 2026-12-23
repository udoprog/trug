# index.html directives

trug reads the page named by `[build] target` (`index.html` by default) and
acts on its `<link data-trug ...>` elements. Each is replaced in the output by
what it produces, or removed. Every other byte of the page is written as it
was.

- A directive is a `<link>` with a `data-trug` attribute. Tag and attribute
  names are matched case-insensitively; values may be double-quoted,
  single-quoted or bare. In a value, `&amp;`, `&lt;`, `&gt;`, `&quot;`,
  `&apos;` and numeric references such as `&#38;` are decoded.
- Links inside comments, `<script>` and `<style>` are not directives. One a
  browser would not read as a link either, in a `<title>` or `<textarea>`,
  or after a tag or quote that is never closed, is an error.
- `rel` picks what the directive does. A missing or unknown `rel` is an error.
- `href` is relative to the page's directory.

| `rel` | `href` | Becomes |
| --- | --- | --- |
| [`rust`](#rust) | a crate directory or `Cargo.toml`; default `Cargo.toml` | the script that loads the app |
| [`scss`](#scss) | a Sass stylesheet; required | a `<link rel="stylesheet">` to the compiled CSS |
| [`css`](#css) | a CSS file; required, unless `data-cargo-out` names a build script's output | a `<link rel="stylesheet">` to a copy |
| [`icon`](#icon) | an image; required | the same `<link>` pointing at a hashed copy |
| [`copy-dir`](#copy-dir) | a directory; required | nothing (the directory is copied) |
| [`copy-file`](#copy-file) | a file; required | nothing (the file is copied) |

## rust

```html
<link data-trug rel="rust" href="Cargo.toml">
```

The crate to build for `wasm32-unknown-unknown`. `href` is the crate's
`Cargo.toml` or its directory; without `href`, `Cargo.toml` beside the page. At
most one per page.

The directive is replaced by preload tags and a module script that loads and
initializes the WebAssembly:

```html
<link rel="modulepreload" href="/hello-<hash>.js" crossorigin>
<link rel="preload" href="/hello_bg-<hash>.wasm" as="fetch" type="application/wasm" crossorigin>
<script type="module">import init from '/hello-<hash>.js'; await init({ module_or_path: '/hello_bg-<hash>.wasm' });</script>
```

A page without a `rel="rust"` link is still an app when there is a
`Cargo.toml` beside it; the loader then goes before `</head>`, or where the
body starts when the page leaves that tag out. A page with
neither is a static site: the cargo, wasm-bindgen and wasm-opt steps are
skipped and no loader is written.

The crate must depend on `wasm-bindgen` and build a `cdylib` or a binary; a
`cdylib` wins when it has both. Of several binaries, the app is the one that
`default-run` in the crate's `[package]` names; without it the build fails.

## scss

```html
<link data-trug rel="scss" href="style/app.scss">
```

Compiles a Sass stylesheet with [`pkg:` URLs](sass.md) and the app's Cargo
flags. Development builds embed an inline source map with the original sources
included; `--release` builds omit it. The output style is expanded
(unminified CSS) in both. The compiled file is written as `<stem>-<hash>.css`
and linked as `<link rel="stylesheet" href="...">`; other attributes on the
directive are not carried over. A page without a Rust app compiles plain Sass;
`pkg:` URLs there require `--manifest-path` to locate the crates.

## css

```html
<link data-trug rel="css" href="vendor/reset.css">
```

Copies a plain stylesheet as `<stem>-<hash>.css` and links it like `scss`.

### A stylesheet a build script writes

```html
<link data-trug rel="css" data-cargo-out="style.css">
<link data-trug rel="css" data-cargo-package="some-dep" data-cargo-out="sheets/theme.css">
```

With `data-cargo-out` in place of `href`, the stylesheet is a file a cargo build script
wrote into its `OUT_DIR`. The page then loads it as its own cached file before the wasm
runs, so the app doesn't compile it in with `include_str!` and inject it.

| Attribute | Default | Does |
| --- | --- | --- |
| `data-cargo-out` | required | The file, relative to the build script's `OUT_DIR`. A relative path of plain segments: no `/` prefix, `.` or `..`. |
| `data-cargo-package` | the app's own package | The package whose build script wrote it, by name, from anywhere in the app's dependency graph. |

- The file is read after the `cargo` step, from the `OUT_DIR` cargo reports
  (`build-script-executed`) for that package in that build. It is copied as
  `<stem>-<hash>.css` and linked like any other `css`.
- It is read on every build, so whatever the build script last wrote is what
  `dist` gets. `trug serve` rebuilds when the build script's inputs change, as
  for any change cargo would rebuild for: a path package with a build script is
  watched as a whole (less its `target` and what git ignores, as cargo lists
  it), or by the files it names with `cargo::rerun-if-changed`.
- The page must be an app (see [`rust`](#rust)). The build fails when the
  package is not in the build, ran no build script, or did not write the file.
  A package that is in the build twice under one name (two versions) is an
  error. A package built both for the host and for the wasm target is not:
  the wasm build's `OUT_DIR` is used.
- `href` and `data-cargo-out` together, `data-cargo-package` without
  `data-cargo-out`, and `data-cargo-out` on any `rel` but `css` are errors.

For example, an app whose `build.rs` writes `OUT_DIR/style.css` links it with
`<link data-trug rel="css" data-cargo-out="style.css">`. It then drops the
`include_str!(concat!(env!("OUT_DIR"), "/style.css"))` and the code that puts
that string into the page.

## icon

```html
<link data-trug rel="icon" type="image/png" href="favicon.png">
```

Copies the file as `<stem>-<hash>.<ext>`. The directive becomes the same
`<link>` with `data-trug` dropped and `href` pointing at the copy, so `rel`,
`type`, `sizes` and other attributes are kept.

## copy-dir

```html
<link data-trug rel="copy-dir" href="assets/images" data-target-path="img">
```

Copies a directory, recursively, into `dist`. The directive is removed. Symbolic
links are followed; one that leads back to a directory it is in is an error. When
the directory holds `dist` itself, `dist` and its staging directories are left
out of the copy.

| Attribute | Default | Does |
| --- | --- | --- |
| `data-target-path` | the directory's own name (`images`) | Where in `dist` it goes. A relative path of plain segments: no `/` prefix, `.` or `..`. |

## copy-file

```html
<link data-trug rel="copy-file" href="robots.txt">
```

Copies one file into `dist` unchanged, under its own name. The directive is
removed, so a page that also links the file needs its own plain `<link>` or
`<a>`. `trug serve` rebuilds when the file changes.

| Attribute | Default | Does |
| --- | --- | --- |
| `data-target-path` | the `href` itself | Where in `dist` it goes, as for `copy-dir`. Needed when `href` leaves the page's directory (`../shared/robots.txt`). |

The target may not be `index.html`.

## The public URL

```html
<base data-trug-public-url href="/app/">
```

Sets the prefix of every URL trug writes into the page: the loader, styles and
icons. `--public-url` overrides it; without either it is `/`. A missing
trailing `/` is added. The `<base>` stays in the output with `data-trug-public-url`
dropped and `href` set to the public URL. `trug serve` also serves `dist` under
that path. Only the first such `<base>` counts.
