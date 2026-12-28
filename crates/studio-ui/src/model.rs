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
    match opener(cfg, id) {
        Some((_, _, t)) if !t.is_empty() => trf!("Ordner {}", t),
        Some((pid, k, _)) if depth <= 2 => {
            trf!("Ordner ({}, Taste {})", page_label(cfg, pid, depth + 1, false), key_no(k))
        }
        _ => tr("Ordner").into(),
    }
}

/// The first key that opens folder `id`: its page, place and text.
fn opener<'a>(cfg: &'a Value, id: &str) -> Option<(&'a str, &'a str, String)> {
    cfg["pages"].as_object()?.iter().filter(|(pid, _)| *pid != id).find_map(|(pid, p)| {
        let (kk, k) = p["keys"].as_object()?.iter().find(|(_, k)| opened_folders(&k["action"]).contains(&id))?;
        Some((pid.as_str(), kk.as_str(), s(k, "text").replace('\n', " ").trim().to_string()))
    })
}

/// Folder pages an action opens: its own, or those of the steps of a multi action.
fn opened_folders(a: &Value) -> Vec<&str> {
    match s(a, "type") {
        "folder" => vec![s(a, "page")],
        "multi" => steps(a).iter().flat_map(opened_folders).collect(),
        _ => Vec::new(),
    }
}

/// The steps of a multi action.
pub fn steps(a: &Value) -> &[Value] {
    a["actions"].as_array().map_or(&[], Vec::as_slice)
}

/// Can this action be a step of a multi action? (Plugins and what a key shows can not.)
pub fn is_step(t: &str) -> bool {
    !matches!(t, "" | "multi" | "plugin" | "face" | "smallwindow" | "page.indicator")
}

/// A new multi action; the action the key had before becomes its first step.
pub fn new_multi(old: Value) -> Value {
    let steps = if is_step(s(&old, "type")) { vec![old] } else { Vec::new() };
    json!({"type": "multi", "delay": 0.1, "actions": steps})
}

/// Field a step needs to do anything (None: it has no such field).
pub fn needed_field(t: &str) -> Option<&'static str> {
    Some(match t {
        "hotkey" => "keys",
        "open" => "path",
        "game" => "game",
        "website" => "url",
        "text" => "text",
        "command" => "command",
        "folder" => "page",
        "profile" => "profile",
        _ => return None,
    })
}

/// Set the game of a key, or of step `step` of its multi action. The game's name becomes the text of the key, unless
/// the user wrote one or the key is part of a wallpaper.
pub fn set_game(k: &mut Value, step: Option<usize>, id: &str, name: &str) {
    if let Some(i) = step {
        if let Some(a) = k.pointer_mut(&format!("/action/actions/{i}")) {
            a["game"] = json!(id);
            a["name"] = json!(name);
        }
        return;
    }
    let before = s(&k["action"], "name").to_string();
    let text = s(k, "text");
    if text.is_empty() && s(k, "wall").is_empty() || !text.is_empty() && text == before {
        k["text"] = json!(name);
    }
    k["action"]["game"] = json!(id);
    k["action"]["name"] = json!(name);
}

/// Put a game's picture on its key. Unless asked for `by_hand`, an own image and a wallpaper tile stay; the picture of
/// the game chosen before (`cover`) does not.
pub fn set_game_icon(k: &mut Value, icon: &str, by_hand: bool) {
    let cur = s(k, "icon");
    if by_hand || cur.is_empty() || cur == s(&k["action"], "cover") {
        k["icon"] = json!(icon);
        k["action"]["cover"] = json!(icon);
    }
}

/// Seconds typed by hand, with point or comma (0 to 60, the limit in deckd).
pub fn parse_seconds(t: &str) -> Option<f64> {
    t.trim().replace(',', ".").parse().ok().filter(|n| (0.0..=60.0).contains(n))
}

/// Short folder name for the strip and lists.
pub fn folder_name(cfg: &Value, id: &str, no_name: bool) -> String {
    let pg = &cfg["pages"][id];
    let name = if no_name { "" } else { s(pg, "name").trim() };
    if !name.is_empty() {
        return name.to_string();
    }
    if profile_pages(cfg, s(pg, "profile")).iter().any(|p| p == id) {
        return page_default(cfg, id);
    }
    match opener(cfg, id) {
        Some((_, _, t)) if !t.is_empty() => t,
        Some((_, k, _)) => trf!("Taste {}", key_no(k)),
        None => tr("Ordner").into(),
    }
}

fn sub_folders(cfg: &Value, id: &str, profile: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(ks) = cfg["pages"][id]["keys"].as_object() {
        for k in ks.values() {
            for target in opened_folders(&k["action"]) {
                if target != id && cfg["pages"].get(target).is_some_and(|p| s(p, "profile") == profile) {
                    out.push(target.to_string());
                }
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
    cfg["pages"][&id] = page_value(pid, with_back);
    id
}

fn page_value(pid: &str, with_back: bool) -> Value {
    let mut keys = json!({ WIDE: {"action": {"type": "smallwindow", "mode": 1}} });
    if with_back {
        keys["0_0"] = json!({"text": tr("Zurück"), "action": {"type": "page.back"}});
    }
    json!({"profile": pid, "keys": keys})
}

/// Labels are German keys: show them with `tr`.
pub const MEDIA: [(&str, &str); 7] = [
    ("Play_Pause", "Wiedergabe / Pause"),
    ("Next_Track", "Nächster Titel"),
    ("Prev_Track", "Vorheriger Titel"),
    ("Stop", "Stopp"),
    ("Volume_Up", "Lauter"),
    ("Volume_Down", "Leiser"),
    ("Volume_Mute", "Stummschalten"),
];
/// Labels are German keys: show them with `tr`.
/// 3 is not a firmware mode: Deck Studio draws the clock and sends it as background image.
pub const SMALL: [(i64, &str); 4] =
    [(0, "Statistik (CPU/RAM)"), (1, "Uhr"), (2, "Hintergrundbild"), (3, "Eigene Anzeige")];

/// Labels are German keys: show them with `tr`.
pub const ACTIONS: [(&str, &str); 18] = [
    ("", "– keine –"),
    ("hotkey", "Tastenkombination"),
    ("media", "Medien"),
    ("open", "Programm / Datei öffnen"),
    ("game", "Spiel starten"),
    ("website", "Website"),
    ("text", "Text tippen"),
    ("command", "Befehl ausführen"),
    ("multi", "Mehrfachaktion"),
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
        "game" => "gamepad",
        "website" => "globe",
        "text" => "i-cursor",
        "command" => "terminal",
        "multi" => "list-ol",
        "wait" => "hourglass-half",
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
    MEDIA.iter().any(|(m, _)| *m == keys) || matches!(keys, "Volumn_Up" | "Volumn_Down" | "Volumn_Mute")
}

/// What a media key does (also in Ulanzi's spelling "Volumn").
pub fn media_name(keys: &str) -> &str {
    let k = keys.replace("Volumn", "Volume");
    MEDIA.iter().find(|(m, _)| *m == k).map_or(keys, |(_, n)| tr(n))
}

/// Name of a built-in action, `t` as in `ui_type`.
pub fn action_name(t: &str) -> &str {
    ACTIONS.iter().find(|(id, _)| *id == t).map_or(t, |(_, n)| tr(n))
}

/// Type shown in the action select ("media" is a hotkey with a media key).
pub fn ui_type(a: &Value) -> String {
    let t = s(a, "type");
    if t == "hotkey" && is_media(s(a, "keys")) { "media".into() } else { t.into() }
}

pub fn color_hex(c: Option<u64>) -> String {
    format!("#{:06x}", c.unwrap_or(0xffffff))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Profile p with pages a, b; a opens folder f (key text "Spiele"), f opens folder g (no text);
    /// h is a folder of p nobody opens; x belongs to another profile.
    fn cfg() -> Value {
        json!({
            "profiles": {"p": {"pages": ["a", "b"]}, "q": {"pages": ["x"]}},
            "pages": {
                "a": {"profile": "p", "name": "", "keys": {
                    "0_0": {"text": "Spiele", "action": {"type": "folder", "page": "f"}},
                    "1_0": {"text": "Andere", "action": {"type": "folder", "page": "x"}},
                    "2_0": {"action": {"type": "folder", "page": "a"}}
                }},
                "b": {"profile": "p", "name": " Musik ", "keys": {"3_1": {"icon": "i.png"}}},
                "f": {"profile": "p", "keys": {"4_0": {"action": {"type": "folder", "page": "g"}}}},
                "g": {"profile": "p", "keys": {}},
                "h": {"profile": "p", "keys": {}},
                "x": {"profile": "q", "keys": {}}
            }
        })
    }

    /// The test in the i18n crate only sees texts written inside a call of `tr`, not those of tables.
    #[test]
    fn labels_have_english() {
        let small = SMALL.iter().map(|x| x.1);
        for l in ACTIONS.iter().chain(&MEDIA).map(|x| x.1).chain(small) {
            assert!(i18n::has_english(l), "{l}");
        }
        assert_eq!(media_name("Volumn_Up"), "Lauter");
        assert_eq!(action_name("open"), "Programm / Datei öffnen");
        assert_eq!(action_name("other"), "other");
    }

    #[test]
    fn game_on_a_key() {
        let mut k = json!({"action": {"type": "game"}});
        set_game(&mut k, None, "steam:1", "A");
        set_game_icon(&mut k, "a.png", false);
        assert_eq!((s(&k, "text"), s(&k, "icon"), s(&k["action"], "game")), ("A", "a.png", "steam:1"));
        // another game: its name and picture replace those of the first
        set_game(&mut k, None, "steam:2", "B");
        set_game_icon(&mut k, "b.png", false);
        assert_eq!((s(&k, "text"), s(&k, "icon")), ("B", "b.png"));
        // the user's own stay
        k["text"] = json!("Mine");
        k["icon"] = json!("mine.png");
        set_game(&mut k, None, "steam:1", "A");
        set_game_icon(&mut k, "a.png", false);
        assert_eq!((s(&k, "text"), s(&k, "icon")), ("Mine", "mine.png"));
        set_game_icon(&mut k, "a.png", true);
        assert_eq!(s(&k, "icon"), "a.png");
        // so does a wallpaper
        let mut w = json!({"icon": "t.png", "wall": "t.png", "action": {"type": "game"}});
        set_game(&mut w, None, "steam:1", "A");
        set_game_icon(&mut w, "a.png", false);
        assert_eq!((s(&w, "text"), s(&w, "icon")), ("", "t.png"));
        // a step changes nothing but itself
        let mut m = json!({"action": {"type": "multi", "actions": [{"type": "wait"}, {"type": "game"}]}});
        set_game(&mut m, Some(1), "steam:1", "A");
        assert_eq!(m["action"]["actions"][1], json!({"type": "game", "game": "steam:1", "name": "A"}));
        assert!(m.get("text").is_none());
    }

    #[test]
    fn key_cells() {
        let k = keys();
        assert_eq!(k.len(), 14);
        assert!(!k.contains(&"4_2".to_string()), "covered by the wide key");
        assert_eq!(k.last().map(String::as_str), Some(WIDE));
        assert_eq!(key_no("0_0"), "01");
        assert_eq!(key_no(WIDE), "14");
        assert_eq!(key_no("9_9"), "9_9");
    }

    #[test]
    fn file_names() {
        assert_eq!(file_stem("Mein: Profil?"), "Mein_ Profil_");
        assert_eq!(file_stem("  Ende...  "), "Ende");
        assert_eq!(file_stem("<>"), "__");
        assert_eq!(file_stem(" . "), "profile");
    }

    #[test]
    fn pages_and_folders() {
        let c = cfg();
        assert_eq!(profile_pages(&c, "p"), ["a", "b"]);
        assert!(profile_pages(&c, "none").is_empty());
        let mut f = folders(&c, "p");
        f.sort();
        assert_eq!(f, ["f", "g", "h"]);
        assert_eq!(used(&c, "a"), 3);
        assert_eq!(used(&c, "b"), 1);
        assert_eq!(used(&c, "missing"), 0);
    }

    #[test]
    fn labels() {
        let c = cfg();
        assert_eq!(page_label(&c, "a", 0, false), "Seite 1");
        assert_eq!(page_label(&c, "b", 0, false), "Musik");
        assert_eq!(page_label(&c, "b", 0, true), "Seite 2");
        assert_eq!(page_label(&c, "f", 0, false), "Ordner Spiele");
        assert_eq!(page_label(&c, "g", 0, false), "Ordner (Ordner Spiele, Taste 05)");
        assert_eq!(page_label(&c, "h", 0, false), "Ordner");
        assert_eq!(folder_name(&c, "f", false), "Spiele");
        assert_eq!(folder_name(&c, "g", false), "Taste 05");
    }

    #[test]
    fn multi_actions() {
        let key = json!({"type": "hotkey", "keys": "F2"});
        assert_eq!(steps(&new_multi(key.clone())), [key]);
        assert!(steps(&new_multi(json!({"type": "plugin"}))).is_empty());
        assert!(steps(&new_multi(Value::Null)).is_empty());
        assert_eq!((parse_seconds("1,5"), parse_seconds(" 60 ")), (Some(1.5), Some(60.0)));
        assert_eq!(
            (parse_seconds("61"), parse_seconds("-1"), parse_seconds("x"), parse_seconds("NaN")),
            (None, None, None, None)
        );
        // a folder opened by a step belongs to that page as well
        let mut c = cfg();
        c["pages"]["b"]["keys"]["0_0"] = json!({"text": "Los", "action": {"type": "multi", "actions": [
            {"type": "wait", "seconds": 1}, {"type": "folder", "page": "h"}
        ]}});
        assert_eq!(page_label(&c, "h", 0, false), "Ordner Los");
        assert_eq!(strip_order(&c, "p").last().unwrap(), &("h".to_string(), 1));
        assert_eq!(sub_folders(&c, "b", "p"), ["h"]);
    }

    #[test]
    fn strip() {
        let c = cfg();
        let order = strip_order(&c, "p");
        let order: Vec<(&str, u8)> = order.iter().map(|(id, d)| (id.as_str(), *d)).collect();
        // folders follow the page that opens them; x (other profile) and a's link to itself stay out
        assert_eq!(order, [("a", 0), ("f", 1), ("g", 2), ("b", 0), ("h", 1)]);
    }

    #[test]
    fn strip_survives_folder_loops() {
        let mut c = cfg();
        c["pages"]["g"]["keys"]["0_0"] = json!({"action": {"type": "folder", "page": "f"}});
        assert_eq!(strip_order(&c, "p").len(), 5);
    }

    #[test]
    fn new_pages() {
        let p = page_value("p", false);
        assert_eq!(p["profile"], "p");
        assert_eq!(p["keys"][WIDE]["action"], json!({"type": "smallwindow", "mode": 1}));
        assert!(p["keys"].get("0_0").is_none());
        let f = page_value("p", true);
        assert_eq!(f["keys"]["0_0"]["action"]["type"], "page.back");
    }

    #[test]
    fn action_kinds() {
        assert!(is_face(&json!({"type": "smallwindow", "mode": 3}), WIDE));
        assert!(!is_face(&json!({"type": "smallwindow", "mode": 1}), WIDE));
        assert!(!is_face(&json!({"type": "face"}), WIDE));
        assert!(is_face(&json!({"type": "face"}), "0_0"));
        assert_eq!(face_size(WIDE), "wide");
        assert_eq!(face_size("1_1"), "key");
        assert_eq!(ui_type(&json!({"type": "hotkey", "keys": "Volume_Up"})), "media");
        assert_eq!(ui_type(&json!({"type": "hotkey", "keys": "Volumn_Mute"})), "media"); // Ulanzi's spelling
        assert_eq!(ui_type(&json!({"type": "hotkey", "keys": "Ctrl+C"})), "hotkey");
        assert_eq!(color_hex(Some(0xff8800)), "#ff8800");
        assert_eq!(color_hex(None), "#ffffff");
        // every action in the select has an icon or is "none"
        for (t, _) in ACTIONS {
            assert!(t.is_empty() || matches!(t, "smallwindow") || action_icon(t).is_some(), "{t}");
        }
    }
}
