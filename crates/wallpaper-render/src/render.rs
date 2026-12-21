//! Drawing, following the canvas calls of the classic generator (renderTile in index.html) and how Chromium
//! carries them out: `drawImage` with high-quality smoothing, `fillText` with the em-box baselines and
//! `maxWidth`, `shadowBlur` (sigma = blur / 2), `difference` + `destination-in` for invert.

use rustybuzz::ttf_parser::{GlyphId, OutlineBuilder};
use tiny_skia::{
    Color, FillRule, FilterQuality, Paint, PathBuilder, Pixmap, PixmapPaint, PremultipliedColorU8, Transform,
};

use crate::{COLS, Project, Tile, keys};

/// The fonts of the generator: Font Awesome Free (solid 900, regular 400, brands 400) and the label font
/// (Selawik Semibold, metric-compatible with the Segoe UI the classic generator used).
pub struct Fonts {
    pub solid: Vec<u8>,
    pub regular: Vec<u8>,
    pub brands: Vec<u8>,
    pub label: Vec<u8>,
}

impl Fonts {
    /// The file names under which the UI serves them (`/app/assets/gen/…`), in the order of the fields.
    pub const FILES: [&'static str; 4] =
        ["fa-solid-900.ttf", "fa-regular-400.ttf", "fa-brands-400.ttf", "selawik-semibold.ttf"];

    #[cfg(feature = "embed-fonts")]
    pub fn embedded() -> Fonts {
        Fonts {
            solid: include_bytes!("../fonts/fa-solid-900.ttf").to_vec(),
            regular: include_bytes!("../fonts/fa-regular-400.ttf").to_vec(),
            brands: include_bytes!("../fonts/fa-brands-400.ttf").to_vec(),
            label: include_bytes!("../fonts/selawik-semibold.ttf").to_vec(),
        }
    }

    fn icon(&self, style: &str) -> &[u8] {
        match style {
            "regular" => &self.regular,
            "brands" => &self.brands,
            _ => &self.solid,
        }
    }
}

/// The background picture, premultiplied, with smaller copies (halved each time) for strong downscaling.
pub struct Source {
    levels: Vec<Pixmap>,
}

impl Source {
    /// From straight (not premultiplied) RGBA, as the browser's `getImageData` and most decoders give it.
    pub fn from_rgba(w: u32, h: u32, rgba: &[u8]) -> Option<Source> {
        if w == 0 || h == 0 || rgba.len() != (w as usize) * (h as usize) * 4 {
            return None;
        }
        let mut pm = Pixmap::new(w, h)?;
        let (px, _) = rgba.as_chunks::<4>();
        for (d, [r, g, b, a]) in pm.pixels_mut().iter_mut().zip(px) {
            *d = tiny_skia::ColorU8::from_rgba(*r, *g, *b, *a).premultiply();
        }
        let mut levels = vec![pm];
        loop {
            let last = levels.last().expect("level");
            let (w, h) = (last.width() / 2, last.height() / 2);
            if w < 16 || h < 16 {
                break;
            }
            let half = halve(last, w, h);
            levels.push(half);
        }
        Some(Source { levels })
    }

    pub fn width(&self) -> u32 {
        self.levels[0].width()
    }

    pub fn height(&self) -> u32 {
        self.levels[0].height()
    }
}

/// 2x2 box filter.
fn halve(src: &Pixmap, w: u32, h: u32) -> Pixmap {
    let mut out = Pixmap::new(w, h).expect("size");
    let sw = src.width() as usize;
    let s = src.pixels();
    let o = out.pixels_mut();
    for y in 0..h as usize {
        for x in 0..w as usize {
            let i = 2 * y * sw + 2 * x;
            let px = [s[i], s[i + 1], s[i + sw], s[i + sw + 1]];
            let avg =
                |f: fn(&PremultipliedColorU8) -> u8| ((px.iter().map(|p| f(p) as u32).sum::<u32>() + 2) / 4) as u8;
            let (r, g, b, a) = (avg(|p| p.red()), avg(|p| p.green()), avg(|p| p.blue()), avg(|p| p.alpha()));
            o[y * w as usize + x] = PremultipliedColorU8::from_rgba(r, g, b, a).expect("premultiplied");
        }
    }
    out
}

/// "#rrggbb" / "#rgb"; anything else is white.
fn color(s: &str) -> Color {
    let h = s.trim().trim_start_matches('#');
    let hex = |i: usize, n: usize| u8::from_str_radix(&h[i..i + n], 16).ok();
    let rgb = match h.len() {
        6 => (hex(0, 2), hex(2, 2), hex(4, 2)),
        3 => (hex(0, 1).map(|v| v * 17), hex(1, 1).map(|v| v * 17), hex(2, 1).map(|v| v * 17)),
        _ => (None, None, None),
    };
    match rgb {
        (Some(r), Some(g), Some(b)) => Color::from_rgba8(r, g, b, 255),
        _ => Color::WHITE,
    }
}

/// The whole picture: background colour, then the picture scaled to cover it (times zoom), moved by offX/offY.
pub fn background(p: &Project, src: Option<&Source>) -> Pixmap {
    let (w, h) = p.size();
    let mut pm = Pixmap::new(w, h).expect("size");
    pm.fill(color(&p.bg_color));
    let Some(src) = src else { return pm };
    let (wf, hf) = (w as f64, h as f64);
    let (iw, ih) = (src.width() as f64, src.height() as f64);
    let cover = (wf / iw).max(hf / ih) * p.zoom;
    let (dw, dh) = (iw * cover, ih * cover);
    let (max_x, max_y) = ((dw - wf) / 2.0, (dh - hf) / 2.0);
    let x = (wf - dw) / 2.0 + p.off_x * max_x;
    let y = (hf - dh) / 2.0 + p.off_y * max_y;
    // the smallest copy that is still at least as big as needed, then at most halve it with a filter
    let level =
        src.levels.iter().rev().find(|l| l.width() as f64 >= dw && l.height() as f64 >= dh).unwrap_or(&src.levels[0]);
    let (sx, sy) = (dw / level.width() as f64, dh / level.height() as f64);
    if sx <= 1.0 && sy <= 1.0 {
        // the usual case (picture larger than the deck): bilinear in integers
        bilinear_over(&mut pm, level, x, y, sx, sy);
        return pm;
    }
    // enlarged: bicubic (Mitchell), as the canvas does with imageSmoothingQuality "high"
    bicubic_over(&mut pm, level, x, y, sx, sy);
    pm
}

/// Source pixel and weight (0..=256 for the right/lower one) per output pixel along one axis; None outside.
fn taps(n: u32, src_n: u32, off: f64, scale: f64) -> Vec<Option<(usize, usize, u32)>> {
    (0..n)
        .map(|i| {
            let f = (i as f64 + 0.5 - off) / scale - 0.5;
            if f < -0.5 || f > src_n as f64 - 0.5 {
                return None;
            }
            let f = f.clamp(0.0, (src_n - 1) as f64);
            let a = f.floor() as usize;
            let b = (a + 1).min(src_n as usize - 1);
            Some((a, b, ((f - a as f64) * 256.0).round() as u32))
        })
        .collect()
}

/// Draw `src` scaled by (sx, sy) at (x, y) over `dst` (source-over), bilinear, sampling at pixel centres.
fn bilinear_over(dst: &mut Pixmap, src: &Pixmap, x: f64, y: f64, sx: f64, sy: f64) {
    let (dw, dh) = (dst.width(), dst.height());
    let cols = taps(dw, src.width(), x, sx);
    let rows = taps(dh, src.height(), y, sy);
    let sw = src.width() as usize;
    let s = src.pixels();
    let d = dst.pixels_mut();
    let ch = |p: PremultipliedColorU8| [p.red() as u32, p.green() as u32, p.blue() as u32, p.alpha() as u32];
    for (yy, row) in rows.iter().enumerate() {
        let Some((r0, r1, wy)) = *row else { continue };
        for (xx, col) in cols.iter().enumerate() {
            let Some((c0, c1, wx)) = *col else { continue };
            let (p00, p01, p10, p11) =
                (ch(s[r0 * sw + c0]), ch(s[r0 * sw + c1]), ch(s[r1 * sw + c0]), ch(s[r1 * sw + c1]));
            let mut o = [0u32; 4];
            for k in 0..4 {
                let top = p00[k] * (256 - wx) + p01[k] * wx;
                let bot = p10[k] * (256 - wx) + p11[k] * wx;
                o[k] = (top * (256 - wy) + bot * wy + (1 << 15)) >> 16;
            }
            let di = yy * dw as usize + xx;
            d[di] = blend(d[di], o[0], o[1], o[2], o[3].min(255));
        }
    }
}

/// Premultiplied source-over of one pixel.
fn blend(dst: PremultipliedColorU8, r: u32, g: u32, b: u32, a: u32) -> PremultipliedColorU8 {
    if a >= 255 {
        return PremultipliedColorU8::from_rgba(r.min(255) as u8, g.min(255) as u8, b.min(255) as u8, 255)
            .expect("premultiplied");
    }
    let k = 255 - a;
    let mix = |v: u32, dv: u8| (v + (dv as u32 * k + 127) / 255).min(255);
    let na = mix(a, dst.alpha());
    let c = |v: u32, dv: u8| mix(v, dv).min(na) as u8;
    PremultipliedColorU8::from_rgba(c(r, dst.red()), c(g, dst.green()), c(b, dst.blue()), na as u8)
        .expect("premultiplied")
}

/// Mitchell-Netravali filter (B = C = 1/3).
fn mitchell(x: f32) -> f32 {
    let (b, c) = (1.0 / 3.0, 1.0 / 3.0);
    let x = x.abs();
    if x < 1.0 {
        ((12.0 - 9.0 * b - 6.0 * c) * x * x * x + (-18.0 + 12.0 * b + 6.0 * c) * x * x + (6.0 - 2.0 * b)) / 6.0
    } else if x < 2.0 {
        ((-b - 6.0 * c) * x * x * x + (6.0 * b + 30.0 * c) * x * x + (-12.0 * b - 48.0 * c) * x + (8.0 * b + 24.0 * c))
            / 6.0
    } else {
        0.0
    }
}

/// Four source indices and weights per output pixel along one axis; None outside the picture.
fn cubic_taps(n: u32, src_n: u32, off: f64, scale: f64) -> Vec<Option<([usize; 4], [f32; 4])>> {
    let last = src_n as isize - 1;
    (0..n)
        .map(|i| {
            let f = (i as f64 + 0.5 - off) / scale - 0.5;
            if f < -0.5 || f > src_n as f64 - 0.5 {
                return None;
            }
            let base = f.floor();
            let t = (f - base) as f32;
            let b = base as isize;
            let idx = [b - 1, b, b + 1, b + 2].map(|v| v.clamp(0, last) as usize);
            let w = [mitchell(t + 1.0), mitchell(t), mitchell(1.0 - t), mitchell(2.0 - t)];
            let sum: f32 = w.iter().sum();
            Some((idx, w.map(|v| v / sum)))
        })
        .collect()
}

/// Draw `src` enlarged by (sx, sy) at (x, y) over `dst`: separable bicubic, rows first.
fn bicubic_over(dst: &mut Pixmap, src: &Pixmap, x: f64, y: f64, sx: f64, sy: f64) {
    let (dw, dh) = (dst.width() as usize, dst.height() as usize);
    let cols = cubic_taps(dw as u32, src.width(), x, sx);
    let rows = cubic_taps(dh as u32, src.height(), y, sy);
    let sw = src.width() as usize;
    let s = src.pixels();
    // the source rows the output needs, each filtered horizontally once
    let (lo, hi) = rows.iter().flatten().fold((usize::MAX, 0), |(lo, hi), (idx, _)| (lo.min(idx[0]), hi.max(idx[3])));
    if lo > hi {
        return;
    }
    let mut tmp = vec![[0f32; 4]; (hi - lo + 1) * dw];
    for r in lo..=hi {
        let line = &s[r * sw..(r + 1) * sw];
        let out = &mut tmp[(r - lo) * dw..(r - lo + 1) * dw];
        for (o, col) in out.iter_mut().zip(&cols) {
            let Some((idx, w)) = col else { continue };
            let mut v = [0f32; 4];
            for k in 0..4 {
                let p = line[idx[k]];
                v[0] += p.red() as f32 * w[k];
                v[1] += p.green() as f32 * w[k];
                v[2] += p.blue() as f32 * w[k];
                v[3] += p.alpha() as f32 * w[k];
            }
            *o = v;
        }
    }
    let d = dst.pixels_mut();
    for (yy, row) in rows.iter().enumerate() {
        let Some((idx, w)) = row else { continue };
        for (xx, col) in cols.iter().enumerate() {
            if col.is_none() {
                continue;
            }
            let mut v = [0f32; 4];
            for k in 0..4 {
                let t = tmp[(idx[k] - lo) * dw + xx];
                for (c, tv) in v.iter_mut().zip(t) {
                    *c += tv * w[k];
                }
            }
            let a = v[3].round().clamp(0.0, 255.0);
            let ch = |c: f32| c.round().clamp(0.0, a) as u32;
            let di = yy * dw + xx;
            d[di] = blend(d[di], ch(v[0]), ch(v[1]), ch(v[2]), a as u32);
        }
    }
}

struct Outline<'a> {
    pb: &'a mut PathBuilder,
    /// font units -> pixels: x = ox + gx * s, y = oy - gy * sy
    ox: f32,
    oy: f32,
    sx: f32,
    sy: f32,
}

impl Outline<'_> {
    fn p(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.sx, self.oy - y * self.sy)
    }
}

impl OutlineBuilder for Outline<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.move_to(x, y);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.p(x, y);
        self.pb.line_to(x, y);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b) = self.p(x1, y1);
        let (x, y) = self.p(x, y);
        self.pb.quad_to(a, b, x, y);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (a, b) = self.p(x1, y1);
        let (c, d) = self.p(x2, y2);
        let (x, y) = self.p(x, y);
        self.pb.cubic_to(a, b, c, d, x, y);
    }
    fn close(&mut self) {
        self.pb.close();
    }
}

#[derive(Clone, Copy)]
enum Align {
    Top,
    Middle,
    Bottom,
}

/// Chromium's canvas baselines: the em box from OS/2 typo ascender/descender, scaled so that both add up to
/// the font size. Returns how far the alphabetic baseline lies below `y` (for textBaseline top/middle/bottom).
fn baseline_shift(face: &rustybuzz::Face, px: f32, align: Align) -> f32 {
    let (a, d) = match (face.typographic_ascender(), face.typographic_descender()) {
        (Some(a), Some(d)) if a > 0 => (a as f32, -(d as f32)),
        _ => (face.ascender() as f32, -(face.descender() as f32)),
    };
    let asc = if a + d > 0.0 { a * px / (a + d) } else { px * 0.8 };
    let desc = px - asc;
    match align {
        Align::Top => asc,
        Align::Middle => (asc - desc) / 2.0,
        Align::Bottom => -desc,
    }
}

/// `fillText(text, cx, y, maxWidth)` with textAlign center: the glyph outlines as a path.
#[allow(clippy::too_many_arguments)]
fn text_path(
    pb: &mut PathBuilder,
    font: &[u8],
    text: &str,
    px: f32,
    cx: f32,
    y: f32,
    align: Align,
    max_w: Option<f32>,
) {
    let Some(face) = rustybuzz::Face::from_slice(font, 0) else { return };
    let mut buf = rustybuzz::UnicodeBuffer::new();
    buf.push_str(text);
    let shaped = rustybuzz::shape(&face, &[], buf);
    let s = px / face.units_per_em() as f32;
    let width: f32 = shaped.glyph_positions().iter().map(|p| p.x_advance as f32 * s).sum();
    // wider than maxWidth: squeezed horizontally, like the canvas does
    let sx = match max_w {
        Some(m) if width > m && width > 0.0 => s * m / width,
        _ => s,
    };
    let baseline = y + baseline_shift(&face, px, align);
    let mut x = cx - width * (sx / s) / 2.0;
    for (info, pos) in shaped.glyph_infos().iter().zip(shaped.glyph_positions()) {
        if info.glyph_id != 0 {
            let mut o =
                Outline { pb, ox: x + pos.x_offset as f32 * sx, oy: baseline - pos.y_offset as f32 * s, sx, sy: s };
            face.outline_glyph(GlyphId(info.glyph_id as u16), &mut o);
        }
        x += pos.x_advance as f32 * sx;
    }
}

/// One icon glyph by code point (no shaping, like a single character in fillText).
fn icon_path(pb: &mut PathBuilder, font: &[u8], code: u32, px: f32, cx: f32, cy: f32) {
    let Some(face) = rustybuzz::Face::from_slice(font, 0) else { return };
    let Some(g) = char::from_u32(code).and_then(|c| face.glyph_index(c)) else { return };
    let s = px / face.units_per_em() as f32;
    let adv = face.glyph_hor_advance(g).unwrap_or(0) as f32 * s;
    let mut o = Outline { pb, ox: cx - adv / 2.0, oy: cy + baseline_shift(&face, px, Align::Middle), sx: s, sy: s };
    face.outline_glyph(g, &mut o);
}

/// One box blur pass over a line: window of `d` samples starting `left` before each output (outside = 0).
fn box_pass(src: &[f32], dst: &mut [f32], d: usize, left: usize) {
    let n = src.len();
    let mut sum = 0.0f32;
    // window for output 0 is [-left, d - 1 - left]
    sum += src[..d.saturating_sub(left).min(n)].iter().sum::<f32>();
    let inv = 1.0 / d as f32;
    for i in 0..n {
        dst[i] = sum * inv;
        // slide: add i + d - left, drop i - left
        let add = i + d - left;
        if add < n {
            sum += src[add];
        }
        if i >= left {
            sum -= src[i - left];
        }
    }
}

/// Gaussian blur of an alpha plane as browsers do it: three box blurs per direction
/// (d = floor(sigma * 3 * sqrt(2 pi) / 4 + 0.5), SVG feGaussianBlur).
fn blur(a: &mut [f32], w: usize, h: usize, sigma: f32) {
    if sigma < 0.5 {
        return;
    }
    let d = (sigma * 3.0 * (2.0 * std::f32::consts::PI).sqrt() / 4.0 + 0.5).floor() as usize;
    let passes: [(usize, usize); 3] =
        if d % 2 == 1 { [(d, d / 2); 3] } else { [(d, d / 2), (d, d / 2 - 1), (d + 1, d / 2)] };
    let mut line = vec![0f32; w.max(h)];
    let mut tmp = vec![0f32; w.max(h)];
    for y in 0..h {
        line[..w].copy_from_slice(&a[y * w..(y + 1) * w]);
        for (dd, l) in passes {
            box_pass(&line[..w], &mut tmp[..w], dd, l);
            line[..w].copy_from_slice(&tmp[..w]);
        }
        a[y * w..(y + 1) * w].copy_from_slice(&line[..w]);
    }
    for x in 0..w {
        for y in 0..h {
            line[y] = a[y * w + x];
        }
        for (dd, l) in passes {
            box_pass(&line[..h], &mut tmp[..h], dd, l);
            line[..h].copy_from_slice(&tmp[..h]);
        }
        for y in 0..h {
            a[y * w + x] = line[y];
        }
    }
}

/// Bounding box of the drawn pixels (x0, y0, x1, y1), exclusive.
fn ink_box(pm: &Pixmap) -> Option<(usize, usize, usize, usize)> {
    let w = pm.width() as usize;
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, p) in pm.pixels().iter().enumerate() {
        if p.alpha() > 0 {
            let (x, y) = (i % w, i / w);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    (x1 > x0).then_some((x0, y0, x1, y1))
}

/// Drop shadow of `layer` (rgba(0,0,0,.6), blur t*0.04, offset y t*0.01, like shadowColor / shadowBlur /
/// shadowOffsetY) drawn onto `ctx`, the layer placed at (dx, dy).
fn shadow(ctx: &mut Pixmap, layer: &Pixmap, dx: i32, dy: i32, t: f32) {
    let Some((x0, y0, x1, y1)) = ink_box(layer) else { return };
    let sigma = t * 0.04 / 2.0;
    let m = (sigma * 3.0).ceil() as usize + 2;
    let (lw, lh) = (layer.width() as usize, layer.height() as usize);
    let (x0, y0, x1, y1) = (x0.saturating_sub(m), y0.saturating_sub(m), (x1 + m).min(lw), (y1 + m).min(lh));
    let (w, h) = (x1 - x0, y1 - y0);
    let px = layer.pixels();
    let mut a = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            a[y * w + x] = px[(y0 + y) * lw + x0 + x].alpha() as f32 / 255.0;
        }
    }
    blur(&mut a, w, h, sigma);
    let mut sh = Pixmap::new(w as u32, h as u32).expect("size");
    for (d, v) in sh.pixels_mut().iter_mut().zip(&a) {
        let al = (v * 0.6 * 255.0).round().clamp(0.0, 255.0) as u8;
        *d = PremultipliedColorU8::from_rgba(0, 0, 0, al).expect("premultiplied");
    }
    let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
    let tf = Transform::from_translate((dx + x0 as i32) as f32, (dy + y0 as i32) as f32 + t * 0.01);
    ctx.draw_pixmap(0, 0, sh.as_ref(), &paint, tf, None);
}

/// Icon and label of a key as paths (pixel coordinates of the key, shifted by `m`).
fn glyphs(d: &Tile, fonts: &Fonts, t: f32, w: f32, m: f32) -> (Option<tiny_skia::Path>, Option<tiny_skia::Path>) {
    let cx = w / 2.0;
    let has_label = !d.label.trim().is_empty();
    let icon = d.icon.as_ref().and_then(|ic| {
        let mut pb = PathBuilder::new();
        let px = t * d.size as f32 / 100.0;
        let mut cy = t / 2.0 + t * d.dy as f32 / 100.0;
        if has_label && d.label_pos == "bottom" {
            cy -= t * d.label_size as f32 / 200.0;
        }
        if has_label && d.label_pos == "top" {
            cy += t * d.label_size as f32 / 200.0;
        }
        icon_path(&mut pb, fonts.icon(&ic.style), ic.code, px, m + cx + t * d.dx as f32 / 100.0, m + cy);
        pb.finish()
    });
    let label = has_label.then(|| {
        let mut pb = PathBuilder::new();
        let px = t * d.label_size as f32 / 100.0;
        let pad = t * 0.07;
        let (y, align) = match d.label_pos.as_str() {
            "top" => (pad, Align::Top),
            "center" => {
                let below = if d.icon.is_some() { t * d.size as f32 / 200.0 + px * 0.7 } else { 0.0 };
                (t / 2.0 + below, Align::Middle)
            }
            _ => (t - pad, Align::Bottom),
        };
        text_path(&mut pb, &fonts.label, &d.label, px, m + cx, m + y, align, Some(w - pad));
        pb.finish()
    });
    (icon, label.flatten())
}

/// What a key draws over its part of the picture: independent of the picture, so the preview keeps it while
/// the picture is moved. Source-over is associative, so drawing it at once gives the same as drawing each
/// part onto the picture.
pub struct Overlay {
    /// icon and label with their shadows (invert: only the shadow)
    layer: Option<Pixmap>,
    /// invert: where icon and label show the inverted picture
    mask: Option<Pixmap>,
}

/// The overlay of key `i` (needs the fonts; the picture does not matter).
pub fn overlay(p: &Project, i: usize, fonts: &Fonts) -> Overlay {
    let none = Overlay { layer: None, mask: None };
    let Some(d) = p.tiles.get(i) else { return none };
    if d.icon.is_none() && d.label.trim().is_empty() {
        return none;
    }
    let (w, t) = (p.key_width(i), p.tile);
    let tf = t as f32;
    let fill = |pm: &mut Pixmap, path: &tiny_skia::Path, col: Color| {
        let mut paint = Paint::default();
        paint.set_color(col);
        paint.anti_alias = true;
        pm.fill_path(path, &paint, FillRule::Winding, Transform::identity(), None);
    };
    let mut layer = Pixmap::new(w, t).expect("size");
    if !d.invert {
        // each fillText on its own layer with a margin, so the shadow of a glyph reaching out of the key still
        // falls into it; the label always has a shadow, the icon only with "Schatten"
        let m = (tf * 0.04 * 1.5 + tf * 0.01).ceil() as i32 + 1;
        let (icon, label) = glyphs(d, fonts, tf, w as f32, m as f32);
        let col = color(&d.color);
        for (path, with_shadow) in [(icon, d.shadow), (label, true)] {
            let Some(path) = path else { continue };
            let mut g = Pixmap::new(w + 2 * m as u32, t + 2 * m as u32).expect("size");
            fill(&mut g, &path, col);
            if with_shadow {
                shadow(&mut layer, &g, -m, -m, tf);
            }
            layer.draw_pixmap(-m, -m, g.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        return Overlay { layer: Some(layer), mask: None };
    }
    // invert: icon and label as a white mask; its shadow comes from the masked (inverted) picture, whose alpha
    // is the mask's
    let (icon, label) = glyphs(d, fonts, tf, w as f32, 0.0);
    let mut mask = Pixmap::new(w, t).expect("size");
    for path in [icon, label].into_iter().flatten() {
        fill(&mut mask, &path, Color::WHITE);
    }
    if d.shadow {
        shadow(&mut layer, &mask, 0, 0, tf);
    }
    Overlay { layer: Some(layer), mask: Some(mask) }
}

/// Key `i` from the whole picture and its overlay: its part of the picture, darkened, icon and label.
pub fn compose(p: &Project, i: usize, bg: &Pixmap, ov: &Overlay) -> Pixmap {
    let (t, g) = (p.tile as i32, p.gap as i32);
    let (c, r) = ((i % COLS) as i32, (i / COLS) as i32);
    let w = p.key_width(i);
    let mut ctx = Pixmap::new(w, p.tile).expect("size");
    // its part of the picture: a plain copy (whole pixels)
    let (bw, x0, y0) = (bg.width() as usize, (c * (t + g)) as usize, (r * (t + g)) as usize);
    let wu = w as usize;
    for (row, out) in ctx.pixels_mut().chunks_exact_mut(wu).enumerate() {
        let start = (y0 + row) * bw + x0;
        if let Some(src) = bg.pixels().get(start..start + wu) {
            out.copy_from_slice(src);
        }
    }
    let Some(d) = p.tiles.get(i) else { return ctx };
    if d.dim > 0.0 {
        // fillRect with rgba(0,0,0,dim): source-over of black
        let k = 255 - ((d.dim / 100.0).clamp(0.0, 1.0) * 255.0).round() as u32;
        let sc = |v: u8| ((v as u32 * k + 127) / 255) as u8;
        let ka = 255 - k;
        for px in ctx.pixels_mut() {
            let a = (ka + px.alpha() as u32 * k / 255).min(255) as u8;
            *px =
                PremultipliedColorU8::from_rgba(sc(px.red()), sc(px.green()), sc(px.blue()), a).expect("premultiplied");
        }
    }
    if ov.layer.is_none() && ov.mask.is_none() {
        return ctx;
    }
    let inv = ov.mask.as_ref().map(|mask| {
        let mut inv = ctx.clone();
        for (px, mk) in inv.pixels_mut().iter_mut().zip(mask.pixels()) {
            // difference with opaque white gives 1 - colour at alpha 1 (premultiplied); destination-in then
            // keeps only what the mask covers
            let k = mk.alpha() as u32;
            let sc = |v: u8| ((v as u32 * k + 127) / 255) as u8;
            let (r, g, b) = (255 - px.red(), 255 - px.green(), 255 - px.blue());
            *px = PremultipliedColorU8::from_rgba(sc(r), sc(g), sc(b), sc(255)).expect("premultiplied");
        }
        inv
    });
    let k = ((d.opacity / 100.0).clamp(0.0, 1.0) * 255.0).round() as u32;
    let plain = (k < 255).then(|| ctx.clone());
    for pm in [ov.layer.as_ref(), inv.as_ref()].into_iter().flatten() {
        over(&mut ctx, pm);
    }
    // opacity of the whole overlay: a mix of the key with and without it, so the shadow does not show through
    // the icon
    if let Some(plain) = plain {
        for (px, p) in ctx.pixels_mut().iter_mut().zip(plain.pixels()) {
            let mix = |a: u8, b: u8| ((a as u32 * k + b as u32 * (255 - k) + 127) / 255) as u8;
            let a = mix(px.alpha(), p.alpha());
            let c = |x: u8, y: u8| mix(x, y).min(a);
            *px = PremultipliedColorU8::from_rgba(
                c(px.red(), p.red()),
                c(px.green(), p.green()),
                c(px.blue(), p.blue()),
                a,
            )
            .expect("premultiplied");
        }
    }
    ctx
}

/// Source-over of a same-sized layer (premultiplied), skipping its transparent pixels.
fn over(dst: &mut Pixmap, src: &Pixmap) {
    for (d, s) in dst.pixels_mut().iter_mut().zip(src.pixels()) {
        let sa = s.alpha() as u32;
        if sa == 0 {
            continue;
        }
        if sa == 255 {
            *d = *s;
            continue;
        }
        let k = 255 - sa;
        let mix = |sv: u8, dv: u8| (sv as u32 + (dv as u32 * k + 127) / 255).min(255) as u8;
        let a = mix(s.alpha(), d.alpha());
        let c = |sv: u8, dv: u8| mix(sv, dv).min(a);
        *d = PremultipliedColorU8::from_rgba(c(s.red(), d.red()), c(s.green(), d.green()), c(s.blue(), d.blue()), a)
            .expect("premultiplied");
    }
}

/// One key: its part of the picture, darkened, with icon and label.
pub fn tile(p: &Project, i: usize, bg: &Pixmap, fonts: &Fonts) -> Pixmap {
    compose(p, i, bg, &overlay(p, i, fonts))
}

/// "Gesamtvorschau": all keys on a dark device with gaps.
pub fn full_preview(p: &Project, tiles: &[Option<Pixmap>]) -> Pixmap {
    let t = p.tile;
    let g = p.gap.max((t as f32 * 0.08).round() as u32);
    let (w, h) = (COLS as u32 * t + (COLS as u32 + 1) * g, crate::ROWS as u32 * t + (crate::ROWS as u32 + 1) * g);
    let mut pm = Pixmap::new(w, h).expect("size");
    pm.fill(Color::from_rgba8(0x0b, 0x0c, 0x0f, 255));
    for i in keys() {
        if let Some(Some(tp)) = tiles.get(i) {
            let (c, r) = ((i % COLS) as u32, (i / COLS) as u32);
            let (x, y) = (g + c * (t + g), g + r * (t + g));
            pm.draw_pixmap(x as i32, y as i32, tp.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
    }
    pm
}

#[cfg(all(test, feature = "embed-fonts"))]
mod tests {
    use super::*;
    use crate::{Icon, WIDE};

    fn ink(pm: &Pixmap) -> (f32, f32, usize) {
        // centre of the bright pixels
        let (mut sx, mut sy, mut n) = (0.0, 0.0, 0usize);
        for (i, p) in pm.pixels().iter().enumerate() {
            if p.red() > 128 {
                sx += (i % pm.width() as usize) as f32;
                sy += (i / pm.width() as usize) as f32;
                n += 1;
            }
        }
        (sx / n.max(1) as f32, sy / n.max(1) as f32, n)
    }

    #[test]
    fn icon_is_centred() {
        let fonts = Fonts::embedded();
        let mut p = Project::default();
        // fa-square (solid): a filled square, symmetric
        p.tiles[0].icon = Some(Icon { name: "square".into(), code: 0xf0c8, style: "solid".into() });
        p.tiles[0].shadow = false;
        let bg = background(&p, None);
        let t = tile(&p, 0, &bg, &fonts);
        let (x, y, n) = ink(&t);
        assert!(n > 1000, "icon drawn");
        assert!((x - 97.5).abs() < 1.5 && (y - 97.5).abs() < 3.0, "centre {x},{y}");
    }

    #[test]
    fn label_dim_invert_and_wide_key() {
        let fonts = Fonts::embedded();
        let mut p = Project { bg_color: "#808080".into(), ..Project::default() };
        p.tiles[WIDE].label = "Hallo Welt".into();
        p.tiles[WIDE].dim = 50.0;
        p.tiles[2].icon = Some(Icon { name: "play".into(), code: 0xf04b, style: "solid".into() });
        p.tiles[2].invert = true;
        let bg = background(&p, None);
        let wide = tile(&p, WIDE, &bg, &fonts);
        assert_eq!((wide.width(), wide.height()), (2 * 196 + 40, 196));
        // dimmed grey
        let px = wide.pixel(5, 5).unwrap();
        assert!((px.red() as i32 - 64).abs() <= 1, "{}", px.red());
        let (_, y, n) = ink(&wide);
        assert!(n > 100 && y > 140.0, "label at the bottom: {y}");
        let inv = tile(&p, 2, &bg, &fonts);
        // inside the icon the grey is inverted (127), outside it stays 128
        let c = inv.pixel(98, 98).unwrap();
        assert!((c.red() as i32 - 127).abs() <= 1, "{}", c.red());
        assert_eq!(inv.pixel(3, 3).unwrap().red(), 128);
    }

    #[test]
    fn opacity_lets_the_picture_through() {
        let fonts = Fonts::embedded();
        let mut p = Project { bg_color: "#404040".into(), ..Project::default() };
        p.tiles[0].icon = Some(Icon { name: "square".into(), code: 0xf0c8, style: "solid".into() });
        p.tiles[1] = p.tiles[0].clone();
        p.tiles[1].invert = true;
        let bg = background(&p, None);
        // in the middle of the icon: white (or the inverted 191) over 64
        let mut at = |i: usize, opacity: f64| {
            p.tiles[i].opacity = opacity;
            tile(&p, i, &bg, &fonts).pixel(98, 98).unwrap().red() as i32
        };
        for (i, opacity, want) in
            [(0, 100.0, 255), (0, 50.0, 160), (0, 0.0, 64), (1, 100.0, 191), (1, 50.0, 128), (1, 0.0, 64)]
        {
            let got = at(i, opacity);
            assert!((got - want).abs() <= 2, "key {i} at {opacity} %: {got}, not {want}");
        }
    }

    #[test]
    fn picture_covers_and_moves() {
        // 4x2 picture: left half red, right half blue
        let mut rgba = Vec::new();
        for _y in 0..2 {
            for x in 0..4 {
                rgba.extend_from_slice(if x < 2 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
            }
        }
        let src = Source::from_rgba(4, 2, &rgba).unwrap();
        let mut p = Project::default();
        let bg = background(&p, Some(&src));
        let (w, h) = p.size();
        assert_eq!((bg.width(), bg.height()), (w, h));
        assert!(bg.pixel(10, 10).unwrap().red() > 200);
        assert!(bg.pixel(w - 10, 10).unwrap().blue() > 200);
        // zoomed in and moved fully to the right edge of the picture: only blue
        p.zoom = 3.0;
        p.off_x = -1.0;
        let bg = background(&p, Some(&src));
        assert!(bg.pixel(10, 10).unwrap().blue() > 200);
    }
}
