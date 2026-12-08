//! Firmware-safe page ZIP.
//!
//! A minimal ZIP writer that produces what Python's zipfile writes for writestr() (deflate, no extra
//! fields, no data descriptor). Own code, because building a firmware-safe ZIP needs entries to be
//! moved around cheaply: every image is compressed once, only its header changes.

use std::collections::HashMap;
use std::io::Write;

use flate2::{Compression, write::DeflateEncoder};
use md5::{Digest, Md5};
use serde_json::{Map, Value, json};

use crate::{HEAD, REPORT, SMALL_WINDOW};

const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = (2020 - 1980) << 9 | 1 << 5 | 1; // 2020-01-01 00:00

/// One key of a page.
#[derive(Debug, Clone, Default)]
pub struct KeyView {
    /// Key image: PNG, or an animated GIF (the device plays it; it goes in as Images/<md5>.gif).
    pub png: Option<Vec<u8>>,
    pub text: String,
    /// Per-key font overrides (merged over the page font).
    pub font: Option<Map<String, Value>>,
}

#[derive(Debug)]
pub enum PageZipError {
    NoSafeLayout,
}

impl std::fmt::Display for PageZipError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("could not build a firmware-safe zip")
    }
}

impl std::error::Error for PageZipError {}

/// Label style the device uses when nothing else is set.
pub fn default_font() -> Map<String, Value> {
    let v = json!({"Align": "bottom", "Color": 0xFFFFFF, "FontName": "Source Han Sans SC",
                   "ShowTitle": true, "Size": 10, "Weight": 80});
    v.as_object().unwrap().clone()
}

struct Entry {
    cdata: Vec<u8>,
    crc: u32,
    size: u32,
}

impl Entry {
    fn new(data: &[u8]) -> Self {
        let mut e = DeflateEncoder::new(Vec::new(), Compression::new(1));
        e.write_all(data).expect("deflate to memory");
        let cdata = e.finish().expect("deflate to memory");
        Entry { cdata, crc: crc32fast::hash(data), size: data.len() as u32 }
    }

    fn local(&self, name: &[u8]) -> Vec<u8> {
        let mut b = Vec::with_capacity(30 + name.len() + self.cdata.len());
        b.extend_from_slice(b"PK\x03\x04");
        for v in [20u16, 0, 8, DOS_TIME, DOS_DATE] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for v in [self.crc, self.cdata.len() as u32, self.size] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&(name.len() as u16).to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(name);
        b.extend_from_slice(&self.cdata);
        b
    }

    fn central(&self, name: &[u8], offset: u32) -> Vec<u8> {
        let mut b = Vec::with_capacity(46 + name.len());
        b.extend_from_slice(b"PK\x01\x02");
        for v in [20u16, 20, 0, 8, DOS_TIME, DOS_DATE] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for v in [self.crc, self.cdata.len() as u32, self.size] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for v in [name.len() as u16, 0, 0, 0, 0] {
            b.extend_from_slice(&v.to_le_bytes());
        }
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(&offset.to_le_bytes());
        b.extend_from_slice(name);
        b
    }
}

/// parts: [(name, entry)] -> complete ZIP.
fn zip(parts: &[(Vec<u8>, &Entry)]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut cd = Vec::new();
    for (name, e) in parts {
        cd.extend(e.central(name, body.len() as u32));
        body.extend(e.local(name));
    }
    let at = body.len() as u32;
    let n = parts.len() as u16;
    body.extend_from_slice(&cd);
    body.extend_from_slice(b"PK\x05\x06");
    for v in [0u16, 0, n, n] {
        body.extend_from_slice(&v.to_le_bytes());
    }
    body.extend_from_slice(&(cd.len() as u32).to_le_bytes());
    body.extend_from_slice(&at.to_le_bytes());
    body.extend_from_slice(&0u16.to_le_bytes());
    body
}

/// zip_is_safe for the continuation blocks that start inside `chunk` placed at offset `at`.
fn fits(chunk: &[u8], at: usize) -> bool {
    let first = REPORT - HEAD;
    let o = if at <= first { first } else { first + (at - first).div_ceil(REPORT) * REPORT };
    (o..at + chunk.len()).step_by(REPORT).all(|i| !matches!(chunk[i - at], 0x00 | 0x7C))
}

/// File extension in the page ZIP, by content.
fn image_ext(data: &[u8]) -> &'static str {
    if data.starts_with(b"GIF8") {
        "gif"
    } else if data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP" {
        "webp"
    } else {
        "png"
    }
}

fn md5_hex(data: &[u8]) -> String {
    Md5::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Python's `json.dumps(m, ensure_ascii=False, indent=1)`.
fn dumps_indent1(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    serde::Serialize::serialize(v, &mut ser).expect("json to memory");
    out
}

/// keys: [((col,row), view)] in the order they go into the manifest.
/// Builds the same manifest layout Ulanzi Studio sends (see TempData/*.zip).
///
/// Firmware-safe (see [`crate::zip_is_safe`]) one image at a time: if a block boundary inside an
/// image lands on a bad byte, a longer file name shifts that image and its blocks get other first
/// bytes. Each image only has to pass its own ~70 boundaries; re-rolling a whole 1 MB ZIP at once
/// almost never succeeds. If a boundary hits the fixed header of an entry, the previous image is
/// moved instead (backtracking). The tail (dummy.txt with random content + manifest + central
/// directory) is re-rolled until it fits.
pub fn build_page_zip(
    keys: &[((u8, u8), KeyView)],
    font: Option<&Map<String, Value>>,
    small_mode: Option<i64>,
) -> Result<Vec<u8>, PageZipError> {
    let mut page_font = default_font();
    if let Some(f) = font {
        for (k, v) in f {
            page_font.insert(k.clone(), v.clone());
        }
    }
    // md5 -> (extension, entry), the same icon on several keys is stored once (first-seen order)
    let mut order: Vec<(String, &str, Entry)> = Vec::new();
    for (_, k) in keys {
        if let Some(png) = k.png.as_deref().filter(|p| !p.is_empty()) {
            let h = md5_hex(png);
            if !order.iter().any(|(m, ..)| *m == h) {
                order.push((h, image_ext(png), Entry::new(png)));
            }
        }
    }

    let manifest = |names: &HashMap<String, String>| -> Vec<u8> {
        let mut m = Map::new();
        for ((c, r), k) in keys {
            let (c, r) = (*c, *r);
            let mut f = page_font.clone();
            if let Some(kf) = &k.font {
                for (a, b) in kf {
                    f.insert(a.clone(), b.clone());
                }
            }
            let mut view = Map::new();
            view.insert("Font".into(), Value::Object(f));
            view.insert("Text".into(), Value::String(k.text.clone()));
            if let Some(png) = k.png.as_deref().filter(|p| !p.is_empty()) {
                view.insert("Icon".into(), Value::String(names[&md5_hex(png)].clone()));
            }
            let mut entry = Map::new();
            entry.insert("State".into(), json!(0));
            entry.insert("ViewParam".into(), json!([view]));
            if let Some(mode) = small_mode.filter(|_| (c, r) == SMALL_WINDOW) {
                entry.insert("SmallViewMode".into(), json!(mode));
            }
            m.insert(format!("{c}_{r}"), Value::Object(entry));
        }
        dumps_indent1(&Value::Object(m))
    };

    fn tail(
        parts: &[(Vec<u8>, &Entry)],
        names: &HashMap<String, String>,
        at: usize,
        manifest: &dyn Fn(&HashMap<String, String>) -> Vec<u8>,
    ) -> Option<Vec<u8>> {
        let man = Entry::new(&manifest(names));
        for n in 0..48usize {
            let rnd: Vec<u8> = (0..4 + n * 5).map(|_| fastrand::u8(..)).collect();
            let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
            let dummy = Entry::new(hex.as_bytes());
            let mut all: Vec<(Vec<u8>, &Entry)> = parts.to_vec();
            all.push((b"dummy.txt".to_vec(), &dummy));
            all.push((b"manifest.json".to_vec(), &man));
            let data = zip(&all);
            if fits(&data[at..], at) {
                return Some(data);
            }
        }
        None
    }

    /// Filler files of 1..=1023 random bytes: put in front of an image they shift it by any amount.
    /// Large images (GIFs) have so many block boundaries that 48 name lengths rarely give a clean
    /// shift; the device ignores extra files (like dummy.txt).
    fn make_fillers() -> Vec<Entry> {
        (1..1024usize).map(|n| Entry::new(&(0..n).map(|_| fastrand::u8(..)).collect::<Vec<u8>>())).collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn place<'a>(
        i: usize,
        at: usize,
        parts: &mut Vec<(Vec<u8>, &'a Entry)>,
        names: &mut HashMap<String, String>,
        order: &'a [(String, &str, Entry)],
        fillers: &'a std::cell::OnceCell<Vec<Entry>>,
        manifest: &dyn Fn(&HashMap<String, String>) -> Vec<u8>,
    ) -> Option<Vec<u8>> {
        if i == order.len() {
            return tail(parts, names, at, manifest);
        }
        let (md5, ext, e) = &order[i];
        let mut try_at = |filler: Option<(Vec<u8>, &'a Entry)>, name: String, loc: &[u8], at: usize| {
            let n = parts.len();
            parts.extend(filler);
            parts.push((name.clone().into_bytes(), e));
            names.insert(md5.clone(), name);
            let done = place(i + 1, at + loc.len(), parts, names, order, fillers, manifest);
            if done.is_none() {
                parts.truncate(n);
                names.remove(md5);
            }
            done
        };
        for pad in 0..48usize {
            // the device caches images by file name: the name follows the content
            let name = if pad == 0 {
                format!("Images/{md5}.{ext}")
            } else {
                format!("Images/{md5}_{}.{ext}", "x".repeat(pad))
            };
            let loc = e.local(name.as_bytes());
            if fits(&loc, at)
                && let Some(done) = try_at(None, name, &loc, at)
            {
                return Some(done);
            }
        }
        let name = format!("Images/{md5}.{ext}");
        let loc = e.local(name.as_bytes());
        let fname = format!("pad{i}.bin").into_bytes();
        for f in fillers.get_or_init(make_fillers) {
            let floc = f.local(&fname);
            let img_at = at + floc.len();
            if fits(&floc, at)
                && fits(&loc, img_at)
                && let Some(done) = try_at(Some((fname.clone(), f)), name.clone(), &loc, img_at)
            {
                return Some(done);
            }
        }
        None
    }

    let mut parts = Vec::new();
    let mut names = HashMap::new();
    let fillers = std::cell::OnceCell::new();
    place(0, 0, &mut parts, &mut names, &order, &fillers, &manifest).ok_or(PageZipError::NoSafeLayout)
}
