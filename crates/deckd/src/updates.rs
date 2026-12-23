//! Updates: Deck Studio itself (selfupdate.rs, GitHub releases), marketplace plugins, Ulanzi Studio and the
//! D200 firmware.
//!
//! Ulanzi's own update endpoints (same ones Ulanzi Studio 3.4 calls):
//! - GET /deck/software?os=Windows&ver=<studio>&lang=     -> needUpdate, version, downloadUrl, md5, versionInfo
//! - GET /deck/firmware?pid=d200&ver=<firmware>&lang=     -> needUpdate, version, downloadUrl, md5, versionInfo
//!
//! Firmware is never written by us: the transfer command is not public and a wrong guess could brick the
//! device. Ulanzi Studio ships the current D200 firmware and flashes it itself, so "install" here means:
//! release the device and start Ulanzi Studio.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{anyhow, bail};
use parking_lot::Mutex;
use regex::Regex;
use serde_json::{Value, json};

use crate::selfupdate::{SelfUpdater, is_experimental};
use crate::studio::{Studio, now, spawn};
use crate::{market, paths, win};

const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);

pub fn vtuple(v: &str) -> Vec<u64> {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\d+").unwrap()).find_iter(v).filter_map(|m| m.as_str().parse().ok()).collect()
}

/// True if version a is newer than b.
pub fn newer(a: &str, b: &str) -> bool {
    let a = vtuple(a);
    !a.is_empty() && a > vtuple(b)
}

/// (exe path, version) of the installed Ulanzi Studio.
pub fn studio_install() -> (Option<PathBuf>, Option<String>) {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    for (root, key) in [
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\UlanziDeck"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\UlanziDeck"),
        (HKEY_CURRENT_USER, r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\UlanziDeck"),
    ] {
        let Ok(k) = RegKey::predef(root).open_subkey(key) else { continue };
        let exe: String = k.get_value("DisplayIcon").unwrap_or_default();
        let exe = PathBuf::from(exe.split(',').next().unwrap_or("").trim_matches('"'));
        if exe.is_file() {
            return (Some(exe), k.get_value("DisplayVersion").ok());
        }
    }
    let exe = PathBuf::from(r"C:\Program Files (x86)\Ulanzi Studio\UlanziDeck.exe");
    if exe.is_file() { (Some(exe), None) } else { (None, None) }
}

fn read_trim(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// Firmware versions Ulanzi Studio carries for the model: app (bin/01) and system image (bin/02/01).
pub fn bundled_firmware(studio_exe: Option<&Path>, model: &str) -> Value {
    let mut out = serde_json::Map::new();
    let mut bases = Vec::new();
    if let Some(dir) = studio_exe.and_then(Path::parent) {
        bases.push(dir.join("Ulanzi").join("UlanziDeck").join("defProfile").join(model));
    }
    bases.push(paths::ulanzi_appdata().join("defProfile").join(model));
    for base in bases {
        for (part, rel) in [("app", vec!["bin", "01", "binversion"]), ("system", vec!["bin", "02", "01", "binversion"])]
        {
            let p = rel.iter().fold(base.clone(), |p, r| p.join(r));
            if let Some(v) = read_trim(&p)
                && newer(&v, out.get(part).and_then(Value::as_str).unwrap_or("0"))
            {
                out.insert(part.into(), json!(v));
            }
        }
    }
    Value::Object(out)
}

/// The D200 reports a JSON blob (IN 0x0303) with Dversion / HardwareVersion - if it sent one.
pub fn device_firmware(info: Option<&str>) -> Value {
    let Some(info) = info else { return Value::Null };
    if let Ok(d) = serde_json::from_str::<Value>(info)
        && d.is_object()
    {
        return json!({"version": d["Dversion"], "hardware": d["HardwareVersion"]});
    }
    Regex::new(r"Dversion\W+([\d.]+)").unwrap().captures(info).map(|m| json!({"version": &m[1]})).unwrap_or(Value::Null)
}

pub struct Updater {
    st: Weak<Studio>,
    status: Mutex<Value>,
    dl_dir: PathBuf,
    pub app: SelfUpdater,
}

impl Updater {
    pub fn new(st: &Arc<Studio>) -> Arc<Updater> {
        Arc::new(Updater {
            st: Arc::downgrade(st),
            status: Mutex::new(json!({"checked": null, "checking": false, "error": null, "plugins": [], "studio": {},
                                      "firmware": {}, "download": null})),
            dl_dir: st.paths.downloads.clone(),
            app: SelfUpdater::new(st.paths.clone()),
        })
    }

    fn studio(&self) -> anyhow::Result<Arc<Studio>> {
        self.st.upgrade().ok_or_else(|| anyhow!("beendet"))
    }

    fn log(&self, t: &str) {
        match self.st.upgrade() {
            Some(s) => s.log_ui(t),
            None => tracing::info!("{t}"),
        }
    }

    pub fn start(self: &Arc<Self>, first_delay: Duration) {
        let u = self.clone();
        spawn("updates", move || {
            std::thread::sleep(first_delay);
            loop {
                let auto =
                    u.st.upgrade()
                        .is_some_and(|s| s.cfg_get(|c| c["auto_update_plugins"].clone()).as_bool().unwrap_or(true));
                u.check();
                if auto && u.status.lock()["plugins"].as_array().is_some_and(|a| !a.is_empty()) {
                    u.update_plugins(None, true);
                }
                std::thread::sleep(CHECK_EVERY);
            }
        });
    }

    /// The update channel from the config (`update_channel`: "stable" or "experimental"). Not chosen yet: the one the
    /// running version comes from, so a tester who installed an experimental setup by hand stays on it.
    fn sync_channel(&self) {
        let Some(s) = self.st.upgrade() else { return };
        let on = match s.cfg_get(|c| c["update_channel"].clone()).as_str() {
            Some(c) => c == "experimental",
            None => is_experimental(crate::VERSION),
        };
        self.app.set_experimental(on);
    }

    /// Look for a Deck Studio release only (the channel was changed).
    pub fn check_app(&self) -> anyhow::Result<Value> {
        self.sync_channel();
        let r = self.app.check();
        if let Some(s) = self.st.upgrade() {
            s.emit("updates", json!({"count": self.count()}));
        }
        r?;
        Ok(self.get())
    }

    pub fn check(&self) -> Value {
        {
            let mut s = self.status.lock();
            if s["checking"] == true {
                return s.clone();
            }
            s["checking"] = json!(true);
        }
        let mut err = Vec::new();
        let mut plugins = Vec::new();
        self.sync_channel();
        if let Err(e) = self.app.check() {
            err.push(format!("Deck Studio: {e}"));
        }
        // plugins vs. marketplace
        let st = self.st.upgrade();
        match market::catalog(true) {
            Ok(_) => {
                for (uuid, have, name, builtin) in
                    st.as_ref().and_then(|s| s.plugins().map(|p| p.installed())).unwrap_or_default()
                {
                    let have = have.as_str().unwrap_or("").to_string();
                    if let Ok(Some(m)) = market::find_by_uuid(&uuid)
                        && newer(m["version"].as_str().unwrap_or(""), &have)
                    {
                        plugins.push(json!({"uuid": uuid, "id": m["id"], "name": name, "installed": have,
                                                "available": m["version"], "icon": m["icon"], "builtin": builtin}));
                    }
                }
            }
            Err(e) => err.push(format!("Marketplace: {e}")),
        }
        // Ulanzi Studio
        let (exe, ver) = studio_install();
        let mut studio = json!({"installed": ver, "path": exe.as_ref().map(|e| e.to_string_lossy())});
        if let Some(v) = &ver {
            let q = format!("/deck/software?os=Windows&ver={}&lang={}", enc(v), market::lang());
            match market::get_json(&q) {
                Ok(d) => {
                    let d = &d["data"];
                    if d["needUpdate"].as_bool().unwrap_or(false) && newer(d["version"].as_str().unwrap_or(""), v) {
                        studio["available"] = d["version"].clone();
                        studio["url"] = d["downloadUrl"].clone();
                        studio["md5"] = json!(d["md5"].as_str().unwrap_or(""));
                        studio["size"] = json!(d["size"].as_u64().unwrap_or(0));
                        studio["notes"] = json!(d["versionInfo"].as_str().unwrap_or(""));
                        studio["title"] = json!(d["versionTitle"].as_str().unwrap_or(""));
                    }
                }
                Err(e) => err.push(format!("Ulanzi Studio: {e}")),
            }
        }
        // D200 firmware
        let info = st.as_ref().and_then(|s| s.dev()).and_then(|d| d.info());
        let mut fw =
            json!({"bundled": bundled_firmware(exe.as_deref(), "D200"), "device": device_firmware(info.as_deref())});
        let current = fw["device"]["version"].as_str().or(fw["bundled"]["app"].as_str()).map(str::to_string);
        if let Some(cur) = current {
            match market::get_json(&format!("/deck/firmware?pid=d200&ver={}&lang={}", enc(&cur), market::lang())) {
                Ok(d) => {
                    let d = &d["data"];
                    if d["needUpdate"].as_bool().unwrap_or(false) && d["version"].is_string() {
                        fw["online"] = json!({"version": d["version"], "notes": d["versionInfo"].as_str().unwrap_or(""),
                                              "title": d["versionTitle"].as_str().unwrap_or("")});
                    }
                }
                Err(e) => err.push(format!("Firmware: {e}")),
            }
        }
        let dv = fw["device"]["version"].as_str().map(str::to_string);
        let needed = fw.get("online").is_some()
            || dv.is_some_and(|dv| fw["bundled"]["app"].as_str().is_some_and(|b| newer(b, &dv)));
        fw["needed"] = json!(needed);
        let out = {
            let mut s = self.status.lock();
            s["checking"] = json!(false);
            s["checked"] = json!(now());
            s["error"] = if err.is_empty() { Value::Null } else { json!(err.join("; ")) };
            s["plugins"] = json!(plugins);
            s["studio"] = studio;
            s["firmware"] = fw;
            s.clone()
        };
        let n = self.count();
        if let Some(s) = &st {
            s.emit("updates", json!({"count": n}));
        }
        if n > 0 {
            self.log(&i18n::trf!("Updates verfügbar: {}", n));
        }
        out
    }

    pub fn count(&self) -> usize {
        let s = self.status.lock();
        self.app.available() as usize
            + s["plugins"].as_array().map_or(0, Vec::len)
            + s["studio"].get("available").is_some() as usize
            + (s["firmware"]["needed"] == true) as usize
    }

    pub fn get(&self) -> Value {
        self.sync_channel();
        let auto =
            self.st.upgrade().is_none_or(|s| s.cfg_get(|c| c["auto_update_plugins"].clone()).as_bool().unwrap_or(true));
        let mut v = self.status.lock().clone();
        v["app"] = self.app.get();
        v["count"] = json!(self.count());
        v["auto_plugins"] = json!(auto);
        v
    }

    /// Drop a pending plugin update (the plugin was uninstalled).
    pub fn forget_plugin(&self, uuid: &str) {
        if let Some(a) = self.status.lock()["plugins"].as_array_mut() {
            a.retain(|x| x["uuid"] != uuid);
        }
        if let Some(s) = self.st.upgrade() {
            s.emit("updates", json!({"count": self.count()}));
        }
    }

    pub fn update_plugins(&self, uuids: Option<Vec<String>>, auto: bool) -> Value {
        let (mut done, mut failed) = (Vec::new(), Vec::new());
        let list = self.status.lock()["plugins"].as_array().cloned().unwrap_or_default();
        for u in list {
            let uuid = u["uuid"].as_str().unwrap_or("").to_string();
            if uuids.as_ref().is_some_and(|l| !l.contains(&uuid)) {
                continue;
            }
            let name = u["name"].as_str().unwrap_or("").to_string();
            match self.studio().and_then(|s| s.market_install(u["id"].as_i64().unwrap_or(0))) {
                Ok(_) => {
                    let how = if auto { i18n::tr(" (automatisch)") } else { "" };
                    self.log(&i18n::trf!(
                        "Plugin aktualisiert{}: {} {} → {}",
                        how,
                        name,
                        u["installed"].as_str().unwrap_or(""),
                        u["available"].as_str().unwrap_or("")
                    ));
                    done.push(name);
                    let mut s = self.status.lock();
                    if let Some(a) = s["plugins"].as_array_mut() {
                        a.retain(|x| x["uuid"] != uuid.as_str());
                    }
                }
                Err(e) => {
                    self.log(&i18n::trf!("Plugin-Update fehlgeschlagen: {}: {}", name, e));
                    failed.push(format!("{name}: {e}"));
                }
            }
        }
        if let Some(s) = self.st.upgrade() {
            s.emit("updates", json!({"count": self.count()}));
        }
        json!({"updated": done, "failed": failed})
    }

    /// Download the Ulanzi Studio installer (Ulanzi CDN only, md5 checked) and start it.
    pub fn install_studio(self: &Arc<Self>) -> anyhow::Result<Value> {
        let s = self.status.lock()["studio"].clone();
        let url = s["url"]
            .as_str()
            .filter(|u| !u.is_empty())
            .ok_or_else(|| anyhow!(i18n::tr("Kein Ulanzi-Studio-Update verfügbar")))?
            .to_string();
        {
            let mut st = self.status.lock();
            if st["download"]["state"] == "loading" {
                return Ok(st["download"].clone());
            }
            st["download"] = json!({"state": "loading", "done": 0, "total": s["size"].as_u64().unwrap_or(0)});
        }
        let me = self.clone();
        spawn("studio-download", move || {
            let r = (|| -> anyhow::Result<()> {
                std::fs::create_dir_all(&me.dl_dir)?;
                let u = url::Url::parse(&url)?;
                let name: String = u
                    .path_segments()
                    .and_then(|mut s| s.next_back())
                    .unwrap_or("UlanziStudioSetup.exe")
                    .chars()
                    .map(|c| if c.is_alphanumeric() || "._-".contains(c) { c } else { '_' })
                    .collect();
                if !name.to_lowercase().ends_with(".exe") {
                    bail!(i18n::tr("Unerwarteter Dateityp"));
                }
                let dest = me.dl_dir.join(&name);
                let md5 = market::fetch_to(&url, &dest, |d, t| {
                    let mut st = me.status.lock();
                    st["download"]["done"] = json!(d);
                    if t > 0 {
                        st["download"]["total"] = json!(t);
                    }
                })?;
                let want = s["md5"].as_str().unwrap_or("");
                if !want.is_empty() && !md5.eq_ignore_ascii_case(want) {
                    let _ = std::fs::remove_file(&dest);
                    bail!(i18n::tr("Prüfsumme stimmt nicht - Download verworfen"));
                }
                {
                    let mut st = me.status.lock();
                    st["download"]["state"] = json!("starting");
                    st["download"]["path"] = json!(dest.to_string_lossy());
                }
                me.log(&i18n::trf!(
                    "Ulanzi Studio {} heruntergeladen, starte Installer …",
                    s["available"].as_str().unwrap_or("")
                ));
                win::shell_open(&dest.to_string_lossy(), None)?; // ShellExecute -> UAC prompt of the installer
                me.status.lock()["download"]["state"] = json!("started");
                Ok(())
            })();
            if let Err(e) = r {
                let mut st = me.status.lock();
                st["download"]["state"] = json!("error");
                st["download"]["error"] = json!(e.to_string());
                drop(st);
                me.log(&i18n::trf!("Ulanzi-Studio-Update fehlgeschlagen: {}", e));
            }
        });
        Ok(self.status.lock()["download"].clone())
    }

    pub fn firmware_via_studio(&self) -> anyhow::Result<Value> {
        let exe = studio_install().0.ok_or_else(|| anyhow!(i18n::tr("Ulanzi Studio ist nicht installiert")))?;
        self.log(i18n::tr("Starte Ulanzi Studio für das Firmware-Update - das D200 wird solange freigegeben."));
        win::shell_open(&exe.to_string_lossy(), None)?;
        Ok(json!({"ok": true}))
    }
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(newer("1.10.0", "1.9.9"));
        assert!(!newer("1.4.0", "1.4.0"));
        assert!(newer("v2.0.0", "1.4.0"));
        assert!(!newer("", "1.0"));
        assert_eq!(device_firmware(Some(r#"{"Dversion":"1.2.3","HardwareVersion":"H1"}"#))["version"], "1.2.3");
        assert_eq!(device_firmware(Some("xx Dversion: 2.0.1 yy"))["version"], "2.0.1");
    }
}
