//! Writes every logo and icon file of Deck Studio from the SVG sources in branding/src: `cargo run -p brand`.
//! The sources set their text in Michroma; the written SVGs carry it as outlines (no font needed to show them),
//! the PNGs and the ICO are rendered from them. Run it again after changing a source and commit what it writes.

use std::path::Path;
use std::sync::Arc;

use resvg::{tiny_skia, usvg};

/// Source -> where its outlined copy goes.
const SVGS: [(&str, &[&str]); 6] = [
    ("icon.svg", &["branding/icon.svg", "crates/studio-ui/assets/icon.svg"]),
    ("logo.svg", &["branding/logo.svg", "crates/studio-ui/assets/logo.svg"]),
    ("wordmark-dark.svg", &["branding/wordmark-dark.svg", "crates/studio/ui/wordmark.svg"]),
    ("wordmark-light.svg", &["branding/wordmark-light.svg"]),
    ("wordmark-horizontal-dark.svg", &["branding/wordmark-horizontal-dark.svg"]),
    ("wordmark-horizontal-light.svg", &["branding/wordmark-horizontal-light.svg"]),
];

/// Source, pixel size, PNG. icon-16 and icon-32 are drawn for their size; icon.svg is for 48 px and up.
const PNGS: [(&str, u32, &str); 6] = [
    ("icon-16.svg", 16, "crates/studio/icons/16x16.png"),
    ("icon-32.svg", 32, "crates/studio/icons/32x32.png"),
    ("icon.svg", 128, "crates/studio/icons/128x128.png"),
    ("icon.svg", 256, "crates/studio/icons/128x128@2x.png"),
    ("icon.svg", 512, "crates/studio/icons/icon.png"),
    ("icon.svg", 1024, "crates/studio/icons/source.png"),
];

/// The sizes in icon.ico (as before), each from the source drawn for it.
const ICO: [(&str, u32); 6] = [
    ("icon-16.svg", 16),
    ("icon-32.svg", 24),
    ("icon-32.svg", 32),
    ("icon.svg", 48),
    ("icon.svg", 64),
    ("icon.svg", 256),
];

/// Pictures of the NSIS installer's own pages (24-bit BMP at the source's size): header 150 x 57,
/// welcome / finish page 164 x 314 (tauri.conf.json: bundle.windows.nsis.headerImage, sidebarImage).
const BMPS: [(&str, &str); 2] = [
    ("nsis-header.svg", "crates/studio/icons/nsis-header.bmp"),
    ("nsis-sidebar.svg", "crates/studio/icons/nsis-sidebar.bmp"),
];

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut db = usvg::fontdb::Database::new();
    db.load_font_data(include_bytes!("../../setup/fonts/michroma-400.ttf").to_vec());
    let opt = usvg::Options { fontdb: Arc::new(db), ..Default::default() };
    let tree = |name: &str| {
        let src =
            std::fs::read_to_string(root.join("branding/src").join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
        usvg::Tree::from_str(&src, &opt).unwrap_or_else(|e| panic!("{name}: {e}"))
    };
    let write = |rel: &str, data: &[u8]| {
        std::fs::write(root.join(rel), data).unwrap_or_else(|e| panic!("{rel}: {e}"));
        println!("{rel}");
    };

    let wo = usvg::WriteOptions { coordinates_precision: 3, transforms_precision: 4, ..Default::default() };
    for (src, outs) in SVGS {
        let t = tree(src);
        let (w, h) = (t.size().width(), t.size().height());
        // the writer drops the viewBox; without one an <img> could not scale the file
        let svg = t.to_string(&wo).replacen("<svg ", &format!(r#"<svg viewBox="0 0 {w} {h}" "#), 1);
        for out in outs {
            write(out, svg.as_bytes());
        }
    }
    for (src, size, out) in PNGS {
        write(out, &png(&tree(src), size));
    }
    let entries: Vec<(u32, Vec<u8>)> = ICO.iter().map(|&(src, size)| (size, png(&tree(src), size))).collect();
    write("crates/studio/icons/icon.ico", &ico(&entries));
    for (src, out) in BMPS {
        write(out, &bmp(&tree(src)));
    }

    // previews to look at (not shipped): target/brand-preview
    let dir = root.join("target/brand-preview");
    std::fs::create_dir_all(&dir).expect("preview dir");
    for src in SVGS.iter().map(|(s, _)| *s).chain(BMPS.iter().map(|(s, _)| *s)) {
        let t = tree(src);
        let s = 3.0;
        let (w, h) = ((t.size().width() * s) as u32 + 80, (t.size().height() * s) as u32 + 80);
        let mut pm = tiny_skia::Pixmap::new(w, h).expect("pixmap");
        pm.fill(if src.contains("light") {
            tiny_skia::Color::from_rgba8(232, 232, 232, 255)
        } else {
            tiny_skia::Color::from_rgba8(5, 5, 5, 255)
        });
        resvg::render(&t, tiny_skia::Transform::from_row(s, 0.0, 0.0, s, 40.0, 40.0), &mut pm.as_mut());
        pm.save_png(dir.join(src.replace(".svg", ".png"))).expect("preview png");
    }
}

/// `tree` scaled to `size` x `size`, as PNG.
fn png(tree: &usvg::Tree, size: u32) -> Vec<u8> {
    let mut pm = tiny_skia::Pixmap::new(size, size).expect("pixmap");
    let s = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(tree, tiny_skia::Transform::from_scale(s, s), &mut pm.as_mut());
    pm.encode_png().expect("png")
}

/// `tree` at its own size as a 24-bit BMP (rows bottom-up, each padded to 4 bytes). The sources are opaque.
fn bmp(tree: &usvg::Tree) -> Vec<u8> {
    let (w, h) = (tree.size().width().round() as u32, tree.size().height().round() as u32);
    let mut pm = tiny_skia::Pixmap::new(w, h).expect("pixmap");
    resvg::render(tree, tiny_skia::Transform::identity(), &mut pm.as_mut());
    let row = (w * 3).div_ceil(4) * 4;
    let size = 54 + row * h;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // BI_RGB
    out.extend_from_slice(&(row * h).to_le_bytes());
    out.extend_from_slice(&[0; 16]); // resolution, palette
    for y in (0..h).rev() {
        let start = out.len();
        for x in 0..w {
            let p = pm.pixel(x, y).expect("pixel").demultiply();
            out.extend_from_slice(&[p.blue(), p.green(), p.red()]);
        }
        out.resize(start + row as usize, 0);
    }
    out
}

/// An ICO of PNG images (read by Windows since Vista, and by tauri-build and NSIS).
fn ico(entries: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * entries.len() as u32;
    for (size, data) in entries {
        let side = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[side, side, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in entries {
        out.extend_from_slice(data);
    }
    out
}
