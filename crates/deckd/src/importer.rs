//! Import Ulanzi Studio profiles (ProfilesV2 folders or .ulanziDeckProfile files) into our config.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::anyhow;
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};

use crate::images::hex;

pub fn ulanzi_profiles() -> PathBuf {
    crate::paths::ulanzi_appdata().join("ProfilesV2")
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

pub fn map_action(a: &Value) -> Value {
    let t = s(a, "Action");
    let empty = json!({});
    let p = a.get("ActionParam").filter(|v| v.is_object()).unwrap_or(&empty);
    let short = t.strip_prefix("com.ulanzi.ulanzideck.").unwrap_or(t);
    match short {
        "system.hotkey" | "system.multimedia" => json!({"type": "hotkey", "keys": s(p, "Hotkey")}),
        "system.open" => json!({"type": "open", "path": s(p, "Path")}),
        "system.website" => json!({"type": "website", "url": s(p, "Url")}),
        "system.text" => json!({"type": "text", "text": s(p, "Text")}),
        "page.next" | "page.prev" | "page.back" | "page.indicator" => json!({"type": short}),
        "page.folder" => json!({"type": "folder", "page": s(p, "ProfileUUID")}),
        "smallwindow.window" => {
            let mode =
                p.get("SmallViewMode").and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())).unwrap_or(1);
            json!({"type": "smallwindow", "mode": mode})
        }
        // plugin actions (Discord, Spotify, Govee ...): run by our plugin host with the same settings
        _ => {
            let id = Some(s(a, "ActionID")).filter(|x| !x.is_empty()).map(str::to_string);
            json!({"type": "plugin", "plugin": t, "name": s(a, "Name"),
                   "actionid": id.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()), "param": p})
        }
    }
}

/// Uniform read access to a profile folder on disk or inside a zip.
enum Src<'a> {
    Dir(PathBuf),
    Zip(&'a RefCell<zip::ZipArchive<Cursor<Vec<u8>>>>, String),
}

impl Src<'_> {
    fn read(&self, rel: &str) -> Option<Vec<u8>> {
        match self {
            Src::Zip(z, prefix) => {
                let mut z = z.borrow_mut();
                let mut f = z.by_name(&format!("{prefix}{}", rel.replace('\\', "/"))).ok()?;
                let mut b = Vec::new();
                f.read_to_end(&mut b).ok()?;
                Some(b)
            }
            Src::Dir(root) => {
                let p = if Path::new(rel).is_absolute() { PathBuf::from(rel) } else { root.join(rel) };
                std::fs::read(p).ok()
            }
        }
    }

    fn listdir(&self, rel: &str) -> Vec<String> {
        match self {
            Src::Zip(z, prefix) => {
                let pre = format!("{prefix}{}/", rel.trim_end_matches('/'));
                let set: BTreeSet<String> = z
                    .borrow()
                    .file_names()
                    .filter_map(|n| n.strip_prefix(&pre))
                    .filter(|r| !r.is_empty())
                    .map(|r| r.split('/').next().unwrap_or("").to_string())
                    .collect();
                set.into_iter().collect()
            }
            Src::Dir(root) => std::fs::read_dir(root.join(rel))
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
        }
    }

    fn is_zip(&self) -> bool {
        matches!(self, Src::Zip(..))
    }
}

fn icon(src: &Src, page_id: &str, icon: &str, icon_dir: &Path) -> Option<String> {
    if icon.is_empty() {
        return None;
    }
    let abs = Path::new(icon).is_absolute();
    let mut data = None;
    if abs && !src.is_zip() {
        data = src.read(icon); // Studio sometimes stores absolute paths
    }
    if data.is_none() {
        let rel =
            if abs { format!("Images/{}", Path::new(icon).file_name()?.to_string_lossy()) } else { icon.to_string() };
        data = src.read(&format!("Profiles/{page_id}/{rel}"));
    }
    let data = data.filter(|d| !d.is_empty())?;
    let ext =
        Path::new(icon).extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())).unwrap_or_default();
    let name = format!("{}{ext}", &hex(&Sha1::digest(&data))[..16]);
    std::fs::write(icon_dir.join(&name), data).ok()?;
    Some(name)
}

fn is_key(k: &str) -> bool {
    let b = k.as_bytes();
    b.len() == 3 && b[0].is_ascii_digit() && b[1] == b'_' && b[2].is_ascii_digit()
}

fn import_profile(src: &Src, pid: &str, cfg: &mut Value, icon_dir: &Path) -> anyhow::Result<String> {
    let man: Value =
        serde_json::from_slice(&src.read("manifest.json").ok_or_else(|| anyhow!(i18n::tr("manifest.json fehlt")))?)?;
    let mut pages_order: Vec<String> = man
        .pointer("/Pages/Pages")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    for page_id in src.listdir("Profiles") {
        let Some(raw) = src.read(&format!("Profiles/{page_id}/manifest.json")) else { continue };
        let raw = raw.strip_prefix(b"\xef\xbb\xbf").map(<[u8]>::to_vec).unwrap_or(raw);
        let pm: Value = serde_json::from_slice(&raw)?;
        let mut keys = Map::new();
        for ctl in pm.get("Controllers").and_then(Value::as_array).into_iter().flatten() {
            if s(ctl, "Type") != "Keypad" {
                continue;
            }
            for (k, a) in ctl.get("Actions").and_then(Value::as_object).into_iter().flatten() {
                if !is_key(k) {
                    continue; // Studio also stores e.g. a page "Icon" entry here
                }
                let vp: Vec<Value> =
                    a.get("ViewParam").and_then(Value::as_array).cloned().unwrap_or_else(|| vec![json!({})]);
                let state = a.get("State").and_then(Value::as_i64).unwrap_or(0).max(0) as usize;
                let view = vp.get(state.min(vp.len().saturating_sub(1))).cloned().unwrap_or_else(|| json!({}));
                let action = map_action(a);
                let mut entry = Map::new();
                entry.insert("action".into(), action.clone());
                entry.insert("text".into(), json!(s(&view, "Text")));
                if let Some(f) = view.get("Font").filter(|f| !f.is_null() && f != &&json!({})) {
                    entry.insert("font".into(), f.clone());
                }
                let mut ic = icon(src, &page_id, s(&view, "Icon"), icon_dir);
                if action["type"] == "plugin" && vp.len() > 1 {
                    // one image per plugin state
                    let icons: Vec<Value> = vp
                        .iter()
                        .map(|v| icon(src, &page_id, s(v, "Icon"), icon_dir).map_or(Value::Null, Value::from))
                        .collect();
                    ic = icons[0].as_str().map(str::to_string);
                    entry.insert("icons".into(), Value::Array(icons));
                }
                if let Some(ic) = ic {
                    entry.insert("icon".into(), json!(ic));
                }
                keys.insert(k.clone(), Value::Object(entry));
            }
        }
        cfg["pages"][&page_id] = json!({"profile": pid, "keys": keys});
    }
    let pages = cfg["pages"].as_object().cloned().unwrap_or_default();
    pages_order.retain(|p| pages.contains_key(p));
    if pages_order.is_empty() {
        pages_order = pages.iter().filter(|(_, v)| v["profile"] == pid).map(|(k, _)| k.clone()).take(1).collect();
    }
    let name = Some(s(&man, "Name")).filter(|n| !n.is_empty()).unwrap_or(i18n::tr("Profil"));
    cfg["profiles"][pid] = json!({"name": name, "app": s(&man, "App"), "pages": pages_order});
    Ok(pid.to_string())
}

pub fn import_ulanzi_folder(cfg: &mut Value, icon_dir: &Path, base: &Path) -> anyhow::Result<Vec<String>> {
    let mut dirs: Vec<String> = std::fs::read_dir(base)
        .map_err(|e| anyhow!(i18n::trf!("Ulanzi-Profile nicht gefunden ({}): {}", base.display(), e)))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    dirs.sort();
    let mut done = Vec::new();
    for d in dirs {
        if d.ends_with(".ulanziProfile") && base.join(&d).join("manifest.json").is_file() {
            let pid = d.split('.').next().unwrap_or(&d).to_string();
            done.push(import_profile(&Src::Dir(base.join(&d)), &pid, cfg, icon_dir)?);
        }
    }
    Ok(done)
}

/// .ulanziDeckProfile = '#Version: 2\n' + zip of <uuid>.ulanziProfile/...
pub fn import_ulanzi_file(cfg: &mut Value, icon_dir: &Path, data: &[u8]) -> anyhow::Result<Vec<String>> {
    let i = data.windows(4).position(|w| w == b"PK\x03\x04").ok_or_else(|| anyhow!(i18n::tr("Keine Profil-Datei")))?;
    let z = RefCell::new(zip::ZipArchive::new(Cursor::new(data[i..].to_vec()))?);
    let tops: BTreeSet<String> = z
        .borrow()
        .file_names()
        .map(|n| n.split('/').next().unwrap_or("").to_string())
        .filter(|t| t.ends_with(".ulanziProfile"))
        .collect();
    tops.iter()
        .map(|t| import_profile(&Src::Zip(&z, format!("{t}/")), t.split('.').next().unwrap_or(t), cfg, icon_dir))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn maps_actions() {
        assert_eq!(
            map_action(&json!({"Action": "com.ulanzi.ulanzideck.system.hotkey", "ActionParam": {"Hotkey": "Ctrl+C"}})),
            json!({"type": "hotkey", "keys": "Ctrl+C"})
        );
        assert_eq!(
            map_action(
                &json!({"Action": "com.ulanzi.ulanzideck.smallwindow.window", "ActionParam": {"SmallViewMode": "2"}})
            ),
            json!({"type": "smallwindow", "mode": 2})
        );
        let p = map_action(&json!({"Action": "com.x.y", "ActionID": "a1", "ActionParam": {"k": 1}, "Name": "N"}));
        assert_eq!(p, json!({"type": "plugin", "plugin": "com.x.y", "name": "N", "actionid": "a1", "param": {"k": 1}}));
    }

    #[test]
    fn imports_profile_file() {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut z = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("P1.ulanziProfile/manifest.json", o).unwrap();
            z.write_all(br#"{"Name":"Test","Pages":{"Pages":["G1"]}}"#).unwrap();
            z.start_file("P1.ulanziProfile/Profiles/G1/manifest.json", o).unwrap();
            z.write_all(br#"{"Controllers":[{"Type":"Keypad","Actions":{"0_0":{"Action":"com.ulanzi.ulanzideck.page.next","ViewParam":[{"Text":"Weiter","Icon":"Images/a.png"}]},"Icon":{}}}]}"#).unwrap();
            z.start_file("P1.ulanziProfile/Profiles/G1/Images/a.png", o).unwrap();
            z.write_all(b"img").unwrap();
            z.finish().unwrap();
        }
        let mut data = b"#Version: 2\n".to_vec();
        data.extend(buf.into_inner());
        let dir = std::env::temp_dir().join(format!("deckd-imp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = crate::config::new_config();
        let ids = import_ulanzi_file(&mut cfg, &dir, &data).unwrap();
        assert_eq!(ids, ["P1"]);
        assert_eq!(cfg["profiles"]["P1"]["pages"], json!(["G1"]));
        let k = &cfg["pages"]["G1"]["keys"]["0_0"];
        assert_eq!(k["action"], json!({"type": "page.next"}));
        assert_eq!(k["text"], "Weiter");
        assert!(dir.join(k["icon"].as_str().unwrap()).is_file());
        assert!(cfg["pages"]["G1"]["keys"].get("Icon").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
