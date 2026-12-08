//! Timing of the stages: cargo run --release -p wallpaper-render --example bench
use std::time::Instant;
use wallpaper_render::*;

fn main() {
    let fonts = Fonts::embedded();
    let (w, h) = (1600u32, 1000u32);
    let rgba: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i % 241) as u8, (i % 239) as u8, 255]).collect();
    let t = Instant::now();
    let src = Source::from_rgba(w, h, &rgba).unwrap();
    println!("source {:?}", t.elapsed());
    let mut p = Project { zoom: 1.3, ..Project::default() };
    for (i, tl) in p.tiles.iter_mut().enumerate() {
        tl.icon = Some(Icon { name: "x".into(), code: 0xf04b, style: "solid".into() });
        if i % 2 == 0 {
            tl.label = "Hallo".into();
        }
    }
    let t = Instant::now();
    let bg = background(&p, Some(&src));
    println!("background {:?}", t.elapsed());
    let t = Instant::now();
    for i in keys() {
        tile(&p, i, &bg, &fonts);
    }
    println!("14 tiles {:?}", t.elapsed());
    p.tiles.iter_mut().for_each(|t| t.shadow = false);
    p.tiles.iter_mut().for_each(|t| t.label.clear());
    let t = Instant::now();
    for i in keys() {
        tile(&p, i, &bg, &fonts);
    }
    println!("14 tiles, no shadow/label {:?}", t.elapsed());
    let t = Instant::now();
    for _ in 0..14 {
        let _ = rustybuzz::Face::from_slice(&fonts.solid, 0);
    }
    println!("14x face parse {:?}", t.elapsed());
}
