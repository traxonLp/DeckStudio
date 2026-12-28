//! Deck Studio texts in German and English, for deckd, the UI (WebAssembly) and the app window.
//!
//! The German text is written in the code and is the key: `tr("Beenden")`, `trf!("{} Profile übernommen", n)`.
//! `en.rs` holds the English for every key; a key without an entry stays German. The test at the bottom
//! checks that every `tr`/`trf!` in the crates has an entry.
//!
//! The language is chosen in the installer and can be changed later in the app (Über Deck Studio); deckd
//! keeps it in the registry, next to the installer's own choice (see crates/deckd/src/lang.rs).

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

mod en;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    De,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::De, Lang::En];

    /// "de" / "en"
    pub fn code(self) -> &'static str {
        match self {
            Lang::De => "de",
            Lang::En => "en",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        match code.get(..2).map(str::to_ascii_lowercase).as_deref() {
            Some("de") => Some(Lang::De),
            Some("en") => Some(Lang::En),
            _ => None,
        }
    }

    /// Windows language id as NSIS stores it ($LANGUAGE): 1031 German, 1033 English.
    pub fn langid(self) -> u32 {
        match self {
            Lang::De => 1031,
            Lang::En => 1033,
        }
    }

    /// Any German / English language id (primary language 0x07 / 0x09).
    pub fn from_langid(id: u32) -> Option<Lang> {
        match id & 0x3ff {
            0x07 => Some(Lang::De),
            0x09 => Some(Lang::En),
            _ => None,
        }
    }

    /// Name in its own language, for the language switch.
    pub fn name(self) -> &'static str {
        match self {
            Lang::De => "Deutsch",
            Lang::En => "English",
        }
    }

    /// For dates and times in the browser: "de-DE" / "en-US".
    pub fn locale(self) -> &'static str {
        match self {
            Lang::De => "de-DE",
            Lang::En => "en-US",
        }
    }
}

static LANG: AtomicU8 = AtomicU8::new(0);

pub fn set(lang: Lang) {
    LANG.store(lang as u8, Ordering::Relaxed);
}

pub fn get() -> Lang {
    if LANG.load(Ordering::Relaxed) == Lang::En as u8 { Lang::En } else { Lang::De }
}

fn english() -> &'static HashMap<&'static str, &'static str> {
    static MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    MAP.get_or_init(|| en::EN.iter().copied().collect())
}

/// The text in the current language.
pub fn tr(de: &'static str) -> &'static str {
    tr_in(get(), de)
}

pub fn tr_in(lang: Lang, de: &'static str) -> &'static str {
    match lang {
        Lang::De => de,
        Lang::En => english().get(de).copied().unwrap_or(de),
    }
}

/// Is there an English entry? For tests of tables whose labels go through `tr` later.
pub fn has_english(de: &str) -> bool {
    english().contains_key(de)
}

/// `tr` for texts with values: `{}` takes the next value, `{0}`, `{1}` a given one (for another word order).
pub fn tr_fmt(de: &'static str, args: &[&dyn Display]) -> String {
    fill(tr(de), args)
}

fn fill(tpl: &str, args: &[&dyn Display]) -> String {
    let mut out = String::with_capacity(tpl.len() + 16);
    let mut next = 0;
    let mut rest = tpl;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('}') {
            Some(j) if after[..j].chars().all(|c| c.is_ascii_digit()) => {
                let idx = if j == 0 {
                    next += 1;
                    next - 1
                } else {
                    after[..j].parse().unwrap_or(usize::MAX)
                };
                if let Some(a) = args.get(idx) {
                    out.push_str(&a.to_string());
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `trf!("Seite {} von {}", a, b)`: like `format!`, but translated (only `{}` / `{0}` placeholders).
#[macro_export]
macro_rules! trf {
    ($de:literal $(, $arg:expr)* $(,)?) => {
        $crate::tr_fmt($de, &[$(&$arg as &dyn ::std::fmt::Display),*])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_placeholders() {
        assert_eq!(fill("{} von {}", &[&1, &"zwei"]), "1 von zwei");
        assert_eq!(fill("{1} before {0}", &[&"a", &"b"]), "b before a");
        assert_eq!(fill("no {x} here {}", &[&7]), "no {x} here 7");
    }

    #[test]
    fn langids() {
        assert_eq!(Lang::from_langid(1031), Some(Lang::De));
        assert_eq!(Lang::from_langid(2055), Some(Lang::De)); // de-CH
        assert_eq!(Lang::from_langid(2057), Some(Lang::En)); // en-GB
        assert_eq!(Lang::from_langid(1036), None);
        assert_eq!(Lang::from_code("en-US"), Some(Lang::En));
    }

    #[test]
    fn english_is_unique_and_keeps_placeholders() {
        let mut seen = std::collections::HashSet::new();
        for (de, en) in en::EN {
            assert!(seen.insert(*de), "doppelt in en.rs: {de:?}");
            let count = |s: &str| s.matches('{').count();
            assert_eq!(count(de), count(en), "Platzhalter passen nicht: {de:?} / {en:?}");
        }
    }

    /// Every `tr("…")` / `trf!("…")` in the crates that show text needs an English entry.
    #[test]
    fn every_text_has_english() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut missing = Vec::new();
        for krate in ["d200-hid", "deckd", "studio", "studio-ui"] {
            let mut stack = vec![root.join(krate).join("src")];
            while let Some(dir) = stack.pop() {
                for e in std::fs::read_dir(&dir).unwrap().flatten() {
                    let p = e.path();
                    if p.is_dir() {
                        stack.push(p);
                    } else if p.extension().is_some_and(|x| x == "rs") {
                        let src = std::fs::read_to_string(&p).unwrap();
                        for key in keys(&src) {
                            if !english().contains_key(key.as_str()) {
                                missing.push(format!("{}: {key:?}", p.display()));
                            }
                        }
                    }
                }
            }
        }
        assert!(missing.is_empty(), "ohne Englisch:\n{}", missing.join("\n"));
    }

    /// In Leptos' `view!`, `<i></i> tr("…")` compiles but shows the call as text: it needs `{tr("…")}`.
    #[test]
    fn view_text_is_braced() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../studio-ui/src");
        let mut bad = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let src = std::fs::read_to_string(e.path()).unwrap();
            for (n, line) in src.lines().enumerate() {
                let mut rest = line;
                while let Some(i) = rest.find("tr(\"") {
                    let before = rest[..i].trim_end();
                    if before.ends_with('>') && !before.ends_with("=>") {
                        bad.push(format!("{}:{}: {}", e.path().display(), n + 1, line.trim()));
                    }
                    rest = &rest[i + 4..];
                }
            }
        }
        assert!(bad.is_empty(), "tr(…) als Text im view! braucht {{}}:\n{}", bad.join("\n"));
    }

    /// The string literals after `tr(` and `trf!(` (plain "…" literals with \" and \\ escapes).
    fn keys(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        for pat in ["tr(\"", "trf!(\""] {
            let mut rest = src;
            while let Some(i) = rest.find(pat) {
                let before = rest[..i].chars().next_back();
                rest = &rest[i + pat.len()..];
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue; // e.g. str(" or attr("
                }
                let mut s = String::new();
                let mut chars = rest.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some(o) => s.push(o),
                            None => break,
                        },
                        '"' => break,
                        c => s.push(c),
                    }
                }
                out.push(s);
            }
        }
        out
    }
}
