//! Language of Deck Studio: German or English.
//!
//! The installer asks for it and keeps it where NSIS remembers its own language:
//! `HKCU\Software\traxonLp\Deck Studio`, value `Installer Language` (Windows language id, 1031 / 1033). deckd reads
//! it at start. Changing the language in the app writes the same value, so the next installer run (update or
//! reinstall) and the app window use it too. Without the value (a build started by hand), the Windows display
//! language decides: German if it is German, else English.

use i18n::Lang;
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

pub const KEY: &str = r"Software\traxonLp\Deck Studio";
pub const VALUE: &str = "Installer Language";

/// Read the language and use it for all texts of this process.
pub fn init() -> Lang {
    let l = match stored() {
        Some(l) => l,
        None => {
            let l = system();
            let _ = store(l); // the next installer run should not ask again
            l
        }
    };
    i18n::set(l);
    l
}

fn stored() -> Option<Lang> {
    let k = RegKey::predef(HKEY_CURRENT_USER).open_subkey(KEY).ok()?;
    let v =
        k.get_value::<String, _>(VALUE).ok().or_else(|| k.get_value::<u32, _>(VALUE).ok().map(|n| n.to_string()))?;
    Lang::from_langid(v.trim().parse().ok()?)
}

fn system() -> Lang {
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    Lang::from_langid(u32::from(id)).unwrap_or(Lang::En)
}

pub fn store(l: Lang) -> std::io::Result<()> {
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(KEY)?;
    k.set_value(VALUE, &l.langid().to_string())
}

/// Switch the language (from the app): remember it, use it, relabel the tray.
pub fn set(l: Lang) -> std::io::Result<()> {
    store(l)?;
    i18n::set(l);
    crate::market::forget();
    crate::tray::language_changed();
    Ok(())
}
