//! HTTP API for the editor (same routes and answers as the Python version had) plus the UI files.
//!
//! Security: only requests for `127.0.0.1:<port>` / `localhost:<port>` (blocks DNS rebinding), POSTs only
//! from our own pages, and every `/api/` call needs the token of this run (Bearer header, `deck_token`
//! cookie set when our page is loaded, or `?token=`). Plugin files, icons and wallpapers stay open: plugin
//! pages and `<img>` tags load them.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::studio::{ConfigError, Studio};
use crate::wallpapers as wp;
use crate::{paths, plugins};

const README: &[u8] = include_bytes!("../../../README_DECK.md");
const README_EN: &[u8] = include_bytes!("../../../README_DECK.en.md");
const MAX_BODY: usize = 512 << 20;

/// Origins of the Deck Studio app window (Tauri) besides our own pages.
const APP_ORIGINS: [&str; 3] = ["http://tauri.localhost", "https://tauri.localhost", "tauri://localhost"];

#[derive(Clone)]
pub struct App {
    pub st: Arc<Studio>,
    pub token: Arc<String>,
    pub port: u16,
}

struct Out {
    code: StatusCode,
    ctype: &'static str,
    body: Vec<u8>,
    cookie: bool,
}

fn json_out(code: u16, v: Value) -> Out {
    Out {
        code: StatusCode::from_u16(code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
        ctype: "application/json",
        body: serde_json::to_vec(&v).unwrap_or_default(),
        cookie: false,
    }
}

fn bytes_out(ctype: &'static str, body: Vec<u8>) -> Out {
    Out { code: StatusCode::OK, ctype, body, cookie: false }
}

// The UI (Leptos, crates/studio-ui), embedded by build.rs if it was built.
include!(concat!(env!("OUT_DIR"), "/ui_files.rs"));

fn ui_file(rel: &str) -> Out {
    let Some((_, data)) = UI_FILES.iter().find(|(n, _)| *n == rel) else {
        if rel == "index.html" {
            let hint = "<!DOCTYPE html><meta charset=utf-8><body style='background:#050505;color:#ddd;font:15px sans-serif;padding:40px'>\
                Die Oberfläche ist in diesem Build nicht enthalten (<code>trunk build --release</code> in \
                <code>crates/studio-ui</code>, dann deckd neu bauen).";
            return Out { cookie: true, ..bytes_out("text/html; charset=utf-8", hint.as_bytes().to_vec()) };
        }
        return not_found();
    };
    let ctype = match rel.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("css") => "text/css; charset=utf-8",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        _ => "application/octet-stream",
    };
    if rel == "index.html" {
        // the UI reads its language from <html lang>; loading the page sets the token cookie
        let page = String::from_utf8_lossy(data).replacen(
            "<html lang=\"de\">",
            &format!("<html lang=\"{}\">", i18n::get().code()),
            1,
        );
        return Out { cookie: true, ..bytes_out(ctype, page.into_bytes()) };
    }
    bytes_out(ctype, data.to_vec())
}

fn not_found() -> Out {
    json_out(404, json!({"error": "not found"}))
}

fn query(uri: &axum::http::Uri) -> HashMap<String, String> {
    url::form_urlencoded::parse(uri.query().unwrap_or("").as_bytes()).into_owned().collect()
}

fn origin_allowed(origin: &str, host: &str) -> bool {
    APP_ORIGINS.contains(&origin)
        || url::Url::parse(origin).is_ok_and(|u| {
            let o = match u.port() {
                Some(p) => format!("{}:{p}", u.host_str().unwrap_or("")),
                None => u.host_str().unwrap_or("").to_string(),
            };
            o == host
        })
}

fn cookie_token(h: &HeaderMap) -> Option<String> {
    h.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(';')).find_map(|c| {
        let (k, v) = c.trim().split_once('=')?;
        (k == "deck_token").then(|| v.to_string())
    })
}

fn token_ok(token: &str, h: &HeaderMap, q: &HashMap<String, String>) -> bool {
    let bearer = h
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    [bearer, cookie_token(h), q.get("token").cloned()]
        .into_iter()
        .flatten()
        .any(|t| constant_eq(t.as_bytes(), token.as_bytes()))
}

fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// What the security checks (see the top of this file) decide for a request, before any route runs.
#[derive(Debug, PartialEq)]
enum Gate {
    Pass,
    /// CORS preflight: answered without a route
    Preflight,
    Deny(u16, &'static str),
}

fn gate(method: &Method, path: &str, h: &HeaderMap, q: &HashMap<String, String>, token: &str, port: u16) -> Gate {
    let host = h.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
    let origin = h.get(header::ORIGIN).and_then(|v| v.to_str().ok());
    // DNS rebinding: a foreign host name pointing at 127.0.0.1 must not reach us
    if host != format!("127.0.0.1:{port}") && host != format!("localhost:{port}") {
        return Gate::Deny(403, "forbidden host");
    }
    if method == Method::OPTIONS {
        return Gate::Preflight;
    }
    // only accept POSTs from our own pages (blocks drive-by requests from other websites)
    if method == Method::POST && origin.is_some_and(|o| !origin_allowed(o, host)) {
        return Gate::Deny(403, "forbidden");
    }
    if path.starts_with("/api/") && !token_ok(token, h, q) {
        return Gate::Deny(401, "unauthorized");
    }
    // a WebSocket only from our own pages (the cookie alone would not stop other sites' pages)
    if path == "/api/live" && !origin.is_some_and(|o| origin_allowed(o, host)) {
        return Gate::Deny(403, "forbidden");
    }
    Gate::Pass
}

pub async fn handle(State(app): State<App>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let origin = parts.headers.get(header::ORIGIN).and_then(|h| h.to_str().ok());
    let cors = origin.filter(|o| APP_ORIGINS.contains(o)).map(str::to_string);
    let finish = |out: Out| -> Response {
        let mut r = Response::builder()
            .status(out.code)
            .header(header::CONTENT_TYPE, out.ctype)
            .header(header::CACHE_CONTROL, "no-store")
            .header("X-Content-Type-Options", "nosniff");
        if let Some(o) = &cors {
            r = r.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, o.as_str()).header(header::VARY, "Origin");
        }
        if out.cookie {
            let c = format!("deck_token={}; Path=/; HttpOnly; SameSite=Strict", app.token);
            r = r.header(header::SET_COOKIE, HeaderValue::from_str(&c).expect("cookie"));
        }
        r.body(Body::from(out.body)).expect("response")
    };

    let path = percent_encoding::percent_decode_str(parts.uri.path()).decode_utf8_lossy().into_owned();
    let q = query(&parts.uri);
    match gate(&parts.method, &path, &parts.headers, &q, &app.token, app.port) {
        Gate::Pass => {}
        Gate::Deny(code, error) => return finish(json_out(code, json!({"error": error}))),
        Gate::Preflight => {
            let mut r =
                finish(Out { code: StatusCode::NO_CONTENT, ctype: "text/plain", body: Vec::new(), cookie: false });
            if cors.is_some() {
                let h = r.headers_mut();
                h.insert(header::ACCESS_CONTROL_ALLOW_METHODS, HeaderValue::from_static("GET, POST, OPTIONS"));
                h.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, HeaderValue::from_static("authorization, content-type"));
                h.insert(header::ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("600"));
            }
            return r;
        }
    }
    if path == "/api/live" {
        let mut parts = parts;
        return match WebSocketUpgrade::from_request_parts(&mut parts, &app).await {
            Ok(ws) => {
                let since = q.get("since").and_then(|v| v.parse().ok()).unwrap_or(0);
                ws.on_upgrade(move |socket| live(app, socket, since))
            }
            Err(e) => e.into_response(),
        };
    }
    let body = match to_bytes(body, MAX_BODY).await {
        Ok(b) => b.to_vec(),
        Err(_) => return finish(json_out(413, json!({"error": i18n::tr("Die Datei ist zu groß.")}))),
    };
    let method = parts.method.clone();
    let a = app.clone();
    let out = tokio::task::spawn_blocking(move || {
        let r = if method == Method::POST { post(&a, &path, &q, &body) } else { get(&a, &path, &q) };
        r.unwrap_or_else(|e| {
            tracing::warn!("{path}: {e:#}");
            json_out(500, json!({"error": e.to_string()}))
        })
    })
    .await
    .unwrap_or_else(|e| json_out(500, json!({"error": format!("{e}")})));
    finish(out)
}

/// /api/live: the state as /api/state gives it, pushed instead of polled. The first message has the config;
/// after that a message goes out when events arrive or the device state changes (checked at least every second).
async fn live(app: App, mut socket: WebSocket, since: u64) {
    let mut changes = app.st.changes();
    let (mut seq, mut first, mut last) = (since, true, Value::Null);
    loop {
        let v = app.st.state_with(seq, first);
        let now = json!([v["connected"], v["serial"], v["blocked"], v["paused"], v["profile"], v["page"], v["stack"]]);
        let events = v["events"].as_array().is_some_and(|a| !a.is_empty());
        if first || events || now != last {
            seq = v["seq"].as_u64().unwrap_or(seq);
            if socket.send(Message::Text(v.to_string().into())).await.is_err() {
                return;
            }
            (first, last) = (false, now);
        }
        tokio::select! {
            r = changes.changed() => {
                if r.is_err() {
                    return;
                }
                // events come in bursts: one message for all of them
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            }
            _ = tokio::time::sleep(std::time::Duration::from_secs(1)) => {}
            m = socket.recv() => match m {
                Some(Ok(Message::Close(_))) | Some(Err(_)) | None => return,
                _ => {}
            },
        }
    }
}

fn file_ctype(p: &std::path::Path) -> &'static str {
    let m = mime_guess::from_path(p).first_raw().unwrap_or("application/octet-stream");
    match m {
        "text/html" => "text/html; charset=utf-8",
        "text/css" => "text/css; charset=utf-8",
        "text/plain" => "text/plain; charset=utf-8",
        "application/javascript" | "text/javascript" => "text/javascript; charset=utf-8",
        "application/json" => "application/json; charset=utf-8",
        m => m,
    }
}

fn image_ctype(data: &[u8], p: &std::path::Path) -> &'static str {
    // imported icons may be SVG/JPEG behind a .png name: the browser needs the real type
    if crate::images::is_svg(data) {
        "image/svg+xml"
    } else if data.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else {
        match mime_guess::from_path(p).first_raw() {
            Some(m) if m.starts_with("image/") => m,
            _ => "image/png",
        }
    }
}

fn get(app: &App, path: &str, q: &HashMap<String, String>) -> anyhow::Result<Out> {
    let st = &app.st;
    let qi = |k: &str| q.get(k).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    Ok(match path {
        "/" | "/app" | "/app/" => ui_file("index.html"),
        "/README_DECK.md" => bytes_out("text/plain; charset=utf-8", README.to_vec()),
        "/README_DECK.en.md" => bytes_out("text/plain; charset=utf-8", README_EN.to_vec()),
        p if p.starts_with("/app/") => ui_file(&p["/app/".len()..]),
        "/api/state" => json_out(200, st.state(qi("since"))),
        "/api/plugins" => json_out(
            200,
            json!({"port": st.plugins().map(|p| p.port), "plugins": st.plugins().map(|p| p.list()).unwrap_or_default()}),
        ),
        "/api/plugin-key.png" => {
            let (page, key) = (q.get("page").cloned().unwrap_or_default(), q.get("key").cloned().unwrap_or_default());
            match st.plugin_visual_for_ui(&page, &key) {
                Some(img) => {
                    let ctype = if crate::images::is_gif(&img) {
                        "image/gif"
                    } else if crate::anim::is_webp(&img) {
                        "image/webp"
                    } else {
                        "image/png"
                    };
                    bytes_out(ctype, img)
                }
                None => json_out(404, json!({"error": "none"})),
            }
        }
        "/api/clock.png" => match st
            .face_key_png(q.get("page").map_or("", String::as_str), q.get("key").map_or("3_2", String::as_str))
        {
            Some(png) => bytes_out("image/png", png),
            None => json_out(404, json!({"error": "none"})),
        },
        "/api/datasources" => json_out(200, st.data.status()),
        "/api/faces" => json_out(200, st.faces_list()),
        "/api/games" => json_out(200, crate::games::listing()),
        "/api/games/picture" => match crate::games::picture(q.get("id").map_or("", String::as_str), false) {
            Ok(img) => {
                let mut out = Vec::new();
                // small: the list shows dozens of them
                crate::images::decode(&img)?
                    .thumbnail(96, 96)
                    .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)?;
                bytes_out("image/png", out)
            }
            Err(e) => json_out(404, json!({"error": e.to_string()})),
        },
        "/api/gpus" => json_out(200, crate::sensors::gpu_list()),
        "/api/faces/status" => json_out(
            200,
            st.face_status(q.get("page").map_or("", String::as_str), q.get("key").map_or("3_2", String::as_str)),
        ),
        "/api/faces/skeleton.deckface" => {
            bytes_out("application/zip", crate::faces::skeleton(q.get("size").map_or("wide", String::as_str))?)
        }
        "/api/faces/preview.png" => match st
            .face_preview(q.get("id").map_or("", String::as_str), q.get("size").map_or("wide", String::as_str))
        {
            Ok(png) => bytes_out("image/png", png),
            Err(e) => json_out(404, json!({"error": e.to_string()})),
        },
        "/api/faces/export" => {
            let (page, key) = (q.get("page").map_or("", String::as_str), q.get("key").map_or("3_2", String::as_str));
            bytes_out("application/zip", st.export_face(page, key)?)
        }
        "/api/profiles/export" => {
            bytes_out("application/zip", st.export_profile(q.get("profile").map_or("", String::as_str))?)
        }
        "/api/clock-template.svg" => bytes_out(
            "image/svg+xml",
            crate::clock::default_template(q.get("size").map_or("wide", String::as_str)).as_bytes().to_vec(),
        ),
        "/api/market" => json_out(
            200,
            json!({"items": crate::market::catalog(q.get("force").is_some_and(|f| f == "1"))?, "installed": st.installed_market()}),
        ),
        "/api/market/item" => json_out(200, crate::market::detail(qi("id") as i64)?),
        "/api/plugin-info" => {
            let uuid = q.get("uuid").cloned().unwrap_or_default();
            let info = st.plugins().and_then(|p| p.plugin_info(&uuid));
            let mk = crate::market::find_by_uuid(&uuid)
                .ok()
                .flatten()
                .and_then(|m| crate::market::detail(m["id"].as_i64()?).ok());
            json_out(200, json!({"installed": info, "market": mk}))
        }
        "/api/updates" => json_out(200, st.updates.get().map(|u| u.get()).unwrap_or(Value::Null)),
        "/api/devlog" => json_out(200, st.devlog(qi("since"))),
        "/api/about" => json_out(200, st.about()),
        "/api/ui-state" => json_out(200, crate::uistate::list(&st.paths.ui)),
        "/api/iconpacks" => json_out(200, st.iconpacks()),
        "/api/wallpapers" => json_out(200, Value::Array(wp::listing(&st.paths.wallpapers))),
        p if p.starts_with("/plugins/") => {
            let rest = &p["/plugins/".len()..];
            let Some((folder, rel)) = rest.split_once('/') else { return Ok(not_found()) };
            let host = st.plugins();
            let base = host.as_ref().and_then(|h| h.folder_path(folder));
            match base.and_then(|b| paths::inside(&b, rel)).filter(|f| f.is_file()) {
                Some(f) => {
                    // a property inspector page for one key (see PropertyInspector in studio-ui)
                    if let (Some(h), Some(a), Some(id)) = (&host, q.get("uuid"), q.get("actionid"))
                        && !id.is_empty()
                    {
                        h.pi_opened(a, id);
                    }
                    bytes_out(file_ctype(&f), std::fs::read(&f)?)
                }
                None => not_found(),
            }
        }
        p if p.starts_with("/iconpacks/") => {
            match paths::inside(&st.paths.iconpacks, &p["/iconpacks/".len()..]).filter(|f| f.is_file()) {
                Some(f) => {
                    let d = std::fs::read(&f)?;
                    bytes_out(image_ctype(&d, &f), d)
                }
                None => not_found(),
            }
        }
        p if p.starts_with("/wallpapers/") => {
            match paths::inside(&st.paths.wallpapers, &p["/wallpapers/".len()..]).filter(|f| f.is_file()) {
                Some(f) if f.extension().is_some_and(|e| e == "png") => bytes_out("image/png", std::fs::read(&f)?),
                Some(f) if f.file_name().is_some_and(|n| n == "project.json") => {
                    bytes_out("application/json", std::fs::read(&f)?)
                }
                _ => not_found(),
            }
        }
        p if p.starts_with("/icons/") => {
            let name = std::path::Path::new(&p["/icons/".len()..]).file_name().map(|n| n.to_os_string());
            match name.map(|n| st.paths.icons.join(n)).filter(|f| f.is_file()) {
                Some(f) => {
                    let d = std::fs::read(&f)?;
                    bytes_out(image_ctype(&d, &f), d)
                }
                None => not_found(),
            }
        }
        _ => not_found(),
    })
}

fn body_json(body: &[u8]) -> anyhow::Result<Value> {
    if body.is_empty() { Ok(json!({})) } else { Ok(serde_json::from_slice(body)?) }
}

fn post(app: &App, path: &str, q: &HashMap<String, String>, body: &[u8]) -> anyhow::Result<Out> {
    let st = &app.st;
    let qs = |k: &str| q.get(k).map(String::as_str);
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let updates = || st.updates.get().cloned().ok_or_else(|| anyhow::anyhow!(i18n::tr("Updates nicht bereit")));
    Ok(match path {
        "/api/config" => {
            let base = qs("rev").and_then(|r| r.parse().ok());
            match st.set_config(serde_json::from_slice(body)?, base, qs("by").map(str::to_string)) {
                Ok(rev) => json_out(200, json!({"ok": true, "rev": rev})),
                Err(ConfigError::Conflict(rev)) => json_out(409, json!({"error": "conflict", "rev": rev})),
                Err(e) => json_out(500, json!({"error": e.to_string()})),
            }
        }
        "/api/faces/import" => match st.faces.import(body, qs("name").unwrap_or(""), qs("replace") == Some("1"))? {
            crate::faces::Import::Done(id) => json_out(200, json!({"id": id})),
            crate::faces::Import::Exists(info) => json_out(409, info),
        },
        "/api/faces/delete" => {
            st.faces.delete(&s(&body_json(body)?, "id"))?;
            json_out(200, json!({"ok": true}))
        }
        "/api/faces/refresh" => {
            let b = body_json(body)?;
            st.face_refresh(&s(&b, "page"), b["key"].as_str().unwrap_or("3_2"))?;
            json_out(200, json!({"ok": true}))
        }
        "/api/faces/local" => {
            let b = body_json(body)?;
            st.faces.set_local(&s(&b, "id"), b["on"].as_bool().unwrap_or(false))?;
            json_out(200, json!({"ok": true}))
        }
        // the second view of a display: an SVG, an empty body removes it
        "/api/faces/alt" => {
            st.faces.set_alt(qs("id").unwrap_or(""), (!body.is_empty()).then_some(body))?;
            json_out(200, json!({"ok": true}))
        }
        "/api/faces/open" => {
            let dir = st.faces.dir(&s(&body_json(body)?, "id")).ok_or_else(|| anyhow::anyhow!("not installed"))?;
            crate::win::shell_open(&dir.to_string_lossy(), None)?;
            json_out(200, json!({"ok": true}))
        }
        "/api/pick-file" => {
            // a path for a `file` setting: only the user picks it, in the system dialog
            let path = rfd::FileDialog::new().set_title(i18n::tr("Datei wählen")).pick_file();
            json_out(200, json!({"path": path.map(|p| p.to_string_lossy().into_owned())}))
        }
        "/api/icon" => json_out(200, json!({"icon": st.save_icon(body, qs("wide") == Some("1"))?})),
        "/api/games/icon" => {
            let b = body_json(body)?;
            let wide = b["wide"].as_bool().unwrap_or(false);
            json_out(200, json!({"icon": st.save_icon(&crate::games::picture(&s(&b, "id"), wide)?, wide)?}))
        }
        "/api/goto" => {
            let b = body_json(body)?;
            st.goto(b["profile"].as_str(), b["page"].as_str(), false);
            json_out(200, json!({"ok": true}))
        }
        "/api/press" => {
            st.press(&s(&body_json(body)?, "key"));
            json_out(200, json!({"ok": true}))
        }
        "/api/import/ulanzi" => match body.is_empty() {
            true => json_out(200, json!({"profiles": st.import_ulanzi(None)?})),
            false => json_out(200, st.import_profile_file(body)?),
        },
        "/api/import/generator" => {
            let (n, animated) = st.import_generator_zip(body, qs("page").unwrap_or(""))?;
            json_out(200, json!({"icons": n, "animated": animated}))
        }
        "/api/import/legacy" => json_out(200, import_legacy(st, &s(&body_json(body)?, "path"))?),
        "/api/wallpapers/save" => {
            // body: generator ZIP, or ?page= to keep a deck page
            let (mut files, proj) = match qs("page") {
                Some(p) => (st.page_tiles(p), None),
                None => wp::read_zip(body)?,
            };
            // an animated picture: the tiles become animated WebPs (rendered here, the browser only has frame 1)
            let animated = match &proj {
                Some(p) => crate::anim::animate_tiles(&mut files, p)?,
                None => None,
            };
            let mut res = st.save_wallpaper(&files, qs("name").unwrap_or(""), proj.as_deref(), qs("dir"))?;
            if let Some(a) = animated {
                res["animated"] = a;
            }
            json_out(200, res)
        }
        "/api/wallpapers/apply" => {
            let b = body_json(body)?;
            let files = wp::load(&st.paths.wallpapers, &s(&b, "dir"))?;
            json_out(200, json!({"icons": st.apply_tiles(&files, &s(&b, "page"), Some(&s(&b, "dir")))?}))
        }
        "/api/wallpapers/delete" => {
            wp::delete(&st.paths.wallpapers, &s(&body_json(body)?, "dir"))?;
            json_out(200, json!({"ok": true}))
        }
        "/api/market/install" => {
            let b = body_json(body)?;
            let id = b["id"].as_i64().or_else(|| b["id"].as_str()?.parse().ok()).unwrap_or(0);
            json_out(200, st.market_install(id)?)
        }
        "/api/plugins/uninstall" => json_out(200, st.plugin_uninstall(&s(&body_json(body)?, "uuid"))?),
        "/api/updates/check" => {
            let u = updates()?;
            u.check();
            json_out(200, u.get())
        }
        "/api/updates/app/check" => json_out(200, updates()?.check_app()?),
        "/api/updates/app" => json_out(200, updates()?.app.install()?),
        "/api/updates/app/rollback" => json_out(200, updates()?.app.rollback()?),
        "/api/updates/plugins" => {
            let b = body_json(body)?;
            let uuids =
                b["uuids"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect());
            json_out(200, updates()?.update_plugins(uuids, false))
        }
        "/api/updates/studio" => json_out(200, updates()?.install_studio()?),
        "/api/updates/firmware" => json_out(200, updates()?.firmware_via_studio()?),
        "/api/icon/frompack" => {
            let b = body_json(body)?;
            let Some(f) = paths::inside(&st.paths.iconpacks, &s(&b, "path")).filter(|f| f.is_file()) else {
                return Ok(json_out(403, json!({"error": "forbidden"})));
            };
            let data = std::fs::read(&f)?;
            let low = f.to_string_lossy().to_lowercase();
            let png = if low.ends_with(".svg") {
                crate::images::render_image(&data, crate::images::ICON)
                    .ok_or_else(|| anyhow::anyhow!(i18n::tr("Bild nicht lesbar")))?
            } else {
                data
            };
            json_out(200, json!({"icon": st.save_icon(&png, b["wide"].as_bool().unwrap_or(false))?}))
        }
        "/api/devlog/clear" => {
            st.devlog_clear();
            json_out(200, json!({"ok": true}))
        }
        "/api/ui-state" => {
            let v = body_json(body)?;
            crate::uistate::set(&st.paths.ui, v["key"].as_str().unwrap_or(""), v["value"].as_str())?;
            json_out(200, json!({"ok": true}))
        }
        "/api/open-data" => {
            crate::win::shell_open(&st.paths.data.to_string_lossy(), None)?;
            json_out(200, json!({"ok": true}))
        }
        "/api/render" => {
            st.render();
            json_out(200, json!({"ok": true}))
        }
        "/api/language" => {
            let code = body_json(body)?["lang"].as_str().unwrap_or("").to_string();
            let l = i18n::Lang::from_code(&code).ok_or_else(|| anyhow::anyhow!("unknown language: {code}"))?;
            crate::lang::set(l)?;
            st.emit("language", json!({"lang": l.code()}));
            json_out(200, json!({"ok": true, "lang": l.code()}))
        }
        "/api/autostart" => {
            let on = body_json(body)?["on"].as_bool().ok_or_else(|| anyhow::anyhow!("on: bool expected"))?;
            crate::autostart::set(on)?;
            json_out(200, json!({"ok": true, "autostart": crate::autostart::enabled()}))
        }
        "/api/pause" => {
            st.set_paused(body_json(body)?["paused"].as_bool().unwrap_or(true));
            json_out(200, json!({"ok": true}))
        }
        "/api/shutdown" => {
            let s2 = st.clone();
            crate::studio::spawn("shutdown", move || {
                std::thread::sleep(std::time::Duration::from_millis(200));
                s2.shutdown();
            });
            json_out(200, json!({"ok": true}))
        }
        _ => not_found(),
    })
}

/// Take over the data folder of the Python version (deck_data): copies, never moves or changes the source.
fn import_legacy(st: &Arc<Studio>, from: &str) -> anyhow::Result<Value> {
    let src = std::path::PathBuf::from(from);
    let cfg_path = src.join("config.json");
    let cfg: Value =
        serde_json::from_slice(&std::fs::read(&cfg_path).map_err(|e| anyhow::anyhow!("{}: {e}", cfg_path.display()))?)?;
    crate::config::validate(&cfg).map_err(|e| anyhow::anyhow!(e))?;
    let mut files = 0;
    for d in ["icons", "plugins", "iconpacks", "wallpapers"] {
        if src.join(d).is_dir() {
            files += paths::copy_tree(&src.join(d), &st.paths.data.join(d))?;
        }
    }
    if src.join("plugin_globals.json").is_file() && !st.paths.data.join("plugin_globals.json").exists() {
        std::fs::copy(src.join("plugin_globals.json"), st.paths.data.join("plugin_globals.json"))?;
    }
    let rev = st.set_config(cfg, None, None)?;
    st.log_ui(&i18n::trf!("Daten übernommen aus {} ({} Dateien)", src.display(), files));
    Ok(json!({"ok": true, "files": files, "rev": rev, "restart_plugins": src.join("plugins").is_dir()}))
}

/// Router for the plugin WebSocket port.
pub fn plugin_router(host: Arc<plugins::PluginHost>) -> axum::Router {
    axum::Router::new().fallback(plugins::ws_handler).with_state(host)
}

pub fn router(app: App) -> axum::Router {
    axum::Router::new().fallback(handle).with_state(app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        assert!(origin_allowed("http://127.0.0.1:8200", "127.0.0.1:8200"));
        assert!(origin_allowed("http://tauri.localhost", "127.0.0.1:8200"));
        assert!(!origin_allowed("https://evil.example", "127.0.0.1:8200"));
        assert!(!origin_allowed("http://127.0.0.1:9999", "127.0.0.1:8200"));
    }

    #[test]
    fn cookies() {
        let mut h = HeaderMap::new();
        h.insert(header::COOKIE, HeaderValue::from_static("a=1; deck_token=abc; b=2"));
        assert_eq!(cookie_token(&h).as_deref(), Some("abc"));
    }

    const TOKEN: &str = "0123456789abcdef";

    /// `gate` for a request with the given headers (`Host` defaults to ours) and query.
    fn check(method: Method, path: &str, headers: &[(&'static str, &str)], query: &str) -> Gate {
        let mut h = HeaderMap::new();
        h.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8200"));
        for (k, v) in headers {
            h.insert(*k, HeaderValue::from_str(v).unwrap());
        }
        let q = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect();
        gate(&method, path, &h, &q, TOKEN, 8200)
    }

    #[test]
    fn gate_checks_host() {
        let bearer = format!("Bearer {TOKEN}");
        let auth = [("authorization", bearer.as_str())];
        assert_eq!(check(Method::GET, "/api/state", &auth, ""), Gate::Pass);
        assert_eq!(check(Method::GET, "/api/state", &[("host", "localhost:8200"), auth[0]], ""), Gate::Pass);
        // DNS rebinding: right address, foreign name or port, even with the token
        for host in ["evil.example:8200", "127.0.0.1:8201", "127.0.0.1", ""] {
            assert_eq!(
                check(Method::GET, "/api/state", &[("host", host), auth[0]], ""),
                Gate::Deny(403, "forbidden host")
            );
        }
        assert_eq!(check(Method::GET, "/", &[("host", "evil.example:8200")], ""), Gate::Deny(403, "forbidden host"));
    }

    #[test]
    fn gate_needs_token_for_api() {
        let unauthorized = Gate::Deny(401, "unauthorized");
        assert_eq!(check(Method::GET, "/api/state", &[], ""), unauthorized);
        assert_eq!(check(Method::GET, "/api/state", &[("authorization", "Bearer 0123456789abcdeX")], ""), unauthorized);
        assert_eq!(check(Method::GET, "/api/state", &[("authorization", "Bearer 0123")], ""), unauthorized);
        assert_eq!(check(Method::GET, "/api/state", &[("authorization", TOKEN)], ""), unauthorized); // no "Bearer "
        assert_eq!(check(Method::GET, "/api/state", &[], "token=wrong"), unauthorized);
        // the three ways to send it
        let bearer = format!("Bearer {TOKEN}");
        let cookie = format!("x=1; deck_token={TOKEN}");
        assert_eq!(check(Method::GET, "/api/state", &[("authorization", &bearer)], ""), Gate::Pass);
        assert_eq!(check(Method::GET, "/api/state", &[("cookie", &cookie)], ""), Gate::Pass);
        assert_eq!(check(Method::GET, "/api/state", &[], &format!("token={TOKEN}")), Gate::Pass);
        // our pages, plugin files, icons and wallpapers stay open
        for path in
            ["/", "/app/style.css", "/README_DECK.md", "/README_DECK.en.md", "/plugins/x/icon.png", "/icons/a.png"]
        {
            assert_eq!(check(Method::GET, path, &[], ""), Gate::Pass, "{path}");
        }
    }

    #[test]
    fn gate_checks_post_origin() {
        let cookie = format!("deck_token={TOKEN}");
        let post = |origin: Option<&str>| {
            let mut h = vec![("cookie", cookie.as_str())];
            h.extend(origin.map(|o| ("origin", o)));
            check(Method::POST, "/api/press", &h, "")
        };
        assert_eq!(post(Some("http://127.0.0.1:8200")), Gate::Pass);
        assert_eq!(post(Some("http://tauri.localhost")), Gate::Pass);
        assert_eq!(post(None), Gate::Pass); // curl, the installer test
        // another site, even with the cookie the browser would send along
        assert_eq!(post(Some("https://evil.example")), Gate::Deny(403, "forbidden"));
        assert_eq!(post(Some("http://localhost:8200")), Gate::Deny(403, "forbidden")); // other host than requested
        assert_eq!(post(Some("null")), Gate::Deny(403, "forbidden"));
    }

    #[test]
    fn gate_live_socket_and_preflight() {
        let cookie = format!("deck_token={TOKEN}");
        let live = |origin: Option<&str>| {
            let mut h = vec![("cookie", cookie.as_str())];
            h.extend(origin.map(|o| ("origin", o)));
            check(Method::GET, "/api/live", &h, "")
        };
        assert_eq!(live(Some("http://127.0.0.1:8200")), Gate::Pass);
        assert_eq!(live(None), Gate::Deny(403, "forbidden"));
        assert_eq!(live(Some("https://evil.example")), Gate::Deny(403, "forbidden"));
        assert_eq!(check(Method::OPTIONS, "/api/state", &[("origin", "http://tauri.localhost")], ""), Gate::Preflight);
        assert_eq!(
            check(Method::OPTIONS, "/api/state", &[("host", "evil.example:8200")], ""),
            Gate::Deny(403, "forbidden host")
        );
    }
}
