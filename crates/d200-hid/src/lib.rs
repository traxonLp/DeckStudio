//! Direct driver for the Ulanzi D200 - no Ulanzi Studio needed (it must NOT run at the same time).
//!
//! ```no_run
//! use d200_hid::{D200, Callbacks};
//! let d = D200::open(Callbacks { on_button: Some(Box::new(|key, down| println!("{key:?} {down}"))), ..Default::default() }).unwrap();
//! d.set_brightness(70).unwrap();
//! ```
//!
//! Two handles are opened on the same interface: one only reads (blocking, 250 ms timeout), one
//! only writes. So a key press is never held up by a page upload and the other way round.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::Duration;

use d200_proto as p;
use hidapi::{HidApi, HidDevice};
use parking_lot::Mutex;
use serde_json::{Map, Value};

pub use d200_proto::KeyView;

pub type ButtonFn = Box<dyn Fn((u8, u8), bool) + Send + Sync>;
pub type InfoFn = Box<dyn Fn(&str) + Send + Sync>;
pub type LogFn = Box<dyn Fn(&str) + Send + Sync>;
/// trace(direction "out"|"in"|"warn", cmd, text)
pub type TraceFn = Box<dyn Fn(&str, Option<u16>, &str) + Send + Sync>;

#[derive(Default)]
pub struct Callbacks {
    pub on_button: Option<ButtonFn>,
    pub on_info: Option<InfoFn>,
    pub log: Option<LogFn>,
    pub trace: Option<TraceFn>,
}

/// What the small window shows (sent with every keep-alive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Small {
    pub mode: i64,
    pub cpu: i64,
    pub mem: i64,
    pub gpu: i64,
}

#[derive(Debug)]
pub enum Error {
    NotFound,
    Hid(hidapi::HidError),
    Zip(p::PageZipError),
    Closed,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotFound => f.write_str("Ulanzi D200 nicht gefunden (USB 2207:0019)"),
            Error::Hid(e) => write!(f, "HID: {e}"),
            Error::Zip(e) => write!(f, "{e}"),
            Error::Closed => f.write_str(i18n::tr("Gerät getrennt")),
        }
    }
}

impl std::error::Error for Error {}

impl From<hidapi::HidError> for Error {
    fn from(e: hidapi::HidError) -> Self {
        Error::Hid(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn api() -> Result<&'static Mutex<HidApi>> {
    static API: OnceLock<std::result::Result<Mutex<HidApi>, String>> = OnceLock::new();
    API.get_or_init(|| HidApi::new().map(Mutex::new).map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| Error::Hid(hidapi::HidError::HidApiError { message: e.clone() }))
}

/// Info about a connected D200 control interface (interface 0).
#[derive(Debug, Clone)]
pub struct Found {
    pub path: std::ffi::CString,
    pub serial: Option<String>,
}

/// The D200 control interface or None.
pub fn find() -> Result<Option<Found>> {
    let mut api = api()?.lock();
    api.refresh_devices()?;
    Ok(api
        .device_list()
        .find(|d| d.vendor_id() == p::VID && d.product_id() == p::PID && d.interface_number() == 0)
        .map(|d| Found { path: d.path().to_owned(), serial: d.serial_number().map(str::to_string) }))
}

struct Inner {
    writer: Mutex<HidDevice>,
    alive: AtomicBool,
    small: Mutex<Small>,
    info: Mutex<Option<String>>,
    cb: Callbacks,
}

impl Inner {
    fn log(&self, s: &str) {
        if let Some(f) = &self.cb.log {
            f(s)
        }
    }
    fn trace(&self, dir: &str, cmd: Option<u16>, text: &str) {
        if let Some(f) = &self.cb.trace {
            f(dir, cmd, text)
        }
    }
}

pub struct D200 {
    inner: Arc<Inner>,
    pub serial: Option<String>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl D200 {
    /// Open the first D200, start the reader and a keep-alive every second.
    pub fn open(cb: Callbacks) -> Result<Self> {
        Self::open_with(cb, Some(Duration::from_secs(1)))
    }

    pub fn open_with(cb: Callbacks, keepalive: Option<Duration>) -> Result<Self> {
        let found = find()?.ok_or(Error::NotFound)?;
        let (reader, writer) = {
            let api = api()?.lock();
            (api.open_path(&found.path)?, api.open_path(&found.path)?)
        };
        reader.set_blocking_mode(true)?;
        let inner = Arc::new(Inner {
            writer: Mutex::new(writer),
            alive: AtomicBool::new(true),
            small: Mutex::new(Small { mode: p::SMALL_CLOCK, cpu: 0, mem: 0, gpu: 0 }),
            info: Mutex::new(None),
            cb,
        });
        let mut threads = Vec::new();
        let i = inner.clone();
        threads.push(
            std::thread::Builder::new()
                .name("d200-reader".into())
                .spawn(move || reader_loop(&i, reader))
                .expect("spawn reader"),
        );
        if let Some(every) = keepalive {
            let i = inner.clone();
            threads.push(
                std::thread::Builder::new()
                    .name("d200-keepalive".into())
                    .spawn(move || {
                        while i.alive.load(Ordering::Relaxed) {
                            if let Err(e) = send_small(&i, None) {
                                i.log(&format!("D200: keep-alive fehlgeschlagen: {e}"));
                                i.trace(
                                    "warn",
                                    Some(p::CMD_SMALL_WINDOW),
                                    &i18n::trf!("Keep-alive fehlgeschlagen: {}", e),
                                );
                            }
                            std::thread::sleep(every);
                        }
                    })
                    .expect("spawn keepalive"),
            );
        }
        Ok(D200 { inner, serial: found.serial, threads: Mutex::new(threads) })
    }

    pub fn alive(&self) -> bool {
        self.inner.alive.load(Ordering::Relaxed)
    }

    /// Device info string (IN 0x0303), once the device sent it.
    pub fn info(&self) -> Option<String> {
        self.inner.info.lock().clone()
    }

    pub fn small(&self) -> Small {
        *self.inner.small.lock()
    }

    /// Change what the small window shows without sending (the next keep-alive carries it).
    pub fn update_small(&self, f: impl FnOnce(&mut Small)) {
        f(&mut self.inner.small.lock())
    }

    pub fn send(&self, cmd: u16, payload: &[u8]) -> Result<()> {
        send(&self.inner, cmd, payload, None)
    }

    pub fn set_brightness(&self, value: i64) -> Result<()> {
        self.send(p::CMD_BRIGHTNESS, value.clamp(0, 100).to_string().as_bytes())
    }

    pub fn set_label_style(&self, font: &Map<String, Value>) -> Result<()> {
        let mut f = p::default_font();
        for (k, v) in font {
            f.insert(k.clone(), v.clone());
        }
        self.send(p::CMD_LABEL_STYLE, Value::Object(f).to_string().as_bytes())
    }

    /// Set the small window mode (and send it right away).
    pub fn set_small_mode(&self, mode: i64) -> Result<()> {
        send_small(&self.inner, Some(mode))
    }

    /// keys in manifest order. Returns the size of the sent ZIP.
    pub fn set_page(
        &self,
        keys: &[((u8, u8), KeyView)],
        font: Option<&Map<String, Value>>,
        partial: bool,
    ) -> Result<usize> {
        let mode = self.inner.small.lock().mode;
        let data = p::build_page_zip(keys, font, Some(mode)).map_err(Error::Zip)?;
        send(&self.inner, if partial { p::CMD_UPDATE_BUTTONS } else { p::CMD_SET_BUTTONS }, &data, None)?;
        Ok(data.len())
    }

    pub fn close(&self) {
        self.inner.alive.store(false, Ordering::Relaxed);
        for t in self.threads.lock().drain(..) {
            let _ = t.join();
        }
    }
}

impl Drop for D200 {
    fn drop(&mut self) {
        self.close();
    }
}

fn send(inner: &Inner, cmd: u16, payload: &[u8], note: Option<String>) -> Result<()> {
    if !inner.alive.load(Ordering::Relaxed) {
        return Err(Error::Closed);
    }
    let reports = p::packets(cmd, payload);
    {
        let w = inner.writer.lock();
        let mut buf = [0u8; p::REPORT + 1]; // report id 0 + 1024 bytes
        for r in &reports {
            buf[1..].copy_from_slice(r);
            w.write(&buf)?;
        }
    }
    inner.trace("out", Some(cmd), &note.unwrap_or_else(|| describe(cmd, payload, reports.len())));
    Ok(())
}

fn send_small(inner: &Inner, mode: Option<i64>) -> Result<()> {
    let s = {
        let mut s = inner.small.lock();
        if let Some(m) = mode {
            s.mode = m;
        }
        *s
    };
    let clock = chrono::Local::now().format("%H:%M:%S");
    let text = format!("{}|{}|{}|{}|{}", s.mode, s.cpu, s.mem, clock, s.gpu);
    send(inner, p::CMD_SMALL_WINDOW, text.as_bytes(), None)
}

fn describe(cmd: u16, payload: &[u8], n: usize) -> String {
    let size = if payload.len() >= 1024 {
        format!("{:.0} KB", payload.len() as f64 / 1024.0)
    } else {
        format!("{} B", payload.len())
    };
    let text = || String::from_utf8_lossy(payload).into_owned();
    match cmd {
        p::CMD_SET_BUTTONS => i18n::trf!("Seite senden · {} · {} Pakete", size, n),
        p::CMD_UPDATE_BUTTONS => i18n::trf!("Tasten aktualisieren · {} · {} Pakete", size, n),
        p::CMD_SMALL_WINDOW => format!("Keep-alive · {}", text()),
        p::CMD_BRIGHTNESS => i18n::trf!("Helligkeit {}", text()),
        p::CMD_LABEL_STYLE => i18n::trf!("Beschriftungsstil · {}", text().chars().take(80).collect::<String>()),
        _ => format!("{size} · {}", hex(&payload[..payload.len().min(16)])),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn reader_loop(inner: &Inner, dev: HidDevice) {
    let mut buf = [0u8; p::REPORT + 1];
    while inner.alive.load(Ordering::Relaxed) {
        let n = match dev.read_timeout(&mut buf, 250) {
            Ok(n) => n,
            Err(_) => {
                if inner.alive.swap(false, Ordering::Relaxed) {
                    inner.log("D200: Lesefehler - Gerät getrennt?");
                    inner.trace("warn", None, i18n::tr("Lesefehler – Gerät getrennt?"));
                }
                return;
            }
        };
        if n == 0 {
            continue;
        }
        let mut data = &buf[..n];
        if data[..2] != p::MAGIC && data.len() > 2 && data[1..3] == p::MAGIC {
            data = &data[1..]; // some backends keep the report id
        }
        let Some((cmd, payload)) = p::parse(data) else { continue };
        match cmd {
            p::IN_BUTTON => {
                if let Some(b) = p::parse_button(&payload) {
                    let key = p::key_of(b.index);
                    let k = format!("{}_{}", key.0, key.1);
                    let what = if b.pressed {
                        i18n::trf!("Taste {} gedrückt", k)
                    } else {
                        i18n::trf!("Taste {} losgelassen", k)
                    };
                    inner.trace("in", Some(cmd), &what);
                    if let Some(f) = &inner.cb.on_button {
                        // never kill the reader
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(key, b.pressed))).is_err() {
                            inner.log("D200: Fehler im Button-Handler");
                        }
                    }
                }
            }
            p::IN_DEVICE_INFO => {
                let end = payload.iter().position(|&b| b == 0).unwrap_or(payload.len());
                let info = String::from_utf8_lossy(&payload[..end]).into_owned();
                *inner.info.lock() = Some(info.clone());
                if let Some(f) = &inner.cb.on_info {
                    f(&info);
                }
            }
            _ => {
                let h = hex(&payload[..payload.len().min(32)]);
                inner.log(&format!("D200: unbekannte Nachricht 0x{cmd:04x} {h}"));
                inner.trace("warn", Some(cmd), &i18n::trf!("Unbekannte Nachricht · {}", h));
            }
        }
    }
}
