# A first app

This chapter walks through a minimal browser app from scratch: a Rust crate, an
`index.html`, a Sass stylesheet, and `trug serve`.

## The crate

trug works with any Rust crate that compiles to WebAssembly and uses
[`wasm-bindgen`](https://wasm-bindgen.github.io/wasm-bindgen/) (the bridge between
Rust and browser APIs). Start by creating a library crate with
`crate-type = ["cdylib"]` so Cargo emits a WebAssembly module:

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

`src/lib.rs` appends a paragraph to the page when the WebAssembly module loads:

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

A binary crate (`src/main.rs`) works too, which is how frameworks such as Yew
usually start: `fn main() { yew::Renderer::<App>::new().render(); }`. When a
crate defines both a `cdylib` and a binary, trug builds the `cdylib`.

## The page

Create an `index.html` beside `Cargo.toml`. Any `<link>` element with a
`data-trug` attribute is a *directive*: trug builds or copies what it points to
and replaces the tag in the output HTML.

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

- `rel="rust"` names the crate to compile. trug replaces it with the script tags
  that load and initialize the WebAssembly.
- `rel="scss"` names a Sass stylesheet to compile into plain CSS. trug replaces
  it with a standard `<link rel="stylesheet">`.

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

From inside `hello/`, start the dev server:

```sh
trug serve
```

trug compiles the crate to WebAssembly, runs `wasm-bindgen`, compiles the Sass,
writes the output to `dist/`, and serves it on <http://127.0.0.1:8080/>.

When you edit `src/lib.rs` or `style/app.scss`, trug rebuilds and reloads the
page automatically once the build succeeds. If a build fails, the page stays on
the last working version and shows the compiler errors in an overlay on top.

You do not need a `Trug.toml` for this basic layout. Without one, trug builds
the `index.html` in the current directory into `dist` beside it. When you need
custom hooks, response headers, backend proxies, or a different layout, add a
`Trug.toml`; see [Trug.toml](reference/trug-toml.md).

## What is in dist

```text
dist/
  index.html
  hello-3f2a9c0d1e4b5a67.js
  hello_bg-8c1d2e3f4a5b6c7d.wasm
  app-0a1b2c3d4e5f6a7b.css
```

Each generated file has a short hash of its contents in its filename. Because
the filename changes whenever the file's content changes, browsers and CDNs can
cache assets aggressively without serving stale files. `index.html` is updated
to point at those hashed filenames, while every other byte of your HTML stays
exactly as you wrote it.

Next: [Sass from crates](sass-from-crates.md).
