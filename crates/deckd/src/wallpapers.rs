//! Wallpaper library: every wallpaper from the generator is kept in its own folder under wallpapers/.
//!
//! A folder holds the 14 tiles with the generator's names (key_01_r1c1.png ... key_14_r3c4-5.png; animated
//! wallpapers have key_01_r1c1.webp ... instead),
//! preview.png (the whole deck in small), meta.json ({name, created, updated, hash}) and, for wallpapers
//! made in the generator, project.json: its composition, so it can be edited again later.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail};
use d200_proto::{KEYS, SMALL_WINDOW};
use image::imageops::FilterType;
use regex::Regex;
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use crate::images;

pub type Tiles = BTreeMap<String, Vec<u8>>;

/// 'key_14_r3c4-5.png' (or .webp: animated) -> (col, row)
pub fn key_of(name: &str) -> Option<(u8, u8)> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name).to_lowercase();
    if !base.ends_with(".png") && !base.ends_with(".webp") {
        return None;
    }
    let m = RE.get_or_init(|| Regex::new(r"r(\d)c(\d)").unwrap()).captures(&base)?;
    let r: u8 = m[1].parse().ok()?;
    let c: u8 = m[2].parse().ok()?;
    let cr = (c.checked_sub(1)?, r.checked_sub(1)?);
    KEYS.contains(&cr).then_some(cr)
}

pub fn file_name(c: u8, r: u8) -> String {
    let i = r as usize * 5 + c as usize;
    let wide = if (c, r) == SMALL_WINDOW { format!("-{}", c + 2) } else { String::new() };
    format!("key_{:02}_r{}c{}{wide}.png", i + 1, r + 1, c + 1)
}

/// The tile's file name by its content: animated WebPs as .webp, everything else .png.
pub fn tile_name(c: u8, r: u8, data: &[u8]) -> String {
    let n = file_name(c, r);
    if crate::anim::is_webp(data) { n.replace(".png", ".webp") } else { n }
}

/// Generator ZIP -> (tiles, project.json)
pub fn read_zip(data: &[u8]) -> anyhow::Result<(Tiles, Option<Vec<u8>>)> {
    let mut z = zip::ZipArchive::new(Cursor::new(data))?;
    let mut tiles = Tiles::new();
    let mut proj = None;
    for i in 0..z.len() {
        let mut f = z.by_index(i)?;
        let name = f.name().to_string();
        if let Some((c, r)) = key_of(&name) {
            let mut b = Vec::new();
            f.read_to_end(&mut b)?;
            tiles.insert(tile_name(c, r, &b), b);
        } else if proj.is_none() && name.rsplit('/').next() == Some("project.json") {
            let mut b = Vec::new();
            f.read_to_end(&mut b)?;
            proj = Some(b);
        }
    }
    Ok((tiles, proj))
}

fn safe_dir(root: &Path, d: &str) -> anyhow::Result<PathBuf> {
    crate::paths::inside(root, d).filter(|p| p.is_dir()).ok_or_else(|| anyhow!(i18n::tr("Wallpaper nicht gefunden")))
}

pub fn preview(files: &Tiles) -> anyhow::Result<Vec<u8>> {
    let (t, g) = (40u32, 4u32);
    let mut out = image::RgbaImage::from_pixel(5 * t + 6 * g, 3 * t + 4 * g, image::Rgba([0, 0, 0, 255]));
    for (name, data) in files {
        let Some((c, r)) = key_of(name) else { continue };
        let w = if (c, r) == SMALL_WINDOW { 2 * t + g } else { t };
        let img = images::decode(data)?.to_rgba8();
        let img = image::imageops::resize(&img, w, t, FilterType::Lanczos3);
        image::imageops::overlay(&mut out, &img, (g + c as u32 * (t + g)) as i64, (g + r as u32 * (t + g)) as i64);
    }
    Ok(images::encode_png(&out))
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn read_meta(p: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

pub fn listing(root: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let d = e.file_name().to_string_lossy().into_owned();
        let Some(meta) = read_meta(&e.path().join("meta.json")) else { continue };
        let tiles = std::fs::read_dir(e.path())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|f| key_of(&f.file_name().to_string_lossy()).is_some())
            .count();
        out.push(json!({
            "dir": d, "name": meta.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(&d),
            "created": meta.get("created").cloned().unwrap_or(json!(0)), "hash": meta.get("hash").cloned().unwrap_or(Value::Null),
            "tiles": tiles, "editable": e.path().join("project.json").is_file(),
        }));
    }
    out.sort_by(|a, b| {
        let f = |v: &Value| v["created"].as_f64().unwrap_or(0.0);
        f(b).partial_cmp(&f(a)).unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

fn write(path: &Path, files: &Tiles, project: Option<&[u8]>) -> anyhow::Result<()> {
    for e in std::fs::read_dir(path)?.flatten() {
        if key_of(&e.file_name().to_string_lossy()).is_some() {
            std::fs::remove_file(e.path())?; // an update may have fewer tiles than before
        }
    }
    for (f, data) in files {
        std::fs::write(path.join(f), data)?;
    }
    std::fs::write(path.join("preview.png"), preview(files)?)?;
    if let Some(p) = project {
        std::fs::write(path.join("project.json"), p)?;
    }
    Ok(())
}

fn tiles_hash(files: &Tiles) -> String {
    let mut h = Sha1::new();
    for (k, v) in files {
        h.update(k.as_bytes());
        h.update(v);
    }
    images::hex(&h.finalize())[..16].to_string()
}

/// Store a wallpaper, or with `d` replace the wallpaper in that folder (edited in the generator).
/// The same tiles twice as a new wallpaper -> the existing entry (new=false).
pub fn save(root: &Path, files: &Tiles, name: &str, project: Option<&[u8]>, d: Option<&str>) -> anyhow::Result<Value> {
    if files.is_empty() {
        bail!(i18n::tr("Keine Tastenbilder gefunden"));
    }
    let h = tiles_hash(files);
    let name = name.trim();
    if let Some(d) = d {
        let path = safe_dir(root, d)?;
        let m = path.join("meta.json");
        let mut meta = read_meta(&m).unwrap_or_else(|| json!({}));
        write(&path, files, project)?;
        let old_name = meta.get("name").and_then(Value::as_str).unwrap_or(d).to_string();
        meta["name"] = json!(if name.is_empty() { old_name } else { name.to_string() });
        meta["hash"] = json!(h);
        meta["updated"] = json!(now());
        std::fs::write(&m, serde_json::to_vec(&meta)?)?;
        let mut out = json!({"dir": d});
        merge(&mut out, &meta);
        merge(&mut out, &json!({"tiles": files.len(), "new": false, "updated": true, "editable": true}));
        return Ok(out);
    }
    for mut w in listing(root) {
        if w["hash"] == json!(h) {
            if let Some(p) = project.filter(|_| w["editable"] != json!(true)) {
                std::fs::write(root.join(w["dir"].as_str().unwrap_or_default()).join("project.json"), p)?;
                w["editable"] = json!(true);
            }
            w["new"] = json!(false);
            return Ok(w);
        }
    }
    let name = if name.is_empty() { "Wallpaper" } else { name };
    let safe: String =
        name.chars().map(|c| if r#"<>:"/\|?*"#.contains(c) || (c as u32) < 0x20 { '_' } else { c }).collect();
    let safe: String = safe.trim_matches([' ', '.']).chars().take(60).collect();
    let safe = if safe.is_empty() { "Wallpaper".to_string() } else { safe };
    let (mut d, mut n) = (safe.clone(), 2);
    while root.join(&d).exists() {
        d = format!("{safe} ({n})");
        n += 1;
    }
    let path = root.join(&d);
    std::fs::create_dir_all(&path)?;
    write(&path, files, project)?;
    let meta = json!({"name": name, "created": now(), "hash": h});
    std::fs::write(path.join("meta.json"), serde_json::to_vec(&meta)?)?;
    let mut out = json!({"dir": d});
    merge(&mut out, &meta);
    merge(&mut out, &json!({"tiles": files.len(), "new": true, "editable": project.is_some()}));
    Ok(out)
}

fn merge(a: &mut Value, b: &Value) {
    if let (Some(a), Some(b)) = (a.as_object_mut(), b.as_object()) {
        for (k, v) in b {
            a.insert(k.clone(), v.clone());
        }
    }
}

pub fn load(root: &Path, d: &str) -> anyhow::Result<Tiles> {
    let p = safe_dir(root, d)?;
    let mut out = Tiles::new();
    for e in std::fs::read_dir(&p)?.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if key_of(&n).is_some() {
            out.insert(n, std::fs::read(e.path())?);
        }
    }
    Ok(out)
}

pub fn delete(root: &Path, d: &str) -> anyhow::Result<()> {
    Ok(std::fs::remove_dir_all(safe_dir(root, d)?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(file_name(0, 0), "key_01_r1c1.png");
        assert_eq!(file_name(3, 2), "key_14_r3c4-5.png");
        assert_eq!(key_of("x/key_14_r3c4-5.png"), Some((3, 2)));
        assert_eq!(key_of("key_15_r3c5.png"), None); // covered by the wide key
        assert_eq!(key_of("key_01_r1c1.jpg"), None);
        assert_eq!(key_of("key_14_r3c4-5.webp"), Some((3, 2)));
        assert_eq!(tile_name(3, 2, b"RIFF\0\0\0\0WEBPVP8X"), "key_14_r3c4-5.webp");
        assert_eq!(tile_name(0, 0, b"\x89PNG"), "key_01_r1c1.png");
        for &(c, r) in &KEYS {
            assert_eq!(key_of(&file_name(c, r)), Some((c, r)));
        }
    }
}
