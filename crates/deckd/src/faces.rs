//! Own displays as files (`.deckface`, reference for authors: WATCHFACES.md). An installed display is a
//! folder `faces\<id>\` in the data folder:
//!
//! ```text
//! face.json    name, settings, data sources
//! face.svg     the design with placeholders
//! alt.svg      optional second view, a press on the key switches between the two
//! preview.png  optional picture for the selection
//! assets\…     optional images face.svg links to (relative paths, nothing else can be loaded)
//! ```
//!
//! A `.deckface` is a ZIP of that folder. A single SVG can be imported too: it becomes a display
//! `custom-<hash>` without sources. Displays are files from others, so an import checks paths and sizes and
//! renders the design once before anything is installed.
//!
//! Whether a display may reach the local network is the user's choice, kept per display in
//! `faces_local.json` next to the `faces` folder (not in the display, so it never travels with an export).

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use sha2::Digest;

use crate::datasrc::{self, SourceDef};

/// `format` this version understands; a higher one is refused.
pub const FORMAT: u64 = 1;
const MAX_SVG: u64 = 256 * 1024;
const MAX_UNPACKED: u64 = 5 * 1024 * 1024;
const MAX_FILES: usize = 500;
const SETTING_TYPES: [&str; 6] = ["text", "number", "select", "color", "file", "secret"];

/// Settings only the user fills in: a path on this computer, a token. No default from the file, never
/// exported.
pub fn personal(def: &Value) -> bool {
    matches!(def["type"].as_str(), Some("file" | "secret"))
}

/// An installed display, checked.
#[derive(Debug)]
pub struct Face {
    pub id: String,
    pub dir: PathBuf,
    /// face.json as written (unknown fields kept, they are ignored)
    pub meta: Value,
    pub svg: String,
    /// the second view (alt.svg)
    pub alt: Option<String>,
    pub sources: Vec<SourceDef>,
    /// what is wrong but not fatal (a broken source, a bad setting): logged, the rest still works
    pub problems: Vec<String>,
}

/// An id is also a folder name: lowercase, so two ids never collide on Windows.
pub fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.'))
}

/// Check face.json. Fatal problems are `Err`; the rest is returned with the sources that work.
fn check(meta: &Value) -> Result<(Vec<SourceDef>, Vec<String>), String> {
    if !meta.is_object() {
        return Err(i18n::tr("face.json: kein JSON-Objekt").into());
    }
    let format = meta["format"].as_u64().unwrap_or(FORMAT);
    if format > FORMAT {
        return Err(i18n::trf!("braucht ein neueres Deck Studio (Format {})", format));
    }
    match meta["size"].as_str().unwrap_or("wide") {
        "wide" | "key" => {}
        s => return Err(i18n::trf!("unbekannte Größe „{}“", s)),
    }
    let mut problems = Vec::new();
    let mut types = HashMap::new();
    for s in meta["settings"].as_array().into_iter().flatten() {
        let id = s["id"].as_str().unwrap_or("");
        let ty = s["type"].as_str().unwrap_or("text");
        if !datasrc::is_name(id) {
            problems.push(i18n::trf!("Einstellung „{}“: ungültige ID", id));
        } else if !SETTING_TYPES.contains(&ty) {
            problems.push(i18n::trf!("Einstellung „{}“: unbekannter Typ „{}“", id, ty));
        } else if ty == "select" && !s["options"].as_array().is_some_and(|o| !o.is_empty()) {
            problems.push(i18n::trf!("Einstellung „{}“: select braucht options", id));
        } else if types.insert(id, ty).is_some() {
            problems.push(i18n::trf!("Einstellung „{}“ doppelt", id));
        }
    }
    let (sources, bad) = datasrc::parse_sources(&meta["sources"]);
    problems.extend(bad);
    // a file path must come from a setting the user picks: type `file`, never a value from the file
    let sources = sources
        .into_iter()
        .filter(|s| match s.file_setting() {
            Some(name) if types.get(name) != Some(&"file") => {
                problems.push(i18n::trf!("{}: path muss eine Einstellung vom Typ file sein", s.id));
                false
            }
            _ => true,
        })
        .collect();
    Ok((sources, problems))
}

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", file_name(path)))?;
    let mut out = Vec::new();
    f.take(max + 1).read_to_end(&mut out).map_err(|e| format!("{}: {e}", file_name(path)))?;
    if out.len() as u64 > max {
        return Err(i18n::trf!("{} ist zu groß (max. {} KB)", file_name(path), max / 1024));
    }
    Ok(out)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Load the display in `dir`. A folder with only face.svg is a display without sources.
pub fn load(dir: &Path, id: &str) -> Result<Face, String> {
    let svg = |name: &str| {
        String::from_utf8(read_limited(&dir.join(name), MAX_SVG)?).map_err(|_| i18n::trf!("{} ist kein UTF-8", name))
    };
    let alt = if dir.join("alt.svg").is_file() { Some(svg("alt.svg")?) } else { None };
    let svg = svg("face.svg")?;
    let jp = dir.join("face.json");
    let meta: Value = if jp.is_file() {
        serde_json::from_slice(&read_limited(&jp, MAX_SVG)?).map_err(|e| format!("face.json: {e}"))?
    } else {
        json!({})
    };
    let (sources, problems) = check(&meta)?;
    Ok(Face { id: id.to_string(), dir: dir.to_path_buf(), meta, svg, alt, sources, problems })
}

impl Face {
    pub fn name(&self) -> &str {
        self.meta["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or(&self.id)
    }

    pub fn size(&self) -> &str {
        self.meta["size"].as_str().unwrap_or("wide")
    }

    fn setting_defs(&self) -> impl Iterator<Item = &Value> {
        self.meta["settings"].as_array().into_iter().flatten()
    }

    /// The settings as the design and the sources see them: the defaults from face.json, overwritten by
    /// the values of the key. A `file` or `secret` setting never takes a default from the file.
    pub fn settings(&self, values: &Map<String, Value>) -> Map<String, Value> {
        let mut out = Map::new();
        for d in self.setting_defs() {
            if let (Some(id), Some(v)) = (d["id"].as_str(), d.get("default"))
                && !personal(d)
                && !v.is_null()
            {
                out.insert(id.to_string(), v.clone());
            }
        }
        for (k, v) in values {
            out.insert(k.clone(), v.clone());
        }
        out
    }

    /// For the selection in the editor.
    pub fn summary(&self) -> Value {
        let mut hosts: Vec<&str> = self.sources.iter().filter_map(SourceDef::host).collect();
        hosts.dedup();
        let local_hosts: Vec<&str> = hosts.iter().copied().filter(|h| datasrc::is_local_host(h)).collect();
        json!({
            "id": self.id,
            "name": self.name(),
            "author": self.meta["author"].as_str().unwrap_or(""),
            "version": self.meta["version"].as_str().unwrap_or(""),
            "size": self.size(),
            "alt": self.alt.is_some(),
            "settings": self.meta["settings"].as_array().cloned().unwrap_or_default(),
            "sources": self.sources.iter().map(|s| s.id.clone()).collect::<Vec<_>>(),
            "sensors": self.sources.iter().filter_map(SourceDef::sensor).collect::<Vec<_>>(),
            "hosts": hosts,
            "local_hosts": local_hosts,
            "preview": self.dir.join("preview.png").is_file(),
            "problems": self.problems,
        })
    }
}

/// Where `Faces` keeps the local-network permissions: `faces_local.json` beside the `faces` folder.
fn local_file(root: &Path) -> PathBuf {
    root.with_file_name("faces_local.json")
}

/// Result of an import.
pub enum Import {
    Done(String),
    /// A display with this id is installed already: details for the question "replace?".
    Exists(Value),
}

/// The installed displays, loaded on demand and reloaded when face.json, face.svg or alt.svg change on disk
/// (an author edits the folder, the key follows within a second).
pub struct Faces {
    root: PathBuf,
    cache: Mutex<HashMap<String, (Stamp, Arc<Face>)>>,
    /// displays the user allowed to reach the local network
    local: Mutex<HashSet<String>>,
}

type Stamp = [Option<(SystemTime, u64)>; 3];

fn stamp(dir: &Path) -> Stamp {
    let st = |n: &str| std::fs::metadata(dir.join(n)).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    [st("face.json"), st("face.svg"), st("alt.svg")]
}

impl Faces {
    pub fn new(root: PathBuf) -> Faces {
        let local = std::fs::read(local_file(&root))
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
            .unwrap_or_default()
            .into_iter()
            .collect();
        Faces { root, cache: Mutex::new(HashMap::new()), local: Mutex::new(local) }
    }

    /// The user allowed this display to reach the local network (datasrc.rs).
    pub fn local_allowed(&self, id: &str) -> bool {
        self.local.lock().contains(id)
    }

    /// Allow or forbid a display to reach the local network.
    pub fn set_local(&self, id: &str, on: bool) -> anyhow::Result<()> {
        if !valid_id(id) {
            anyhow::bail!(i18n::trf!("Ungültige Anzeige-ID „{}“", id));
        }
        let mut l = self.local.lock();
        let changed = if on { l.insert(id.to_string()) } else { l.remove(id) };
        if changed {
            self.save_local(&l)?;
        }
        Ok(())
    }

    fn save_local(&self, l: &HashSet<String>) -> std::io::Result<()> {
        let mut v: Vec<&String> = l.iter().collect();
        v.sort();
        std::fs::create_dir_all(&self.root)?;
        crate::config::write_atomic(&local_file(&self.root), json!(v).to_string().as_bytes(), false)
    }

    pub fn get(&self, id: &str) -> Result<Arc<Face>, String> {
        if !valid_id(id) {
            return Err(i18n::trf!("Ungültige Anzeige-ID „{}“", id));
        }
        let dir = self.root.join(id);
        let now = stamp(&dir);
        if let Some((s, f)) = self.cache.lock().get(id)
            && *s == now
        {
            return Ok(f.clone());
        }
        if now[1].is_none() {
            return Err(i18n::trf!("Anzeige „{}“ ist nicht installiert", id));
        }
        let f = Arc::new(load(&dir, id)?);
        if !f.problems.is_empty() {
            tracing::warn!("Anzeige {id}: {}", f.problems.join("; "));
        }
        self.cache.lock().insert(id.to_string(), (now, f.clone()));
        Ok(f)
    }

    /// Every installed display (broken ones with their error, so the editor can show them).
    pub fn list(&self) -> Vec<Value> {
        let mut out: Vec<Value> = std::fs::read_dir(&self.root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().to_str().filter(|n| valid_id(n)).map(str::to_string))
            .map(|id| match self.get(&id) {
                Ok(f) => {
                    let mut v = f.summary();
                    v["local"] = json!(self.local_allowed(&id));
                    v
                }
                Err(e) => json!({"id": id, "name": id, "error": e}),
            })
            .collect();
        out.sort_by_key(|v| v["name"].as_str().unwrap_or("").to_lowercase());
        out
    }

    /// Install a `.deckface` (ZIP) or a single SVG. `name`: for an SVG, the file name it came from.
    /// `replace`: overwrite a display with the same id (the editor asked first).
    pub fn import(&self, data: &[u8], name: &str, replace: bool) -> anyhow::Result<Import> {
        let (mut files, meta) = if data.starts_with(b"PK\x03\x04") {
            let files = unzip(data)?;
            let meta: Value = files
                .iter()
                .find(|(p, _)| p == "face.json")
                .map(|(_, d)| serde_json::from_slice(d))
                .ok_or_else(|| anyhow::anyhow!(i18n::tr("In der Datei fehlt face.json.")))?
                .map_err(|e| anyhow::anyhow!("face.json: {e}"))?;
            (files, meta)
        } else if looks_like_svg(data) {
            let id = format!("custom-{}", &hex(&sha2::Sha256::digest(data))[..10]);
            let stem = Path::new(name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let name = if stem.trim().is_empty() { i18n::tr("Eigenes Design").to_string() } else { stem };
            let meta = json!({"format": FORMAT, "id": id, "name": name, "size": svg_size(data)});
            (vec![("face.svg".to_string(), data.to_vec())], meta)
        } else {
            anyhow::bail!(i18n::tr("Das ist weder eine .deckface- noch eine SVG-Datei."));
        };
        let id = meta["id"].as_str().unwrap_or("").to_string();
        if !valid_id(&id) {
            anyhow::bail!(i18n::trf!("Ungültige ID in face.json: „{}“ (erlaubt: a-z, 0-9, - _ .)", id));
        }
        let svg = files.iter().find(|(p, _)| p == "face.svg").map(|(_, d)| d.as_slice());
        let svg = svg.ok_or_else(|| anyhow::anyhow!(i18n::tr("In der Datei fehlt face.svg.")))?;
        if svg.len() as u64 > MAX_SVG {
            anyhow::bail!(i18n::tr("face.svg ist zu groß (max. 256 KB)."));
        }
        let alt = files.iter().find(|(p, _)| p == "alt.svg").map(|(_, d)| d.as_slice());
        let (_, problems) = check(&meta).map_err(anyhow::Error::msg)?;
        if !problems.is_empty() {
            anyhow::bail!("face.json: {}", problems.join("; "));
        }
        let dest = self.root.join(&id);
        if dest.join("face.svg").is_file() {
            let old = load(&dest, &id).ok();
            let same = old.as_ref().is_some_and(|o| {
                o.svg.as_bytes() == svg && o.alt.as_ref().map(|a| a.as_bytes()) == alt && o.meta == meta
            });
            if same || id.starts_with("custom-") && old.is_some() {
                return Ok(Import::Done(id));
            }
            if !replace {
                return Ok(Import::Exists(json!({
                    "error": "exists",
                    "id": id,
                    "name": meta["name"].as_str().unwrap_or(&id),
                    "version": meta["version"].as_str().unwrap_or(""),
                    "installed": old.as_ref().and_then(|o| o.meta["version"].as_str()).unwrap_or(""),
                })));
            }
        }
        if !files.iter().any(|(p, _)| p == "face.json") {
            files.push(("face.json".into(), serde_json::to_vec_pretty(&meta)?));
        }
        // unpack next to the target, check it there, then swap: a broken file never replaces a working one
        std::fs::create_dir_all(&self.root)?;
        let tmp = self.root.join(format!(".import-{}", uuid::Uuid::new_v4().simple()));
        let r = (|| -> anyhow::Result<()> {
            for (rel, d) in &files {
                let p = crate::paths::inside(&tmp, rel).ok_or_else(|| anyhow::anyhow!("{rel}"))?;
                std::fs::create_dir_all(p.parent().unwrap_or(&tmp))?;
                std::fs::write(&p, d)?;
            }
            let face = load(&tmp, &id).map_err(anyhow::Error::msg)?;
            test_render(&face, "face.svg", &face.svg)?;
            if let Some(alt) = &face.alt {
                test_render(&face, "alt.svg", alt)?;
            }
            if dest.exists() {
                let old = self.root.join(format!(".old-{}", uuid::Uuid::new_v4().simple()));
                std::fs::rename(&dest, &old)?;
                let _ = std::fs::remove_dir_all(&old);
            }
            std::fs::rename(&tmp, &dest)?;
            Ok(())
        })();
        if r.is_err() {
            let _ = std::fs::remove_dir_all(&tmp);
        }
        r?;
        self.cache.lock().remove(&id);
        Ok(Import::Done(id))
    }

    /// The display as a `.deckface` to pass on, with `values` (the settings of a key) as the new
    /// defaults. `file` and `secret` settings are left out: paths on this computer, tokens.
    pub fn export(&self, id: &str, values: &Map<String, Value>) -> anyhow::Result<Vec<u8>> {
        let face = self.get(id).map_err(anyhow::Error::msg)?;
        let mut meta = face.meta.clone();
        if meta.get("format").is_none() {
            meta["format"] = json!(FORMAT);
        }
        meta["id"] = json!(face.id);
        if let Some(defs) = meta["settings"].as_array_mut() {
            for d in defs {
                if personal(d) {
                    if let Some(o) = d.as_object_mut() {
                        o.remove("default");
                    }
                } else if let Some(v) = d["id"].as_str().and_then(|i| values.get(i)) {
                    d["default"] = v.clone();
                }
            }
        }
        let mut buf = Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        z.start_file("face.json", o)?;
        z.write_all(&serde_json::to_vec_pretty(&meta)?)?;
        z.start_file("face.svg", o)?;
        z.write_all(face.svg.as_bytes())?;
        if let Some(alt) = &face.alt {
            z.start_file("alt.svg", o)?;
            z.write_all(alt.as_bytes())?;
        }
        if let Ok(p) = std::fs::read(face.dir.join("preview.png")) {
            z.start_file("preview.png", o)?;
            z.write_all(&p)?;
        }
        let mut assets = Vec::new();
        walk(&face.dir.join("assets"), "assets", &mut assets);
        for (rel, path) in assets {
            z.start_file(rel, o)?;
            z.write_all(&std::fs::read(path)?)?;
        }
        z.finish()?;
        Ok(buf.into_inner())
    }

    /// Give an installed display a second view (an SVG), or take it away (`None`).
    pub fn set_alt(&self, id: &str, svg: Option<&[u8]>) -> anyhow::Result<()> {
        let face = self.get(id).map_err(anyhow::Error::msg)?;
        let path = face.dir.join("alt.svg");
        let Some(svg) = svg else {
            if path.is_file() {
                std::fs::remove_file(&path)?;
            }
            return Ok(());
        };
        if !looks_like_svg(svg) {
            anyhow::bail!(i18n::tr("Das ist keine SVG-Datei."));
        }
        if svg.len() as u64 > MAX_SVG {
            anyhow::bail!(i18n::trf!("{} ist zu groß (max. {} KB)", "alt.svg", MAX_SVG / 1024));
        }
        test_render(&face, "alt.svg", std::str::from_utf8(svg)?)?;
        crate::config::write_atomic(&path, svg, false)?;
        Ok(())
    }

    /// Remove an installed display. Keys that show it fall back to the built-in clock.
    pub fn delete(&self, id: &str) -> anyhow::Result<()> {
        if !valid_id(id) {
            anyhow::bail!(i18n::trf!("Ungültige Anzeige-ID „{}“", id));
        }
        let dir = self.root.join(id);
        if dir.is_dir() {
            // rename first: a folder that is open in Explorer can not be removed, but it must not stay a display
            let old = self.root.join(format!(".old-{}", uuid::Uuid::new_v4().simple()));
            std::fs::rename(&dir, &old)?;
            let _ = std::fs::remove_dir_all(&old);
        }
        self.cache.lock().remove(id);
        let mut l = self.local.lock();
        if l.remove(id) {
            self.save_local(&l)?;
        }
        Ok(())
    }

    /// The folder of an installed display (for authors: "Ordner öffnen").
    pub fn dir(&self, id: &str) -> Option<PathBuf> {
        Some(self.root.join(id)).filter(|d| valid_id(id) && d.is_dir())
    }

    /// Move an SVG design that was stored in a key action (before displays were files) into a display.
    /// Sources and settings that were stored there go into face.json; the values stay in the key.
    pub fn install_inline(&self, svg: &str, sources: &Value, values: &Map<String, Value>) -> anyhow::Result<String> {
        let mut h = sha2::Sha256::new();
        h.update(svg.as_bytes());
        h.update(sources.to_string().as_bytes());
        let id = format!("custom-{}", &hex(&h.finalize())[..10]);
        let dir = self.root.join(&id);
        if dir.join("face.svg").is_file() {
            return Ok(id);
        }
        let (defs, _) = datasrc::parse_sources(sources);
        let settings: Vec<Value> = values
            .keys()
            .map(|k| {
                let file = defs.iter().any(|d| d.file_setting() == Some(k));
                json!({"id": k, "label": k, "type": if file { "file" } else { "text" }})
            })
            .collect();
        let mut meta = json!({"format": FORMAT, "id": id, "name": i18n::tr("Eigenes Design")});
        if !settings.is_empty() {
            meta["settings"] = json!(settings);
        }
        if sources.as_array().is_some_and(|a| !a.is_empty()) {
            meta["sources"] = sources.clone();
        }
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("face.json"), serde_json::to_vec_pretty(&meta)?)?;
        std::fs::write(dir.join("face.svg"), svg)?;
        Ok(id)
    }
}

/// An empty `.deckface` to start a display from: the fields of face.json, an SVG with only a comment. On
/// purpose no design. `size`: `wide` or `key`.
pub fn skeleton(size: &str) -> anyhow::Result<Vec<u8>> {
    let key = size == "key";
    let meta = json!({
        "format": FORMAT,
        "id": "meine-anzeige",
        "name": i18n::tr("Meine Anzeige"),
        "author": "",
        "version": "1.0.0",
        "size": if key { "key" } else { "wide" },
        "settings": [],
        "sources": [],
    });
    let (w, h) = crate::clock::dims(size);
    let what = if key { "a normal key" } else { "the wide key" };
    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\">
  <!-- Design for {what}, {w} x {h}. Placeholders, settings and sources: WATCHFACES.md -->
</svg>
"
    );
    let mut buf = Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    z.start_file("face.json", o)?;
    z.write_all(&serde_json::to_vec_pretty(&meta)?)?;
    z.start_file("face.svg", o)?;
    z.write_all(svg.as_bytes())?;
    z.finish()?;
    Ok(buf.into_inner())
}

/// The display size of a single SVG: `key` when it is square, else `wide`.
fn svg_size(data: &[u8]) -> &'static str {
    match resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()) {
        Ok(t) if (t.size().width() - t.size().height()).abs() < 1.0 => "key",
        _ => "wide",
    }
}

fn looks_like_svg(data: &[u8]) -> bool {
    let head = String::from_utf8_lossy(&data[..data.len().min(4096)]);
    head.contains("<svg")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Files under `dir` as (zip path, file path).
fn walk(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let r = format!("{rel}/{name}");
        if e.path().is_dir() {
            walk(&e.path(), &r, out);
        } else {
            out.push((r, e.path()));
        }
    }
}

/// The files of a `.deckface` that belong to a display (face.json, face.svg, alt.svg, preview.png, assets/…), with
/// checked paths and sizes. A ZIP of the folder itself (`name/face.json`) is fine too.
fn unzip(data: &[u8]) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
    let mut z = zip::ZipArchive::new(Cursor::new(data))?;
    if z.len() > MAX_FILES {
        anyhow::bail!(i18n::tr("Die Datei enthält zu viele Dateien."));
    }
    let names: Vec<String> = z.file_names().map(|n| n.replace('\\', "/")).collect();
    let prefix = if names.iter().any(|n| n == "face.svg") {
        String::new()
    } else {
        let tops: Vec<&String> =
            names.iter().filter(|n| n.matches('/').count() == 1 && n.ends_with("/face.svg")).collect();
        match tops.as_slice() {
            [one] => one.trim_end_matches("face.svg").to_string(),
            _ => String::new(),
        }
    };
    let mut out = Vec::new();
    let mut total = 0u64;
    for i in 0..z.len() {
        let mut f = z.by_index(i)?;
        if f.is_dir() {
            continue;
        }
        let raw = f.name().replace('\\', "/");
        let Some(rel) = raw.strip_prefix(&prefix) else { continue };
        let wanted = matches!(rel, "face.json" | "face.svg" | "alt.svg" | "preview.png") || rel.starts_with("assets/");
        if !wanted {
            continue;
        }
        let safe = f.enclosed_name().is_some()
            && !rel.starts_with('/')
            && rel.split('/').all(|p| !p.is_empty() && p != "." && p != ".." && !p.contains(':'));
        if !safe {
            anyhow::bail!(i18n::trf!("Unzulässiger Pfad in der Datei: {}", raw));
        }
        let mut d = Vec::new();
        (&mut f).take(MAX_UNPACKED - total + 1).read_to_end(&mut d)?;
        total += d.len() as u64;
        if total > MAX_UNPACKED {
            anyhow::bail!(i18n::tr("Die Datei ist entpackt zu groß (max. 5 MB)."));
        }
        out.push((rel.to_string(), d));
    }
    Ok(out)
}

/// Render a design (`file`: its name for the message) once with empty data: a display that can not be drawn is
/// not installed.
fn test_render(face: &Face, file: &str, svg: &str) -> anyhow::Result<()> {
    let mut data = HashMap::new();
    for (k, v) in face.settings(&Map::new()) {
        data.insert(format!("setting.{k}"), v);
    }
    let (w, h) = crate::clock::dims(face.size());
    let svg = crate::clock::fill(svg, &chrono::Local::now(), false, false, &data);
    crate::images::render_svg_sandboxed(svg.as_bytes(), w, h, Some(&face.dir))
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!(i18n::trf!("{} lässt sich nicht zeichnen: {}", file, e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &str =
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196"><text>{HH} {poe.divine|0}</text></svg>"#;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("deckd-faces-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// The media and game example in WATCHFACES.md (.en.md) is there to be copied: it installs, draws and has no
    /// problems.
    #[test]
    fn documented_example_installs() {
        let root = tmp("doc");
        let faces = Faces::new(root.clone());
        for (doc, title, id) in [
            (include_str!("../../../WATCHFACES.md"), "### Beispiel: Musik und Spielzeit", "musik-und-spiel"),
            (include_str!("../../../WATCHFACES.en.md"), "### Example: music and playtime", "music-and-game"),
        ] {
            let part = doc.split(title).nth(1).unwrap();
            let blocks: Vec<&str> = part.split("```").skip(1).step_by(2).take(3).collect();
            let body = |i: usize| blocks[i].split_once('\n').unwrap().1.as_bytes();
            let file = deckface(&[("face.json", body(0)), ("face.svg", body(1)), ("alt.svg", body(2))]);
            assert!(matches!(faces.import(&file, "", false).unwrap(), Import::Done(_)));
            let f = faces.get(id).unwrap().summary();
            assert_eq!((&f["alt"], &f["sensors"]), (&json!(true), &json!(["media", "game"])));
            assert_eq!(f["problems"], json!([]));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn second_view_comes_goes_and_travels() {
        let root = tmp("alt");
        let faces = Faces::new(root.clone());
        let alt = SVG.replace("{HH}", "alt");
        let meta = br#"{"id": "two", "sources": [{"id": "pc", "type": "system"}]}"#;
        let file =
            |alt: &str| deckface(&[("face.json", meta), ("face.svg", SVG.as_bytes()), ("alt.svg", alt.as_bytes())]);
        assert!(matches!(faces.import(&file(&alt), "", false).unwrap(), Import::Done(_)));
        let f = faces.get("two").unwrap();
        assert_eq!(f.alt.as_deref(), Some(alt.as_str()));
        assert_eq!((&f.summary()["alt"], &f.summary()["sensors"]), (&json!(true), &json!(["system"])));
        // another second view is another version of the display, the same one is not
        assert!(matches!(faces.import(&file(&alt), "", false).unwrap(), Import::Done(_)));
        assert!(matches!(faces.import(&file(SVG), "", false).unwrap(), Import::Exists(_)));
        let names: Vec<String> =
            unzip(&faces.export("two", &Map::new()).unwrap()).unwrap().into_iter().map(|f| f.0).collect();
        assert_eq!(names, ["face.json", "face.svg", "alt.svg"]);

        faces.set_alt("two", None).unwrap();
        assert!(faces.get("two").unwrap().alt.is_none());
        // a broken one is refused, the display stays as it is
        assert!(faces.set_alt("two", Some(b"<svg xmlns=")).is_err());
        assert!(faces.set_alt("two", Some(b"text")).is_err());
        assert!(faces.get("two").unwrap().alt.is_none());
        faces.set_alt("two", Some(alt.as_bytes())).unwrap();
        assert!(faces.get("two").unwrap().alt.is_some());
        // a display whose second view can not be drawn is not installed
        let bad = deckface(&[("face.json", br#"{"id": "bad"}"#), ("face.svg", SVG.as_bytes()), ("alt.svg", b"<svg>")]);
        assert!(faces.import(&bad, "", false).is_err() && faces.get("bad").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    fn deckface(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        for (n, d) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(d).unwrap();
        }
        z.finish().unwrap();
        buf.into_inner()
    }

    fn poe_json(version: &str) -> Vec<u8> {
        json!({
            "format": 1, "id": "poe-currency", "name": "PoE", "version": version,
            "settings": [
                {"id": "league", "type": "text", "default": "Covens"},
                {"id": "log", "type": "file", "default": "C:/secret.json"},
                {"id": "token", "type": "secret", "default": "from-the-file"}
            ],
            "sources": [{"id": "poe", "type": "http-json",
                "url": "https://poe.ninja/poe1/api?league={setting.league}", "fields": {"divine": "lines[0].v"}}]
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn local_network_permission() {
        let root = tmp("local");
        let faces = Faces::new(root.clone());
        let json = |url: &str| {
            json!({"format": 1, "id": "ha", "name": "HA", "sources": [
                {"id": "a", "type": "http-json", "url": url, "fields": {}},
                {"id": "b", "type": "http-json", "url": "https://api.example.com/x", "fields": {}}
            ]})
            .to_string()
        };
        let file =
            deckface(&[("face.json", json("http://192.168.1.20:8123/api").as_bytes()), ("face.svg", SVG.as_bytes())]);
        assert!(matches!(faces.import(&file, "", false).unwrap(), Import::Done(_)));
        let list = faces.list();
        assert_eq!(list[0]["local_hosts"], json!(["192.168.1.20:8123"]));
        assert_eq!(list[0]["local"], json!(false), "forbidden until the user allows it");

        faces.set_local("ha", true).unwrap();
        assert!(faces.local_allowed("ha"));
        assert_eq!(faces.list()[0]["local"], json!(true));
        // kept across restarts, outside the display's folder (an export never carries it)
        assert!(Faces::new(root.clone()).local_allowed("ha"));
        assert!(!root.join("ha").join("faces_local.json").exists());
        // replacing the display keeps the choice, deleting it forgets it
        assert!(matches!(faces.import(&file, "", true).unwrap(), Import::Done(_)));
        assert!(faces.local_allowed("ha"));
        faces.set_local("ha", false).unwrap();
        assert!(!Faces::new(root.clone()).local_allowed("ha"));
        faces.set_local("ha", true).unwrap();
        faces.delete("ha").unwrap();
        assert!(!Faces::new(root.clone()).local_allowed("ha"));
        assert!(faces.set_local("../x", true).is_err());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_file(local_file(&root));
    }

    #[test]
    fn ids() {
        assert!(valid_id("poe-currency") && valid_id("a.b_c-1"));
        assert!(!valid_id("") && !valid_id("Poe") && !valid_id(".x") && !valid_id("a/b") && !valid_id("a b"));
    }

    #[test]
    fn import_list_get_export() {
        let root = tmp("import");
        let faces = Faces::new(root.clone());
        let png = crate::images::encode_png(&image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255])));
        let file = deckface(&[
            ("poe/face.json", &poe_json("1.0.0")),
            ("poe/face.svg", SVG.as_bytes()),
            ("poe/assets/bg.png", &png),
            ("poe/readme.txt", b"ignored"),
        ]);
        let Import::Done(id) = faces.import(&file, "poe.deckface", false).unwrap() else { panic!() };
        assert_eq!(id, "poe-currency");
        assert!(root.join("poe-currency/assets/bg.png").is_file());
        assert!(!root.join("poe-currency/readme.txt").exists());

        let list = faces.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["hosts"], json!(["poe.ninja"]));

        let f = faces.get("poe-currency").unwrap();
        let s = f.settings(&Map::new());
        assert_eq!(s["league"], "Covens");
        assert!(s.get("log").is_none(), "a file setting never takes a default from the file");
        assert!(s.get("token").is_none(), "nor a secret");
        let s = f.settings(&json!({"league": "Settlers"}).as_object().unwrap().clone());
        assert_eq!(s["league"], "Settlers");

        // same id, newer version: ask first
        let newer = deckface(&[("face.json", &poe_json("1.1.0")), ("face.svg", SVG.as_bytes())]);
        let Import::Exists(info) = faces.import(&newer, "", false).unwrap() else { panic!() };
        assert_eq!((info["version"].as_str(), info["installed"].as_str()), (Some("1.1.0"), Some("1.0.0")));
        assert!(matches!(faces.import(&newer, "", true).unwrap(), Import::Done(_)));
        assert_eq!(faces.get("poe-currency").unwrap().meta["version"], "1.1.0");
        assert!(!root.join("poe-currency/assets").exists(), "replaced as a whole");

        // export: the key's values become the defaults, file paths stay here
        let vals =
            json!({"league": "Settlers", "log": "C:/me/x.json", "token": "hunter2"}).as_object().unwrap().clone();
        let out = faces.export("poe-currency", &vals).unwrap();
        let files = unzip(&out).unwrap();
        let meta: Value = serde_json::from_slice(&files.iter().find(|f| f.0 == "face.json").unwrap().1).unwrap();
        assert_eq!(meta["settings"][0]["default"], "Settlers");
        assert!(meta["settings"][1].get("default").is_none());
        assert!(meta["settings"][2].get("default").is_none());
        assert!(!String::from_utf8_lossy(&out).contains("C:/me"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn import_refuses_bad_files() {
        let root = tmp("bad");
        let faces = Faces::new(root.clone());
        let err = |d: &[u8]| faces.import(d, "", false).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!err(b"hello").is_empty());
        assert!(err(&deckface(&[("face.svg", SVG.as_bytes())])).contains("face.json"));
        assert!(err(&deckface(&[("face.json", &poe_json("1")), ("assets/../../x.png", b"x")])).contains("Pfad"));
        let big = vec![b' '; 300 * 1024];
        assert!(err(&deckface(&[("face.json", &poe_json("1")), ("face.svg", &big)])).contains("256"));
        let newer = json!({"format": 99, "id": "x"}).to_string();
        assert!(err(&deckface(&[("face.json", newer.as_bytes()), ("face.svg", SVG.as_bytes())])).contains("99"));
        let bad_id = json!({"id": "../x"}).to_string();
        assert!(err(&deckface(&[("face.json", bad_id.as_bytes()), ("face.svg", SVG.as_bytes())])).contains("ID"));
        // a file source whose path is not a `file` setting
        let sneaky = json!({"id": "s", "settings": [{"id": "p", "type": "text", "default": "C:/x"}],
            "sources": [{"id": "f", "type": "file-json", "path": "{setting.p}"}]})
        .to_string();
        assert!(err(&deckface(&[("face.json", sneaky.as_bytes()), ("face.svg", SVG.as_bytes())])).contains("file"));
        let not_svg = json!({"id": "n"}).to_string();
        assert!(!err(&deckface(&[("face.json", not_svg.as_bytes()), ("face.svg", b"<svg")])).is_empty());
        assert!(faces.list().is_empty(), "nothing half-installed");
        assert_eq!(std::fs::read_dir(&root).map(|d| d.count()).unwrap_or(0), 0, "no leftovers");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn single_svg_and_inline_migration() {
        let root = tmp("svg");
        let faces = Faces::new(root.clone());
        let Import::Done(id) = faces.import(SVG.as_bytes(), "Meine Uhr.svg", false).unwrap() else { panic!() };
        assert!(id.starts_with("custom-"));
        assert_eq!(faces.get(&id).unwrap().name(), "Meine Uhr");
        // the same SVG again: same display, no question
        assert!(matches!(faces.import(SVG.as_bytes(), "x.svg", false).unwrap(), Import::Done(i) if i == id));

        let sources = json!([{"id": "f", "type": "file-json", "path": "{setting.p}"}]);
        let vals = json!({"p": "C:/data.json"}).as_object().unwrap().clone();
        let id2 = faces.install_inline(SVG, &sources, &vals).unwrap();
        let f = faces.get(&id2).unwrap();
        assert!(f.problems.is_empty(), "{:?}", f.problems);
        assert_eq!(f.sources.len(), 1);
        assert_eq!(faces.install_inline(SVG, &sources, &vals).unwrap(), id2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skeleton_imports_and_delete() {
        let root = tmp("skeleton");
        let faces = Faces::new(root.clone());
        let Import::Done(id) = faces.import(&skeleton("key").unwrap(), "", false).unwrap() else { panic!() };
        assert_eq!(id, "meine-anzeige");
        assert_eq!(faces.get(&id).unwrap().size(), "key");
        assert!(faces.get(&id).unwrap().svg.contains("width=\"196\" height=\"196\""));
        let Import::Done(_) = faces.import(&skeleton("wide").unwrap(), "", true).unwrap() else { panic!() };
        assert_eq!(faces.get(&id).unwrap().size(), "wide");
        assert!(faces.get(&id).unwrap().sources.is_empty());
        let square = r#"<svg xmlns="http://www.w3.org/2000/svg" width="196" height="196"><text>{HH}</text></svg>"#;
        let Import::Done(sq) = faces.import(square.as_bytes(), "q.svg", false).unwrap() else { panic!() };
        assert_eq!(faces.get(&sq).unwrap().size(), "key", "a square SVG is a display for normal keys");
        faces.delete(&sq).unwrap();
        assert!(faces.dir(&id).is_some());
        faces.delete(&id).unwrap();
        assert!(faces.get(&id).is_err() && faces.dir(&id).is_none());
        assert!(faces.list().is_empty());
        assert!(faces.delete("../x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reloads_after_edit() {
        let root = tmp("reload");
        let faces = Faces::new(root.clone());
        let Import::Done(id) = faces.import(SVG.as_bytes(), "", false).unwrap() else { panic!() };
        assert!(faces.get(&id).unwrap().svg.contains("{HH}"));
        std::fs::write(root.join(&id).join("face.svg"), "<svg xmlns=\"http://www.w3.org/2000/svg\"/>  ").unwrap();
        assert!(!faces.get(&id).unwrap().svg.contains("{HH}"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn images_only_from_the_display_folder() {
        let root = tmp("assets");
        std::fs::create_dir_all(root.join("assets")).unwrap();
        let green = crate::images::encode_png(&image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255])));
        std::fs::write(root.join("assets/g.png"), &green).unwrap();
        std::fs::write(root.with_extension("png"), &green).unwrap();
        let draw = |href: &str| {
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196"><image href="{href}" width="432" height="196"/></svg>"#
            );
            let img = crate::images::render_svg_sandboxed(svg.as_bytes(), 432, 196, Some(&root)).unwrap();
            img.get_pixel(200, 100)[3] != 0
        };
        assert!(draw("assets/g.png"));
        let outside = root.with_extension("png");
        assert!(!draw(&format!("../{}", file_name(&outside))));
        assert!(!draw(&outside.to_string_lossy().replace('\\', "/")));
        assert!(!draw(&format!("file:///{}", outside.to_string_lossy().replace('\\', "/"))));
        let _ = std::fs::remove_file(&outside);
        let _ = std::fs::remove_dir_all(&root);
    }
}
