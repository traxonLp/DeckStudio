//! Wallpaper generator (Phase 5): one picture across the deck, icon and label per key. The tiles come from the
//! `wallpaper-render` crate, the same code that makes the PNGs for the device, so the preview is exact.
//! Same controls and storage as the former classic generator (index.html): its state in localStorage ("d200",
//! "d200-edit", "d200-wpname") carries over.

use std::sync::Arc;

use i18n::{tr, trf};
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wallpaper_render::{self as wr, Fonts, Icon, Overlay, Pixmap, Project, Source, Tile};
use wasm_bindgen::prelude::*;
use wasm_bindgen::{Clamped, JsCast};
use wasm_bindgen_futures::JsFuture;

use crate::api;
use crate::model::{self, s};
use crate::store::{Store, use_store};

#[derive(Clone, Copy, PartialEq)]
pub enum Pane {
    Key,
    Img,
    Proj,
}

/// Font Awesome names -> code points, parsed from the CSS that ships with the UI.
#[derive(Default)]
pub struct Icons {
    solid: Vec<(String, u32)>,
    brands: Vec<(String, u32)>,
}

#[derive(Default)]
struct Cache {
    bg_key: String,
    bg: Option<Pixmap>,
    tiles: Vec<Option<Tile>>,
    /// icon/label/shadow per key and what it was made for (tile, key size): kept while the picture moves
    ovs: Vec<Option<(Tile, String, Overlay)>>,
}

struct Drag {
    x: f64,
    y: f64,
    ox: f64,
    oy: f64,
    moved: bool,
}

#[derive(Clone, Copy)]
pub struct Gen {
    /// the composition (without the picture, which is in `image`)
    pub proj: RwSignal<Project>,
    image: StoredValue<Option<String>>,
    src: StoredValue<Option<Source>>,
    img_ver: RwSignal<u32>,
    /// natural size of the picture
    img_size: RwSignal<Option<(u32, u32)>>,
    /// frames of the picture: more than 1 for an animated GIF/WebP (deckd renders those as animated WebPs)
    frames: RwSignal<usize>,
    pub sel: RwSignal<usize>,
    pub pane: RwSignal<Pane>,
    fonts: StoredValue<Option<Arc<Fonts>>>,
    fonts_ready: RwSignal<bool>,
    icons: RwSignal<Option<Arc<Icons>>>,
    /// the library wallpaper being edited (dir, name): saving replaces it
    pub edit: RwSignal<Option<(String, String)>>,
    pub name: RwSignal<String>,
    target: RwSignal<String>,
    cache: StoredValue<Cache>,
    pending: StoredValue<bool>,
    started: StoredValue<bool>,
    restored: RwSignal<bool>,
    save_gen: StoredValue<u32>,
    drag: StoredValue<Option<Drag>, LocalStorage>,
    /// display size of a key and of the gap in the preview
    disp: RwSignal<(f64, f64)>,
}

pub fn use_gen() -> Gen {
    expect_context::<Gen>()
}

fn storage() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

fn ls_get(k: &str) -> Option<String> {
    storage().and_then(|s| s.get_item(k).ok().flatten())
}

fn ls_set(k: &str, v: Option<&str>) -> bool {
    let Some(s) = storage() else { return false };
    match v {
        Some(v) => s.set_item(k, v).is_ok(),
        None => s.remove_item(k).is_ok(),
    }
}

/// `.fa-name{--fa:"\f04b"}` rules of fontawesome.min.css / brands.min.css; aliases included, first wins.
fn parse_icons(css: &str) -> Vec<(String, u32)> {
    let mut out: Vec<(String, u32)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for rule in css.split('}') {
        let Some((sel, body)) = rule.split_once('{') else { continue };
        let Some(at) = body.find("--fa:\"\\").or_else(|| body.find("content:\"\\")) else { continue };
        let hex: String =
            body[at..].split("\"\\").nth(1).unwrap_or("").chars().take_while(char::is_ascii_hexdigit).collect();
        let Ok(code) = u32::from_str_radix(&hex, 16) else { continue };
        if code < 0x21 {
            continue;
        }
        for sel in sel.split(',') {
            let sel = sel.trim().trim_end_matches("::before").trim_end_matches(":before");
            let Some(name) = sel.strip_prefix(".fa-") else { continue };
            if !name.is_empty()
                && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                && seen.insert(name.to_string())
            {
                out.push((name.to_string(), code));
            }
        }
    }
    out
}

/// Data URL of a file (FileReader).
async fn data_url(blob: &web_sys::Blob) -> Option<String> {
    let fr = web_sys::FileReader::new().ok()?;
    let (tx, rx) = futures::channel::oneshot::channel::<Option<String>>();
    let fr2 = fr.clone();
    let cb = Closure::once(move || {
        let _ = tx.send(fr2.result().ok().and_then(|v| v.as_string()));
    });
    fr.set_onloadend(Some(cb.as_ref().unchecked_ref()));
    fr.read_as_data_url(blob).ok()?;
    let r = rx.await.ok().flatten();
    drop(cb);
    r
}

/// Decode a picture with the browser: (pixels for the renderer, natural size). Very large pictures are scaled
/// to 8192 px on the long side (more than any zoom needs).
async fn decode(url: &str) -> Result<(Source, (u32, u32)), String> {
    let e = |_| tr("Bild kann nicht gelesen werden").to_string();
    let img = web_sys::HtmlImageElement::new().map_err(e)?;
    img.set_src(url);
    JsFuture::from(img.decode()).await.map_err(e)?;
    let (w, h) = (img.natural_width(), img.natural_height());
    if w == 0 || h == 0 {
        return Err(tr("Bild ist leer").into());
    }
    let k = (8192.0 / w.max(h) as f64).min(1.0);
    let (cw, ch) = (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1));
    let cv: web_sys::HtmlCanvasElement = document().create_element("canvas").map_err(e)?.unchecked_into();
    cv.set_width(cw);
    cv.set_height(ch);
    let ctx: web_sys::CanvasRenderingContext2d =
        cv.get_context("2d").ok().flatten().ok_or(tr("kein Canvas"))?.unchecked_into();
    // web-sys has no setter for it
    let _ = js_sys::Reflect::set(&ctx, &"imageSmoothingQuality".into(), &"high".into());
    ctx.draw_image_with_html_image_element_and_dw_and_dh(&img, 0.0, 0.0, cw as f64, ch as f64).map_err(e)?;
    let data = ctx.get_image_data(0.0, 0.0, cw as f64, ch as f64).map_err(e)?.data();
    let src = Source::from_rgba(cw, ch, &data.0).ok_or(tr("Bild zu groß"))?;
    Ok((src, (w, h)))
}

/// Frames of the picture in a data: URL (see [`wr::anim_frames`]).
fn url_frames(url: &str) -> usize {
    let Some((_, b64)) = url.split_once(";base64,") else { return 0 };
    let Ok(bin) = window().atob(b64) else { return 0 };
    let bytes: Vec<u8> = bin.chars().map(|c| c as u32 as u8).collect();
    wr::anim_frames(&bytes)
}

fn empty_fonts() -> Fonts {
    Fonts { solid: Vec::new(), regular: Vec::new(), brands: Vec::new(), label: Vec::new() }
}

fn paint(i: usize, pm: &Pixmap) {
    let Some(cv) = document().get_element_by_id(&format!("gk{i}")) else { return };
    let cv: web_sys::HtmlCanvasElement = cv.unchecked_into();
    if cv.width() != pm.width() || cv.height() != pm.height() {
        cv.set_width(pm.width());
        cv.set_height(pm.height());
    }
    let Some(ctx) = cv.get_context("2d").ok().flatten() else { return };
    let ctx: web_sys::CanvasRenderingContext2d = ctx.unchecked_into();
    // tiles are opaque: premultiplied = straight RGBA
    if let Ok(data) = web_sys::ImageData::new_with_u8_clamped_array_and_sh(Clamped(pm.data()), pm.width(), pm.height())
    {
        let _ = ctx.put_image_data(&data, 0.0, 0.0);
    }
}

impl Gen {
    pub fn new() -> Gen {
        let edit = ls_get("d200-edit").and_then(|e| serde_json::from_str::<Value>(&e).ok()).and_then(|v| {
            let d = s(&v, "dir").to_string();
            (!d.is_empty()).then(|| (d, s(&v, "name").to_string()))
        });
        Gen {
            proj: RwSignal::new(Project::default()),
            image: StoredValue::new(None),
            src: StoredValue::new(None),
            img_ver: RwSignal::new(0),
            img_size: RwSignal::new(None),
            frames: RwSignal::new(0),
            sel: RwSignal::new(0),
            pane: RwSignal::new(Pane::Key),
            fonts: StoredValue::new(None),
            fonts_ready: RwSignal::new(false),
            icons: RwSignal::new(None),
            edit: RwSignal::new(edit),
            name: RwSignal::new(ls_get("d200-wpname").unwrap_or_default()),
            target: RwSignal::new("new".into()),
            cache: StoredValue::new(Cache::default()),
            pending: StoredValue::new(false),
            started: StoredValue::new(false),
            restored: RwSignal::new(false),
            save_gen: StoredValue::new(0),
            drag: StoredValue::new_local(None),
            disp: RwSignal::new((150.0, 30.0)),
        }
    }

    pub fn set_edit(&self, e: Option<(String, String)>) {
        let v = e.as_ref().map(|(d, n)| json!({"dir": d, "name": n}).to_string());
        ls_set("d200-edit", v.as_deref());
        self.edit.set(e);
    }

    pub fn set_name(&self, n: &str) {
        ls_set("d200-wpname", Some(n));
        self.name.set(n.to_string());
    }

    /// First open: fonts, icon list and the last state.
    fn start(self, st: Store) {
        if self.started.get_value() {
            return;
        }
        self.started.set_value(true);
        spawn_local(async move {
            let mut bytes = Vec::new();
            for f in Fonts::FILES {
                let b = match gloo_net::http::Request::get(&format!("/app/assets/gen/{f}")).send().await {
                    Ok(r) if r.ok() => r.binary().await.unwrap_or_default(),
                    _ => Vec::new(),
                };
                bytes.push(b);
            }
            if bytes.iter().any(Vec::is_empty) {
                st.toast(tr("Generator: Schriften fehlen, Icons und Text werden nicht gezeichnet"), true, None);
            }
            let mut it = bytes.into_iter();
            let mut next = || it.next().unwrap_or_default();
            let fonts = Fonts { solid: next(), regular: next(), brands: next(), label: next() };
            self.fonts.set_value(Some(Arc::new(fonts)));
            self.fonts_ready.set(true);
        });
        spawn_local(async move {
            let core = api::get_text("/app/assets/fa/css/fontawesome.min.css").await.unwrap_or_default();
            let brands = api::get_text("/app/assets/fa/css/brands.min.css").await.unwrap_or_default();
            let b = parse_icons(&brands);
            let names: std::collections::HashSet<&str> = b.iter().map(|(n, _)| n.as_str()).collect();
            let mut solid: Vec<_> =
                parse_icons(&core).into_iter().filter(|(n, _)| !names.contains(n.as_str())).collect();
            let mut brands = b.clone();
            solid.sort();
            brands.sort();
            self.icons.set(Some(Arc::new(Icons { solid, brands })));
        });
        spawn_local(async move {
            if let Some(p) = ls_get("d200").and_then(|j| Project::parse(&j)) {
                // an edit from the library may have come first
                if !self.restored.get_untracked() {
                    self.restore(st, p).await;
                }
            }
            self.restored.set(true);
        });
    }

    /// Load a project (from the library, a file or the last state).
    pub async fn restore(self, st: Store, mut p: Project) {
        let image = p.image.take();
        self.proj.set(p);
        self.restored.set(true);
        match image {
            Some(url) => {
                if let Err(e) = self.set_image(&url).await {
                    st.toast(&trf!("Generator: {}", e), true, None);
                }
            }
            None => self.clear_image(),
        }
    }

    fn clear_image(self) {
        self.image.set_value(None);
        self.src.set_value(None);
        self.img_size.set(None);
        self.frames.set(0);
        self.img_ver.update(|v| *v += 1);
    }

    async fn set_image(self, url: &str) -> Result<(u32, u32), String> {
        let (src, size) = decode(url).await?;
        self.image.set_value(Some(url.to_string()));
        self.src.set_value(Some(src));
        self.img_size.set(Some(size));
        self.frames.set(url_frames(url));
        self.img_ver.update(|v| *v += 1);
        Ok(size)
    }

    /// The project as saved: with the picture.
    pub fn snapshot(self, with_image: bool) -> Project {
        let mut p = self.proj.get_untracked();
        if with_image {
            p.image = self.image.get_value();
        }
        p
    }

    fn with_fonts<R>(self, f: impl FnOnce(&Fonts) -> R) -> R {
        match self.fonts.get_value() {
            Some(fs) => f(&fs),
            None => f(&empty_fonts()),
        }
    }

    /// The generator ZIP (14 tiles + project.json), what deckd takes as a wallpaper.
    pub fn zip(self) -> Vec<u8> {
        let p = self.snapshot(true);
        self.src.with_value(|src| self.with_fonts(|f| wr::keys_zip(&p, src.as_ref(), f)))
    }

    fn tiles(self) -> Vec<Option<Pixmap>> {
        let p = self.proj.get_untracked();
        self.src.with_value(|src| {
            let bg = wr::background(&p, src.as_ref());
            self.with_fonts(|f| (0..wr::N).map(|i| (i != wr::HIDDEN).then(|| wr::tile(&p, i, &bg, f))).collect())
        })
    }

    /// Draw the preview (what changed since the last time).
    fn render(self) {
        let p = self.proj.get_untracked();
        let key = format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            p.zoom,
            p.off_x,
            p.off_y,
            p.tile,
            p.gap,
            p.bg_color,
            self.img_ver.get_untracked(),
            self.fonts_ready.get_untracked()
        );
        let mut cache = std::mem::take(&mut *self.cache.write_value());
        if cache.ovs.len() != wr::N {
            cache.ovs = (0..wr::N).map(|_| None).collect();
        }
        if cache.bg_key != key || cache.bg.is_none() {
            cache.bg = Some(self.src.with_value(|src| wr::background(&p, src.as_ref())));
            cache.bg_key = key;
            cache.tiles = vec![None; wr::N];
        }
        let bg = cache.bg.as_ref().expect("bg");
        let fonts_on = self.fonts_ready.get_untracked();
        self.with_fonts(|f| {
            for i in wr::keys() {
                if cache.tiles[i].as_ref() == Some(&p.tiles[i]) {
                    continue;
                }
                let ok = format!("{}|{}|{fonts_on}", p.tile, p.key_width(i));
                let fresh = matches!(&cache.ovs[i], Some((t, k, _)) if *t == p.tiles[i] && *k == ok);
                if !fresh {
                    cache.ovs[i] = Some((p.tiles[i].clone(), ok, wr::overlay(&p, i, f)));
                }
                if let Some((_, _, ov)) = &cache.ovs[i] {
                    paint(i, &wr::compose(&p, i, bg, ov));
                }
                cache.tiles[i] = Some(p.tiles[i].clone());
            }
        });
        *self.cache.write_value() = cache;
    }

    fn schedule(self) {
        if self.pending.get_value() {
            return;
        }
        self.pending.set_value(true);
        request_animation_frame(move || {
            self.pending.set_value(false);
            self.render();
        });
    }

    /// Canvases were re-created: draw everything again.
    fn invalidate(self) {
        self.cache.write_value().bg = None;
        self.schedule();
    }

    /// Size of the preview: as large as the stage allows, by width and by height.
    fn layout(self) {
        let Some(st) = document().get_element_by_id("gStage") else { return };
        let (cw, ch) = (st.client_width() as f64, st.client_height() as f64);
        if cw <= 0.0 {
            return;
        }
        let (t, g) = self.proj.with_untracked(|p| (p.tile as f64, p.gap as f64));
        let r = g.max(8.0) / t;
        let fit_w = ((cw - 90.0).min(1200.0) - 48.0) / (5.0 + 4.0 * r);
        let fit_h = (ch - 90.0 - 48.0) / (3.0 + 2.0 * r);
        let disp = fit_w.min(fit_h).floor().clamp(48.0, 210.0);
        self.disp.set((disp, (disp * r).round()));
    }

    fn edit_tile(self, f: impl FnOnce(&mut Tile)) {
        let i = self.sel.get_untracked();
        self.proj.update(|p| f(&mut p.tiles[i]));
    }

    /// Picture from a file (picker, drop, paste).
    pub fn image_file(self, st: Store, file: web_sys::File) {
        if !file.type_().starts_with("image/") {
            return;
        }
        spawn_local(async move {
            let Some(url) = data_url(&file).await else { return };
            match self.set_image(&url).await {
                Err(e) => st.toast(&trf!("Generator: {}", e), true, None),
                Ok((w, h)) => {
                    self.proj.update(|p| {
                        p.zoom = 1.0;
                        p.off_x = 0.0;
                        p.off_y = 0.0;
                    });
                    st.toast(&trf!("Bild geladen · {}×{} px", w, h), false, None);
                    let n = self.frames.get_untracked();
                    if n > 1 {
                        let msg =
                            trf!("Animiert · {} Frames: wird beim Speichern als animiertes Wallpaper gerendert", n);
                        st.toast(&msg, false, None);
                    }
                    if self.edit.get_untracked().is_some() {
                        // never overwrite the wallpaper edited before with a new picture
                        self.set_edit(None);
                        st.toast(tr("Neues Bild: wird als neues Wallpaper gespeichert"), false, None);
                    }
                    let n = file.name();
                    let base = n.rsplit_once('.').map(|(b, _)| b).unwrap_or(&n);
                    let clean: String = base.split(['_', '-']).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ");
                    if !clean.trim().is_empty() {
                        self.set_name(clean.trim());
                    }
                }
            }
        });
    }

    /// Keep the state in the browser (like the classic generator), without the picture if it does not fit.
    fn autosave(self) {
        let n = self.save_gen.get_value() + 1;
        self.save_gen.set_value(n);
        set_timeout(
            move || {
                if self.save_gen.get_value() != n {
                    return;
                }
                if !ls_set("d200", Some(&self.snapshot(true).to_json(true).to_string())) {
                    ls_set("d200", Some(&self.snapshot(false).to_json(false).to_string()));
                }
            },
            std::time::Duration::from_millis(400),
        );
    }
}

/// Where the tiles can go: (profile name, pages as (id, label)).
fn targets(st: Store) -> (String, Vec<(String, String)>) {
    let p = st.profile.get();
    st.cfg.with(|c| {
        let pages = model::strip_order(c, &p)
            .into_iter()
            .map(|(id, d)| {
                let l = if d > 0 {
                    format!("↳ {}", model::folder_name(c, &id, false))
                } else {
                    model::page_label(c, &id, 0, false)
                };
                let label = format!("{l} · {}/14", model::used(c, &id));
                (id, label)
            })
            .collect();
        (s(&c["profiles"][&p], "name").to_string(), pages)
    })
}

#[component]
pub fn GenView() -> impl IntoView {
    let st = use_store();
    let g = use_gen();
    let shown = RwSignal::new(false);
    Effect::new(move |_| {
        let on = st.generator.get();
        if on {
            shown.set(true);
            g.start(st);
            let pages = targets(st).1;
            let want = st.preferred.get_value().unwrap_or_else(|| "new".into());
            g.target.set(if pages.iter().any(|(id, _)| *id == want) { want } else { "new".into() });
            request_animation_frame(move || {
                g.layout();
                g.invalidate();
            });
        } else {
            st.preferred.set_value(None);
        }
        if let Some(b) = document().body() {
            let _ = b.class_list().toggle_with_force("view-gen", on);
        }
    });
    // preview follows every change
    Effect::new(move |_| {
        g.proj.track();
        g.img_ver.track();
        g.fonts_ready.track();
        if st.generator.get() {
            g.schedule();
        }
    });
    // remember the state (after the start-up restore, so it is not overwritten by the defaults)
    Effect::new(move |prev: Option<()>| {
        g.proj.track();
        g.img_ver.track();
        if prev.is_some() && g.restored.get_untracked() {
            g.autosave();
        }
    });
    Effect::new(move |_| {
        g.proj.with(|p| (p.tile, p.gap));
        if st.generator.get_untracked() {
            g.layout();
        }
    });
    let _ = window_event_listener(ev::resize, move |_| {
        if st.generator.get_untracked() {
            g.layout();
        }
    });
    let _ = window_event_listener(ev::paste, move |e: web_sys::ClipboardEvent| {
        if !st.generator.get_untracked() {
            return;
        }
        let file = e
            .clipboard_data()
            .and_then(|d| d.files())
            .and_then(|f| (0..f.length()).filter_map(|i| f.item(i)).find(|f| f.type_().starts_with("image/")));
        if let Some(f) = file {
            g.image_file(st, f);
        }
    });
    view! {
        <Show when=move || shown.get()>
            <div id="gen" class:hidden=move || !st.generator.get()>
                <GenMain />
                <GenPanel />
            </div>
        </Show>
    }
}

fn pad2(n: usize) -> String {
    format!("{n:02}")
}

#[component]
fn GenMain() -> impl IntoView {
    let st = use_store();
    let g = use_gen();
    let over = RwSignal::new(false);
    let dragging = RwSignal::new(false);
    let device = NodeRef::<leptos::html::Div>::new();
    let sel_pos = move || {
        let i = g.sel.get();
        if i == wr::WIDE {
            tr("Breit · Reihe 3 · Spalte 4–5").to_string()
        } else {
            trf!("Reihe {} · Spalte {}", i / wr::COLS + 1, i % wr::COLS + 1)
        }
    };
    let zoom = move || g.proj.with(|p| p.zoom);
    let down = move |e: web_sys::PointerEvent| {
        let (ox, oy) = g.proj.with_untracked(|p| (p.off_x, p.off_y));
        g.drag.set_value(Some(Drag { x: e.client_x() as f64, y: e.client_y() as f64, ox, oy, moved: false }));
        if let Some(d) = device.get_untracked() {
            let _ = d.set_pointer_capture(e.pointer_id());
        }
    };
    let moving = move |e: web_sys::PointerEvent| {
        let Some((x, y, ox, oy, moved)) = g.drag.with_value(|d| d.as_ref().map(|d| (d.x, d.y, d.ox, d.oy, d.moved)))
        else {
            return;
        };
        let (dx, dy) = (e.client_x() as f64 - x, e.client_y() as f64 - y);
        if !moved && dx.hypot(dy) < 4.0 {
            return;
        }
        g.drag.update_value(|d| {
            if let Some(d) = d {
                d.moved = true
            }
        });
        dragging.set(true);
        let Some((iw, ih)) = g.img_size.get_untracked() else { return };
        // screen pixels -> pixels of the picture -> offset fraction
        let shown_w = document()
            .get_element_by_id("gk0")
            .map(|c| c.get_bounding_client_rect().width())
            .filter(|w| *w > 0.0)
            .unwrap_or(1.0);
        g.proj.update(|p| {
            let scale = p.tile as f64 / shown_w;
            let (mx, my) = p.pan_room(iw, ih);
            if mx > 0.5 {
                p.off_x = (ox + dx * scale / mx).clamp(-1.0, 1.0);
            }
            if my > 0.5 {
                p.off_y = (oy + dy * scale / my).clamp(-1.0, 1.0);
            }
        });
    };
    let up = move |e: web_sys::PointerEvent| {
        let moved = g.drag.with_value(|d| d.as_ref().is_some_and(|d| d.moved));
        g.drag.set_value(None);
        dragging.set(false);
        if !moved
            && let Some(el) = document().element_from_point(e.client_x() as f32, e.client_y() as f32)
            && let Some(i) = el.get_attribute("data-i").and_then(|v| v.parse::<usize>().ok())
        {
            g.pane.set(Pane::Key);
            g.sel.set(i);
        }
    };
    let wheel = move |e: web_sys::WheelEvent| {
        e.prevent_default();
        let f = if e.delta_y() < 0.0 { 1.06 } else { 1.0 / 1.06 };
        g.proj.update(|p| p.zoom = (p.zoom * f).clamp(1.0, 4.0));
    };
    let canvas = move |i: usize| {
        let style = move || {
            let (d, dg) = g.disp.get();
            let w = if i == wr::WIDE { 2.0 * d + dg } else { d };
            format!(
                "--i:{};width:{w}px;height:{d}px;border-radius:{}px;{}{}",
                i % wr::COLS + i / wr::COLS,
                d * 0.06,
                if i == wr::WIDE { "grid-column:span 2;" } else { "" },
                if i == wr::HIDDEN { "display:none;" } else { "" }
            )
        };
        view! { <canvas id=format!("gk{i}") data-i=i.to_string() class:sel=move || g.sel.get() == i style=style></canvas> }
    };
    let dropped = move |e: ev::DragEvent| {
        e.prevent_default();
        over.set(false);
        if let Some(f) = e.data_transfer().and_then(|d| d.files()).and_then(|f| f.item(0)) {
            g.image_file(st, f);
        }
    };
    let drag_over = move |e: ev::DragEvent| {
        e.prevent_default();
        if e.data_transfer().is_some_and(|d| d.types().includes(&"Files".into(), 0)) {
            over.set(true);
        }
    };
    let icons_n = move || g.proj.with(|p| wr::keys().filter(|&i| p.tiles[i].icon.is_some()).count());
    view! {
        <div id="gMain" on:dragover=drag_over on:dragleave=move |e: ev::DragEvent| {
            if e.related_target().is_none() {
                over.set(false);
            }
        } on:drop=dropped>
            <div class="topbar">
                <span class="lbl">"Generator"</span>
                <span class="sl">"/"</span>
                <h1 id="gSelTitle">{move || trf!("Taste {}", pad2(g.sel.get() + 1))}</h1>
                <span id="gSelPos">{sel_pos}</span>
                <span class="grow"></span>
                <label>
                    <span>"Zoom"</span>
                    <input
                        type="range"
                        id="gZoom"
                        min="1"
                        max="4"
                        step="0.01"
                        prop:value=move || zoom().to_string()
                        style=move || format!("--p:{}%", (zoom() - 1.0) / 3.0 * 100.0)
                        on:input=move |e| {
                            let v: f64 = event_target_value(&e).parse().unwrap_or(1.0);
                            g.proj.update(|p| p.zoom = v);
                        }
                    />
                </label>
            </div>
            <div id="gStage" class:over=move || over.get()>
                <div id="gWrap">
                    <div
                        id="gDevice"
                        node_ref=device
                        class:dragging=move || dragging.get()
                        style=move || {
                            let (d, dg) = g.disp.get();
                            format!("grid-template-columns:repeat(5, {d}px);gap:{dg}px")
                        }
                        on:pointerdown=down
                        on:pointermove=moving
                        on:pointerup=up
                        on:wheel=wheel
                    >
                        {(0..wr::N).map(canvas).collect_view()}
                    </div>
                </div>
                <div id="gDropHint">{tr("Bild loslassen")}</div>
                <crate::deck::Toasts />
                <div id="gHint">{tr("Ziehen = verschieben · Mausrad = zoomen")} <br /> {tr("Bild hierher ziehen oder Strg+V")}</div>
            </div>
            <ExportBar icons_n=Signal::derive(icons_n) />
        </div>
    }
}

#[component]
fn ExportBar(icons_n: Signal<usize>) -> impl IntoView {
    let st = use_store();
    let g = use_gen();
    let busy = RwSignal::new(false);
    let armed = RwSignal::new(false);
    let to_deck = move || {
        let target = g.target.get_untracked();
        if target != "new" && !armed.get_untracked() {
            armed.set(true);
            set_timeout(move || armed.set(false), std::time::Duration::from_secs(3));
            return;
        }
        armed.set(false);
        busy.set(true);
        spawn_local(async move {
            let zip = js_sys::Uint8Array::from(g.zip().as_slice());
            let dir = g.edit.get_untracked().map(|(d, _)| d);
            let name = g.name.get_untracked().trim().to_string();
            let r = crate::wallpaper::deck_apply(st, target, zip.into(), &name, dir.as_deref()).await;
            if r.get("error").is_none() {
                let w = &r["wallpaper"];
                g.set_edit(Some((s(w, "dir").to_string(), s(w, "name").to_string())));
            }
            busy.set(false);
        });
    };
    let to_lib = move |_| {
        busy.set(true);
        spawn_local(async move {
            let zip = js_sys::Uint8Array::from(g.zip().as_slice());
            let dir = g.edit.get_untracked().map(|(d, _)| d);
            let name = g.name.get_untracked().trim().to_string();
            let r = crate::wallpaper::save(st, Some(zip.into()), &name, None, dir.as_deref()).await;
            if let Some(e) = r["error"].as_str() {
                st.toast(&trf!("Fehler: {}", e), true, None);
            } else {
                g.set_edit(Some((s(&r, "dir").to_string(), s(&r, "name").to_string())));
                let n = s(&r, "name");
                let msg = if r["updated"].as_bool().unwrap_or(false) {
                    let pages = r["pages"].as_u64().unwrap_or(0);
                    let extra = match pages {
                        0 => String::new(),
                        1 => tr(" · 1 Seite nachgezogen").into(),
                        k => trf!(" · {} Seiten nachgezogen", k),
                    };
                    trf!("Aktualisiert · {}{}", n, extra)
                } else if r["new"].as_bool().unwrap_or(false) {
                    trf!("In Bibliothek gespeichert · {}", n)
                } else {
                    trf!("Schon in der Bibliothek · {}", n)
                };
                st.toast(&(msg + &crate::wallpaper::anim_note(&r)), false, None);
            }
            busy.set(false);
        });
    };
    let target_label = move || {
        let t = g.target.get();
        targets(st).1.into_iter().find(|(id, _)| *id == t).map(|(_, l)| l.split(" · ").next().unwrap_or("").to_string())
    };
    let export_zip = move |_| {
        api::download(&g.zip(), "application/zip", "ulanzi-d200-keys.zip");
        st.toast(tr("14 Tasten als ZIP exportiert"), false, None);
    };
    let export_one = move |_| {
        let i = g.sel.get_untracked();
        if let Some(Some(t)) = g.tiles().get(i) {
            api::download(&t.encode_png().unwrap_or_default(), "image/png", &wr::file_name(i));
            st.toast(&trf!("Taste {} exportiert", wr::file_name(i)), false, None);
        }
    };
    let export_full = move |_| {
        let p = g.proj.get_untracked();
        let pm = wr::full_preview(&p, &g.tiles());
        api::download(&pm.encode_png().unwrap_or_default(), "image/png", "ulanzi-d200-preview.png");
        st.toast(tr("Gesamtvorschau exportiert"), false, None);
    };
    view! {
        <div id="gBar">
            <label>
                <span style="width:auto">"Name"</span>
                <input
                    type="text"
                    id="gName"
                    placeholder="Wallpaper"
                    title=tr("Unter diesem Namen landet das Wallpaper in der Bibliothek (Seite › Wallpaper)")
                    prop:value=move || g.name.get()
                    on:input=move |e| g.set_name(&event_target_value(&e))
                />
            </label>
            <label>
                <span style="width:auto">{tr("Ziel")}</span>
                <select
                    id="gTarget"
                    aria-label=tr("Deck-Seite")
                    prop:value=move || g.target.get()
                    on:change=move |e| g.target.set(event_target_value(&e))
                >
                    {move || {
                        let (prof, pages) = targets(st);
                        let t = g.target.get_untracked();
                        let mut v = vec![view! { <option value="new".to_string() selected=t == "new">{trf!("+ Neue Seite in „{}“", prof)}</option> }];
                        v.extend(pages.into_iter().map(|(id, l)| {
                            let sel = id == t;
                            view! { <option value=id selected=sel>{l}</option> }
                        }));
                        v.collect_view()
                    }}
                </select>
            </label>
            <button
                class="primary"
                class:arm=move || armed.get()
                disabled=move || busy.get()
                title=tr("Schneidet das Bild in die 14 Tasten und legt sie auf die gewählte Seite. Beschriftungen und Aktionen bleiben.")
                on:click=move |_| to_deck()
            >
                {move || {
                    if busy.get() {
                        view! { <i class="fa-solid fa-circle-notch fa-spin"></i> {tr(" Überträgt")} }.into_any()
                    } else if armed.get() {
                        trf!("Bilder auf „{}“ ersetzen?", target_label().unwrap_or_default()).into_any()
                    } else {
                        view! { <i class="fa-solid fa-arrow-right-to-bracket"></i> {tr(" Auf Deck legen")} }.into_any()
                    }
                }}
            </button>
            <button
                disabled=move || busy.get()
                title=tr("Nur in der Wallpaper-Bibliothek speichern. Später im Seite-Tab auf eine beliebige Seite legen.")
                on:click=to_lib
            >
                {move || {
                    if g.edit.get().is_some() {
                        view! { <i class="fa-solid fa-floppy-disk"></i> {tr(" Aktualisieren")} }.into_any()
                    } else {
                        view! { <i class="fa-solid fa-folder-plus"></i> {tr(" In Bibliothek")} }.into_any()
                    }
                }}
            </button>
            {move || {
                g.edit.get().map(|(_, n)| {
                    view! {
                        <span class="edittag" title=tr("Speichern aktualisiert dieses Wallpaper und alle Seiten, die es benutzen")>
                            <i class="fa-solid fa-pen"></i>
                            <span>{n}</span>
                            <button
                                class="icon ghost"
                                title=tr("Nicht mehr bearbeiten: als neues Wallpaper speichern")
                                on:click=move |_| {
                                    g.set_edit(None);
                                    st.toast(tr("Nächstes Speichern legt ein neues Wallpaper an"), false, None);
                                }
                            >
                                <i class="fa-solid fa-xmark"></i>
                            </button>
                        </span>
                    }
                })
            }}
            <span class="sep"></span>
            <button title=tr("key_01_r1c1.png … key_13_r3c3.png, breite Taste key_14_r3c4-5.png") on:click=export_zip>
                {tr("Alle 14 als ZIP")}
            </button>
            <button on:click=export_one>{tr("Ausgewählte Taste")}</button>
            <button on:click=export_full>{tr("Gesamtvorschau")}</button>
            <div class="stats">
                <div class="readout">"Icons" <b>{move || format!("{}/14", pad2(icons_n.get()))}</b></div>
                <div class="readout">
                    {tr("Bild")}
                    <b>
                        {move || g.img_size.get().map(|(w, h)| format!("{w}×{h}")).unwrap_or_else(|| "—".into())}
                        {move || {
                            let n = g.frames.get();
                            (n > 1).then(|| view! { " · " <i class="fa-solid fa-play"></i> {format!(" {n}")} })
                        }}
                    </b>
                </div>
            </div>
        </div>
    }
}

/// Reset button next to a setting.
fn reset(f: impl Fn() + 'static) -> impl IntoView {
    view! {
        <button class="reset" title=tr("Zurücksetzen") on:click=move |e| {
            e.prevent_default();
            f();
        }><i class="fa-solid fa-rotate-left"></i></button>
    }
}

/// A slider of the selected key.
fn tile_range(
    g: Gen,
    label: &'static str,
    min: f64,
    max: f64,
    get: fn(&Tile) -> f64,
    set: fn(&mut Tile, f64),
) -> impl IntoView {
    let val = move || g.proj.with(|p| get(&p.tiles[g.sel.get()]));
    let def = get(&Tile::default());
    view! {
        <label>
            <span>{label}</span>
            <input
                type="range"
                min=min.to_string()
                max=max.to_string()
                prop:value=move || val().to_string()
                style=move || format!("--p:{}%", (val() - min) / (max - min) * 100.0)
                on:input=move |e| {
                    let v: f64 = event_target_value(&e).parse().unwrap_or(def);
                    g.edit_tile(|t| set(t, v));
                }
            />
            {reset(move || g.edit_tile(|t| set(t, def)))}
        </label>
    }
}

fn tile_check(
    g: Gen,
    label: &'static str,
    title: &'static str,
    get: fn(&Tile) -> bool,
    set: fn(&mut Tile, bool),
) -> impl IntoView {
    let def = get(&Tile::default());
    view! {
        <label title=title>
            <span>{label}</span>
            <input
                type="checkbox"
                prop:checked=move || g.proj.with(|p| get(&p.tiles[g.sel.get()]))
                on:change=move |e| {
                    let v = event_target_checked(&e);
                    g.edit_tile(|t| set(t, v));
                }
            />
            {reset(move || g.edit_tile(|t| set(t, def)))}
        </label>
    }
}

#[component]
fn GenPanel() -> impl IntoView {
    let g = use_gen();
    let tab = move |p: Pane, label: Signal<String>| {
        view! {
            <button class="tab" class:on=move || g.pane.get() == p role="tab" on:click=move |_| g.pane.set(p)>
                {move || label.get()}
            </button>
        }
    };
    view! {
        <aside id="gPanel">
            <div class="tabs" role="tablist">
                {tab(Pane::Key, Signal::derive(move || trf!("Taste {}", pad2(g.sel.get() + 1))))}
                {tab(Pane::Img, Signal::derive(|| tr("Bild").to_string()))}
                {tab(Pane::Proj, Signal::derive(|| tr("Projekt").to_string()))}
            </div>
            <Show when=move || g.pane.get() == Pane::Key>
                <KeyPane />
            </Show>
            <Show when=move || g.pane.get() == Pane::Img>
                <ImgPane />
            </Show>
            <Show when=move || g.pane.get() == Pane::Proj>
                <ProjPane />
            </Show>
            <div class="pfoot">
                <span>{tr("Auswahl ")} <b>{move || pad2(g.sel.get() + 1)}</b></span>
                <span>{tr("Taste ")} <b>{move || g.proj.with(|p| p.tile)}</b> " px"</span>
                <span>{tr("Abstand ")} <b>{move || g.proj.with(|p| p.gap)}</b> " px"</span>
            </div>
        </aside>
    }
}

fn fa_class(style: &str) -> &'static str {
    match style {
        "regular" => "fa-regular",
        "brands" => "fa-brands",
        _ => "fa-solid",
    }
}

#[component]
fn KeyPane() -> impl IntoView {
    let g = use_gen();
    let style = RwSignal::new("solid".to_string());
    let search = RwSignal::new(String::new());
    let cur = move || g.proj.with(|p| p.tiles[g.sel.get()].icon.clone());
    let list = Memo::new(move |_| {
        let st = style.get();
        let q = search.get().trim().to_lowercase();
        g.icons.with(|i| {
            let Some(i) = i else { return (Vec::new(), 0) };
            let src = if st == "brands" { &i.brands } else { &i.solid };
            let all: Vec<&(String, u32)> = src.iter().filter(|(n, _)| q.is_empty() || n.contains(&q)).collect();
            let n = all.len();
            (all.into_iter().take(400).cloned().collect::<Vec<_>>(), n)
        })
    });
    let count = move || {
        let (shown, n) = list.with(|(l, n)| (l.len(), *n));
        if g.icons.with(Option::is_none) {
            tr("Icons werden geladen …").to_string()
        } else if n > shown {
            trf!("{} von {} – Suche verfeinern", shown, n)
        } else if style.get() == "regular" {
            trf!("{} Icons (in der Free-Version gibt es nicht alle als Regular – leere Kacheln fehlen)", n)
        } else {
            trf!("{} Icons", n)
        }
    };
    let apply_all = move |_| {
        g.proj.update(|p| {
            let src = p.tiles[g.sel.get_untracked()].clone();
            for t in &mut p.tiles {
                t.color = src.color.clone();
                t.size = src.size;
                t.dx = src.dx;
                t.dy = src.dy;
                t.shadow = src.shadow;
                t.invert = src.invert;
                t.label_size = src.label_size;
                t.label_pos = src.label_pos.clone();
                t.dim = src.dim;
            }
        });
    };
    let label = move || g.proj.with(|p| p.tiles[g.sel.get()].label.clone());
    view! {
        <div class="pane">
            <div id="gCurIcon">
                <div class="ibox">
                    {move || cur().map(|i| view! { <i class=format!("{} fa-{}", fa_class(&i.style), i.name)></i> })}
                </div>
                <div class="kinfo">
                    <span>{move || cur().map(|i| i.name).unwrap_or_else(|| tr("kein Icon").into())}</span>
                    <small>
                        {move || {
                            cur()
                                .map(|i| format!("Font Awesome · {}", i.style))
                                .unwrap_or_else(|| tr("Icon unten auswählen").into())
                        }}
                    </small>
                    <Show when=move || cur().is_some()>
                        <a class="lnk" style="margin-top:6px;align-self:flex-start" on:click=move |_| g.edit_tile(|t| t.icon = None)>
                            {tr("Icon entfernen")}
                        </a>
                    </Show>
                </div>
            </div>
            <div class="grp">"Icon"</div>
            <div class="row">
                <select style="flex:0 0 auto" prop:value=move || style.get() on:change=move |e| style.set(event_target_value(&e))>
                    <option value="solid">"Solid"</option>
                    <option value="regular">"Regular"</option>
                    <option value="brands">"Brands"</option>
                </select>
                <input
                    type="search"
                    placeholder=tr("Suchen: play, volume, claude…")
                    style="flex:1;width:auto"
                    prop:value=move || search.get()
                    on:input=move |e| search.set(event_target_value(&e))
                />
            </div>
            <div id="gIconGrid">
                <For each=move || list.get().0 key=|(n, _)| n.clone() let:ic>
                    {
                        let (name, code) = ic;
                        let n2 = name.clone();
                        let is_cur = move || {
                            let st = style.get();
                            cur().is_some_and(|c| c.name == n2 && c.style == st)
                        };
                        let n3 = name.clone();
                        let title = name.clone();
                        view! {
                            <button
                                title=title
                                class:cur=is_cur
                                on:click=move |_| {
                                    let icon = Icon { name: n3.clone(), code, style: style.get_untracked() };
                                    g.edit_tile(|t| t.icon = Some(icon));
                                }
                            >
                                <i class=move || format!("{} fa-{}", fa_class(&style.get()), name)></i>
                            </button>
                        }
                    }
                </For>
            </div>
            <div class="hint">{count}</div>
            <div class="grp">{tr("Darstellung")}</div>
            <label>
                <span>{tr("Farbe")}</span>
                <input
                    type="color"
                    prop:value=move || g.proj.with(|p| p.tiles[g.sel.get()].color.clone())
                    on:input=move |e| {
                        let v = event_target_value(&e);
                        g.edit_tile(|t| t.color = v);
                    }
                />
                {reset(move || g.edit_tile(|t| t.color = Tile::default().color))}
            </label>
            {tile_range(g, tr("Größe"), 10.0, 95.0, |t| t.size, |t, v| t.size = v)}
            {tile_range(g, tr("Versatz X"), -50.0, 50.0, |t| t.dx, |t, v| t.dx = v)}
            {tile_range(g, tr("Versatz Y"), -50.0, 50.0, |t| t.dy, |t, v| t.dy = v)}
            {tile_check(g, tr("Schatten"), "", |t| t.shadow, |t, v| t.shadow = v)}
            {tile_check(g, tr("Invertieren"), tr("Icon und Text zeigen den Hintergrund invertiert"), |t| t.invert, |t, v| t.invert = v)}
            <div class="grp">"Text"</div>
            <input
                type="text"
                placeholder=tr("Beschriftung (optional)")
                prop:value=label
                on:input=move |e| {
                    let v = event_target_value(&e);
                    g.edit_tile(|t| t.label = v);
                }
            />
            {tile_range(g, tr("Textgröße"), 6.0, 30.0, |t| t.label_size, |t, v| t.label_size = v)}
            <label>
                <span>"Position"</span>
                <select
                    prop:value=move || g.proj.with(|p| p.tiles[g.sel.get()].label_pos.clone())
                    on:change=move |e| {
                        let v = event_target_value(&e);
                        g.edit_tile(|t| t.label_pos = v);
                    }
                >
                    <option value="bottom">{tr("Unten")}</option>
                    <option value="top">{tr("Oben")}</option>
                    <option value="center">{tr("Mitte")}</option>
                </select>
                {reset(move || g.edit_tile(|t| t.label_pos = Tile::default().label_pos))}
            </label>
            <div class="grp">{tr("Hintergrund")}</div>
            {tile_range(g, tr("Abdunkeln"), 0.0, 90.0, |t| t.dim, |t, v| t.dim = v)}
            <div class="row" style="margin-top:6px">
                <button on:click=apply_all>{tr("Auf alle Tasten anwenden")}</button>
            </div>
            <p class="hint">
                {tr("Überträgt Farbe, Größe, Versatz, Schatten, Invertieren, Textgröße und Abdunkeln – nicht Icon/Text.")}
            </p>
        </div>
    }
}

#[component]
fn ImgPane() -> impl IntoView {
    let st = use_store();
    let g = use_gen();
    let file = NodeRef::<leptos::html::Input>::new();
    let off = move |label: &'static str, x: bool| {
        let val = move || g.proj.with(|p| if x { p.off_x } else { p.off_y });
        view! {
            <label>
                <span>{label}</span>
                <input
                    type="range"
                    min="-1"
                    max="1"
                    step="0.001"
                    prop:value=move || val().to_string()
                    style=move || format!("--p:{}%", (val() + 1.0) * 50.0)
                    on:input=move |e| {
                        let v: f64 = event_target_value(&e).parse().unwrap_or(0.0);
                        g.proj.update(|p| if x { p.off_x = v } else { p.off_y = v });
                    }
                />
                {reset(move || g.proj.update(|p| if x { p.off_x = 0.0 } else { p.off_y = 0.0 }))}
            </label>
        }
    };
    let num = move |label: &'static str, tile: bool| {
        view! {
            <label>
                <span>{label}</span>
                <input
                    type="number"
                    min=if tile { "32" } else { "0" }
                    max=if tile { "512" } else { "200" }
                    prop:value=move || g.proj.with(|p| if tile { p.tile } else { p.gap }).to_string()
                    on:change=move |e| {
                        let v = event_target_value(&e).parse::<f64>().map(|v| v.round() as i64).ok();
                        g.proj.update(|p| {
                            if tile {
                                p.tile = v.filter(|v| *v > 0).unwrap_or(196).clamp(32, 512) as u32;
                            } else {
                                p.gap = v.unwrap_or(0).clamp(0, 200) as u32;
                            }
                        });
                    }
                />
                {reset(move || g.proj.update(|p| if tile { p.tile = 196 } else { p.gap = 40 }))}
            </label>
        }
    };
    view! {
        <div class="pane">
            <div class="grp">{tr("Hintergrundbild")}</div>
            <div class="drop" on:click=move |_| { if let Some(f) = file.get() { f.click(); } }>
                <i class="fa-solid fa-arrow-down"></i>
                {tr("Bild hierher ziehen oder klicken")}
            </div>
            <input
                type="file"
                accept="image/*"
                hidden
                node_ref=file
                on:change=move |e| {
                    let input: web_sys::HtmlInputElement = event_target(&e);
                    if let Some(f) = input.files().and_then(|f| f.item(0)) {
                        g.image_file(st, f);
                    }
                    input.set_value("");
                }
            />
            {off("Pos. X", true)}
            {off("Pos. Y", false)}
            <div class="row">
                <button on:click=move |_| {
                    g.proj.update(|p| {
                        p.zoom = 1.0;
                        p.off_x = 0.0;
                        p.off_y = 0.0;
                    })
                }>{tr("Ausschnitt zurücksetzen")}</button>
            </div>
            <div class="grp">{tr("Raster")}</div>
            {num(tr("Tastengröße"), true)}
            {num(tr("Abstand"), false)}
            <label>
                <span>{tr("Hintergrund")}</span>
                <input
                    type="color"
                    prop:value=move || g.proj.with(|p| p.bg_color.clone())
                    on:input=move |e| {
                        let v = event_target_value(&e);
                        g.proj.update(|p| p.bg_color = v);
                    }
                />
                {reset(move || g.proj.update(|p| p.bg_color = "#000000".into()))}
            </label>
            <p class="hint">
                {tr("Abstand-Ausgleich: das Bild läuft „hinter“ den Lücken zwischen den Tasten weiter. 0 = exakt in 5×3 schneiden.")}
            </p>
        </div>
    }
}

#[component]
fn ProjPane() -> impl IntoView {
    let st = use_store();
    let g = use_gen();
    let file = NodeRef::<leptos::html::Input>::new();
    let save = move |_| {
        let j = g.snapshot(true).to_json(true).to_string();
        api::download(j.as_bytes(), "application/json", "ulanzi-d200-projekt.json");
        st.toast(tr("Projekt gespeichert"), false, None);
    };
    let load = move |e: ev::Event| {
        let input: web_sys::HtmlInputElement = event_target(&e);
        let Some(f) = input.files().and_then(|f| f.item(0)) else { return };
        input.set_value("");
        spawn_local(async move {
            let text = JsFuture::from(f.text()).await.ok().and_then(|v| v.as_string()).unwrap_or_default();
            match Project::parse(&text) {
                Some(p) => {
                    g.restore(st, p).await;
                    st.toast(&trf!("Projekt geladen · {}", f.name()), false, None);
                }
                None => st.toast(tr("Keine Projektdatei des Generators"), true, None),
            }
        });
    };
    let clear = move || {
        g.proj.update(|p| {
            for t in &mut p.tiles {
                t.icon = None;
                t.label.clear();
            }
        })
    };
    view! {
        <div class="pane">
            <div class="grp">{tr("Projekt")}</div>
            <div class="row">
                <button on:click=save>{tr("Speichern")}</button>
                <button on:click=move |_| { if let Some(f) = file.get() { f.click(); } }>{tr("Laden")}</button>
            </div>
            <input type="file" accept=".json" hidden node_ref=file on:change=load />
            <p class="hint">
                {tr("Speichert Bild, Ausschnitt und alle Tasten als ")} <code>".json"</code>
                {tr(". Der Stand wird außerdem automatisch im Browser gemerkt.")}
            </p>
            <div class="grp">"Export"</div>
            <p class="hint">
                <code>"key_01_r1c1.png"</code> " … " <code>"key_13_r3c3.png"</code> {tr(", breite Taste ")}
                <code>"key_14_r3c4-5.png"</code>
            </p>
            <div class="grp">{tr("Zurücksetzen")}</div>
            <div class="hazard"></div>
            <div class="row">
                <crate::panel::ConfirmButton label=tr("Alle Icons entfernen") confirm=tr("Wirklich alle Icons und Texte entfernen?") on=clear />
            </div>
        </div>
    }
}

/// Open a wallpaper of the library in the generator.
pub async fn edit(st: Store, g: Gen, dir: String, name: String) {
    let Some(p) =
        api::get_text(&format!("/wallpapers/{}/project.json", api::enc(&dir))).await.and_then(|t| Project::parse(&t))
    else {
        st.toast(tr("Kein Generator-Projekt zu diesem Wallpaper"), true, None);
        return;
    };
    st.preferred.set_value(Some(st.page.get_untracked()));
    st.close_all();
    g.restored.set(true); // the start-up restore must not overwrite it
    st.generator.set(true);
    g.restore(st, p).await;
    g.set_name(&name);
    g.set_edit(Some((dir, name.clone())));
    g.pane.set(Pane::Img);
    st.toast(&trf!("Bearbeite „{}“", name), false, None);
}
