# index.html directives

trug reads the page named by `[build] target` (`index.html` by default) and
acts on its `<link data-trug ...>` elements. Each is replaced in the output by
what it produces, or removed. Every other byte of the page is written as it
was.

- A directive is a `<link>` with a `data-trug` attribute. Tag and attribute
  names are matched case-insensitively; values may be double-quoted,
  single-quoted or bare.
- Links inside comments, `<script>` and `<style>` are not directives.
- `rel` picks what the directive does. A missing or unknown `rel` is an error.
- `href` is relative to the page's directory.

| `rel` | `href` | Becomes |
| --- | --- | --- |
| [`rust`](#rust) | a crate directory or `Cargo.toml`; default `Cargo.toml` | the script that loads the app |
| [`scss`](#scss) | a Sass stylesheet; required | a `<link rel="stylesheet">` to the compiled CSS |
| [`css`](#css) | a CSS file; required | a `<link rel="stylesheet">` to a copy |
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
`Cargo.toml` beside it; the loader then goes before `</head>`. A page with
neither is a static site: the cargo, wasm-bindgen and wasm-opt steps are
skipped and no loader is written.

The crate must depend on `wasm-bindgen` and build a `cdylib` or a binary; a
`cdylib` wins when it has both.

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

Copies a directory, recursively, into `dist`. The directive is removed.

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
