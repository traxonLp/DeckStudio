//! config.json: profiles, pages, keys. Kept as plain JSON (same format as the Python version, unknown
//! fields survive). Written atomically with the previous version kept as config.json.bak.

use std::io::Write;
use std::path::Path;

use serde_json::{Value, json};

pub fn new_config() -> Value {
    let pid = uuid::Uuid::new_v4().to_string();
    let page = uuid::Uuid::new_v4().to_string();
    json!({
        "version": 1, "brightness": 80, "font": Value::Object(d200_proto::default_font()), "default_profile": pid,
        "profiles": {pid.clone(): {"name": i18n::tr("Standard"), "app": "", "pages": [page.clone()]}},
        "pages": {page: {"profile": pid, "keys": {"3_2": {"action": {"type": "smallwindow", "mode": 1}}}}}
    })
}

/// Python's `json.dumps(v, ensure_ascii=False, indent=1)`.
pub fn dumps(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut out, fmt);
    serde::Serialize::serialize(v, &mut ser).expect("json to memory");
    out
}

/// A config is usable when its start profile exists and has pages.
pub fn validate(cfg: &Value) -> Result<(), String> {
    let profiles = cfg.get("profiles").and_then(Value::as_object).filter(|p| !p.is_empty());
    let Some(profiles) = profiles else { return Err(i18n::tr("Konfiguration ungültig: keine Profile").into()) };
    let def = cfg.get("default_profile").and_then(Value::as_str).unwrap_or("");
    if !profiles.contains_key(def) {
        return Err(i18n::tr("Konfiguration ungültig: Start-Profil fehlt").into());
    }
    if !cfg.get("pages").is_some_and(Value::is_object) {
        return Err(i18n::tr("Konfiguration ungültig: Seiten fehlen").into());
    }
    for (id, p) in profiles {
        if p.get("pages").and_then(Value::as_array).is_none_or(|a| a.is_empty()) {
            return Err(i18n::trf!("Konfiguration ungültig: Profil {} hat keine Seite", id));
        }
    }
    Ok(())
}

/// Load config.json; if it is broken, config.json.bak; if both are missing, a new config.
/// Returns the config and a warning to show when something had to be repaired.
pub fn load(path: &Path) -> (Value, Option<String>) {
    let read = |p: &Path| -> Option<Result<Value, String>> {
        let data = std::fs::read(p).ok()?;
        let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data);
        Some(serde_json::from_slice::<Value>(data).map_err(|e| e.to_string()).and_then(|v| validate(&v).map(|_| v)))
    };
    let bak = path.with_extension("json.bak");
    match read(path) {
        Some(Ok(v)) => (v, None),
        Some(Err(e)) => {
            let keep = path.with_extension(format!("broken-{}.json", chrono::Local::now().format("%Y%m%d-%H%M%S")));
            let _ = std::fs::copy(path, &keep);
            match read(&bak) {
                Some(Ok(v)) => {
                    let _ = save(path, &v);
                    (
                        v,
                        Some(i18n::trf!(
                            "config.json war beschädigt ({}), letzte Sicherung geladen. Kopie: {}",
                            e,
                            keep.display()
                        )),
                    )
                }
                _ => {
                    let v = new_config();
                    let _ = save(path, &v);
                    (
                        v,
                        Some(i18n::trf!(
                            "config.json war beschädigt ({}) und keine Sicherung lesbar. Neu angelegt, Kopie: {}",
                            e,
                            keep.display()
                        )),
                    )
                }
            }
        }
        None => match read(&bak) {
            Some(Ok(v)) => {
                let _ = save(path, &v);
                (v, Some(i18n::tr("config.json fehlte, Sicherung geladen").into()))
            }
            _ => {
                let v = new_config();
                let _ = save(path, &v);
                (v, None)
            }
        },
    }
}

/// tmp file + fsync + rename; the version before goes to config.json.bak.
pub fn save(path: &Path, cfg: &Value) -> std::io::Result<()> {
    write_atomic(path, &dumps(cfg), true)
}

pub fn write_atomic(path: &Path, data: &[u8], backup: bool) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    if backup && path.exists() {
        let _ = std::fs::copy(path, path.with_extension("json.bak"));
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repairs_from_backup() {
        let dir = std::env::temp_dir().join(format!("deckd-cfg-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.json");
        let (a, w) = load(&p);
        assert!(w.is_none());
        let mut b = a.clone();
        b["brightness"] = json!(33);
        save(&p, &b).unwrap(); // a -> .bak, b -> config
        std::fs::write(&p, b"{ broken").unwrap();
        let (c, w) = load(&p);
        assert!(w.is_some());
        assert_eq!(c, a);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_unknown_fields_and_order() {
        let src = r#"{"version":1,"zzz":{"b":1,"a":2},"default_profile":"p","profiles":{"p":{"name":"x","pages":["g"]}},"pages":{"g":{"profile":"p","keys":{}}}}"#;
        let v: Value = serde_json::from_str(src).unwrap();
        let out: Value = serde_json::from_slice(&dumps(&v)).unwrap();
        assert_eq!(serde_json::to_string(&out).unwrap(), serde_json::to_string(&v).unwrap());
    }
}
