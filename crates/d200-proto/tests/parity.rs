//! The Rust page ZIP must carry the same content as the Python reference (tests/fixtures/pagezip,
//! made with the former Python version) and must be firmware-safe.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::PathBuf;

use d200_proto::{KeyView, build_page_zip, zip_is_safe};
use proptest::prelude::*;
use serde_json::Value;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pagezip")
}

fn b64(s: &str) -> Vec<u8> {
    // tiny standard base64 decoder, keeps the crate's dev-deps small
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    let (mut buf, mut bits) = (0u32, 0);
    for &c in s.as_bytes() {
        if c == b'=' {
            break;
        }
        buf = buf << 6 | T.iter().position(|&x| x == c).unwrap() as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    out
}

/// name -> content, with image names reduced to their md5 (padding differs between runs)
fn contents(data: &[u8]) -> (BTreeMap<String, Vec<u8>>, Value) {
    let mut z = zip::ZipArchive::new(Cursor::new(data)).unwrap();
    let mut files = BTreeMap::new();
    let mut manifest = Value::Null;
    for i in 0..z.len() {
        let mut f = z.by_index(i).unwrap();
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).unwrap();
        let name = f.name().to_string();
        if name == "manifest.json" {
            manifest = serde_json::from_slice(&buf).unwrap();
        } else if name.starts_with("Images/") {
            files.insert(name[7..39].to_string(), buf);
        }
    }
    // normalize icon names in the manifest the same way
    if let Value::Object(m) = &mut manifest {
        for entry in m.values_mut() {
            if let Some(icon) = entry.pointer_mut("/ViewParam/0/Icon") {
                *icon = Value::String(icon.as_str().unwrap()[7..39].to_string());
            }
        }
    }
    (files, manifest)
}

type Case = (Vec<((u8, u8), KeyView)>, Option<serde_json::Map<String, Value>>, Option<i64>);

fn load_case(name: &str) -> Case {
    let spec: Value = serde_json::from_slice(&std::fs::read(fixtures().join(format!("{name}.json"))).unwrap()).unwrap();
    let keys = spec["keys"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| {
            let cr = (k["c"].as_u64().unwrap() as u8, k["r"].as_u64().unwrap() as u8);
            (
                cr,
                KeyView {
                    png: k["png"].as_str().map(b64),
                    text: k["text"].as_str().unwrap_or("").to_string(),
                    font: k["font"].as_object().cloned(),
                },
            )
        })
        .collect();
    (keys, spec["font"].as_object().cloned(), spec["small_mode"].as_i64())
}

#[test]
fn same_content_as_python() {
    for name in ["empty", "labels", "icons", "wallpaper"] {
        let (keys, font, mode) = load_case(name);
        let ours = build_page_zip(&keys, font.as_ref(), mode).unwrap();
        assert!(zip_is_safe(&ours), "{name}: not firmware-safe");
        let theirs = std::fs::read(fixtures().join(format!("{name}.zip"))).unwrap();
        let (fa, ma) = contents(&ours);
        let (fb, mb) = contents(&theirs);
        assert_eq!(fa, fb, "{name}: images differ");
        assert_eq!(ma, mb, "{name}: manifest differs");
        // key order in the manifest matters to nobody, but keep it identical anyway
        let ka: Vec<_> = ma.as_object().unwrap().keys().collect();
        let kb: Vec<_> = mb.as_object().unwrap().keys().collect();
        assert_eq!(ka, kb, "{name}: key order");
    }
}

#[test]
fn manifest_text_matches_python_formatting() {
    // indent=1, ensure_ascii=False: compare the raw manifest of the label case
    let (keys, font, mode) = load_case("labels");
    let ours = build_page_zip(&keys, font.as_ref(), mode).unwrap();
    let read = |data: &[u8]| {
        let mut z = zip::ZipArchive::new(Cursor::new(data.to_vec())).unwrap();
        let mut s = String::new();
        z.by_name("manifest.json").unwrap().read_to_string(&mut s).unwrap();
        s
    };
    let theirs = std::fs::read(fixtures().join("labels.zip")).unwrap();
    assert_eq!(read(&ours), read(&theirs));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]
    #[test]
    fn random_pages_are_safe(seeds in proptest::collection::vec(any::<u64>(), 14)) {
        let keys: Vec<_> = d200_proto::KEYS.iter().zip(&seeds).map(|(&k, &s)| {
            let mut rng = fastrand_like(s);
            let len = 200 + (rng() % 60_000) as usize;
            let png: Vec<u8> = (0..len).map(|_| rng() as u8).collect();
            (k, KeyView { png: Some(png), text: String::new(), font: None })
        }).collect();
        let data = build_page_zip(&keys, None, Some(2)).unwrap();
        prop_assert!(zip_is_safe(&data));
        let mut z = zip::ZipArchive::new(Cursor::new(data)).unwrap();
        for i in 0..z.len() {
            let mut buf = Vec::new();
            z.by_index(i).unwrap().read_to_end(&mut buf).unwrap();
        }
    }
}

fn fastrand_like(mut s: u64) -> impl FnMut() -> u64 {
    move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    }
}

#[test]
fn gif_icons_keep_their_type() {
    let gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec();
    let png = b"\x89PNG\r\n\x1a\nnot really".to_vec();
    let keys = vec![
        ((0, 0), KeyView { png: Some(gif), ..Default::default() }),
        ((1, 0), KeyView { png: Some(png), ..Default::default() }),
    ];
    let data = build_page_zip(&keys, None, None).unwrap();
    assert!(zip_is_safe(&data));
    let mut z = zip::ZipArchive::new(Cursor::new(&data[..])).unwrap();
    let mut man = String::new();
    z.by_name("manifest.json").unwrap().read_to_string(&mut man).unwrap();
    let man: Value = serde_json::from_str(&man).unwrap();
    let icon = |k: &str| man[k]["ViewParam"][0]["Icon"].as_str().unwrap().to_string();
    assert!(icon("0_0").ends_with(".gif") && icon("1_0").ends_with(".png"), "{man}");
    assert!(z.by_name(&icon("0_0")).is_ok());
}

#[test]
fn large_images_still_get_a_safe_layout() {
    // incompressible 600-900 KB images have ~600-900 block boundaries each
    let mut rnd = fastrand_like(7);
    let mut img = |n: usize| {
        let mut v = b"GIF89a".to_vec();
        v.extend((0..n).map(|_| rnd() as u8));
        v
    };
    let keys = vec![
        ((0, 0), KeyView { png: Some(img(900_000)), ..Default::default() }),
        ((3, 2), KeyView { png: Some(img(600_000)), ..Default::default() }),
    ];
    let data = build_page_zip(&keys, None, None).unwrap();
    assert!(zip_is_safe(&data));
    let mut z = zip::ZipArchive::new(Cursor::new(&data[..])).unwrap();
    let mut man = String::new();
    z.by_name("manifest.json").unwrap().read_to_string(&mut man).unwrap();
    let man: Value = serde_json::from_str(&man).unwrap();
    for k in ["0_0", "3_2"] {
        let icon = man[k]["ViewParam"][0]["Icon"].as_str().unwrap();
        assert!(icon.len() < 100 && z.by_name(icon).is_ok(), "{icon}");
    }
}
