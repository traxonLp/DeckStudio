//! Animated WebP for the D200: animated wallpapers and animated WebP keys.
//!
//! Checked on a D200 (Dec 2026): the device plays animated WebPs that sit in the page ZIP as
//! Images/<md5>.webp, up to 300 KB per key like GIFs (295 KB plays, 310 KB shows a yellow "?"). Every
//! key plays on its own clock, so keys only stay in step if every frame of every key lasts the same:
//! libwebp's animation encoder merges unchanged frames into longer ones, which made a wallpaper fall
//! apart within seconds. So the files are put together here: each frame is encoded with libwebp on its
//! own (only the part that changed), a frame without change becomes one transparent pixel. All 14 keys
//! share one timeline of up to 15 fps: on a D200 15 fps played evenly even with every pixel of every key
//! changing (8.9 Mpx/s), 20 fps stuttered with full motion and was borderline with a third of it, so the
//! limit is the frame rate, not the amount of pixels.
//! WebP is about 20 times smaller than GIF for picture content (47 KB vs 980 KB for 60 frames of a key).

use std::io::Cursor;

use anyhow::{anyhow, bail};
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::imageops::FilterType;
use image::{AnimationDecoder, Frame, RgbaImage};
use serde_json::{Value, json};
use wallpaper_render as wr;

use crate::images;
use crate::wallpapers::{self as wp, Tiles};

/// Largest animated WebP of a key; the same limit as for GIFs.
pub const WEBP_MAX: usize = 300 * 1024;
/// The wide key. Ulanzi Studio allows 600 KB for wide GIFs; 619 KB was too much on a D200.
pub const WEBP_MAX_WIDE: usize = 580 * 1024;
/// Shortest frame: 15 fps, what a D200 plays evenly on all 14 keys. Slower sources keep their own pace.
pub const FRAME_MS: u32 = 66;
/// Longest timeline in frames; longer clips get longer frames instead of being cut.
pub const MAX_FRAMES: usize = 120;
/// Quality steps tried before frames are dropped.
const QUALITY: [f32; 5] = [80.0, 70.0, 60.0, 50.0, 40.0];
/// A pixel counts as changed when a channel moved by more than this (lossy anyway).
const TOL: u8 = 4;

pub fn is_animated(data: &[u8]) -> bool {
    wr::anim_frames(data) > 1
}

pub fn is_webp(data: &[u8]) -> bool {
    data.len() >= 12 && data.starts_with(b"RIFF") && &data[8..12] == b"WEBP"
}

pub fn is_animated_webp(data: &[u8]) -> bool {
    is_webp(data) && is_animated(data)
}

// ---------- the WebP file ----------

fn chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(tag);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

fn u24(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes()[..3]);
}

/// The bitstream chunks (ALPH, VP8, VP8L) of a still WebP file, as they go into an ANMF chunk.
fn bitstream(file: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 12;
    while i + 8 <= file.len() {
        let len = u32::from_le_bytes([file[i + 4], file[i + 5], file[i + 6], file[i + 7]]) as usize;
        let end = (i + 8 + len + (len & 1)).min(file.len());
        if matches!(&file[i..i + 4], b"ALPH" | b"VP8 " | b"VP8L") {
            out.extend_from_slice(&file[i..end]);
        }
        i = end;
    }
    out
}

struct Anmf {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    blend: bool,
    data: Vec<u8>,
}

/// One looping animation, every frame `ms` long.
fn mux(w: u32, h: u32, frames: &[Anmf], ms: u32, alpha: bool) -> Vec<u8> {
    let mut body = b"WEBP".to_vec();
    let mut vp8x = vec![0x02 | if alpha { 0x10 } else { 0 }, 0, 0, 0];
    u24(&mut vp8x, w - 1);
    u24(&mut vp8x, h - 1);
    chunk(&mut body, b"VP8X", &vp8x);
    chunk(&mut body, b"ANIM", &[0, 0, 0, 0, 0, 0]); // background (a hint only), loop forever
    for f in frames {
        let mut a = Vec::with_capacity(16 + f.data.len());
        u24(&mut a, f.x / 2);
        u24(&mut a, f.y / 2);
        u24(&mut a, f.w - 1);
        u24(&mut a, f.h - 1);
        u24(&mut a, ms);
        a.push(if f.blend { 0 } else { 0x02 }); // dispose: keep
        a.extend_from_slice(&f.data);
        chunk(&mut body, b"ANMF", &a);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn has_alpha(img: &RgbaImage) -> bool {
    img.pixels().any(|p| p[3] < 255)
}

/// A still WebP file.
fn encode_webp(img: &RgbaImage, q: f32) -> Vec<u8> {
    let file = if has_alpha(img) {
        webp::Encoder::from_rgba(img.as_raw(), img.width(), img.height()).encode(q)
    } else {
        let rgb: Vec<u8> = img.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
        webp::Encoder::from_rgb(&rgb, img.width(), img.height()).encode(q)
    };
    file.to_vec()
}

fn lossy(img: &RgbaImage, q: f32) -> Vec<u8> {
    bitstream(&encode_webp(img, q))
}

/// For sending key images: a PNG as a still WebP of the same size, if that is smaller. None for
/// everything else (GIFs and WebPs stay as they are). Quality 90: on a D200 a wallpaper page went from 602 to
/// 112 KB and was sent in 34 instead of 103 ms.
pub fn still_webp(png: &[u8]) -> Option<Vec<u8>> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let webp = encode_webp(&images::decode(png).ok()?.to_rgba8(), 90.0);
    (is_webp(&webp) && webp.len() < png.len()).then_some(webp)
}

/// Animated WebP, every frame `ms` long. Opaque frames store only the rectangle that changed since the
/// picture shown before (a frame without change: one transparent pixel, blended, so the frame count and
/// timing stay); frames with transparency are stored whole.
pub fn encode(frames: &[RgbaImage], ms: u32, q: f32) -> Vec<u8> {
    let (w, h) = frames[0].dimensions();
    let alpha = frames.iter().any(has_alpha);
    let mut out = Vec::with_capacity(frames.len());
    let mut shown: Option<RgbaImage> = None;
    for f in frames {
        let full = |data| Anmf { x: 0, y: 0, w, h, blend: false, data };
        match shown.as_mut().filter(|_| !alpha) {
            None => {
                out.push(full(lossy(f, q)));
                shown = Some(f.clone());
            }
            Some(s) => {
                let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
                for (x, y, p) in f.enumerate_pixels() {
                    let o = s.get_pixel(x, y);
                    if p.0.iter().zip(o.0).any(|(a, b)| a.abs_diff(b) > TOL) {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                    }
                }
                if x1 == 0 {
                    let px = webp::Encoder::from_rgba(&[0, 0, 0, 0], 1, 1).encode_lossless();
                    out.push(Anmf { x: 0, y: 0, w: 1, h: 1, blend: true, data: bitstream(&px) });
                    continue;
                }
                // frame offsets are stored halved
                let (x0, y0) = (x0 & !1, y0 & !1);
                let part = image::imageops::crop_imm(f, x0, y0, x1 - x0, y1 - y0).to_image();
                image::imageops::replace(s, &part, x0 as i64, y0 as i64);
                out.push(Anmf { x: x0, y: y0, w: x1 - x0, h: y1 - y0, blend: false, data: lossy(&part, q) });
            }
        }
    }
    mux(w, h, &out, ms, alpha || out.iter().any(|f| f.blend))
}

/// Encodes every key at the best quality that fits its limit. All keys drop the same frames, so they stay
/// in step: if one key does not fit even at the lowest quality, every key keeps only every 2nd (3rd, ...)
/// frame, each lasting that much longer. keys: (frames, size limit). -> (files, frame ms, frames per key)
pub fn fit(keys: &[(Vec<RgbaImage>, usize)], ms: u32) -> anyhow::Result<(Vec<Vec<u8>>, u32, usize)> {
    let n = keys.iter().map(|(f, _)| f.len()).max().ok_or_else(|| anyhow!("no keys"))?;
    let mut step = 1;
    loop {
        let one = |(frames, max): &(Vec<RgbaImage>, usize)| -> Result<Vec<u8>, usize> {
            let picked: Vec<RgbaImage> = frames.iter().step_by(step).cloned().collect();
            let mut len = 0;
            for q in QUALITY {
                let out = encode(&picked, ms * step as u32, q);
                if out.len() <= *max {
                    return Ok(out);
                }
                len = out.len();
            }
            Err(len * 100 / max) // percent of the limit at the lowest quality
        };
        let results: Vec<Result<Vec<u8>, usize>> = std::thread::scope(|s| {
            let hs: Vec<_> = keys.iter().map(|k| s.spawn(move || one(k))).collect();
            hs.into_iter().map(|h| h.join().unwrap_or(Err(usize::MAX))).collect()
        });
        let worst = results.iter().filter_map(|r| r.as_ref().err().copied()).max();
        match worst {
            None => {
                let files = results.into_iter().map(|r| r.unwrap_or_default()).collect();
                return Ok((files, ms * step as u32, n.div_ceil(step)));
            }
            Some(_) if step >= n => bail!(i18n::tr("Die Animation ist zu groß, auch mit nur einem Bild")),
            // the size is roughly proportional to the frame count
            Some(pct) => step = (step + 1).max(step * pct.min(10_000) / 100 + 1).min(n),
        }
    }
}

// ---------- animated sources ----------

fn frames_of(data: &[u8]) -> anyhow::Result<Box<dyn Iterator<Item = image::ImageResult<Frame>> + '_>> {
    Ok(if images::is_gif(data) {
        Box::new(GifDecoder::new(Cursor::new(data))?.into_frames())
    } else if is_webp(data) {
        Box::new(WebPDecoder::new(Cursor::new(data))?.into_frames())
    } else {
        bail!("not an animated GIF or WebP")
    })
}

fn delay_ms(f: &Frame) -> u32 {
    let (n, d) = f.delay().numer_denom_ms();
    let ms = n / d.max(1);
    // like browsers: 0 or 10 ms means "as fast as you like", shown at 100 ms
    if ms <= 10 { 100 } else { ms }
}

/// The source frames on one timeline of equal frames: (frame length in ms, picture of each frame after
/// `fit`). Two passes, so only the frames that are used are kept in memory.
pub fn timeline<T: Clone>(
    data: &[u8],
    base_ms: u32,
    mut fit: impl FnMut(&RgbaImage) -> T,
) -> anyhow::Result<(u32, Vec<T>)> {
    let (mut total, mut shortest) = (0u64, u32::MAX);
    for f in frames_of(data)? {
        let d = delay_ms(&f?);
        total += d as u64;
        shortest = shortest.min(d);
    }
    // a source slower than base_ms keeps its pace (no repeated frames); a long one gets longer frames
    let ms = (base_ms.max(shortest) as u64).max(total.div_ceil(MAX_FRAMES as u64).div_ceil(10) * 10) as u32;
    let n = ((total as f64 / ms as f64).round() as usize).clamp(1, MAX_FRAMES);
    let mut out = Vec::with_capacity(n);
    let mut start = 0u64;
    for f in frames_of(data)? {
        let f = f?;
        let end = start + delay_ms(&f) as u64;
        // every output frame whose start falls into this source frame shows it
        let mut made: Option<T> = None;
        while out.len() < n && (out.len() as u64 * ms as u64) < end {
            let t = made.get_or_insert_with(|| fit(f.buffer())).clone();
            out.push(t);
        }
        start = end;
    }
    if out.is_empty() {
        bail!("no frames");
    }
    while out.len() < n {
        out.push(out.last().expect("frame").clone());
    }
    Ok((ms, out))
}

/// An animated GIF or WebP for a key: kept byte for byte if it is a WebP that `keep`s its size and fits
/// `max`, otherwise every frame goes through `fit` and is encoded as a WebP that fits.
pub fn key_webp(
    data: &[u8],
    keep: impl Fn(u32, u32) -> bool,
    max: usize,
    fit_frame: impl Fn(&RgbaImage) -> RgbaImage,
) -> anyhow::Result<Vec<u8>> {
    if is_animated_webp(data) && data.len() <= max {
        let (w, h) = (u24_at(data, 24) + 1, u24_at(data, 27) + 1);
        if keep(w, h) {
            return Ok(data.to_vec());
        }
    }
    let (ms, frames) = timeline(data, FRAME_MS, fit_frame)?;
    let (mut files, ..) = fit(&[(frames, max)], ms)?;
    Ok(files.remove(0))
}

fn u24_at(d: &[u8], i: usize) -> u32 {
    d.get(i..i + 3).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], 0]))
}

// ---------- animated wallpapers ----------

fn data_url_bytes(url: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let (head, body) = url.strip_prefix("data:")?.split_once(',')?;
    if !head.contains(";base64") {
        return None;
    }
    base64::engine::general_purpose::STANDARD.decode(body.trim()).ok()
}

fn to_rgba(pm: &wr::Pixmap) -> RgbaImage {
    let mut px = pm.data().to_vec();
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(pm.width(), pm.height(), px).expect("pixmap size")
}

/// A generator wallpaper whose picture is animated: renders every frame like the generator does
/// (picture, then icons and labels on top) and replaces the PNG tiles by animated WebPs.
/// None if the picture is not animated. -> {"frames", "fps", "kb"}
pub fn animate_tiles(files: &mut Tiles, project: &[u8]) -> anyhow::Result<Option<Value>> {
    let Some(p) = std::str::from_utf8(project).ok().and_then(wr::Project::parse) else { return Ok(None) };
    let Some(data) = p.image.as_deref().and_then(data_url_bytes).filter(|d| is_animated(d)) else {
        return Ok(None);
    };
    let (webps, ms, n) = render_wallpaper(&p, &data, FRAME_MS)?;
    files.retain(|name, _| wp::key_of(name).is_none());
    let mut bytes = 0;
    for (i, data) in webps {
        let (c, r) = ((i % wr::COLS) as u8, (i / wr::COLS) as u8);
        bytes += data.len();
        files.insert(wp::tile_name(c, r, &data), data);
    }
    Ok(Some(json!({"frames": n, "fps": (1000.0 / ms as f64).round(), "kb": bytes / 1024})))
}

/// The 14 keys of a wallpaper with an animated picture, as animated WebPs: [(tile index, webp)], frame ms,
/// frames.
type KeyWebps = Vec<(usize, Vec<u8>)>;

fn render_wallpaper(p: &wr::Project, data: &[u8], base_ms: u32) -> anyhow::Result<(KeyWebps, u32, usize)> {
    let fonts = wr::Fonts::embedded();
    let keys: Vec<usize> = wr::keys().collect();
    let ovs: Vec<wr::Overlay> = keys.iter().map(|&i| wr::overlay(p, i, &fonts)).collect();
    let icon = d200_proto::ICON;
    // tile size on the device: keys 196 px, the wide key as wide as it is in the picture
    let size = |i: usize| {
        let w = p.key_width(i) as f64 * icon as f64 / p.tile as f64;
        (if i == wr::WIDE { w.round() as u32 } else { icon }, icon)
    };
    let render = |frame: &RgbaImage| -> Vec<RgbaImage> {
        let src = wr::Source::from_rgba(frame.width(), frame.height(), frame.as_raw());
        let bg = wr::background(p, src.as_ref());
        keys.iter()
            .zip(&ovs)
            .map(|(&i, ov)| {
                let t = to_rgba(&wr::compose(p, i, &bg, ov));
                let (w, h) = size(i);
                if t.dimensions() == (w, h) { t } else { image::imageops::resize(&t, w, h, FilterType::Triangle) }
            })
            .collect()
    };
    let (ms, frames) = timeline(data, base_ms, |f| std::sync::Arc::new(render(f)))?;
    let per_key: Vec<(Vec<RgbaImage>, usize)> = keys
        .iter()
        .enumerate()
        .map(|(k, &i)| {
            let max = if i == wr::WIDE { WEBP_MAX_WIDE } else { WEBP_MAX };
            (frames.iter().map(|f| f[k].clone()).collect(), max)
        })
        .collect();
    drop(frames);
    let (webps, ms, n) = fit(&per_key, ms)?;
    Ok((keys.into_iter().zip(webps).collect(), ms, n))
}

/// Pixels the device decodes per frame, on average: the area of every ANMF frame of the file / frames.
#[cfg(test)]
fn pixels_per_frame(webp: &[u8]) -> f64 {
    let (mut i, mut px, mut n) = (12, 0u64, 0u64);
    while i + 8 <= webp.len() {
        let len = u32::from_le_bytes([webp[i + 4], webp[i + 5], webp[i + 6], webp[i + 7]]) as usize;
        if &webp[i..i + 4] == b"ANMF" {
            px += (u24_at(webp, i + 14) as u64 + 1) * (u24_at(webp, i + 17) as u64 + 1);
            n += 1;
        }
        i += 8 + len + (len & 1);
    }
    px as f64 / n.max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(n: usize, w: u32, h: u32, still_bg: bool) -> Vec<RgbaImage> {
        (0..n)
            .map(|i| {
                RgbaImage::from_fn(w, h, |x, y| {
                    let bg = if still_bg { (x * 3 + y) as u8 } else { (x + y + i as u32 * 7) as u8 };
                    let ball = (x as i32 - (i as i32 * 9) % w as i32).abs() < 12 && y.abs_diff(h / 2) < 12;
                    if ball { image::Rgba([255, 200, 40, 255]) } else { image::Rgba([bg, 80, 255 - bg, 255]) }
                })
            })
            .collect()
    }

    fn decode_all(data: &[u8]) -> Vec<(RgbaImage, u32)> {
        WebPDecoder::new(Cursor::new(data))
            .unwrap()
            .into_frames()
            .map(|f| {
                let f = f.unwrap();
                let ms = delay_ms(&f);
                (f.into_buffer(), ms)
            })
            .collect()
    }

    #[test]
    fn every_frame_stays_and_lasts_the_same() {
        // a still background: libwebp's own encoder would merge most of these frames
        let frames = clip(30, 196, 196, true);
        let mut frames = frames;
        frames[10] = frames[9].clone(); // no change at all
        let out = encode(&frames, 100, 80.0);
        assert!(is_animated_webp(&out));
        assert_eq!(wr::anim_frames(&out), 30);
        let back = decode_all(&out);
        assert_eq!(back.len(), 30);
        assert!(back.iter().all(|(_, ms)| *ms == 100));
        for ((img, _), src) in back.iter().zip(&frames) {
            let diff: u64 = img.as_raw().iter().zip(src.as_raw()).map(|(a, b)| a.abs_diff(*b) as u64).sum();
            assert!(diff / (196 * 196 * 4) < 8, "frame differs too much");
        }
    }

    #[test]
    fn fit_drops_frames_for_all_keys_alike() {
        let a = clip(40, 196, 196, false);
        let b = clip(40, 196, 196, true);
        let small = encode(&a, 100, 40.0).len();
        let (files, ms, n) = fit(&[(a, small / 3), (b, WEBP_MAX)], 100).unwrap();
        assert!(ms > 100 && n < 40);
        assert!(files[0].len() <= small / 3);
        assert_eq!(wr::anim_frames(&files[0]), n);
        assert_eq!(wr::anim_frames(&files[1]), n);
    }

    #[test]
    fn animated_wallpaper() {
        use base64::Engine;
        let src = encode(&clip(30, 600, 350, false), 100, 90.0);
        let url = format!("data:image/webp;base64,{}", base64::engine::general_purpose::STANDARD.encode(&src));
        let mut p = wr::Project::default();
        p.tiles[0].label = "Hi".into();
        p.image = Some(url);
        let mut files = Tiles::new();
        files.insert("key_01_r1c1.png".into(), b"still".to_vec());
        files.insert("project.json".into(), b"{}".to_vec());
        let t = std::time::Instant::now();
        let info = animate_tiles(&mut files, p.to_json(true).to_string().as_bytes()).unwrap().unwrap();
        eprintln!("{info} in {:?}", t.elapsed());
        assert_eq!(info["frames"], 30);
        assert_eq!(files.keys().filter(|f| f.ends_with(".webp")).count(), 14);
        assert!(files.contains_key("project.json") && !files.contains_key("key_01_r1c1.png"));
        let wide = &files["key_14_r3c4-5.webp"];
        assert_eq!(u24_at(wide, 24) + 1, 2 * 196 + 40);
        for (f, d) in files.iter().filter(|(f, _)| f.ends_with(".webp")) {
            assert_eq!(wr::anim_frames(d), 30, "{f}");
            assert!(d.len() <= WEBP_MAX_WIDE);
        }
        // a still picture: nothing to do
        p.image = None;
        assert!(animate_tiles(&mut files, p.to_json(true).to_string().as_bytes()).unwrap().is_none());
    }

    /// Hardware probe, not a test: PROBE_SRC=<gif/webp> PROBE_OUT=<dir> PROBE_MS=100,80,66
    /// cargo test -p deckd --release probe_fps -- --ignored --nocapture
    /// writes <dir>/<ms>/<c>_<r>__.webp for `cargo run -p d200-hid --example image-probe -- <dir>/<ms>`.
    #[test]
    #[ignore]
    fn probe_fps() {
        let src = std::fs::read(std::env::var("PROBE_SRC").unwrap()).unwrap();
        let out = std::path::PathBuf::from(std::env::var("PROBE_OUT").unwrap());
        for ms in std::env::var("PROBE_MS").unwrap().split(',').map(|m| m.trim().parse::<u32>().unwrap()) {
            let (webps, got, n) = render_wallpaper(&wr::Project::default(), &src, ms).unwrap();
            let dir = out.join(ms.to_string());
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (mut kb, mut px) = (0, 0.0);
            for (i, d) in &webps {
                kb += d.len() / 1024;
                px += pixels_per_frame(d);
                std::fs::write(dir.join(format!("{}_{}__.webp", i % wr::COLS, i / wr::COLS)), d).unwrap();
            }
            let mpx = px * 1000.0 / got as f64 / 1e6;
            eprintln!("{ms} ms -> {got} ms x {n} frames, {kb} KB, {px:.0} px/frame, {mpx:.2} Mpx/s");
        }
    }

    #[test]
    fn timeline_resamples_to_equal_frames() {
        // GIF with 3 frames of 50, 250, 100 ms -> 4 frames of 100 ms: 0, 1, 1, 2 (by start time)
        let mut gif = Vec::new();
        {
            let mut e = gif::Encoder::new(&mut gif, 4, 4, &[0, 0, 0, 255, 255, 255, 255, 0, 0, 0, 0, 255]).unwrap();
            e.set_repeat(gif::Repeat::Infinite).unwrap();
            for (i, d) in [(0u8, 5u16), (1, 25), (2, 10)] {
                let f =
                    gif::Frame { width: 4, height: 4, delay: d, buffer: vec![i + 1; 16].into(), ..Default::default() };
                e.write_frame(&f).unwrap();
            }
        }
        let (ms, frames) = timeline(&gif, 100, |f| f.get_pixel(0, 0).0).unwrap();
        assert_eq!(ms, 100);
        let (white, red, blue) = ([255, 255, 255, 255], [255, 0, 0, 255], [0, 0, 255, 255]);
        assert_eq!(frames, vec![white, red, red, blue]);
        // shortest source frame 50 ms, faster than 15 fps: 66 ms frames over the 400 ms
        let (ms, frames) = timeline(&gif, FRAME_MS, |f| f.get_pixel(0, 0).0).unwrap();
        assert_eq!((ms, frames.len()), (66, 6));
        // a source of 200 ms frames keeps them
        let mut slow = Vec::new();
        {
            let mut e = gif::Encoder::new(&mut slow, 2, 2, &[0, 0, 0, 255, 255, 255]).unwrap();
            for i in 0..3u8 {
                let f =
                    gif::Frame { width: 2, height: 2, delay: 20, buffer: vec![i % 2; 4].into(), ..Default::default() };
                e.write_frame(&f).unwrap();
            }
        }
        let (ms, frames) = timeline(&slow, FRAME_MS, |f| f.get_pixel(0, 0).0).unwrap();
        assert_eq!((ms, frames.len()), (200, 3));
    }
}
