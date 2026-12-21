//! Wallpaper generator of Deck Studio (Phase 5 of docs/RUST_PLAN.md): one picture across the D200, cut into the
//! 14 key tiles, each with an optional Font Awesome icon and a label. Port of the canvas code of the former
//! classic generator (index.html); `project.json` keeps its format, so wallpapers made there can be edited here.
//!
//! The same code runs in the web UI (WebAssembly, live preview and export), so what you see is what lands on
//! the device.

mod anim;
mod render;
mod zip;

pub use anim::anim_frames;
pub use render::{Fonts, Overlay, Source, background, compose, full_preview, overlay, tile};
pub use tiny_skia::Pixmap;
pub use zip::store as zip_store;

use serde_json::{Map, Value, json};

pub const COLS: usize = 5;
pub const ROWS: usize = 3;
pub const N: usize = COLS * ROWS;
/// The two right keys of the bottom row are one wide key (r3c4 + r3c5).
pub const WIDE: usize = 13;
pub const HIDDEN: usize = 14;

/// The 14 keys (index into `Project::tiles`).
pub fn keys() -> impl Iterator<Item = usize> {
    (0..N).filter(|&i| i != HIDDEN)
}

/// `key_01_r1c1.png` … `key_14_r3c4-5.png`, the names deckd expects in a generator ZIP.
pub fn file_name(i: usize) -> String {
    let (c, r) = (i % COLS, i / COLS);
    let wide = if i == WIDE { format!("-{}", c + 2) } else { String::new() };
    format!("key_{:02}_r{}c{}{wide}.png", i + 1, r + 1, c + 1)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Icon {
    pub name: String,
    /// Unicode code point in the Font Awesome font
    pub code: u32,
    /// "solid", "regular" or "brands"
    pub style: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub icon: Option<Icon>,
    pub color: String,
    /// icon size in % of the key
    pub size: f64,
    /// icon offset in % of the key
    pub dx: f64,
    pub dy: f64,
    pub shadow: bool,
    /// icon and label show the background inverted
    pub invert: bool,
    pub label: String,
    pub label_size: f64,
    /// "bottom", "top" or "center"
    pub label_pos: String,
    /// of icon and label with their shadows, 0…100 %
    pub opacity: f64,
    /// darken the key, 0…90 %
    pub dim: f64,
}

impl Default for Tile {
    fn default() -> Self {
        Tile {
            icon: None,
            color: "#ffffff".into(),
            size: 50.0,
            dx: 0.0,
            dy: 0.0,
            shadow: true,
            invert: false,
            label: String::new(),
            label_size: 12.0,
            label_pos: "bottom".into(),
            opacity: 100.0,
            dim: 0.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub zoom: f64,
    /// picture offset, -1…1 of the room it has to move
    pub off_x: f64,
    pub off_y: f64,
    /// key size and gap in pixels
    pub tile: u32,
    pub gap: u32,
    pub bg_color: String,
    pub tiles: Vec<Tile>,
    /// the picture as data: URL (only in saved projects)
    pub image: Option<String>,
}

impl Default for Project {
    fn default() -> Self {
        Project {
            zoom: 1.0,
            off_x: 0.0,
            off_y: 0.0,
            tile: 196,
            gap: 40,
            bg_color: "#000000".into(),
            tiles: vec![Tile::default(); N],
            image: None,
        }
    }
}

fn num(v: &Value, d: f64) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(d),
        Value::String(s) => s.trim().parse().unwrap_or(d),
        _ => d,
    }
}

fn text(v: &Value, d: &str) -> String {
    v.as_str().map(str::to_string).unwrap_or_else(|| d.to_string())
}

fn flag(v: &Value, d: bool) -> bool {
    v.as_bool().unwrap_or(d)
}

impl Tile {
    fn from_json(v: &Value) -> Tile {
        let d = Tile::default();
        let icon = v["icon"].as_object().and_then(|o| {
            let code = num(&o.get("code").cloned().unwrap_or(Value::Null), 0.0) as u32;
            (code > 0).then(|| Icon {
                name: o.get("name").and_then(Value::as_str).unwrap_or_default().to_string(),
                code,
                style: o.get("style").and_then(Value::as_str).unwrap_or("solid").to_string(),
            })
        });
        Tile {
            icon,
            color: text(&v["color"], &d.color),
            size: num(&v["size"], d.size),
            dx: num(&v["dx"], d.dx),
            dy: num(&v["dy"], d.dy),
            shadow: flag(&v["shadow"], d.shadow),
            invert: flag(&v["invert"], d.invert),
            label: text(&v["label"], ""),
            label_size: num(&v["labelSize"], d.label_size),
            label_pos: text(&v["labelPos"], &d.label_pos),
            opacity: num(&v["opacity"], d.opacity),
            dim: num(&v["dim"], d.dim),
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "icon": self.icon.as_ref().map(|i| json!({"name": i.name, "code": i.code, "style": i.style})),
            "color": self.color, "size": self.size, "dx": self.dx, "dy": self.dy, "shadow": self.shadow,
            "invert": self.invert, "label": self.label, "labelSize": self.label_size, "labelPos": self.label_pos,
            "opacity": self.opacity, "dim": self.dim,
        })
    }
}

impl Project {
    /// Reads a project.json of the classic or this generator. Missing or broken fields get their default,
    /// like `{...defaultTile(), ...t}` did.
    pub fn from_json(v: &Value) -> Project {
        let d = Project::default();
        let mut tiles: Vec<Tile> =
            v["tiles"].as_array().map(|a| a.iter().map(Tile::from_json).collect()).unwrap_or_default();
        tiles.resize(N, Tile::default());
        tiles.truncate(N);
        Project {
            zoom: num(&v["zoom"], d.zoom).clamp(1.0, 4.0),
            off_x: num(&v["offX"], 0.0).clamp(-1.0, 1.0),
            off_y: num(&v["offY"], 0.0).clamp(-1.0, 1.0),
            tile: (num(&v["tile"], 196.0).round() as u32).clamp(32, 512),
            gap: (num(&v["gap"], 40.0).round().max(0.0) as u32).min(200),
            bg_color: text(&v["bgColor"], &d.bg_color),
            tiles,
            image: v["image"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
        }
    }

    pub fn parse(s: &str) -> Option<Project> {
        serde_json::from_str::<Value>(s).ok().filter(Value::is_object).map(|v| Project::from_json(&v))
    }

    /// project.json; the picture only `with_image`.
    pub fn to_json(&self, with_image: bool) -> Value {
        let mut m = Map::new();
        m.insert("zoom".into(), json!(self.zoom));
        m.insert("offX".into(), json!(self.off_x));
        m.insert("offY".into(), json!(self.off_y));
        m.insert("tile".into(), json!(self.tile));
        m.insert("gap".into(), json!(self.gap));
        m.insert("bgColor".into(), json!(self.bg_color));
        m.insert("tiles".into(), Value::Array(self.tiles.iter().map(Tile::to_json).collect()));
        if with_image && let Some(i) = &self.image {
            m.insert("image".into(), json!(i));
        }
        Value::Object(m)
    }

    /// Width of the whole picture (5 keys and 4 gaps) and its height (3 keys, 2 gaps).
    pub fn size(&self) -> (u32, u32) {
        let (t, g) = (self.tile, self.gap);
        (COLS as u32 * t + (COLS as u32 - 1) * g, ROWS as u32 * t + (ROWS as u32 - 1) * g)
    }

    pub fn key_width(&self, i: usize) -> u32 {
        if i == WIDE { 2 * self.tile + self.gap } else { self.tile }
    }

    /// Room the picture has to move at the current zoom (in pixels of the whole picture), for dragging.
    pub fn pan_room(&self, img_w: u32, img_h: u32) -> (f64, f64) {
        let (w, h) = self.size();
        let (w, h, iw, ih) = (w as f64, h as f64, img_w.max(1) as f64, img_h.max(1) as f64);
        let cover = (w / iw).max(h / ih) * self.zoom;
        ((iw * cover - w) / 2.0, (ih * cover - h) / 2.0)
    }
}

/// The ZIP deckd takes as a wallpaper: the 14 tiles and project.json (the composition, to edit it again).
pub fn keys_zip(p: &Project, src: Option<&Source>, fonts: &Fonts) -> Vec<u8> {
    let bg = background(p, src);
    let mut files: Vec<(String, Vec<u8>)> =
        keys().map(|i| (file_name(i), tile(p, i, &bg, fonts).encode_png().unwrap_or_default())).collect();
    files.push(("project.json".into(), p.to_json(true).to_string().into_bytes()));
    zip_store(&files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(file_name(0), "key_01_r1c1.png");
        assert_eq!(file_name(WIDE), "key_14_r3c4-5.png");
        assert_eq!(keys().count(), 14);
    }

    #[test]
    fn project_roundtrip_and_old_files() {
        // a project of the classic generator: fewer tiles, numbers as strings, unknown style
        let old = r##"{"zoom":1.5,"offX":0.2,"offY":-0.1,"tile":196,"gap":40,"bgColor":"#101010",
            "tiles":[{"icon":{"name":"play","code":61515,"style":"solid"},"size":"60","label":"Hi"},{}],
            "image":"data:image/png;base64,AAAA"}"##;
        let p = Project::parse(old).unwrap();
        assert_eq!(p.tiles.len(), N);
        assert_eq!(p.tiles[0].size, 60.0);
        assert_eq!(p.tiles[0].opacity, 100.0); // did not exist then
        assert_eq!(p.tiles[0].icon.as_ref().unwrap().code, 0xf04b);
        assert_eq!(p.tiles[1], Tile::default());
        assert_eq!(p.image.as_deref(), Some("data:image/png;base64,AAAA"));
        let again = Project::from_json(&p.to_json(true));
        assert_eq!(again, p);
        assert!(p.to_json(false).get("image").is_none());
        assert_eq!(p.size(), (5 * 196 + 4 * 40, 3 * 196 + 2 * 40));
    }
}
