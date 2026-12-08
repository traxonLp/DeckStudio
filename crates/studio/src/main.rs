//! Deck Studio app (DeckStudio.exe): a window onto the UI that deckd serves.
//!
//! deckd (the backend, started by autostart) writes `<data>/run/deckd.json` with its port and token. This
//! app reads it, checks that deckd answers and loads `http://127.0.0.1:<port>/` (the Leptos UI) - deckd sets its token cookie
//! there. If deckd is not running when the app starts, the app starts it. If deckd restarts on another port,
//! the window follows. Links to other sites open in the default browser.
//!
//! Everything goes through deckd's HTTP API, like in a browser. The only Tauri IPC is the window's own title bar:
//! the window has no system frame, the UI draws it (capabilities/window.json).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use i18n::{Lang, tr, trf};
use serde_json::Value;
use tauri::{Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Same rule as deckd (crates/deckd/src/paths.rs): DECKSTUDIO_DATA or %LOCALAPPDATA%\DeckStudio.
fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("DECKSTUDIO_DATA") {
        return PathBuf::from(d);
    }
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("DeckStudio")
}

/// The language the installer stored (and the app changes), see crates/deckd/src/lang.rs.
fn language() -> Lang {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\traxonLp\Deck Studio")
        .ok()
        .and_then(|k| k.get_value::<String, _>("Installer Language").ok())
        .and_then(|v| v.trim().parse().ok())
        .and_then(Lang::from_langid)
        .unwrap_or(Lang::De)
}

struct Backend {
    port: u16,
    token: String,
}

fn runtime() -> Option<Backend> {
    let v: Value = serde_json::from_slice(&std::fs::read(data_dir().join("run").join("deckd.json")).ok()?).ok()?;
    Some(Backend { port: u16::try_from(v["port"].as_u64()?).ok()?, token: v["token"].as_str()?.to_owned() })
}

/// Does deckd answer on its port with this token?
fn alive(b: &Backend) -> bool {
    let addr = SocketAddr::from(([127, 0, 0, 1], b.port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(3)));
    let req = format!(
        "GET /api/about HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",
        b.port, b.token
    );
    if s.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut head = [0u8; 12];
    s.read_exact(&mut head).is_ok() && head.starts_with(b"HTTP/1.") && &head[9..12] == b"200"
}

fn exe_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(Into::into)).unwrap_or_default()
}

/// Start deckd (installed next to DeckStudio.exe). A second deckd exits by itself (single instance).
fn start_deckd() -> Result<(), String> {
    let exe = exe_dir().join("deckd.exe");
    if !exe.is_file() {
        return Err(trf!("{} fehlt - bitte Deck Studio neu installieren.", exe.display()));
    }
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    Command::new(&exe)
        .creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
        .or_else(|_| Command::new(&exe).creation_flags(flags).spawn())
        .map(drop)
        .map_err(|e| trf!("deckd.exe startet nicht: {}", e))
}

fn status(win: &WebviewWindow, msg: &str, detail: &str, error: bool) {
    let js = format!("window.deckStatus && window.deckStatus({}, {}, {error})", Value::from(msg), Value::from(detail));
    let _ = win.eval(&js);
}

/// Size of the cut top-right corner in CSS px; the pages draw its diagonal (studio-ui/style.css, ui/index.html).
/// 16 px is a whole number of device pixels at 100, 125, 150, 175 and 200 % scaling, so the cut and the line meet.
const CUT: f64 = 16.0;

/// The outline of the frameless window: the top-right corner cut off, square when maximized or fullscreen.
fn shape(win: &WebviewWindow) {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{ALTERNATE, CreatePolygonRgn, DeleteObject, SetWindowRgn};
    let Ok(hwnd) = win.hwnd() else { return };
    if win.is_minimized().unwrap_or(false) {
        return;
    }
    let full = win.is_maximized().unwrap_or(false) || win.is_fullscreen().unwrap_or(false);
    let size = win.outer_size().unwrap_or_default();
    if full || size.width == 0 || size.height == 0 {
        unsafe { SetWindowRgn(hwnd, None, true) };
        return;
    }
    let (w, h) = (size.width as i32, size.height as i32);
    let c = (CUT * win.scale_factor().unwrap_or(1.0)).round() as i32;
    let pts = [
        POINT { x: 0, y: 0 },
        POINT { x: w - c, y: 0 },
        POINT { x: w, y: c },
        POINT { x: w, y: h },
        POINT { x: 0, y: h },
    ];
    unsafe {
        let rgn = CreatePolygonRgn(&pts, ALTERNATE);
        // on success the system owns the region
        if SetWindowRgn(hwnd, Some(rgn), true) == 0 {
            let _ = DeleteObject(rgn.into());
        }
    }
}

fn is_ours(url: &Url) -> bool {
    matches!(url.scheme(), "tauri" | "about" | "data" | "blob")
        || matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "tauri.localhost"))
}

/// The loading page (ui/index.html), to come back to when deckd is gone. Right after build() the webview can still
/// report about:blank; the window has no system frame, so a blank page would leave it without a title bar.
fn loader_url(win: &WebviewWindow) -> Url {
    for _ in 0..100 {
        if let Ok(u) = win.url()
            && u.scheme() != "about"
        {
            return u;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Url::parse("http://tauri.localhost/index.html").expect("url")
}

/// Keeps the window on the running deckd (runs for the lifetime of the app).
fn watch(win: WebviewWindow) {
    let loader = loader_url(&win);
    let mut shown: Option<u16> = None; // port of the deckd page in the window
    let mut started: Option<Instant> = None; // when this app started deckd
    let mut lost: Option<Instant> = None; // since when the shown deckd is gone
    loop {
        match runtime().filter(alive) {
            Some(b) => {
                lost = None;
                started = None;
                if shown != Some(b.port) {
                    let url = Url::parse(&format!("http://127.0.0.1:{}/", b.port)).expect("url");
                    if win.navigate(url).is_ok() {
                        shown = Some(b.port);
                    }
                }
            }
            None if shown.is_some() => {
                // deckd restarts within seconds after a crash; only if it stays gone, say so.
                let since = *lost.get_or_insert_with(Instant::now);
                if since.elapsed() > Duration::from_secs(8) {
                    shown = None;
                    let _ = win.navigate(loader.clone());
                    std::thread::sleep(Duration::from_millis(700));
                    status(
                        &win,
                        tr("Der Deck-Dienst wurde beendet."),
                        tr("Schließe dieses Fenster und öffne Deck Studio erneut, um ihn wieder zu starten."),
                        true,
                    );
                }
            }
            None => match started {
                None if lost.is_none() => {
                    status(&win, tr("Starte den Deck-Dienst …"), "", false);
                    match start_deckd() {
                        Ok(()) => started = Some(Instant::now()),
                        Err(e) => {
                            status(&win, tr("Der Deck-Dienst kann nicht gestartet werden."), &e, true);
                            lost = Some(Instant::now()); // do not try again
                        }
                    }
                }
                Some(t) if t.elapsed() > Duration::from_secs(30) => {
                    let log = data_dir().join("logs");
                    status(
                        &win,
                        tr("Der Deck-Dienst startet nicht."),
                        &trf!("Details stehen im Log: {}", log.display()),
                        true,
                    );
                    started = None;
                    lost = Some(Instant::now());
                }
                _ => {}
            },
        }
        std::thread::sleep(Duration::from_millis(if shown.is_some() { 1000 } else { 300 }));
    }
}

fn main() {
    let lang = language();
    i18n::set(lang);
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .setup(move |app| {
            let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Deck Studio")
                .inner_size(1440.0, 920.0)
                .min_inner_size(900.0, 600.0)
                .center()
                // no system frame: the pages draw the title bar and the border (see shape())
                .decorations(false)
                .shadow(false)
                // the loading page (ui/index.html) shows its first line in this language;
                // deckFrame tells the pages to draw the title bar (not in a browser)
                .initialization_script(format!("window.deckLang = {:?}; window.deckFrame = true;", lang.code()))
                .on_navigation(|url| {
                    if is_ours(url) {
                        return true;
                    }
                    let _ = open::that_detached(url.as_str());
                    false
                })
                // window.open / target=_blank (README, market links, banner images): default browser
                .on_new_window(|url, _features| {
                    let _ = open::that_detached(url.as_str());
                    tauri::webview::NewWindowResponse::Deny
                })
                .build()?;
            shape(&win);
            let w = win.clone();
            win.on_window_event(move |e| {
                if matches!(e, WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }) {
                    shape(&w);
                }
            });
            std::thread::spawn(move || watch(win));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Deck Studio startet nicht");
}
