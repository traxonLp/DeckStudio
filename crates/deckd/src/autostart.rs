//! Start Deck Studio with Windows.
//!
//! The installer registers deckd under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `DeckStudio`.
//! The switch in the app (Über Deck Studio) adds or removes that value and also remembers the choice as `Autostart`
//! (1 / 0) next to the language (`lang::KEY`). The installer reads it (installer/hooks.nsh), so an update or a
//! reinstall does not switch a disabled autostart back on. Uninstalling removes both.

use std::io;
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const RUN_VALUE: &str = "DeckStudio";
pub const CHOICE: &str = "Autostart";

/// deckd starts with Windows.
pub fn enabled() -> bool {
    enabled_in(RUN_KEY)
}

/// Switch it on (for this deckd.exe) or off and remember the choice for the installer.
pub fn set(on: bool) -> io::Result<()> {
    set_in(RUN_KEY, crate::lang::KEY, &std::env::current_exe()?, on)
}

fn enabled_in(run_key: &str) -> bool {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(run_key)
        .and_then(|k| k.get_value::<String, _>(RUN_VALUE))
        .is_ok_and(|v| !v.trim().is_empty())
}

fn set_in(run_key: &str, choice_key: &str, exe: &std::path::Path, on: bool) -> io::Result<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (run, _) = hkcu.create_subkey(run_key)?;
    if on {
        // quoted like the installer writes it: the install folder ("Deck Studio") has a space
        run.set_value(RUN_VALUE, &format!("\"{}\"", exe.display()))?;
    } else {
        match run.delete_value(RUN_VALUE) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            r => r?,
        }
    }
    let (choice, _) = hkcu.create_subkey(choice_key)?;
    choice.set_value(CHOICE, &u32::from(on))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Works on a key of its own under HKCU, never on the real Run key.
    #[test]
    fn switch_and_remember() {
        let base = format!(r"Software\traxonLp\Deck Studio Test {}", std::process::id());
        let run = format!(r"{base}\Run");
        let exe = std::path::Path::new(r"C:\Users\x\AppData\Local\Deck Studio\deckd.exe");
        let choice =
            || RegKey::predef(HKEY_CURRENT_USER).open_subkey(&base).unwrap().get_value::<u32, _>(CHOICE).unwrap();

        assert!(!enabled_in(&run));
        set_in(&run, &base, exe, true).unwrap();
        assert!(enabled_in(&run));
        let v: String = RegKey::predef(HKEY_CURRENT_USER).open_subkey(&run).unwrap().get_value(RUN_VALUE).unwrap();
        assert_eq!(v, format!("\"{}\"", exe.display()));
        assert_eq!(choice(), 1);

        set_in(&run, &base, exe, false).unwrap();
        assert!(!enabled_in(&run));
        assert_eq!(choice(), 0);
        set_in(&run, &base, exe, false).unwrap(); // already off: no error

        RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&base).unwrap();
    }
}
