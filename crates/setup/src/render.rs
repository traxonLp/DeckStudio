//! SVG -> premultiplied BGRA pixels for UpdateLayeredWindow, with the app's fonts compiled in.

use std::sync::Arc;

use resvg::{tiny_skia, usvg};

pub struct Renderer {
    opt: usvg::Options<'static>,
}

impl Renderer {
    pub fn new() -> Renderer {
        let mut db = usvg::fontdb::Database::new();
        for font in [
            &include_bytes!("../fonts/michroma-400.ttf")[..],
            &include_bytes!("../fonts/jetbrains-mono-400.ttf")[..],
            &include_bytes!("../fonts/jetbrains-mono-700.ttf")[..],
        ] {
            db.load_font_data(font.to_vec());
        }
        let opt = usvg::Options { fontdb: Arc::new(db), ..Default::default() };
        Renderer { opt }
    }

    /// Draws `svg` at `scale` (DPI / 96) into a `size` x `size` image: premultiplied BGRA, rows top-down.
    pub fn render(&self, svg: &str, scale: f32, size: u32) -> Vec<u8> {
        let mut pixmap = tiny_skia::Pixmap::new(size, size).expect("pixmap size");
        match usvg::Tree::from_str(svg, &self.opt) {
            Ok(tree) => resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut()),
            // a bug in ui.rs, never user input: show it instead of an invisible window
            Err(_) => pixmap.fill(tiny_skia::Color::from_rgba8(255, 0, 0, 255)),
        }
        let mut px = pixmap.take();
        for p in px.as_chunks_mut::<4>().0 {
            p.swap(0, 2);
        }
        px
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{Hit, Lang, Phase, TOTAL, Ui};

    #[test]
    fn text_uses_the_embedded_fonts() {
        let r = Renderer::new();
        let ui = Ui {
            phase: Phase::Idle,
            lang: Lang::De,
            pct: 0.0,
            hover: Hit::None,
            pressed: Hit::None,
            demo: true,
            version: "2.1.0",
            dir: String::new(),
            dir_free: true,
            dir_denied: false,
        };
        let tree = usvg::Tree::from_str(&ui.svg(), &r.opt).unwrap();
        // text without a matching font is dropped: the tree would hold no text paths then
        fn has_text(g: &usvg::Group) -> bool {
            g.children().iter().any(|n| match n {
                usvg::Node::Text(_) => true,
                usvg::Node::Group(g) => has_text(g),
                _ => false,
            })
        }
        assert!(has_text(tree.root()));
        let px = r.render(&ui.svg(), 1.0, TOTAL as u32);
        // the window's middle is opaque black, the corner cut shows only a trace of the shadow
        let at = |x: usize, y: usize| &px[(y * TOTAL as usize + x) * 4..][..4];
        assert_eq!(at(60, 300), &[5, 5, 5, 255]);
        assert!(at(395, 42)[3] < 64, "corner alpha {}", at(395, 42)[3]);
    }

    /// Writes every state as PNG (2x) to target/setup-preview, to look at the design without a window.
    #[test]
    #[ignore]
    fn preview() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/setup-preview");
        std::fs::create_dir_all(&dir).unwrap();
        let r = Renderer::new();
        let size = (TOTAL * 2.0) as u32;
        for (name, phase, lang, hover) in [
            ("1-idle-de", Phase::Idle, Lang::De, Hit::None),
            ("1-idle-en-hover", Phase::Idle, Lang::En, Hit::Main),
            ("1-idle-folder-hover", Phase::Idle, Lang::De, Hit::Folder),
            ("2-installing", Phase::Installing, Lang::De, Hit::None),
            ("3-done", Phase::Done, Lang::De, Hit::Close),
            ("4-error", Phase::Error(2), Lang::De, Hit::None),
        ] {
            let ui = Ui {
                phase,
                lang,
                pct: 64.0,
                hover,
                pressed: Hit::None,
                demo: false,
                version: "2.1.0",
                dir: r"C:\Users\user\AppData\Local\Deck Studio".into(),
                dir_free: true,
                dir_denied: false,
            };
            let mut px = r.render(&ui.svg(), 2.0, size);
            for p in px.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            let img = tiny_skia::Pixmap::from_vec(px, tiny_skia::IntSize::from_wh(size, size).unwrap()).unwrap();
            img.save_png(dir.join(format!("{name}.png"))).unwrap();
        }
    }
}
