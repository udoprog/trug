use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

use crate::{Error, Manual};

/// Fetches the manual the module wrote to `url` and decodes it.
pub async fn fetch(url: &str) -> Result<Manual, Error> {
    let js = |e: JsValue| Error(format!("{url}: {}", describe(&e)));
    let window = web_sys::window().ok_or_else(|| Error("no window".into()))?;
    let response = JsFuture::from(window.fetch_with_str(url))
        .await
        .map_err(js)?;
    let response: web_sys::Response = response.dyn_into().map_err(js)?;

    if !response.ok() {
        return Err(Error(format!("{url}: HTTP {}", response.status())));
    }

    let text = JsFuture::from(response.text().map_err(js)?)
        .await
        .map_err(js)?;
    let text = text
        .as_string()
        .ok_or_else(|| Error(format!("{url}: the response is not text")))?;
    Manual::from_json(&text)
}

fn describe(value: &JsValue) -> String {
    value
        .as_string()
        .or_else(|| {
            value
                .dyn_ref::<wasm_bindgen_futures::js_sys::Error>()
                .map(|e| String::from(e.message()))
        })
        .unwrap_or_else(|| format!("{value:?}"))
}

/// Logs a manual that didn't decode to the browser's console.
pub(crate) fn report(error: &Error) {
    web_sys::console::error_1(&JsValue::from_str(&format!("trug-manual: {error}")));
}
