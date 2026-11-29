# A first app

This chapter builds a small app from nothing: a crate, an `index.html`, a
stylesheet, and `trug serve`.

## The crate

trug builds any crate that compiles to wasm and uses wasm-bindgen. Make a
library crate whose `crate-type` is `cdylib`:

```toml
[package]
name = "hello"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
wasm-bindgen = "0.2"
web-sys = { version = "0.3", features = ["Document", "Element", "HtmlElement", "Node", "Window"] }
```

`src/lib.rs` adds a paragraph to the page when the module starts:

```rust
use wasm_bindgen::prelude::*;

#[wasm_bindgen(start)]
pub fn start() -> Result<(), JsValue> {
    let document = web_sys::window()
        .and_then(|window| window.document())
        .ok_or("no document")?;
    let body = document.body().ok_or("no body")?;
    let p = document.create_element("p")?;
    p.set_text_content(Some("Hello from Rust"));
    body.append_child(&p)?;
    Ok(())
}
```

A binary crate (`src/main.rs`) works too, which is what Yew apps usually are:
`fn main() { yew::Renderer::<App>::new().render(); }`. When a crate has both a
`cdylib` and a binary, trug uses the `cdylib`.

## The page

`index.html` sits beside `Cargo.toml`. Its `<link data-trug>` elements are
*directives*: trug replaces each with what it builds.

```html
<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <title>hello</title>
  <link data-trug rel="rust" href="Cargo.toml">
  <link data-trug rel="scss" href="style/app.scss">
</head>
<body></body>
</html>
```

- `rel="rust"` is the crate to build. It becomes the script that loads the
  app's wasm.
- `rel="scss"` is a stylesheet to compile. It becomes a
  `<link rel="stylesheet">` to the compiled CSS.

And `style/app.scss`:

```scss
$accent: #3b6;

body {
  font-family: system-ui, sans-serif;
  color: $accent;
}
```

The project now looks like this:

```text
hello/
  Cargo.toml
  index.html
  src/lib.rs
  style/app.scss
```

## Serve it

In `hello/`:

```sh
trug serve
```

trug builds the crate, runs wasm-bindgen, compiles the Sass, writes everything
to `dist/` and serves it on <http://127.0.0.1:8080/>. Edit `src/lib.rs` or
`style/app.scss` and the page reloads once the rebuild has succeeded. Break the
build and the page keeps showing the last good version, with the compiler's
errors in an overlay on top.

No `Trug.toml` is needed for this. Without one, trug builds the `index.html` in
the current directory into `dist` beside it. When you need more (hooks, serve
headers, proxies, a different layout), add a `Trug.toml`; see
[Trug.toml](reference/trug-toml.md).

## What is in dist

```text
dist/
  index.html
  hello-3f2a9c0d1e4b5a67.js
  hello_bg-8c1d2e3f4a5b6c7d.wasm
  app-0a1b2c3d4e5f6a7b.css
```

Every file trug generates is named after a hash of its contents, so a browser
can cache it forever and still never see a stale copy. `index.html` is your
page with the directives replaced and every other byte as you wrote it.

Next: [Sass from crates](sass-from-crates.md).
