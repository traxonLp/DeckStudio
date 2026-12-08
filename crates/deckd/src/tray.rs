//! Tray icon and a hidden window that hears about logoff/shutdown, both on one thread with a message loop.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use i18n::tr;

use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, KillTimer, MSG, PostThreadMessageW, RegisterClassW,
    SetTimer, TranslateMessage, WM_APP, WM_ENDSESSION, WM_QUERYENDSESSION, WM_TIMER, WNDCLASSW, WS_OVERLAPPED,
};

use crate::studio::Studio;
use crate::win::wide;

static STUDIO: OnceLock<Arc<Studio>> = OnceLock::new();
/// Thread of the message loop (it owns the menu), for `language_changed`.
static LOOP_THREAD: AtomicU32 = AtomicU32::new(0);
const WM_LANGUAGE: u32 = WM_APP + 1;

/// The language was switched in the app: the tray menu takes the new texts.
pub fn language_changed() {
    let t = LOOP_THREAD.load(Ordering::Relaxed);
    if t != 0 {
        unsafe { PostThreadMessageW(t, WM_LANGUAGE, 0, 0) };
    }
}

/// Open the editor: the Deck Studio app if installed next to us, else the browser.
pub fn open_studio(port: u16) {
    let app = crate::paths::exe_dir().join("DeckStudio.exe");
    if app.is_file() && std::process::Command::new(&app).spawn().is_ok() {
        return;
    }
    let _ = crate::win::shell_open(&format!("http://127.0.0.1:{port}/"), None);
}

/// The app icon (crates/studio/icons/32x32.png, compiled in).
fn icon() -> Icon {
    let img =
        image::load_from_memory(include_bytes!("../../studio/icons/32x32.png")).expect("tray icon png").into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).expect("tray icon")
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_QUERYENDSESSION => {
            if let Some(s) = STUDIO.get() {
                s.flush();
            }
            1
        }
        WM_ENDSESSION => {
            if wp != 0
                && let Some(s) = STUDIO.get()
            {
                tracing::info!("Windows meldet sich ab / fährt herunter");
                s.stop();
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

fn session_window() {
    unsafe {
        let class = wide("DeckStudioSession");
        let hinst = GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);
        // a real (hidden) top-level window: message-only windows do not get WM_QUERYENDSESSION
        CreateWindowExW(
            0,
            class.as_ptr(),
            wide("Deck Studio").as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        );
    }
}

/// Runs the message loop; returns only if the loop ends.
pub fn run(st: Arc<Studio>, port: u16, with_tray: bool) {
    let _ = STUDIO.set(st.clone());
    LOOP_THREAD.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    session_window();
    let mut relabel: Option<Box<dyn Fn()>> = None;
    let menu = with_tray.then(|| {
        let menu = Menu::new();
        let open = MenuItem::new(tr("Deck Studio öffnen"), true, None);
        let browser = MenuItem::new(tr("Im Browser öffnen"), true, None);
        let pause = CheckMenuItem::new(tr("Deck pausieren"), true, false, None);
        let logs = MenuItem::new(tr("Logs öffnen"), true, None);
        let data = MenuItem::new(tr("Datenordner öffnen"), true, None);
        let quit = MenuItem::new(tr("Beenden"), true, None);
        relabel = Some({
            let (open, browser, pause, logs, data, quit) =
                (open.clone(), browser.clone(), pause.clone(), logs.clone(), data.clone(), quit.clone());
            Box::new(move || {
                open.set_text(tr("Deck Studio öffnen"));
                browser.set_text(tr("Im Browser öffnen"));
                pause.set_text(tr("Deck pausieren"));
                logs.set_text(tr("Logs öffnen"));
                data.set_text(tr("Datenordner öffnen"));
                quit.set_text(tr("Beenden"));
            })
        });
        let _ = menu.append_items(&[
            &open,
            &browser,
            &PredefinedMenuItem::separator(),
            &pause,
            &PredefinedMenuItem::separator(),
            &logs,
            &data,
            &PredefinedMenuItem::separator(),
            &quit,
        ]);
        let ids = (
            open.id().clone(),
            browser.id().clone(),
            pause.id().clone(),
            logs.id().clone(),
            data.id().clone(),
            quit.id().clone(),
        );
        let s = st.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let id = e.id();
            if *id == ids.0 {
                open_studio(port);
            } else if *id == ids.1 {
                let _ = crate::win::shell_open(&format!("http://127.0.0.1:{port}/"), None);
            } else if *id == ids.2 {
                s.set_paused(!s.paused.load(std::sync::atomic::Ordering::Relaxed));
            } else if *id == ids.3 {
                let _ = crate::win::shell_open(&s.paths.logs.to_string_lossy(), None);
            } else if *id == ids.4 {
                let _ = crate::win::shell_open(&s.paths.data.to_string_lossy(), None);
            } else if *id == ids.5 {
                s.shutdown();
            }
        }));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                open_studio(port);
            }
        }));
        menu
    });
    let build = |menu: &Menu| {
        TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_tooltip(format!("Deck Studio {}", crate::VERSION))
            .with_icon(icon())
            .build()
    };
    // Started by autostart, deckd can come up before Explorer's taskbar exists: then adding the icon fails
    // and tray-icon does not try again. So: retry every 2 s for 3 minutes.
    let mut tray = None;
    let mut tries = 0;
    let mut timer = 0;
    if let Some(m) = &menu {
        match build(m) {
            Ok(t) => tray = Some(t),
            Err(e) => {
                tracing::info!("Tray-Icon noch nicht möglich ({e}) - versuche es weiter");
                timer = unsafe { SetTimer(std::ptr::null_mut(), 0, 2000, None) };
            }
        }
    }
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if msg.message == WM_LANGUAGE && msg.hwnd.is_null() {
                if let Some(r) = &relabel {
                    r();
                }
                continue;
            }
            if msg.message == WM_TIMER && msg.hwnd.is_null() && msg.wParam == timer && timer != 0 {
                tries += 1;
                match menu.as_ref().map(build) {
                    Some(Ok(t)) => tray = Some(t),
                    Some(Err(e)) if tries >= 90 => tracing::warn!("Tray-Icon nicht möglich: {e}"),
                    _ => continue,
                }
                KillTimer(std::ptr::null_mut(), timer);
                timer = 0;
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    drop(tray);
}
