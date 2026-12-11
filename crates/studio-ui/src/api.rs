//! deckd's HTTP API, same origin: the token comes as the HttpOnly cookie deckd sets on the page.

use gloo_net::http::Request;
use serde_json::Value;
use wasm_bindgen::JsValue;

pub type Res = Result<Value, String>;

async fn json(r: Result<gloo_net::http::Response, gloo_net::Error>) -> Res {
    let r = r.map_err(|e| e.to_string())?;
    let status = r.status();
    let v: Value = r.json().await.map_err(|e| format!("HTTP {status}: {e}"))?;
    Ok(v)
}

pub async fn get(path: &str) -> Res {
    json(Request::get(path).send().await).await
}

pub async fn post(path: &str, body: &Value) -> Res {
    let req = Request::post(path).header("Content-Type", "application/json").body(body.to_string());
    json(req.map_err(|e| e.to_string())?.send().await).await
}

/// POST a file or other raw body (image upload, import).
pub async fn post_raw(path: &str, body: impl Into<JsValue>) -> Res {
    let req = Request::post(path).body(body.into());
    json(req.map_err(|e| e.to_string())?.send().await).await
}

/// Fire and forget.
pub fn post_bg(path: &'static str, body: Value) {
    leptos::task::spawn_local(async move {
        let _ = post(path, &body).await;
    });
}

pub fn enc(s: &str) -> String {
    js_sys::encode_uri_component(s).into()
}

/// GET a file; an error answer of the API comes back as its message.
pub async fn get_bytes(path: &str) -> Result<Vec<u8>, String> {
    let r = Request::get(path).send().await.map_err(|e| e.to_string())?;
    if r.ok() {
        return r.binary().await.map_err(|e| e.to_string());
    }
    let status = r.status();
    match r.json::<Value>().await {
        Ok(v) if v["error"].is_string() => Err(v["error"].as_str().unwrap_or_default().to_string()),
        _ => Err(format!("HTTP {status}")),
    }
}

/// GET a text file (None unless 200).
pub async fn get_text(path: &str) -> Option<String> {
    let r = Request::get(path).send().await.ok()?;
    if r.ok() { r.text().await.ok() } else { None }
}

/// Offer bytes as a download ("Speichern unter" of the browser / webview).
pub fn download(data: &[u8], mime: &str, name: &str) {
    use wasm_bindgen::JsCast;
    let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(data));
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type(mime);
    let Ok(blob) = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &opts) else { return };
    let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
    let a = leptos::prelude::document()
        .create_element("a")
        .ok()
        .and_then(|a| a.dyn_into::<web_sys::HtmlAnchorElement>().ok());
    if let Some(a) = a {
        a.set_href(&url);
        a.set_download(name);
        a.click();
    }
    leptos::prelude::set_timeout(
        move || {
            let _ = web_sys::Url::revoke_object_url(&url);
        },
        std::time::Duration::from_secs(2),
    );
}
