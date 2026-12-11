//! Reading the config (same format as config.json, kept as JSON so no unknown field gets lost on save).
//! Port of the helpers in the former studio.html.

use i18n::{tr, trf};
use serde_json::{Value, json};

pub const COLS: u8 = 5;
pub const ROWS: u8 = 3;
pub const WIDE: &str = "3_2";

/// The 14 key cells in row order; (4,2) is covered by the wide key.
pub fn keys() -> Vec<String> {
    let mut out = Vec::new();
    for r in 0..ROWS {
        for c in 0..COLS {
            if !(c == 4 && r == 2) {
                out.push(format!("{c}_{r}"));
            }
        }
    }
    out
}

/// The number shown for key `k` ("c_r"): its place in `keys()`, 01–14, as in the generator.
pub fn key_no(k: &str) -> String {
    keys().iter().position(|x| x == k).map_or_else(|| k.to_string(), |i| format!("{:02}", i + 1))
}

pub fn uuid() -> String {
    web_sys::window().and_then(|w| w.crypto().ok()).map(|c| c.random_uuid()).unwrap_or_default()
}

pub fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A name as a file name Windows accepts ("profile" when nothing is left).
pub fn file_stem(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let n = n.trim().trim_end_matches('.').to_string();
    if n.is_empty() { "profile".into() } else { n }
}

pub fn profile_pages(cfg: &Value, pid: &str) -> Vec<String> {
    cfg["profiles"][pid]["pages"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

/// Folder pages of a profile: its pages that are not in the profile's page list.
pub fn folders(cfg: &Value, pid: &str) -> Vec<String> {
    let main = profile_pages(cfg, pid);
    cfg["pages"]
        .as_object()
        .map(|o| {
            o.iter().filter(|(id, p)| s(p, "profile") == pid && !main.contains(id)).map(|(id, _)| id.clone()).collect()
        })
        .unwrap_or_default()
}

pub fn has_content(k: &Value) -> bool {
    !s(k, "icon").is_empty() || !s(k, "text").is_empty() || !s(&k["action"], "type").is_empty()
}

pub fn used(cfg: &Value, page: &str) -> usize {
    keys().iter().filter(|k| has_content(&cfg["pages"][page]["keys"][k.as_str()])).count()
}

pub fn page_default(cfg: &Value, id: &str) -> String {
    let ps = profile_pages(cfg, s(&cfg["pages"][id], "profile"));
    trf!("Seite {}", ps.iter().position(|p| p == id).map_or(0, |i| i + 1))
}

/// Name of a page: its own name, "Seite n", or for a folder the text of the key that opens it.
pub fn page_label(cfg: &Value, id: &str, depth: u8, no_name: bool) -> String {
    let pg = &cfg["pages"][id];
    let ps = profile_pages(cfg, s(pg, "profile"));
    let name = if no_name { "" } else { s(pg, "name").trim() };
    if ps.iter().any(|p| p == id) {
        return if name.is_empty() { page_default(cfg, id) } else { name.to_string() };
    }
    if !name.is_empty() {
        return trf!("Ordner {}", name);
    }
    if let Some(pages) = cfg["pages"].as_object() {
        for (pid, p) in pages {
            if let Some(ks) = p["keys"].as_object() {
                for (kk, k) in ks {
                    let a = &k["action"];
                    if s(a, "type") == "folder" && s(a, "page") == id && pid != id {
                        let t = s(k, "text").replace('\n', " ").trim().to_string();
                        if !t.is_empty() {
                            return trf!("Ordner {}", t);
                        }
                        if depth > 2 {
                            return trf!("Ordner {}", "");
                        }
                        return trf!("Ordner ({}, Taste {})", page_label(cfg, pid, depth + 1, false), kk);
                    }
                }
            }
        }
    }
    tr("Ordner").into()
}

/// Short folder name for the strip and lists.
pub fn folder_name(cfg: &Value, id: &str, no_name: bool) -> String {
    let l = page_label(cfg, id, 0, no_name);
    let folder = trf!("Ordner {}", "");
    let key = trf!("Taste {}", "");
    if let Some(inner) = l.strip_prefix(&format!("{folder}(")).and_then(|x| x.strip_suffix(')'))
        && let Some(pos) = inner.rfind(&key)
    {
        return inner[pos..].to_string();
    }
    l.strip_prefix(&folder).map(str::to_string).unwrap_or(l)
}

fn sub_folders(cfg: &Value, id: &str, profile: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(ks) = cfg["pages"][id]["keys"].as_object() {
        for k in ks.values() {
            let a = &k["action"];
            let target = s(a, "page");
            if s(a, "type") == "folder"
                && target != id
                && cfg["pages"].get(target).is_some_and(|p| s(p, "profile") == profile)
            {
                out.push(target.to_string());
            }
        }
    }
    out
}

/// Pages of a profile in strip order with their depth (folders follow the page that opens them).
pub fn strip_order(cfg: &Value, profile: &str) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    fn walk(
        cfg: &Value,
        profile: &str,
        id: &str,
        d: u8,
        seen: &mut std::collections::HashSet<String>,
        out: &mut Vec<(String, u8)>,
    ) {
        if !seen.insert(id.to_string()) || cfg["pages"].get(id).is_none() {
            return;
        }
        out.push((id.to_string(), d));
        for c in sub_folders(cfg, id, profile) {
            walk(cfg, profile, &c, d + 1, seen, out);
        }
    }
    for id in profile_pages(cfg, profile) {
        walk(cfg, profile, &id, 0, &mut seen, &mut out);
    }
    for id in folders(cfg, profile) {
        walk(cfg, profile, &id, 1, &mut seen, &mut out);
    }
    out
}

/// A new page (with the clock in the small window, and a back key for folders). Returns its id.
pub fn new_page(cfg: &mut Value, pid: &str, with_back: bool) -> String {
    let id = uuid();
    let mut keys = json!({ WIDE: {"action": {"type": "smallwindow", "mode": 1}} });
    if with_back {
        keys["0_0"] = json!({"text": tr("Zurück"), "action": {"type": "page.back"}});
    }
    cfg["pages"][&id] = json!({"profile": pid, "keys": keys});
    id
}

pub const MEDIA: [&str; 7] =
    ["Play_Pause", "Next_Track", "Prev_Track", "Stop", "Volume_Up", "Volume_Down", "Volume_Mute"];
/// Labels are German keys: show them with `tr`.
/// 3 is not a firmware mode: Deck Studio draws the clock and sends it as background image.
pub const SMALL: [(i64, &str); 4] =
    [(0, "Statistik (CPU/RAM)"), (1, "Uhr"), (2, "Hintergrundbild"), (3, "Eigene Anzeige")];

/// Labels are German keys: show them with `tr`.
pub const ACTIONS: [(&str, &str); 16] = [
    ("", "– keine –"),
    ("hotkey", "Tastenkombination"),
    ("media", "Medien"),
    ("open", "Programm / Datei öffnen"),
    ("website", "Website"),
    ("text", "Text tippen"),
    ("command", "Befehl ausführen"),
    ("folder", "Ordner öffnen"),
    ("page.back", "Ordner: zurück"),
    ("page.next", "Nächste Seite"),
    ("page.prev", "Vorherige Seite"),
    ("page.indicator", "Seitenanzeige"),
    ("profile", "Profil wechseln"),
    ("brightness", "Helligkeit"),
    ("smallwindow", "Kleines Fenster"),
    ("face", "Eigene Anzeige"),
];

pub fn action_icon(t: &str) -> Option<&'static str> {
    Some(match t {
        "hotkey" => "keyboard",
        "media" => "music",
        "open" => "rocket",
        "website" => "globe",
        "text" => "i-cursor",
        "command" => "terminal",
        "folder" => "folder",
        "page.back" => "arrow-left",
        "page.next" => "chevron-right",
        "page.prev" => "chevron-left",
        "page.indicator" => "hashtag",
        "profile" => "layer-group",
        "brightness" => "sun",
        "plugin" => "puzzle-piece",
        "face" => "gauge-high",
        _ => return None,
    })
}

/// Does action `a` show an own display on key `key` (the wide key: small window mode 3, a normal key:
/// type `face`)?
pub fn is_face(a: &Value, key: &str) -> bool {
    if key == WIDE { s(a, "type") == "smallwindow" && a["mode"].as_i64() == Some(3) } else { s(a, "type") == "face" }
}

/// The display size (face.json `size`) that fits a key.
pub fn face_size(key: &str) -> &'static str {
    if key == WIDE { "wide" } else { "key" }
}

pub fn is_media(keys: &str) -> bool {
    MEDIA.contains(&keys) || matches!(keys, "Volumn_Up" | "Volumn_Down" | "Volumn_Mute")
}

/// Type shown in the action select ("media" is a hotkey with a media key).
pub fn ui_type(a: &Value) -> String {
    let t = s(a, "type");
    if t == "hotkey" && is_media(s(a, "keys")) { "media".into() } else { t.into() }
}

pub fn color_hex(c: Option<u64>) -> String {
    format!("#{:06x}", c.unwrap_or(0xffffff))
}
