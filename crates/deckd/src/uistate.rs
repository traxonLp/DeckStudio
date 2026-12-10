//! What the UI keeps between starts (the generator's last design, whether the tour ran): one file per key in
//! `<data>/ui`, `<key>.txt` (so the temp file of the atomic write, `<key>.tmp`, is never another key's). Not in the page's localStorage, whose origin is `127.0.0.1:<port>`: on another port (8200 taken)
//! it would start empty.

use std::path::Path;

use serde_json::{Map, Value};

/// A key becomes a file name: letters, digits, `.`, `-`, `_`, not starting with a dot.
pub fn valid_key(k: &str) -> bool {
    !k.is_empty()
        && k.len() <= 64
        && !k.starts_with('.')
        && k.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// All keys with their values (a missing folder: none).
pub fn list(dir: &Path) -> Value {
    let mut m = Map::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(key) = name.strip_suffix(".txt").filter(|k| valid_key(k)) else { continue };
        if let Ok(v) = std::fs::read_to_string(e.path()) {
            m.insert(key.to_string(), Value::String(v));
        }
    }
    Value::Object(m)
}

/// Write a key, or remove it with `None`.
pub fn set(dir: &Path, key: &str, value: Option<&str>) -> anyhow::Result<()> {
    anyhow::ensure!(valid_key(key), "invalid key: {key}");
    let path = dir.join(format!("{key}.txt"));
    match value {
        Some(v) => {
            std::fs::create_dir_all(dir)?;
            crate::config::write_atomic(&path, v.as_bytes(), false)?;
        }
        None => match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert!(valid_key("d200"));
        assert!(valid_key("deckstudio.tour"));
        assert!(valid_key("d200-wpname"));
        for bad in ["", ".hidden", "..", "a/b", "a\\b", "c:x", "ä", &"x".repeat(65)] {
            assert!(!valid_key(bad), "{bad}");
        }
    }

    #[test]
    fn roundtrip() {
        let dir = std::env::temp_dir().join(format!("deckd-ui-{}", uuid::Uuid::new_v4()));
        assert_eq!(list(&dir), serde_json::json!({}));
        set(&dir, "d200", Some("{\"a\":1}")).unwrap();
        set(&dir, "deckstudio.tour", Some("1")).unwrap();
        set(&dir, "d200", Some("{\"a\":2}")).unwrap();
        assert_eq!(list(&dir), serde_json::json!({"d200": "{\"a\":2}", "deckstudio.tour": "1"}));
        set(&dir, "d200", None).unwrap();
        set(&dir, "gone", None).unwrap();
        assert_eq!(list(&dir), serde_json::json!({"deckstudio.tour": "1"}));
        assert!(set(&dir, "../x", Some("1")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
