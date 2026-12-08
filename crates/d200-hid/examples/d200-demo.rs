//! Hardware smoke test: `cargo run -p d200-hid --example d200-demo`
//! Sets a page with labels, prints key presses, survives unplug/replug. Ctrl+C ends.

use std::time::Duration;

use d200_hid::{Callbacks, D200, KeyView};

fn main() {
    loop {
        let cb = Callbacks {
            on_button: Some(Box::new(|k, down| {
                println!("Taste {}_{} {}", k.0, k.1, if down { "gedrückt" } else { "losgelassen" })
            })),
            on_info: Some(Box::new(|i| println!("Geräteinfo: {i}"))),
            log: Some(Box::new(|s| println!("{s}"))),
            trace: None,
        };
        match D200::open(cb) {
            Ok(d) => {
                println!("verbunden, SN {:?}", d.serial);
                d.set_brightness(70).unwrap();
                let keys: Vec<_> = d200_proto::KEYS
                    .iter()
                    .map(|&(c, r)| ((c, r), KeyView { png: None, text: format!("{c}_{r}"), font: None }))
                    .collect();
                println!("Seite gesendet: {} Bytes", d.set_page(&keys, None, false).unwrap());
                while d.alive() {
                    std::thread::sleep(Duration::from_millis(500));
                }
                println!("getrennt - warte auf das Gerät …");
            }
            Err(e) => {
                println!("{e} - neuer Versuch in 2 s");
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
