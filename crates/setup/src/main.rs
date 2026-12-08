//! Deck Studio setup: a frameless, per-pixel transparent window (black square, cut top-right corner, install
//! button in the middle) that runs the NSIS installer silently and shows its progress.
//! It is the only installer a release carries: new installs, deckd's self-update and the rollback all run it.
//!
//! Switches (as NSIS has them): `/S` installs without a window and exits with the NSIS installer's exit code
//! (CI, tests/installer-smoke.ps1); `/P` (passive, used by deckd) shows the window, installs at once without a
//! click and closes after a successful install. Without a switch the window waits for the install button.
//!
//! Built by tools/build-installer.ps1 as dist/DeckStudio-Setup.exe, with the NSIS installer inside.
//! Without it (`cargo run -p setup`) the window runs in demo mode (`-- --fail` plays a failed install).

#![cfg_attr(not(test), windows_subsystem = "windows")]

mod install;
mod render;
mod ui;

use std::cell::RefCell;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use render::Renderer;
use ui::{Hit, Lang, PAD, Phase, TOTAL, Ui};

/// (windows-sys keeps it in Win32_UI_Controls)
const WM_MOUSELEAVE: u32 = 0x02A3;
/// wparam: progress in tenths of a percent
const WM_PROGRESS: u32 = WM_APP + 1;
/// wparam: the installer's exit code
const WM_FINISHED: u32 = WM_APP + 2;
/// Timer that closes the passive window after a successful install.
const CLOSE_TIMER: usize = 1;

/// How the setup was started.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    /// A person: the window waits for the install button.
    Normal,
    /// `/P`: window with progress, installs without a click, closes when done.
    Passive,
    /// `/S`: no window at all.
    Silent,
}

impl Mode {
    fn from_args(args: impl IntoIterator<Item = String>) -> Mode {
        let mut mode = Mode::Normal;
        for a in args {
            match a.to_ascii_uppercase().as_str() {
                "/S" => return Mode::Silent,
                "/P" => mode = Mode::Passive,
                _ => {}
            }
        }
        mode
    }
}

struct App {
    ui: Ui,
    renderer: Renderer,
    /// DPI / 96 of the monitor the window is on.
    scale: f32,
    /// WM_MOUSELEAVE is requested.
    tracking: bool,
    mode: Mode,
    /// Exit code of the setup: the installer's last one (0 until it ran).
    exit: i32,
}

impl App {
    /// Window pixel -> window square coordinates.
    fn to_ui(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / self.scale - PAD, y as f32 / self.scale - PAD)
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app state. Never call Win32 functions that send messages to the window inside `f`:
/// the window procedure would find the state borrowed.
fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.borrow_mut().as_mut().map(f))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn lo(v: isize) -> i32 {
    (v & 0xffff) as u16 as i16 as i32
}

fn hi(v: isize) -> i32 {
    ((v >> 16) & 0xffff) as u16 as i16 as i32
}

/// Draws the current state into the layered window; `pos` moves it too (DPI change).
fn redraw(hwnd: HWND, pos: Option<POINT>) {
    let Some((px, size)) = with(|a| {
        let size = (TOTAL * a.scale).round() as u32;
        (a.renderer.render(&a.ui.svg(), a.scale, size), size as i32)
    }) else {
        return;
    };
    // SAFETY: plain GDI calls on objects created and freed here; `bits` holds size*size*4 bytes = px.len().
    unsafe {
        let screen = GetDC(null_mut());
        let mem = CreateCompatibleDC(screen);
        let mut bmi: BITMAPINFO = std::mem::zeroed();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(mem, &bmi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if !bmp.is_null() && !bits.is_null() {
            std::ptr::copy_nonoverlapping(px.as_ptr(), bits.cast::<u8>(), px.len());
            let old = SelectObject(mem, bmp);
            let sz = SIZE { cx: size, cy: size };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let dst = pos.as_ref().map_or(null(), |p| p as *const POINT);
            UpdateLayeredWindow(hwnd, screen, dst, &sz, mem, &src, 0, &blend, ULW_ALPHA);
            SelectObject(mem, old);
            DeleteObject(bmp);
        }
        DeleteDC(mem);
        ReleaseDC(null_mut(), screen);
    }
}

/// A button was clicked (or Enter / Esc pressed).
fn activate(hwnd: HWND, hit: Hit) {
    match hit {
        Hit::Close => {
            // SAFETY: posting to our own window.
            unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
        }
        Hit::De | Hit::En => {
            with(|a| a.ui.lang = if hit == Hit::De { Lang::De } else { Lang::En });
            redraw(hwnd, None);
        }
        Hit::Folder => {
            let Some(cur) = with(|a| a.ui.dir.clone()) else { return };
            let cur = std::path::PathBuf::from(cur);
            let start = cur.ancestors().find(|p| p.is_dir()).map(std::path::Path::to_path_buf);
            let mut dlg = rfd::FileDialog::new().set_title(match with(|a| a.ui.lang) {
                Some(Lang::De) => "Ordner für Deck Studio wählen",
                _ => "Choose a folder for Deck Studio",
            });
            if let Some(d) = start {
                dlg = dlg.set_directory(d);
            }
            // modal: runs its own message loop, so not inside `with`
            if let Some(picked) = dlg.pick_folder() {
                let dir = install::target_in(&picked);
                let ok = install::writable(&dir);
                with(|a| {
                    a.ui.dir_denied = !ok;
                    if ok {
                        a.ui.dir = dir.display().to_string();
                    }
                });
            }
            redraw(hwnd, None);
        }
        Hit::Main => {
            let phase = with(|a| a.ui.phase).unwrap_or(Phase::Idle);
            match phase {
                Phase::Idle | Phase::Error(_) => {
                    let Some((lang, dir)) = with(|a| {
                        a.ui.phase = Phase::Installing;
                        a.ui.pct = 0.0;
                        a.ui.dir_denied = false;
                        // passive (deckd's update) keeps the folder the installer remembers
                        let dir = (a.mode == Mode::Normal).then(|| a.ui.dir.clone().into());
                        (a.ui.lang, dir)
                    }) else {
                        return;
                    };
                    redraw(hwnd, None);
                    let target = hwnd as isize;
                    install::start(lang, dir, move |ev| {
                        let (msg, wp) = match ev {
                            install::Event::Progress(p) => (WM_PROGRESS, (p * 10.0) as usize),
                            install::Event::Finished(code) => (WM_FINISHED, code as isize as usize),
                        };
                        // SAFETY: PostMessageW may be called from any thread; a closed window just drops it.
                        unsafe { PostMessageW(target as HWND, msg, wp, 0) };
                    });
                }
                Phase::Done => {
                    install::launch();
                    // SAFETY: posting to our own window.
                    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
                }
                Phase::Installing => {}
            }
        }
        Hit::None | Hit::Drag => {}
    }
}

/// Sets the hover state from a point in the window (pixels), redraws if it changed.
fn hover(hwnd: HWND, at: Option<(i32, i32)>) {
    let changed = with(|a| {
        let h = at.map_or(Hit::None, |(x, y)| {
            let (x, y) = a.to_ui(x, y);
            a.ui.hit(x, y)
        });
        let changed = h != a.ui.hover;
        a.ui.hover = h;
        changed
    });
    if changed == Some(true) {
        redraw(hwnd, None);
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_NCHITTEST => {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            // SAFETY: our own window, valid out pointer.
            unsafe { GetWindowRect(hwnd, &mut r) };
            let hit = with(|a| {
                let (x, y) = a.to_ui(lo(lp) - r.left, hi(lp) - r.top);
                a.ui.hit(x, y)
            });
            // the empty part of the window moves it
            return if hit == Some(Hit::Drag) { HTCAPTION as LRESULT } else { HTCLIENT as LRESULT };
        }
        // no maximise on double click
        WM_NCLBUTTONDBLCLK => return 0,
        WM_SETCURSOR if lo(lp) as u32 == HTCLIENT => {
            let hand = with(|a| a.ui.hover.is_button()).unwrap_or(false);
            // SAFETY: system cursors.
            unsafe { SetCursor(LoadCursorW(null_mut(), if hand { IDC_HAND } else { IDC_ARROW })) };
            return 1;
        }
        WM_MOUSEMOVE => {
            if with(|a| !std::mem::replace(&mut a.tracking, true)) == Some(true) {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: valid struct for our own window.
                unsafe { TrackMouseEvent(&mut tme) };
            }
            hover(hwnd, Some((lo(lp), hi(lp))));
            return 0;
        }
        WM_MOUSELEAVE => {
            with(|a| a.tracking = false);
            hover(hwnd, None);
            return 0;
        }
        // over the drag area the client area gets no mouse moves
        WM_NCMOUSEMOVE => hover(hwnd, None),
        WM_LBUTTONDOWN => {
            let hit = with(|a| {
                let (x, y) = a.to_ui(lo(lp), hi(lp));
                a.ui.pressed = a.ui.hit(x, y);
                a.ui.pressed
            });
            if hit.is_some_and(Hit::is_button) {
                // SAFETY: our own window.
                unsafe { SetCapture(hwnd) };
                redraw(hwnd, None);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            // SAFETY: releasing our own capture (sends WM_CAPTURECHANGED, so not inside `with`).
            unsafe { ReleaseCapture() };
            let clicked = with(|a| {
                let (x, y) = a.to_ui(lo(lp), hi(lp));
                let hit = a.ui.hit(x, y);
                let pressed = std::mem::replace(&mut a.ui.pressed, Hit::None);
                (hit == pressed && hit.is_button()).then_some(hit)
            });
            redraw(hwnd, None);
            if let Some(Some(hit)) = clicked {
                activate(hwnd, hit);
            }
            return 0;
        }
        WM_KEYDOWN => {
            let key = wp as u16;
            if key == VK_RETURN {
                activate(hwnd, Hit::Main);
            } else if key == VK_ESCAPE {
                activate(hwnd, Hit::Close);
            }
            return 0;
        }
        WM_PROGRESS => {
            with(|a| {
                if a.ui.phase == Phase::Installing {
                    a.ui.pct = a.ui.pct.max(wp as f32 / 10.0);
                }
            });
            redraw(hwnd, None);
            return 0;
        }
        WM_FINISHED => {
            let code = wp as isize as i32;
            let passive = with(|a| {
                a.ui.phase = if code == 0 { Phase::Done } else { Phase::Error(code) };
                a.ui.pct = if code == 0 { 100.0 } else { 0.0 };
                a.exit = code;
                a.mode == Mode::Passive
            });
            redraw(hwnd, None);
            // passive: "installed" stays visible for a moment; an error stays until the window is closed
            if code == 0 && passive == Some(true) {
                // SAFETY: a timer on our own window.
                unsafe { SetTimer(hwnd, CLOSE_TIMER, 1500, None) };
            }
            return 0;
        }
        WM_TIMER if wp == CLOSE_TIMER => {
            // SAFETY: our own window and timer.
            unsafe {
                KillTimer(hwnd, CLOSE_TIMER);
                DestroyWindow(hwnd);
            }
            return 0;
        }
        WM_DPICHANGED => {
            // SAFETY: lparam points to the suggested window rect (documented for WM_DPICHANGED).
            let r = unsafe { *(lp as *const RECT) };
            with(|a| a.scale = (wp & 0xffff) as f32 / 96.0);
            redraw(hwnd, Some(POINT { x: r.left, y: r.top }));
            return 0;
        }
        WM_CLOSE => {
            if with(|a| a.ui.can_close()).unwrap_or(true) {
                // SAFETY: our own window.
                unsafe { DestroyWindow(hwnd) };
            }
            return 0;
        }
        WM_DESTROY => {
            // SAFETY: ends the message loop of this thread.
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ => {}
    }
    // SAFETY: default handling with the arguments we were given.
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// The app icon (PNG) as a window icon.
fn icon(png: &[u8], size: i32) -> HICON {
    // SAFETY: CreateIconFromResourceEx reads `png.len()` bytes; PNG data is accepted since Windows Vista.
    unsafe { CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x0003_0000, size, size, LR_DEFAULTCOLOR) }
}

fn main() {
    let mode = Mode::from_args(std::env::args().skip(1));
    // the language of the last install (an update keeps it), else the one Windows runs in
    let lang = install::stored_lang().unwrap_or_else(system_lang);
    if mode == Mode::Silent {
        std::process::exit(install::run(lang, None, &|_| {}));
    }
    std::process::exit(window(mode, lang));
}

/// Shows the setup window until it is closed; returns the exit code.
fn window(mode: Mode, lang: Lang) -> i32 {
    let title = wide("Deck Studio Setup");
    let class = wide("DeckStudioSetup");
    // SAFETY: Win32 window setup on this (the UI) thread; all pointers outlive the calls.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let module = GetModuleHandleW(null());
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: module,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);

        // centred on the primary monitor's work area
        let size = (TOTAL * GetDpiForSystem() as f32 / 96.0).round() as i32;
        let mut work = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
        let x = work.left + (work.right - work.left - size) / 2;
        let y = work.top + (work.bottom - work.top - size) / 2;
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_APPWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP | WS_SYSMENU | WS_MINIMIZEBOX,
            x,
            y,
            size,
            size,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if hwnd.is_null() {
            return -1;
        }
        SendMessageW(
            hwnd,
            WM_SETICON,
            ICON_SMALL as usize,
            icon(include_bytes!("../../studio/icons/16x16.png"), 16) as isize,
        );
        SendMessageW(
            hwnd,
            WM_SETICON,
            ICON_BIG as usize,
            icon(include_bytes!("../../studio/icons/32x32.png"), 32) as isize,
        );

        let ui = Ui {
            phase: Phase::Idle,
            lang,
            pct: 0.0,
            hover: Hit::None,
            pressed: Hit::None,
            demo: install::demo(),
            version: env!("CARGO_PKG_VERSION"),
            dir: install::install_dir().display().to_string(),
            // moving an install would leave the old folder and its uninstaller behind: uninstall first
            dir_free: install::previous_dir().is_none() && mode == Mode::Normal,
            dir_denied: false,
        };
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        APP.with(|a| {
            *a.borrow_mut() = Some(App { ui, renderer: Renderer::new(), scale, tracking: false, mode, exit: 0 })
        });
        redraw(hwnd, None);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        if mode == Mode::Passive {
            activate(hwnd, Hit::Main);
        }

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    with(|a| a.exit).unwrap_or(0)
}

/// German if Windows runs in German, else English (the user can switch in the window).
fn system_lang() -> Lang {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: no arguments, returns a LANGID.
    let id = unsafe { GetUserDefaultUILanguage() };
    if id & 0x3ff == 0x07 { Lang::De } else { Lang::En }
}

#[cfg(test)]
mod tests {
    use super::Mode;

    fn mode(args: &[&str]) -> Mode {
        Mode::from_args(args.iter().map(|a| a.to_string()))
    }

    #[test]
    fn switches() {
        assert_eq!(mode(&[]), Mode::Normal);
        assert_eq!(mode(&["--fail"]), Mode::Normal);
        assert_eq!(mode(&["/P"]), Mode::Passive);
        assert_eq!(mode(&["/p"]), Mode::Passive);
        assert_eq!(mode(&["/S"]), Mode::Silent);
        assert_eq!(mode(&["/P", "/s"]), Mode::Silent);
    }
}
