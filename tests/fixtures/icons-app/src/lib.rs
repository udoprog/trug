use wasm_bindgen::prelude::*;

mod style;

use style::Icon;

#[wasm_bindgen(inline_js = "export function show(id, t) { document.getElementById(id).innerHTML = t; }")]
extern "C" {
    fn show(id: &str, text: &str);
}

/// An icon as the app renders it: a class and the `--icon` custom property.
fn icon(icon: Icon) -> String {
    format!(
        "<span class=\"{}\" style=\"--icon: url({})\"></span>",
        style::ICON,
        icon.url()
    )
}

#[wasm_bindgen(start)]
fn start() {
    let mut html = icon(Icon::XMark);
    html.push_str(&icon(Icon::Check));
    // Named at runtime: only the `dynamic` icons have a `from_name` arm.
    for name in ["flag-red", "flag-blue"] {
        if let Some(flag) = Icon::from_name(name) {
            html.push_str(&icon(flag));
        }
    }
    show("icons", &html);
    show("out", "wasm ran 42");
}
