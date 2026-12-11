//! Profiles as files (`.deckprofile`) to pass on or keep. A ZIP of
//!
//! ```text
//! deckprofile.json   {"format", "profile": {name, app, pages}, "pages": {id: page}, "plugins", "faces"}
//! icons/<file>       the images the keys use
//! faces/<id>.deckface  the own displays the keys show
//! ```
//!
//! An import gives the profile, its pages, its icons and its plugin keys new ids, so the same file can be
//! imported twice and never overwrites anything. Files come from others: paths, sizes and counts are checked.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Read, Write};
use std::path::Path;

use anyhow::{anyhow, bail};
use serde_json::{Map, Value, json};
use sha1::{Digest, Sha1};

use crate::faces::{Faces, Import};
use crate::images::hex;

/// `format` this version writes and understands; a higher one is refused.
pub const FORMAT: u64 = 1;
const MANIFEST: &str = "deckprofile.json";
const MAX_FILES: usize = 2000;
const MAX_FILE: u64 = 20 * 1024 * 1024;
const MAX_UNPACKED: u64 = 200 * 1024 * 1024;

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// Is this a `.deckprofile` (and not e.g. a `.ulanziDeckProfile`)?
pub fn is_deckprofile(data: &[u8]) -> bool {
    data.starts_with(b"PK\x03\x04")
        && zip::ZipArchive::new(Cursor::new(data)).is_ok_and(|z| z.file_names().any(|n| n == MANIFEST))
}

/// Every action of a key, sub-actions of a `multi` included. `keep` returns false to drop an action.
fn retain_actions(a: &mut Value, keep: &mut impl FnMut(&mut Value) -> bool) -> bool {
    if !keep(a) {
        return false;
    }
    if a["type"] == "multi"
        && let Some(subs) = a.get_mut("actions").and_then(Value::as_array_mut)
    {
        subs.retain_mut(|sub| retain_actions(sub, keep));
    }
    true
}

/// Apply `keep` to the action of every key of a page; a dropped action leaves the key without one.
fn page_actions(page: &mut Value, mut keep: impl FnMut(&mut Value) -> bool) {
    for k in page["keys"].as_object_mut().into_iter().flatten().map(|(_, v)| v) {
        let drop = k.get_mut("action").filter(|a| a.is_object()).is_some_and(|a| !retain_actions(a, &mut keep));
        if drop {
            k.as_object_mut().map(|o| o.remove("action"));
        }
    }
}

/// Icon file names of a key (`icon`, `wall` for its wallpaper tile, and `icons` for plugin states).
fn key_icons(k: &Value) -> impl Iterator<Item = &str> {
    let one = ["icon", "wall"].into_iter().filter_map(|f| k.get(f).and_then(Value::as_str));
    let many = k.get("icons").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    one.chain(many).filter(|n| !n.is_empty())
}

/// A file name in icons/ as the importer and save_icon write them: no folders, a short extension.
fn icon_name_ok(n: &str) -> bool {
    let Some((stem, ext)) = n.rsplit_once('.') else { return false };
    !stem.is_empty()
        && n.len() <= 80
        && stem.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && (1..=5).contains(&ext.len())
        && ext.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// The profile `pid` as a `.deckprofile`. `plugin_of`: action uuid -> (plugin uuid, plugin name).
pub fn export(
    cfg: &Value,
    pid: &str,
    icons: &Path,
    faces: &Faces,
    plugin_of: impl Fn(&str) -> Option<(String, String)>,
) -> anyhow::Result<Vec<u8>> {
    let prof =
        cfg["profiles"].get(pid).filter(|p| p.is_object()).ok_or_else(|| anyhow!(i18n::tr("Profil nicht gefunden")))?;
    let main: Vec<String> =
        prof["pages"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    let all = cfg["pages"].as_object().cloned().unwrap_or_default();
    // the page list first, then its folder pages
    let mut ids: Vec<String> = main.iter().filter(|p| all.contains_key(*p)).cloned().collect();
    let folders: Vec<String> =
        all.iter().filter(|(id, p)| s(p, "profile") == pid && !ids.contains(id)).map(|(id, _)| id.clone()).collect();
    ids.extend(folders);

    let mut pages = Map::new();
    let mut icon_files = BTreeSet::new();
    let mut face_ids = BTreeSet::new();
    let mut plugins: BTreeMap<String, (String, BTreeSet<String>)> = BTreeMap::new();
    for id in &ids {
        let mut page = all[id].clone();
        if let Some(o) = page.as_object_mut() {
            o.remove("profile");
            // the tiles are in the icons; the library folder is not part of the file
            o.remove("wallpaper");
        }
        page_actions(&mut page, |a| {
            match s(a, "type") {
                // another profile is not in the file
                "profile" => return false,
                "plugin" => {
                    let action = s(a, "plugin").to_string();
                    let (uuid, name) = plugin_of(&action).unwrap_or_else(|| (String::new(), s(a, "name").to_string()));
                    let key = if uuid.is_empty() { action.clone() } else { uuid.clone() };
                    plugins.entry(key).or_insert_with(|| (name, BTreeSet::new())).1.insert(action);
                }
                _ => {}
            }
            let face = s(a, "face").to_string();
            if !face.is_empty() {
                // paths on this computer and tokens stay here (as in a .deckface)
                if let (Ok(f), Some(vals)) = (faces.get(&face), a.get_mut("settings").and_then(Value::as_object_mut)) {
                    for d in f.meta["settings"].as_array().into_iter().flatten() {
                        if crate::faces::personal(d) {
                            vals.remove(s(d, "id"));
                        }
                    }
                }
                face_ids.insert(face);
            }
            true
        });
        for k in page["keys"].as_object().into_iter().flatten().map(|(_, v)| v) {
            icon_files.extend(key_icons(k).filter(|n| icon_name_ok(n)).map(str::to_string));
        }
        pages.insert(id.clone(), page);
    }

    let plugins: Vec<Value> = plugins
        .into_iter()
        .map(|(uuid, (name, actions))| json!({"uuid": uuid, "name": name, "actions": actions}))
        .collect();
    let mut buf = Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut faces_out = Vec::new();
    for id in &face_ids {
        // a display that is not installed (any more) is left out: the key falls back to the built-in clock
        let Ok(data) = faces.export(id, &Map::new()) else { continue };
        z.start_file(format!("faces/{id}.deckface"), o)?;
        z.write_all(&data)?;
        faces_out.push(id.clone());
    }
    for n in &icon_files {
        let Ok(data) = std::fs::read(icons.join(n)) else { continue };
        z.start_file(format!("icons/{n}"), o)?;
        z.write_all(&data)?;
    }
    let manifest = json!({
        "format": FORMAT,
        "generator": format!("Deck Studio {}", env!("CARGO_PKG_VERSION")),
        "profile": {"name": prof["name"], "app": prof["app"], "pages": main},
        "pages": pages,
        "plugins": plugins,
        "faces": faces_out,
    });
    z.start_file(MANIFEST, o)?;
    z.write_all(&crate::config::dumps(&manifest))?;
    z.finish()?;
    Ok(buf.into_inner())
}

/// What an import did, for the message in the editor.
#[derive(Debug)]
pub struct Imported {
    pub profile: String,
    pub name: String,
    /// names of plugins the keys need that are not installed
    pub missing_plugins: Vec<String>,
    /// keys that start programs or run commands (worth a look in a file from someone else)
    pub risky: usize,
}

/// The files of the ZIP, checked: no folders outside, not too many, not too big.
fn unzip(data: &[u8]) -> anyhow::Result<HashMap<String, Vec<u8>>> {
    let mut z = zip::ZipArchive::new(Cursor::new(data))?;
    if z.len() > MAX_FILES {
        bail!(i18n::tr("Die Datei enthält zu viele Dateien."));
    }
    let mut out = HashMap::new();
    let mut total = 0u64;
    for i in 0..z.len() {
        let f = z.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        let name = f.name().replace('\\', "/");
        if f.enclosed_name().is_none() || name.split('/').any(|p| p == "..") {
            bail!(i18n::trf!("Ungültiger Pfad in der Datei: {}", name));
        }
        let mut b = Vec::new();
        f.take(MAX_FILE + 1).read_to_end(&mut b)?;
        total += b.len() as u64;
        if b.len() as u64 > MAX_FILE || total > MAX_UNPACKED {
            bail!(i18n::tr("Die Datei ist zu groß."));
        }
        out.insert(name, b);
    }
    Ok(out)
}

/// Add the profile in `data` to `cfg` (icons and displays are installed right away).
/// `has_action`: is the plugin of this action uuid installed?
pub fn import(
    cfg: &mut Value,
    data: &[u8],
    icons: &Path,
    faces: &Faces,
    has_action: impl Fn(&str) -> bool,
) -> anyhow::Result<Imported> {
    let files = unzip(data)?;
    let man: Value =
        serde_json::from_slice(files.get(MANIFEST).ok_or_else(|| anyhow!(i18n::tr("Keine Profil-Datei")))?)
            .map_err(|e| anyhow!("{MANIFEST}: {e}"))?;
    let format = man["format"].as_u64().unwrap_or(0);
    if format == 0 {
        bail!(i18n::tr("Keine Profil-Datei"));
    }
    if format > FORMAT {
        bail!(i18n::trf!("braucht ein neueres Deck Studio (Format {})", format));
    }
    let src_pages = man["pages"].as_object().cloned().unwrap_or_default();
    if src_pages.is_empty() {
        bail!(i18n::tr("Die Profil-Datei enthält keine Seite."));
    }

    // icons: named by their content again, so a file can never replace another icon
    let mut icon_map = HashMap::new();
    std::fs::create_dir_all(icons)?;
    for (path, d) in &files {
        let Some(n) = path.strip_prefix("icons/").filter(|n| icon_name_ok(n)) else { continue };
        if d.is_empty() {
            continue;
        }
        let ext = n.rsplit_once('.').map_or("png", |(_, e)| e).to_ascii_lowercase();
        let new = format!("{}.{ext}", &hex(&Sha1::digest(d))[..16]);
        let p = icons.join(&new);
        if !p.is_file() {
            std::fs::write(&p, d)?;
        }
        icon_map.insert(n.to_string(), new);
    }

    // displays: one that is installed already stays as it is
    for (path, d) in &files {
        if path.starts_with("faces/") && path.ends_with(".deckface") {
            match faces.import(d, "", false) {
                Ok(Import::Done(_) | Import::Exists(_)) => {}
                Err(e) => tracing::warn!("{path}: {e}"),
            }
        }
    }

    let pid = uuid::Uuid::new_v4().to_string();
    let page_map: HashMap<String, String> =
        src_pages.keys().map(|k| (k.clone(), uuid::Uuid::new_v4().to_string())).collect();
    let mut plugin_names = HashMap::new();
    for p in man["plugins"].as_array().into_iter().flatten() {
        for a in p["actions"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            plugin_names.insert(a.to_string(), s(p, "name").to_string());
        }
    }
    let mut missing = BTreeSet::new();
    let mut risky = 0;
    for (old, page) in &src_pages {
        let mut page = if page.is_object() { page.clone() } else { json!({}) };
        if let Some(o) = page.as_object_mut() {
            o.remove("wallpaper");
        }
        page["profile"] = json!(pid);
        if !page["keys"].is_object() {
            page["keys"] = json!({});
        }
        page_actions(&mut page, |a| {
            match s(a, "type") {
                "profile" => return false,
                "folder" => match page_map.get(s(a, "page")) {
                    Some(p) => a["page"] = json!(p),
                    None => return false,
                },
                "plugin" => {
                    // a plugin knows its keys by actionid: a second import must not share them
                    a["actionid"] = json!(uuid::Uuid::new_v4().to_string());
                    let action = s(a, "plugin");
                    if !has_action(action) {
                        let name = plugin_names.get(action).map_or(s(a, "name"), String::as_str);
                        missing.insert(if name.is_empty() { action.to_string() } else { name.to_string() });
                    }
                }
                "open" | "command" => risky += 1,
                _ => {}
            }
            true
        });
        for k in page["keys"].as_object_mut().into_iter().flatten().map(|(_, v)| v) {
            let Some(k) = k.as_object_mut() else { continue };
            for f in ["icon", "wall"] {
                match k.get(f).and_then(Value::as_str).map(|n| icon_map.get(n)) {
                    Some(Some(new)) => {
                        k.insert(f.into(), json!(new));
                    }
                    Some(None) => {
                        k.remove(f);
                    }
                    None => {}
                }
            }
            if let Some(list) = k.get_mut("icons").and_then(Value::as_array_mut) {
                for v in list.iter_mut() {
                    *v = v.as_str().and_then(|n| icon_map.get(n)).map_or(Value::Null, |n| json!(n));
                }
            }
        }
        cfg["pages"][&page_map[old]] = page;
    }

    let mut main: Vec<Value> = man["profile"]["pages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| page_map.get(p.as_str()?))
        .map(|p| json!(p))
        .collect();
    if main.is_empty() {
        // a profile needs a page; the folders keep their links
        main.push(json!(page_map[src_pages.keys().next().expect("not empty")]));
    }
    let name = unique_name(
        cfg,
        Some(s(&man["profile"], "name")).filter(|n| !n.trim().is_empty()).unwrap_or(i18n::tr("Profil")),
    );
    cfg["profiles"][&pid] = json!({"name": name, "app": s(&man["profile"], "app"), "pages": main});
    Ok(Imported { profile: pid, name, missing_plugins: missing.into_iter().collect(), risky })
}

/// `name`, or `name (2)`, `name (3)` … when a profile is called like that already.
fn unique_name(cfg: &Value, name: &str) -> String {
    let taken: BTreeSet<&str> = cfg["profiles"].as_object().into_iter().flatten().map(|(_, p)| s(p, "name")).collect();
    if !taken.contains(name) {
        return name.to_string();
    }
    (2..).map(|i| format!("{name} ({i})")).find(|n| !taken.contains(n.as_str())).expect("a free name")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(std::path::PathBuf);
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp() -> Tmp {
        let d = std::env::temp_dir().join(format!("deckd-prof-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(d.join("icons")).unwrap();
        std::fs::create_dir_all(d.join("faces")).unwrap();
        Tmp(d)
    }

    fn sample(icons: &Path) -> Value {
        std::fs::write(icons.join("aaaa.png"), b"icon-a").unwrap();
        std::fs::write(icons.join("bbbb.webp"), b"icon-b").unwrap();
        let face = icons.with_file_name("faces").join("clocky");
        std::fs::create_dir_all(&face).unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="196" height="196"><text>{HH}</text></svg>"#;
        std::fs::write(face.join("face.svg"), svg).unwrap();
        let meta = json!({"format": 1, "id": "clocky", "name": "Clocky", "size": "key",
            "settings": [{"id": "city", "type": "text"}, {"id": "token", "type": "secret"}]});
        std::fs::write(face.join("face.json"), meta.to_string()).unwrap();
        json!({
            "version": 1, "default_profile": "P",
            "profiles": {
                "P": {"name": "Spiele", "app": "game.exe", "pages": ["G1"]},
                "Q": {"name": "Andere", "app": "", "pages": ["H1"]}
            },
            "pages": {
                "G1": {"profile": "P", "wallpaper": "wp1", "keys": {
                    "0_0": {"icon": "aaaa.png", "text": "Ordner", "action": {"type": "folder", "page": "F1"}},
                    "1_0": {"action": {"type": "profile", "profile": "Q"}},
                    "2_0": {"icon": "bbbb.webp", "icons": ["bbbb.webp", null],
                            "action": {"type": "plugin", "plugin": "com.x.play", "name": "Play", "actionid": "A1", "param": {"k": 1}}},
                    "3_0": {"action": {"type": "multi", "actions": [
                        {"type": "command", "command": "calc"},
                        {"type": "profile", "profile": "Q"}
                    ]}},
                    "4_0": {"action": {"type": "face", "face": "clocky", "settings": {"city": "Berlin", "token": "geheim"}}}
                }},
                "F1": {"profile": "P", "keys": {"0_0": {"action": {"type": "page.back"}}}},
                "H1": {"profile": "Q", "keys": {}}
            }
        })
    }

    #[test]
    fn round_trip_gets_new_ids() {
        let t = tmp();
        let (icons, faces) = (t.0.join("icons"), Faces::new(t.0.join("faces")));
        let cfg = sample(&icons);
        let plugin_of = |a: &str| (a == "com.x.play").then(|| ("com.x".to_string(), "X-Player".to_string()));
        let file = export(&cfg, "P", &icons, &faces, plugin_of).unwrap();
        assert!(is_deckprofile(&file));

        // into an empty data folder: icons and displays come with the file
        let t2 = tmp();
        let (icons2, faces2) = (t2.0.join("icons"), Faces::new(t2.0.join("faces")));
        let mut cfg2 = crate::config::new_config();
        let r = import(&mut cfg2, &file, &icons2, &faces2, |_| false).unwrap();
        crate::config::validate(&cfg2).unwrap();
        assert_ne!(r.profile, "P");
        assert_eq!(r.name, "Spiele");
        assert_eq!(r.missing_plugins, ["X-Player"]);
        assert_eq!(r.risky, 1);
        let prof = &cfg2["profiles"][&r.profile];
        assert_eq!(prof["app"], "game.exe");
        let g = prof["pages"][0].as_str().unwrap();
        assert_ne!(g, "G1");
        let page = &cfg2["pages"][g];
        assert_eq!(page["profile"], json!(r.profile));
        assert!(page.get("wallpaper").is_none());
        let keys = &page["keys"];
        // the folder link points to the new folder page, which belongs to the new profile
        let f = keys["0_0"]["action"]["page"].as_str().unwrap();
        assert_ne!(f, "F1");
        assert_eq!(cfg2["pages"][f]["profile"], json!(r.profile));
        assert!(keys["1_0"].get("action").is_none());
        assert_eq!(keys["3_0"]["action"]["actions"].as_array().unwrap().len(), 1);
        let p = &keys["2_0"];
        assert_ne!(p["action"]["actionid"], "A1");
        assert_eq!(p["action"]["param"], json!({"k": 1}));
        assert_eq!(p["icons"][1], Value::Null);
        assert_eq!(std::fs::read(icons2.join(keys["0_0"]["icon"].as_str().unwrap())).unwrap(), b"icon-a");
        assert_eq!(std::fs::read(icons2.join(p["icons"][0].as_str().unwrap())).unwrap(), b"icon-b");
        assert!(p["icon"].as_str().unwrap().ends_with(".webp"));
        // the display came along, the token did not
        assert!(faces2.get("clocky").is_ok());
        assert_eq!(keys["4_0"]["action"]["settings"], json!({"city": "Berlin"}));
    }

    #[test]
    fn twice_gives_two_profiles() {
        let t = tmp();
        let (icons, faces) = (t.0.join("icons"), Faces::new(t.0.join("faces")));
        let mut cfg = sample(&icons);
        let file = export(&cfg, "P", &icons, &faces, |_| None).unwrap();
        let a = import(&mut cfg, &file, &icons, &faces, |_| true).unwrap();
        let b = import(&mut cfg, &file, &icons, &faces, |_| true).unwrap();
        assert_ne!(a.profile, b.profile);
        assert_eq!((a.name.as_str(), b.name.as_str()), ("Spiele (2)", "Spiele (3)"));
        assert!(a.missing_plugins.is_empty());
        assert_eq!(cfg["profiles"].as_object().unwrap().len(), 4);
        assert_eq!(cfg["pages"].as_object().unwrap().len(), 3 + 2 + 2);
    }

    #[test]
    fn refuses_escapes_and_other_files() {
        let t = tmp();
        let (icons, faces) = (t.0.join("icons"), Faces::new(t.0.join("faces")));
        let zip_of = |files: &[(&str, &[u8])]| {
            let mut buf = Cursor::new(Vec::new());
            let mut z = zip::ZipWriter::new(&mut buf);
            for (n, d) in files {
                z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(d).unwrap();
            }
            z.finish().unwrap();
            buf.into_inner()
        };
        let man = br#"{"format":1,"profile":{"name":"x","pages":["a"]},"pages":{"a":{"keys":{}}}}"#;
        let mut cfg = crate::config::new_config();
        let bad = zip_of(&[(MANIFEST, man), ("../evil.png", b"x")]);
        assert!(import(&mut cfg, &bad, &icons, &faces, |_| true).is_err());
        let newer = zip_of(&[(MANIFEST, br#"{"format":99,"pages":{"a":{}}}"#)]);
        assert!(import(&mut cfg, &newer, &icons, &faces, |_| true).is_err());
        assert!(!is_deckprofile(&zip_of(&[("P1.ulanziProfile/manifest.json", b"{}")])));
        // an icon name with a folder in it is ignored, the rest imports
        let ok = zip_of(&[(MANIFEST, man), ("icons/sub/x.png", b"x")]);
        let r = import(&mut cfg, &ok, &icons, &faces, |_| true).unwrap();
        assert_eq!(cfg["profiles"][&r.profile]["pages"].as_array().unwrap().len(), 1);
        assert_eq!(std::fs::read_dir(&icons).unwrap().count(), 0);
    }
}
