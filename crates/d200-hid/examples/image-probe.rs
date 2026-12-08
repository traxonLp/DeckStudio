//! Hardware probe for image formats: `cargo run -p d200-hid --example image-probe -- <dir>`
//! Puts every file `<col>_<row>__<label>.<ext>` from <dir> on that key (bytes as they are, the
//! label below), prints the device info and keeps the page up until Ctrl+C. Deck Studio must not run.

use std::time::Duration;

use d200_hid::{Callbacks, D200, KeyView};

fn main() {
    let dir = std::env::args().nth(1).expect("usage: image-probe <dir>");
    let mut keys = Vec::new();
    for e in std::fs::read_dir(&dir).expect("read dir").flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some((pos, rest)) = name.split_once("__") else { continue };
        let Some(key) = d200_proto::parse_kname(pos) else { continue };
        let label = rest.rsplit_once('.').map_or(rest, |(l, _)| l).to_string();
        let data = std::fs::read(e.path()).expect("read image");
        println!("{pos}: {label} ({} B)", data.len());
        keys.push((key, KeyView { png: Some(data), text: label, font: None }));
    }
    let order = |k: &(u8, u8)| d200_proto::KEYS.iter().position(|x| x == k).unwrap_or(99);
    keys.sort_by_key(|(k, _)| order(k));
    if std::env::var("PROBE_REVERSE").is_ok() {
        keys.reverse();
    }

    let cb = Callbacks {
        on_button: Some(Box::new(|k, down| {
            if down {
                println!("Taste {}_{}", k.0, k.1)
            }
        })),
        on_info: Some(Box::new(|i| println!("Geräteinfo: {i}"))),
        log: Some(Box::new(|s| println!("{s}"))),
        trace: None,
    };
    let keepalive = std::env::var("PROBE_NOKEEPALIVE").is_err().then_some(Duration::from_secs(1));
    let d = D200::open_with(cb, keepalive).expect("D200 öffnen");
    d.set_small_mode(d200_proto::SMALL_BACKGROUND).unwrap();
    let t = std::time::Instant::now();
    let zip = d200_proto::build_page_zip(&keys, None, Some(d200_proto::SMALL_BACKGROUND)).expect("ZIP bauen");
    println!("ZIP gebaut: {} Bytes in {:?}", zip.len(), t.elapsed());
    std::fs::write(std::path::Path::new(&dir).join("_sent.zip"), &zip).expect("ZIP speichern");
    d.send(d200_proto::CMD_SET_BUTTONS, &zip).expect("Seite senden");
    println!("Seite gesendet in {:?}", t.elapsed());
    while d.alive() {
        std::thread::sleep(Duration::from_millis(500));
    }
}
