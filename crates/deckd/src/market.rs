//! Ulanzi Marketplace client (the public catalog Ulanzi Studio itself uses).
//!
//! - GET https://www.ulanzistudio.com/product/list                       -> all items
//! - GET https://www.ulanzistudio.com/product/download?id=&os=&lang=&ver= -> {"downloadUrl": ...}
//! - type 1 = plugin (.ulanziPlugin zip), 2 = profile (.ulanziDeckProfile), 4 = icon pack (zip)

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use md5::{Digest, Md5};
use parking_lot::Mutex;
use serde_json::{Value, json};

pub const BASE: &str = "https://www.ulanzistudio.com";
pub const UA: &str = "UlanziDeck/3.4.16";
/// Language of the catalog texts: the app's language.
pub fn lang() -> &'static str {
    i18n::get().code()
}
const ALLOWED: [&str; 2] = ["ulanzistudio.com", "ulanzi.com"];
pub const IMG: [&str; 6] = [".png", ".jpg", ".jpeg", ".gif", ".svg", ".webp"];

pub fn host_allowed(u: &url::Url) -> bool {
    let host = u.host_str().unwrap_or("");
    u.scheme() == "https" && ALLOWED.iter().any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

fn check_host(url: &str) -> anyhow::Result<()> {
    let u = url::Url::parse(url)?;
    if !host_allowed(&u) {
        bail!(i18n::trf!("Download von {} nicht erlaubt", u.host_str().unwrap_or("")));
    }
    Ok(())
}

fn client() -> &'static reqwest::blocking::Client {
    static C: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::blocking::Client::builder()
            .user_agent(UA)
            .connect_timeout(Duration::from_secs(20))
            // redirects must stay on Ulanzi hosts too
            .redirect(reqwest::redirect::Policy::custom(|a| {
                if a.previous().len() > 8 || !host_allowed(a.url()) { a.stop() } else { a.follow() }
            }))
            .build()
            .expect("http client")
    })
}

fn get(url: &str, timeout: u64) -> anyhow::Result<Vec<u8>> {
    check_host(url)?;
    let r = client().get(url).timeout(Duration::from_secs(timeout)).send()?;
    if r.status().is_redirection() {
        bail!(i18n::tr("Weiterleitung auf fremden Server abgelehnt"));
    }
    Ok(r.error_for_status()?.bytes()?.to_vec())
}

pub fn get_json(path: &str) -> anyhow::Result<Value> {
    Ok(serde_json::from_slice(&get(&format!("{BASE}{path}"), 30)?)?)
}

/// Stream a (large) manufacturer download to disk; progress(done, total). Returns md5 hex.
pub fn fetch_to(url: &str, dest: &Path, mut progress: impl FnMut(u64, u64)) -> anyhow::Result<String> {
    check_host(url)?;
    let mut r = client().get(url).timeout(Duration::from_secs(3600)).send()?.error_for_status()?;
    check_host(r.url().as_str())?;
    let total = r.content_length().unwrap_or(0);
    let tmp = dest.with_extension("part");
    let mut f = std::fs::File::create(&tmp)?;
    let mut md5 = Md5::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut done = 0;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        md5.update(&buf[..n]);
        done += n as u64;
        progress(done, total);
    }
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, dest)?;
    Ok(crate::images::hex(&md5.finalize()))
}

struct Cache {
    at: Option<Instant>,
    items: Vec<Value>,
    details: HashMap<i64, (Instant, Value)>,
}

fn cache() -> &'static Mutex<Cache> {
    static C: OnceLock<Mutex<Cache>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(Cache { at: None, items: Vec::new(), details: HashMap::new() }))
}

/// After a language change: load the catalog again, in the new language.
pub fn forget() {
    let mut c = cache().lock();
    c.at = None;
    c.details.clear();
}

pub fn catalog(force: bool) -> anyhow::Result<Vec<Value>> {
    {
        let c = cache().lock();
        if !force && c.at.is_some_and(|t| t.elapsed() < Duration::from_secs(600)) {
            return Ok(c.items.clone());
        }
    }
    let d: Value = serde_json::from_slice(&get(&format!("{BASE}/product/list?lang={}", lang()), 60)?)?;
    if d["code"] != 200 {
        bail!("{}", d["message"].as_str().unwrap_or(i18n::tr("Marketplace nicht erreichbar")));
    }
    let mut items = Vec::new();
    for x in d["data"].as_array().into_iter().flatten() {
        let kind = match x["type"].as_i64() {
            Some(1) => "plugin",
            Some(2) => "profile",
            Some(4) => "icons",
            _ => continue,
        };
        let os = x["os"].as_array().cloned().unwrap_or_default();
        if !os.is_empty() && !os.iter().any(|o| o == "Windows") {
            continue;
        }
        let or = |v: &Value, d: Value| if v.is_null() { d } else { v.clone() };
        items.push(json!({
            "id": x["id"], "kind": kind, "name": x["productName"].as_str().unwrap_or("").trim(),
            "author": x["author"], "uuid": x["uuid"], "version": x["version"], "icon": x["iconUrl"],
            "overview": x["overview"], "category": x["contentType"], "popular": or(&x["popular"], json!(0)),
            "device": or(&x["device"], json!([])), "updated": x["updateTime"], "created": x["createTime"],
            "file": x["fileUrl"], "os": os, "links": or(&x["additionalLink"], json!([])),
        }));
    }
    let mut c = cache().lock();
    c.at = Some(Instant::now());
    c.items = items.clone();
    Ok(items)
}

pub fn item(id: i64) -> anyhow::Result<Value> {
    catalog(false)?
        .into_iter()
        .find(|x| x["id"] == id)
        .ok_or_else(|| anyhow!(i18n::trf!("Eintrag {} nicht im Marketplace", id)))
}

/// Full item incl. banner screenshots and long description (cached 1 h).
pub fn detail(id: i64) -> anyhow::Result<Value> {
    if let Some((t, v)) = cache().lock().details.get(&id)
        && t.elapsed() < Duration::from_secs(3600)
    {
        return Ok(v.clone());
    }
    let d: Value = serde_json::from_slice(&get(&format!("{BASE}/product/item?id={id}&lang={}", lang()), 60)?)?;
    let d = d.get("data").cloned().filter(|v| v.is_object()).unwrap_or_else(|| json!({}));
    let mut out = item(id)?;
    let ov =
        if d["overview"].is_null() || d["overview"] == "" { out["overview"].clone() } else { d["overview"].clone() };
    let links = if d["additionalLink"].is_null() { out["links"].clone() } else { d["additionalLink"].clone() };
    out["detail"] = if d["detailDesc"].is_null() { json!("") } else { d["detailDesc"].clone() };
    out["banner"] = if d["banner"].is_null() { json!([]) } else { d["banner"].clone() };
    out["overview"] = ov;
    out["links"] = links;
    cache().lock().details.insert(id, (Instant::now(), out.clone()));
    Ok(out)
}

pub fn find_by_uuid(uuid: &str) -> anyhow::Result<Option<Value>> {
    Ok(catalog(false)?.into_iter().find(|x| x["kind"] == "plugin" && x["uuid"] == uuid))
}

pub fn download(id: i64) -> anyhow::Result<Vec<u8>> {
    let it = item(id)?;
    let mut url = it["file"].as_str().map(str::to_string);
    let q = format!("/product/download?id={id}&os=Windows&lang=en&ver=3.4.16");
    if let Ok(d) = get_json(&q)
        && let Some(u) = d.pointer("/data/downloadUrl").and_then(Value::as_str).filter(|u| !u.is_empty())
    {
        url = Some(u.to_string());
    }
    let url = url.filter(|u| !u.is_empty()).ok_or_else(|| anyhow!(i18n::tr("Kein Download-Link")))?;
    get(&url, 300)
}

/// Icon pack zip -> flat folder of images + meta.json. Returns icon count.
pub fn extract_icon_pack(data: &[u8], dest: &Path, meta: &Value) -> anyhow::Result<usize> {
    let mut z = zip::ZipArchive::new(Cursor::new(data))?;
    std::fs::create_dir_all(dest)?;
    let mut n = 0;
    for i in 0..z.len() {
        let mut f = z.by_index(i)?;
        let name = f.name().to_string();
        let low = name.to_lowercase();
        if name.ends_with('/') || name.contains("__MACOSX") || !IMG.iter().any(|e| low.ends_with(e)) {
            continue;
        }
        let base: String = name
            .rsplit('/')
            .next()
            .unwrap_or("")
            .chars()
            .map(|c| if c.is_alphanumeric() || "_.- ".contains(c) { c } else { '_' })
            .collect();
        let mut out = dest.join(&base);
        let mut k = 1;
        while out.exists() {
            let p = Path::new(&base);
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let ext = p.extension().map(|s| format!(".{}", s.to_string_lossy())).unwrap_or_default();
            out = dest.join(format!("{stem}_{k}{ext}"));
            k += 1;
        }
        let mut b = Vec::new();
        f.read_to_end(&mut b)?;
        std::fs::write(&out, b)?;
        n += 1;
    }
    let mut m = meta.clone();
    m["count"] = json!(n);
    std::fs::write(dest.join("meta.json"), serde_json::to_vec(&m)?)?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        for (u, ok) in [
            ("https://www.ulanzistudio.com/x", true),
            ("https://cdn.ulanzi.com/a.zip", true),
            ("http://www.ulanzistudio.com/x", false),
            ("https://evilulanzi.com/x", false),
            ("https://ulanzi.com.evil.org/x", false),
        ] {
            assert_eq!(host_allowed(&url::Url::parse(u).unwrap()), ok, "{u}");
        }
    }
}
