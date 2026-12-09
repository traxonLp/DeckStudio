//! Image helpers: decode anything (PNG/JPEG/GIF/WebP/BMP/ICO/SVG), scale to key size, encode PNG.
//! Animated GIFs stay GIFs: the D200 plays them itself (Ulanzi Studio puts them into the page ZIP as is).

use std::io::Cursor;
use std::path::Path;
use std::sync::OnceLock;

use base64::Engine;
use image::codecs::gif::GifDecoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::imageops::FilterType as Resize;
use image::{AnimationDecoder, DynamicImage, ImageEncoder, RgbaImage};
use sha1::{Digest, Sha1};

use crate::anim;

pub const ICON: u32 = d200_proto::ICON;

/// Largest key GIF. Ulanzi Studio uses 300 KB (BaseEditor) and 600 KB for the wide key
/// (SystemSmallWindowsEditor); on a D200 a 258 KB GIF plays, a 301 KB one shows a yellow "?".
pub const GIF_MAX: usize = 300 * 1024;
pub const GIF_MAX_WIDE: usize = 600 * 1024;
/// Ulanzi Studio scales key GIFs to 299x299; the device plays GIFs up to that size as they are, square or not.
pub const GIF_SIDE: u32 = 299;
/// Quality steps tried before frames are dropped: (palette colors, tolerance). From the second frame
/// on only pixels whose color moved by more than the tolerance are stored. On a D200, 64 colors with
/// tolerance 24 (26 of 51 frames in 242 KB) looked better than 17 full frames or tolerance 16.
const GIF_QUALITY: [(usize, u8); 4] = [(255, 0), (128, 8), (64, 16), (64, 24)];

pub fn encode_png(img: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Best, FilterType::Adaptive)
        .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8)
        .expect("png to memory");
    out
}

/// SVG/XML by content (Ulanzi profiles contain SVGs saved as .png).
pub fn is_svg(data: &[u8]) -> bool {
    let head = &data[..data.len().min(200)];
    let s = String::from_utf8_lossy(head);
    let s = s.trim_start_matches('\u{feff}').trim_start();
    s.starts_with("<svg") || s.starts_with("<?xml")
}

pub fn decode(data: &[u8]) -> anyhow::Result<DynamicImage> {
    // first frame for animated GIFs
    Ok(image::ImageReader::new(Cursor::new(data)).with_guessed_format()?.decode()?)
}

pub fn is_gif(data: &[u8]) -> bool {
    data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a")
}

/// A GIF with more than one frame (a single-frame GIF is handled like any still image).
pub fn is_animated_gif(data: &[u8]) -> bool {
    is_gif(data) && GifDecoder::new(Cursor::new(data)).is_ok_and(|d| d.into_frames().take(2).count() > 1)
}

/// A GIF the device shows as it is (any shape).
pub fn small_gif(w: u32, h: u32) -> bool {
    w <= GIF_SIDE && h <= GIF_SIDE
}

/// Frames mapped onto one shared palette of up to 255 colors; index `colors` is transparent.
struct Indexed {
    palette: Vec<u8>,
    frames: Vec<Vec<u8>>,
}

fn index_frames(frames: &[RgbaImage], colors: usize) -> Indexed {
    let opaque = |p: &&image::Rgba<u8>| p[3] >= 128;
    let mut sample: Vec<u8> =
        frames.iter().flat_map(|f| f.pixels()).filter(opaque).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
    if sample.is_empty() {
        sample = vec![0, 0, 0, 255];
    }
    let nq = color_quant::NeuQuant::new(10, colors, &sample);
    let index =
        |p: &image::Rgba<u8>| if opaque(&p) { nq.index_of(&[p[0], p[1], p[2], 255]) as u8 } else { colors as u8 };
    Indexed { palette: nq.color_map_rgb(), frames: frames.iter().map(|f| f.pixels().map(index).collect()).collect() }
}

/// `picked`: (frame, delay in ms). Opaque frames store only what moved by more than `tol` since the
/// shown picture (the rest stays, transparent); frames with transparency are written whole and
/// cleared after showing, because there a kept pixel could not be told from a transparent one.
fn encode_indexed(
    ix: &Indexed,
    (w, h): (u16, u16),
    picked: &[(usize, u32)],
    tol: u8,
    alpha: bool,
) -> anyhow::Result<Vec<u8>> {
    let t = (ix.palette.len() / 3) as u8;
    let mut pal = ix.palette.clone();
    pal.extend([0, 0, 0]);
    let color = |i: u8| &pal[i as usize * 3..i as usize * 3 + 3];
    let mut out = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut out, w, h, &pal)?;
        enc.set_repeat(gif::Repeat::Infinite)?;
        let mut shown: Option<Vec<u8>> = None;
        for &(fi, ms) in picked {
            let idx = &ix.frames[fi];
            let mut frame = gif::Frame {
                delay: ms.div_ceil(10).min(u16::MAX.into()) as u16,
                dispose: if alpha { gif::DisposalMethod::Background } else { gif::DisposalMethod::Keep },
                transparent: Some(t),
                width: w,
                height: h,
                buffer: idx.into(),
                ..Default::default()
            };
            match shown.as_mut().filter(|_| !alpha) {
                None => shown = Some(idx.clone()),
                Some(shown) => {
                    // changed pixels and their bounding box
                    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
                    let mut buf = vec![t; idx.len()];
                    for (k, (&n, o)) in idx.iter().zip(shown.iter_mut()).enumerate() {
                        if color(n).iter().zip(color(*o)).any(|(a, b)| a.abs_diff(*b) > tol) {
                            (buf[k], *o) = (n, n);
                            let (x, y) = ((k % w as usize) as u16, (k / w as usize) as u16);
                            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                        }
                    }
                    if x1 == 0 {
                        // nothing moved: one transparent pixel keeps the timing
                        (frame.width, frame.height, frame.buffer) = (1, 1, vec![t].into());
                    } else {
                        let rows = (y0..y1).flat_map(|y| {
                            let r = y as usize * w as usize;
                            buf[r + x0 as usize..r + x1 as usize].iter().copied()
                        });
                        frame.buffer = rows.collect::<Vec<u8>>().into();
                        (frame.left, frame.top, frame.width, frame.height) = (x0, y0, x1 - x0, y1 - y0);
                    }
                }
            }
            enc.write_frame(&frame)?;
        }
    }
    Ok(out)
}

/// Animated GIF for a key. Kept byte for byte if `keep(width, height)` and it fits `max`; otherwise
/// every frame goes through `fit` and is encoded again, at the best step of [`GIF_QUALITY`] that fits.
/// If none does, frames are merged (their delays added up) like Ulanzi Studio does, and so on.
pub fn key_gif(
    data: &[u8],
    keep: impl Fn(u32, u32) -> bool,
    max: usize,
    fit: impl Fn(&RgbaImage) -> RgbaImage,
) -> anyhow::Result<Vec<u8>> {
    let (w, h) = (u16::from_le_bytes([data[6], data[7]]), u16::from_le_bytes([data[8], data[9]]));
    if data.len() <= max && keep(w.into(), h.into()) {
        return Ok(data.to_vec());
    }
    let (imgs, delays): (Vec<RgbaImage>, Vec<u32>) = GifDecoder::new(Cursor::new(data))?
        .into_frames()
        .collect_frames()?
        .into_iter()
        .map(|f| {
            let (n, d) = f.delay().numer_denom_ms();
            (fit(f.buffer()), n / d.max(1))
        })
        .unzip();
    let size = (u16::try_from(imgs[0].width())?, u16::try_from(imgs[0].height())?);
    let alpha = imgs.iter().any(|f| f.pixels().any(|p| p[3] < 128));
    let mut palettes: std::collections::HashMap<usize, Indexed> = Default::default();
    let n = imgs.len();
    let mut step = 1;
    loop {
        let picked: Vec<(usize, u32)> =
            (0..n).step_by(step).map(|i| (i, delays[i..(i + step).min(n)].iter().sum())).collect();
        let mut len = 0;
        for (colors, tol) in GIF_QUALITY {
            let ix = palettes.entry(colors).or_insert_with(|| index_frames(&imgs, colors));
            let out = encode_indexed(ix, size, &picked, tol, alpha)?;
            if out.len() <= max {
                return Ok(out);
            }
            len = out.len();
        }
        if step >= n {
            anyhow::bail!("GIF too large even with one frame ({len} bytes)");
        }
        // the size is roughly proportional to the frame count
        step = (step + 1).max(step * len / max + 1).min(n);
    }
}

fn stretch(img: &RgbaImage, size: u32) -> RgbaImage {
    if img.dimensions() == (size, size) {
        img.clone()
    } else {
        image::imageops::resize(img, size, size, Resize::Lanczos3)
    }
}

fn crop_square(img: &RgbaImage, size: u32) -> RgbaImage {
    let s = img.width().min(img.height());
    let c = image::imageops::crop_imm(img, (img.width() - s) / 2, (img.height() - s) / 2, s, s).to_image();
    image::imageops::resize(&c, size, size, Resize::Lanczos3)
}

/// Any image -> what goes to the device for a size x size key: animated GIF stays GIF, animated WebP stays
/// WebP, all else PNG.
pub fn to_key_image(data: &[u8], size: u32) -> anyhow::Result<Vec<u8>> {
    if anim::is_animated_webp(data) {
        return anim::key_webp(data, |w, h| (w, h) == (size, size), anim::WEBP_MAX, |f| stretch(f, size));
    }
    if is_animated_gif(data) {
        return key_gif(data, small_gif, GIF_MAX, |f| stretch(f, size));
    }
    to_png(data, size)
}

fn fontdb() -> &'static std::sync::Arc<resvg::usvg::fontdb::Database> {
    static DB: OnceLock<std::sync::Arc<resvg::usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = resvg::usvg::fontdb::Database::new();
        db.load_system_fonts();
        std::sync::Arc::new(db)
    })
}

/// SVG -> size x size RGBA (aspect kept, centered).
pub fn render_svg(data: &[u8], size: u32) -> anyhow::Result<RgbaImage> {
    render_svg_wh(data, size, size)
}

/// SVG -> w x h RGBA (aspect kept, centered).
pub fn render_svg_wh(data: &[u8], w: u32, h: u32) -> anyhow::Result<RgbaImage> {
    let opt = resvg::usvg::Options { fontdb: fontdb().clone(), ..Default::default() };
    render_tree(data, &opt, w, h)
}

/// Like [`render_svg_wh`] for designs from others (own displays): `<image>` takes embedded `data:` URIs
/// and relative paths to files inside `dir` (the display's folder), never other files on this computer
/// or URLs.
pub fn render_svg_sandboxed(data: &[u8], w: u32, h: u32, dir: Option<&Path>) -> anyhow::Result<RgbaImage> {
    let dir = dir.map(Path::to_path_buf);
    let load = resvg::usvg::ImageHrefResolver::default_string_resolver();
    let resolve_string: resvg::usvg::ImageHrefStringResolverFn = Box::new(move |href, opt| {
        let href = href.trim();
        if href.contains(':') || href.starts_with(['/', '\\']) {
            return None;
        }
        let file = crate::paths::inside(dir.as_deref()?, href).filter(|f| f.is_file())?;
        load(file.to_str()?, opt)
    });
    let resolver = resvg::usvg::ImageHrefResolver { resolve_string, ..Default::default() };
    let opt = resvg::usvg::Options { fontdb: fontdb().clone(), image_href_resolver: resolver, ..Default::default() };
    render_tree(data, &opt, w, h)
}

fn render_tree(data: &[u8], opt: &resvg::usvg::Options, w: u32, h: u32) -> anyhow::Result<RgbaImage> {
    let tree = resvg::usvg::Tree::from_data(data, opt)?;
    let s = tree.size();
    let scale = (w as f32 / s.width()).min(h as f32 / s.height());
    let (dx, dy) = ((w as f32 - s.width() * scale) / 2.0, (h as f32 - s.height() * scale) / 2.0);
    let mut pm = resvg::tiny_skia::Pixmap::new(w, h).ok_or_else(|| anyhow::anyhow!("pixmap"))?;
    resvg::render(&tree, resvg::tiny_skia::Transform::from_row(scale, 0.0, 0.0, scale, dx, dy), &mut pm.as_mut());
    // tiny-skia stores premultiplied alpha
    let mut px = pm.take();
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a > 0 && a < 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(w, h, px).ok_or_else(|| anyhow::anyhow!("svg size"))
}

/// Any image -> size x size PNG (stretched like PIL's resize).
pub fn to_png(data: &[u8], size: u32) -> anyhow::Result<Vec<u8>> {
    if is_svg(data) {
        return Ok(encode_png(&render_svg(data, size)?));
    }
    Ok(encode_png(&stretch(&decode(data)?.to_rgba8(), size)))
}

/// Any image -> PNG at its own size.
pub fn as_png(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    Ok(encode_png(&decode(data)?.to_rgba8()))
}

/// Plugin image (path, data-URI, raw svg, bytes) -> key image size x size (PNG, or GIF if animated).
pub fn render_image_str(src: &str, base_dir: Option<&Path>, size: u32) -> Option<Vec<u8>> {
    if let Some(rest) = src.strip_prefix("data:") {
        let (head, body) = rest.split_once(',')?;
        let data = if head.contains(";base64") {
            base64::engine::general_purpose::STANDARD.decode(body.trim()).ok()?
        } else {
            percent_encoding::percent_decode_str(body).collect::<Vec<u8>>()
        };
        return render_image(&data, size);
    }
    let t = src.trim_start();
    if t.starts_with("<svg") || t.starts_with("<?xml") {
        return render_image(src.as_bytes(), size);
    }
    let p = Path::new(src);
    let p = match base_dir {
        Some(b) if !p.is_absolute() => {
            let rel = src.trim_start_matches('/');
            let rel = rel.strip_prefix("./").unwrap_or(rel);
            b.join(rel)
        }
        _ => p.to_path_buf(),
    };
    render_image(&std::fs::read(p).ok()?, size)
}

pub fn render_image(data: &[u8], size: u32) -> Option<Vec<u8>> {
    to_key_image(data, size).ok()
}

/// Store a key image in icons/: square keys are center-cropped to 196x196, the wide key keeps its size.
/// Animated GIFs are stored as .gif, animated WebPs as .webp. Returns the file name (content hash).
pub fn save_icon(icons: &Path, data: &[u8], crop_wide: bool) -> anyhow::Result<String> {
    let (raw, ext) = if anim::is_animated_webp(data) {
        let webp = if crop_wide {
            anim::key_webp(data, |_, _| true, anim::WEBP_MAX_WIDE, RgbaImage::clone)?
        } else {
            anim::key_webp(data, |w, h| (w, h) == (ICON, ICON), anim::WEBP_MAX, |f| crop_square(f, ICON))?
        };
        (webp, "webp")
    } else if is_animated_gif(data) {
        let gif = if crop_wide {
            key_gif(data, |_, _| true, GIF_MAX_WIDE, RgbaImage::clone)?
        } else {
            key_gif(data, small_gif, GIF_MAX, |f| crop_square(f, ICON))?
        };
        (gif, "gif")
    } else {
        let img = if is_svg(data) { render_svg(data, ICON)? } else { decode(data)?.to_rgba8() };
        let img = if crop_wide { img } else { crop_square(&img, ICON) };
        (encode_png(&img), "png")
    };
    let name = format!("{}.{ext}", &hex(&Sha1::digest(&raw))[..16]);
    std::fs::write(icons.join(&name), &raw)?;
    Ok(name)
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame};

    #[test]
    fn svg_and_png() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10mm" height="20mm"><rect width="100%" height="100%" fill="red"/></svg>"#;
        let png = to_png(svg, 196).unwrap();
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!((img.width(), img.height()), (196, 196));
        let back = to_png(&png, 64).unwrap();
        assert_eq!(image::load_from_memory(&back).unwrap().width(), 64);
        let uri = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&png));
        assert!(render_image_str(&uri, None, 32).is_some());
    }

    /// GIF with `n` frames of noise (noise compresses badly, so the size grows with the frame count).
    fn noisy_gif(w: u32, h: u32, n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut out);
            enc.set_repeat(Repeat::Infinite).unwrap();
            let mut seed = 0x9e37_79b9_u32;
            let mut rnd = move || {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            };
            for _ in 0..n {
                let img = RgbaImage::from_fn(w, h, |_, _| image::Rgba([rnd(), rnd(), 0, 255]));
                enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(100, 1))).unwrap();
            }
        }
        out
    }

    fn gif_frames(data: &[u8]) -> Vec<Frame> {
        GifDecoder::new(Cursor::new(data)).unwrap().into_frames().collect_frames().unwrap()
    }

    #[test]
    fn animated_gif_stays_gif() {
        let gif = noisy_gif(300, 200, 3);
        assert!(is_animated_gif(&gif));
        let out = to_key_image(&gif, ICON).unwrap();
        assert!(is_gif(&out));
        let f = gif_frames(&out);
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].buffer().dimensions(), (ICON, ICON));
        // already the right size and small enough: untouched
        assert_eq!(to_key_image(&out, ICON).unwrap(), out);
        // a single frame is a still image
        let still = noisy_gif(50, 50, 1);
        assert!(!is_animated_gif(&still));
        assert!(to_key_image(&still, ICON).unwrap().starts_with(b"\x89PNG"));
    }

    #[test]
    fn too_large_gif_drops_frames_and_keeps_duration() {
        let gif = noisy_gif(64, 64, 12);
        let max = gif.len() / 3;
        let out = key_gif(&gif, |_, _| true, max, RgbaImage::clone).unwrap();
        assert!(out.len() <= max);
        let f = gif_frames(&out);
        assert!(f.len() < 12 && !f.is_empty());
        let ms: u32 = f.iter().map(|f| f.delay().numer_denom_ms().0 / f.delay().numer_denom_ms().1).sum();
        assert_eq!(ms, 1200);
        assert!(key_gif(&gif, |_, _| true, 100, RgbaImage::clone).is_err());
    }

    /// Static stepped gradient (under 256 colors, so the source has no dither noise) with a square moving over it.
    fn moving_square(n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut out);
            enc.set_repeat(Repeat::Infinite).unwrap();
            for i in 0..n as u32 {
                let img = RgbaImage::from_fn(96, 64, |x, y| {
                    if (i * 5..i * 5 + 16).contains(&x) && (20..36).contains(&y) {
                        image::Rgba([250, 200, 0, 255])
                    } else {
                        image::Rgba([(x / 8 * 20) as u8, (y / 8 * 30) as u8, 90, 255])
                    }
                });
                enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(50, 1))).unwrap();
            }
        }
        out
    }

    #[test]
    fn only_changes_are_stored_and_frames_stay_right() {
        let gif = moving_square(12);
        let out = key_gif(&gif, |_, _| false, GIF_MAX, RgbaImage::clone).unwrap();
        assert!(out.len() < gif.len() / 2, "{} vs {}", out.len(), gif.len());
        let (a, b) = (gif_frames(&gif), gif_frames(&out));
        assert_eq!(a.len(), b.len());
        for (fa, fb) in a.iter().zip(&b) {
            for (pa, pb) in fa.buffer().pixels().zip(fb.buffer().pixels()) {
                assert!(pa.0.iter().zip(pb.0).all(|(x, y)| x.abs_diff(y) <= 12), "{pa:?} {pb:?}");
            }
        }
    }

    #[test]
    fn lower_quality_before_fewer_frames() {
        let gif = noisy_gif(64, 64, 6);
        let imgs: Vec<RgbaImage> = gif_frames(&gif).into_iter().map(Frame::into_buffer).collect();
        let picked: Vec<(usize, u32)> = (0..6).map(|i| (i, 100)).collect();
        let small = encode_indexed(&index_frames(&imgs, 64), (64, 64), &picked, 24, false).unwrap().len();
        let best = encode_indexed(&index_frames(&imgs, 255), (64, 64), &picked, 0, false).unwrap().len();
        assert!(small < best);
        let out = key_gif(&gif, |_, _| false, small, RgbaImage::clone).unwrap();
        assert_eq!(gif_frames(&out).len(), 6);
    }

    #[test]
    fn transparency_survives() {
        let mut out = Vec::new();
        {
            let mut enc = GifEncoder::new(&mut out);
            for i in 0..3u32 {
                let img = RgbaImage::from_fn(32, 32, |x, _| {
                    if x == i * 10 { image::Rgba([0, 0, 0, 0]) } else { image::Rgba([200, 50, 50, 255]) }
                });
                enc.encode_frame(Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(100, 1))).unwrap();
            }
        }
        let f = gif_frames(&key_gif(&out, |_, _| false, GIF_MAX, RgbaImage::clone).unwrap());
        for (i, fr) in f.iter().enumerate() {
            for x in 0..32 {
                assert_eq!(fr.buffer().get_pixel(x, 5)[3] == 0, x == i as u32 * 10, "frame {i} x {x}");
            }
        }
    }

    #[test]
    fn save_icon_keeps_animation() {
        let dir = std::env::temp_dir().join(format!("deckd-gif-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let name = save_icon(&dir, &noisy_gif(400, 300, 2), false).unwrap();
        assert!(name.ends_with(".gif"));
        let f = gif_frames(&std::fs::read(dir.join(&name)).unwrap());
        assert_eq!((f.len(), f[0].buffer().dimensions()), (2, (ICON, ICON)));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
