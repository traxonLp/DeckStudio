//! Runs the embedded NSIS installer silently (`/S`) and reports progress: on a worker thread for the window,
//! or on the main thread when the setup itself runs silently. In demo mode (no installer embedded) it only plays an install; `--fail` makes that one fail.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::ui::Lang;

mod payload {
    include!(concat!(env!("OUT_DIR"), "/payload.rs"));
}

pub fn demo() -> bool {
    payload::PAYLOAD.is_none()
}

/// What the worker reports.
pub enum Event {
    /// 0..=100
    Progress(f32),
    /// The installer's exit code (0: installed), -1 if it could not be started.
    Finished(i32),
}

/// Where Deck Studio is installed: the folder of the last install (the NSIS installer keeps it as the default
/// value of its product key and reuses it when no `/D=` is given), else the default of installMode currentUser.
pub fn install_dir() -> PathBuf {
    previous_dir().unwrap_or_else(default_dir)
}

pub fn default_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("Deck Studio")
}

/// The folder of an existing install, if there is one.
pub fn previous_dir() -> Option<PathBuf> {
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(LANG_KEY).ok()?;
    let dir: String = key.get_value("").ok()?;
    let dir = PathBuf::from(dir.trim().trim_matches('"'));
    dir.join("deckd.exe").is_file().then_some(dir)
}

/// The folder picked in the dialog as install folder: inside it a "Deck Studio" folder, unless it is one.
pub fn target_in(picked: &Path) -> PathBuf {
    if picked.file_name().is_some_and(|n| n.eq_ignore_ascii_case("Deck Studio")) {
        picked.to_path_buf()
    } else {
        picked.join("Deck Studio")
    }
}

/// Whether this user may write there (the installer runs without admin rights, so Program Files is out).
pub fn writable(dir: &Path) -> bool {
    let existed = dir.exists();
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".deckstudio-setup-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    if !existed {
        let _ = std::fs::remove_dir(dir);
    }
    ok
}

/// Starts DeckStudio.exe from the install folder (it starts deckd if that is not running yet).
pub fn launch() {
    let exe = install_dir().join("DeckStudio.exe");
    if exe.is_file() {
        let _ = Command::new(exe).spawn();
    }
}

/// The language stored by the last install (or switched in the app), if any.
pub fn stored_lang() -> Option<Lang> {
    let key = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).open_subkey(LANG_KEY).ok()?;
    let id: String = key.get_value("Installer Language").ok()?;
    Lang::from_lcid(id.trim().parse().ok()?)
}

/// Where the NSIS installer keeps its language (MANUPRODUCTKEY, installer/hooks.nsh).
const LANG_KEY: &str = r"Software\traxonLp\Deck Studio";

/// Runs the install on a new thread; `report` is called from that thread.
pub fn start(lang: Lang, dir: Option<PathBuf>, report: impl Fn(Event) + Send + 'static) {
    std::thread::spawn(move || {
        let code = run(lang, dir.as_deref(), &|pct| report(Event::Progress(pct)));
        report(Event::Finished(code));
    });
}

/// Runs the install on this thread and returns the installer's exit code (0: installed, -1: did not start).
/// `dir`: install there; None keeps the folder of the last install (or the default).
pub fn run(lang: Lang, dir: Option<&Path>, progress: &dyn Fn(f32)) -> i32 {
    match payload::PAYLOAD {
        Some(setup) => run_payload(setup, lang, dir, progress),
        None => play(progress),
    }
}

fn run_payload(setup: &[u8], lang: Lang, dir: Option<&Path>, progress: &dyn Fn(f32)) -> i32 {
    // The NSIS installer reads the language from here and skips its language dialog (installer/hooks.nsh).
    let _ = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .create_subkey(LANG_KEY)
        .and_then(|(key, _)| key.set_value("Installer Language", &lang.lcid().to_string()));

    let exe = std::env::temp_dir().join(format!("DeckStudio-setup-{}.exe", std::process::id()));
    let mut cmd = Command::new(&exe);
    match dir {
        // NSIS wants /D= last and unquoted, even with spaces in the path
        Some(d) => cmd.raw_arg(format!("/S /D={}", d.display())),
        None => cmd.arg("/S"),
    };
    let mut child = match std::fs::write(&exe, setup).and_then(|_| cmd.spawn()) {
        Ok(c) => c,
        Err(_) => {
            let _ = std::fs::remove_file(&exe);
            return -1;
        }
    };

    let dir = dir.map_or_else(install_dir, Path::to_path_buf);
    // Over an existing install the folder is full from the start: then the bar follows the time instead.
    let total = payload::INSTALLED_BYTES.filter(|_| dir_size(&dir) == 0);
    let t0 = Instant::now();
    let code = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.code().unwrap_or(-1),
            Ok(None) => {}
            Err(_) => break -1,
        }
        let pct = if let Some(total) = total {
            dir_size(&dir) as f32 / total as f32 * 100.0
        } else {
            90.0 * (1.0 - (-t0.elapsed().as_secs_f32() / 20.0).exp())
        };
        progress(pct.min(99.0));
        std::thread::sleep(Duration::from_millis(200));
    };
    // the installer may still hold its file for a moment after exiting
    for _ in 0..20 {
        if std::fs::remove_file(&exe).is_ok() || !exe.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    code
}

/// Demo: the bar fills in a few seconds, like the canvas prototype.
fn play(progress: &dyn Fn(f32)) -> i32 {
    let fail = std::env::args().any(|a| a == "--fail");
    let mut rng = Instant::now().elapsed().subsec_nanos() | 1;
    let mut next = move || {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        (rng % 1000) as f32 / 1000.0
    };
    let fail_at = if fail { 55.0 + next() * 30.0 } else { f32::INFINITY };
    let mut pct = 0.0;
    loop {
        std::thread::sleep(Duration::from_millis(80));
        pct += 1.5 + next() * 4.0;
        if pct >= fail_at {
            return 2;
        }
        if pct >= 100.0 {
            progress(100.0);
            return 0;
        }
        progress(pct);
    }
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_folder_gets_a_deck_studio_folder() {
        assert_eq!(target_in(Path::new(r"D:\Apps")), Path::new(r"D:\Apps\Deck Studio"));
        assert_eq!(target_in(Path::new(r"D:\Apps\deck studio")), Path::new(r"D:\Apps\deck studio"));
    }

    #[test]
    fn write_check_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("deckstudio-setup-test-{}", std::process::id()));
        assert!(writable(&dir));
        assert!(!dir.exists());
        // a path below a file can never be created
        let file = std::env::temp_dir().join(format!("deckstudio-setup-file-{}", std::process::id()));
        std::fs::write(&file, b"").unwrap();
        assert!(!writable(&file.join("Deck Studio")));
        std::fs::remove_file(file).unwrap();
    }
}
