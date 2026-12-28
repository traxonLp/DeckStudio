//! Ulanzi plugin host: runs Ulanzi Studio plugins (Node .js or HTML) and speaks their WebSocket protocol.
//!
//! Wire format (Ulanzi JS plugin protocol V2/V3): every message is JSON {cmd, uuid, key, actionid, param, ...}.
//! - main service   -> connects with {"cmd":"connected","uuid":"<plugin uuid>"}
//! - property insp. -> connects with {"cmd":"connected","uuid":"<action uuid>","actionid":..,"key":..}
//! - host -> plugin : add, setactive, run, keydown, keyup, clear, paramfromapp, paramfromplugin, didReceiveSettings, ...
//! - plugin -> host : state, paramfromplugin/setSettings, toast, openurl, openview, hotkey, selectdialog, ...

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{anyhow, bail};
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use indexmap::IndexMap;
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use crate::studio::{Studio, sget, spawn};
use crate::{actions, images, paths, win};

pub const SOFTWARE_VERSION: &str = "3.4.16";
const DEVICE: &str = "D200";

fn read_json(p: &Path) -> anyhow::Result<Value> {
    let b = std::fs::read(p)?;
    let b = b.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&b);
    Ok(serde_json::from_slice(b)?)
}

pub fn ulanzi_plugins_dir() -> PathBuf {
    paths::ulanzi_appdata().join("Plugins")
}

/// Node.js: the one installed with Deck Studio, else Ulanzi Studio's, else PATH.
pub fn node_exe() -> Option<PathBuf> {
    let exe = paths::exe_dir();
    let mut c = vec![exe.join("node").join("node.exe"), exe.join("resources").join("node").join("node.exe")];
    if let Some(dir) = crate::updates::studio_install().0.and_then(|e| e.parent().map(Path::to_path_buf)) {
        c.push(dir.join("nodejs").join("node.exe"));
    }
    c.push(PathBuf::from(r"C:\Program Files (x86)\Ulanzi Studio\nodejs\node.exe"));
    c.into_iter().find(|p| p.is_file()).or_else(|| win::which("node.exe"))
}

pub struct Plugin {
    pub dir: PathBuf,
    pub folder: String,
    pub manifest: Value,
    pub uuid: String,
    pub actions: IndexMap<String, Value>,
    pub code: String,
    pub lang: String,
    pub loc: Value,
}

impl Plugin {
    pub fn load(path: &Path) -> anyhow::Result<Plugin> {
        let manifest = read_json(&path.join("manifest.json"))?;
        let folder = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let uuid = Some(sget(&manifest, "UUID"))
            .filter(|u| !u.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| folder.replace(".ulanziPlugin", ""));
        let actions = manifest["Actions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| Some((a.get("UUID")?.as_str().filter(|u| !u.is_empty())?.to_string(), a.clone())))
            .collect();
        let code =
            Some(sget(&manifest, "CodePathWin")).filter(|c| !c.is_empty()).unwrap_or(sget(&manifest, "CodePath"));
        // the plugin's texts in the app's language if it has them
        let order = if i18n::get() == i18n::Lang::En { ["en", "de_DE"] } else { ["de_DE", "en"] };
        let (lang, loc) = order
            .iter()
            .find_map(|l| read_json(&path.join(format!("{l}.json"))).ok().map(|v| (l.to_string(), v)))
            .unwrap_or_else(|| ("en".into(), json!({})));
        Ok(Plugin { dir: path.to_path_buf(), folder, code: code.to_string(), manifest, uuid, actions, lang, loc })
    }

    pub fn name(&self) -> String {
        [sget(&self.loc, "Name"), sget(&self.manifest, "Name")]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or(&self.uuid)
            .to_string()
    }

    fn action_name(&self, a_uuid: &str) -> Value {
        let a = self.actions.get(a_uuid).cloned().unwrap_or_else(|| json!({}));
        let pick = |n: &Value| if n.as_str().is_some_and(|s| !s.is_empty()) { n.clone() } else { a["Name"].clone() };
        match &self.loc["Actions"] {
            Value::Object(m) if m.get(a_uuid).is_some_and(Value::is_object) => return pick(&m[a_uuid]["Name"]),
            Value::Array(l) => {
                if let Some(x) = l.iter().find(|x| x["UUID"] == a_uuid) {
                    return pick(&x["Name"]);
                }
            }
            _ => {}
        }
        if a["Name"].is_null() { json!(a_uuid) } else { a["Name"].clone() }
    }

    fn builtin(&self) -> bool {
        self.dir.starts_with(ulanzi_plugins_dir())
    }
}

#[derive(Default, Clone)]
struct Inst {
    state: i64,
    key: String,
    uuid: String,
    added: bool,
    png: Option<Vec<u8>>,
    text: Option<String>,
}

pub struct Appearance {
    pub png: Option<Vec<u8>>,
    pub text: Option<String>,
    pub state: i64,
    pub default: Option<Vec<u8>>,
}

#[derive(Clone)]
enum Role {
    Main(String),
    Pi(String),
}

#[derive(Default)]
struct Inner {
    plugins: IndexMap<String, Plugin>,
    by_action: HashMap<String, String>,
    procs: HashMap<String, Child>,
    ws_of: HashMap<String, u64>,
    inst: HashMap<String, Inst>,
    pis: HashMap<String, u64>,
    active: HashSet<String>,
    tries: HashMap<String, u32>,
    globals: Map<String, Value>,
    /// plugins the user uninstalled: not loaded from any folder (a copy in Ulanzi Studio's folder stays hidden,
    /// and the update check does not bring it back) until installed again
    removed: HashSet<String>,
    /// action UUID -> actionid of the property inspector page the UI loaded last
    pi_hint: HashMap<String, String>,
}

/// Rendered plugin image (None: could not be rendered), keyed by (plugin dir, image)
type PngCache = Option<Vec<u8>>;

pub struct PluginHost {
    st: Weak<Studio>,
    dirs: Vec<PathBuf>,
    pub http_port: u16,
    pub port: u16,
    inner: Mutex<Inner>,
    conns: Mutex<HashMap<u64, UnboundedSender<String>>>,
    next_conn: AtomicU64,
    job: Option<win::KillOnCloseJob>,
    img_cache: Mutex<HashMap<(PathBuf, String), PngCache>>,
    globals_path: PathBuf,
    removed_path: PathBuf,
    logdir: PathBuf,
    edge_profile: PathBuf,
    install_root: PathBuf,
}

impl PluginHost {
    pub fn new(st: &Arc<Studio>, http_port: u16, port: u16) -> Arc<PluginHost> {
        let dirs = vec![st.paths.plugins.clone(), ulanzi_plugins_dir()];
        Self::build(Arc::downgrade(st), &st.paths.data, dirs, st.paths.logs.clone(), http_port, port)
    }

    /// `dirs[0]` is where Deck Studio installs plugins; later folders (Ulanzi Studio's) are only read.
    fn build(
        st: Weak<Studio>,
        data: &Path,
        dirs: Vec<PathBuf>,
        logdir: PathBuf,
        http_port: u16,
        port: u16,
    ) -> Arc<PluginHost> {
        let globals_path = data.join("plugin_globals.json");
        let globals = read_json(&globals_path).ok().and_then(|v| v.as_object().cloned()).unwrap_or_default();
        let removed_path = data.join("plugins_removed.json");
        let removed = read_json(&removed_path)
            .ok()
            .and_then(|v| v.as_array().map(|a| a.iter().filter_map(|u| u.as_str().map(str::to_string)).collect()))
            .unwrap_or_default();
        let install_root = dirs[0].clone();
        let host = Arc::new(PluginHost {
            st,
            dirs,
            http_port,
            port,
            inner: Mutex::new(Inner { globals, removed, ..Default::default() }),
            conns: Mutex::new(HashMap::new()),
            next_conn: AtomicU64::new(1),
            job: win::KillOnCloseJob::new(),
            img_cache: Mutex::new(HashMap::new()),
            globals_path,
            removed_path,
            logdir,
            edge_profile: data.join("edge-profile"),
            install_root,
        });
        host.scan();
        host
    }

    fn studio(&self) -> Option<Arc<Studio>> {
        self.st.upgrade()
    }

    fn log(&self, t: &str) {
        tracing::info!("{t}");
    }

    // ---------- discovery ----------
    fn scan(&self) {
        let mut inner = self.inner.lock();
        for base in &self.dirs {
            let mut dirs: Vec<PathBuf> =
                std::fs::read_dir(base).into_iter().flatten().flatten().map(|e| e.path()).collect();
            dirs.sort();
            for path in dirs {
                let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                if name.ends_with(".tmp") || name.ends_with(".old") || !path.join("manifest.json").is_file() {
                    continue;
                }
                match Plugin::load(&path) {
                    Ok(p)
                        if !p.code.is_empty()
                            && !inner.plugins.contains_key(&p.uuid)
                            && !inner.removed.contains(&p.uuid) =>
                    {
                        for a in p.actions.keys() {
                            inner.by_action.insert(a.clone(), p.uuid.clone());
                        }
                        inner.plugins.insert(p.uuid.clone(), p);
                    }
                    Ok(_) => {}
                    Err(e) => self.log(&format!("Plugin {name} defekt: {e}")),
                }
            }
        }
    }

    pub fn folder_path(&self, folder: &str) -> Option<PathBuf> {
        self.inner.lock().plugins.values().find(|p| p.folder == folder).map(|p| p.dir.clone())
    }

    fn info_of(inner: &mut Inner, p: &Plugin) -> Value {
        let running = inner.procs.get_mut(&p.uuid).is_some_and(|c| matches!(c.try_wait(), Ok(None)));
        let actions: Vec<Value> = p
            .actions
            .iter()
            .map(|(u, a)| {
                let pi = if a["PropertyInspectorPath"].as_str().is_some_and(|s| !s.is_empty()) {
                    a["PropertyInspectorPath"].clone()
                } else {
                    p.manifest["PropertyInspectorPath"].clone()
                };
                json!({"uuid": u, "name": p.action_name(u), "icon": a["Icon"], "pi": pi, "tooltip": a["Tooltip"]})
            })
            .collect();
        json!({"uuid": p.uuid, "folder": p.folder, "name": p.name(), "version": p.manifest["Version"],
               "author": p.manifest["Author"], "icon": p.manifest["Icon"], "running": running,
               "connected": inner.ws_of.contains_key(&p.uuid), "builtin": p.builtin(), "actions": actions})
    }

    pub fn list(&self) -> Vec<Value> {
        let mut inner = self.inner.lock();
        let uuids: Vec<String> = inner.plugins.keys().cloned().collect();
        uuids
            .iter()
            .filter_map(|u| {
                let p = inner.plugins.swap_remove(u)?;
                let v = Self::info_of(&mut inner, &p);
                inner.plugins.insert(u.clone(), p);
                Some(v)
            })
            .collect()
    }

    pub fn plugin_info(&self, uuid: &str) -> Option<Value> {
        let mut inner = self.inner.lock();
        let p = inner.plugins.swap_remove(uuid)?;
        let mut v = Self::info_of(&mut inner, &p);
        let desc = if p.loc["Description"].as_str().is_some_and(|s| !s.is_empty()) {
            p.loc["Description"].clone()
        } else {
            p.manifest["Description"].clone()
        };
        v["description"] = desc;
        v["sdk"] = p.manifest["SDKVersion"].clone();
        v["software"] = p.manifest["Software"]["MinimumVersion"].clone();
        v["path"] = json!(p.dir.to_string_lossy());
        inner.plugins.insert(uuid.to_string(), p);
        Some(v)
    }

    /// (uuid, version, name, builtin) of every installed plugin
    pub fn installed(&self) -> Vec<(String, Value, String, bool)> {
        self.inner
            .lock()
            .plugins
            .values()
            .map(|p| (p.uuid.clone(), p.manifest["Version"].clone(), p.name(), p.builtin()))
            .collect()
    }

    /// (uuid, name) of the installed plugin that brings the action `action_uuid`
    pub fn plugin_of(&self, action_uuid: &str) -> Option<(String, String)> {
        let inner = self.inner.lock();
        let u = inner.by_action.get(action_uuid)?;
        inner.plugins.get(u).map(|p| (p.uuid.clone(), p.name()))
    }

    pub fn versions(&self) -> Vec<(String, Value)> {
        self.installed().into_iter().map(|(u, v, _, _)| (u, v)).collect()
    }

    // ---------- process management ----------
    pub fn start(self: &Arc<Self>) {
        let uuids: Vec<String> = self.inner.lock().plugins.keys().cloned().collect();
        for u in uuids {
            self.launch(&u);
        }
        let h = self.clone();
        spawn("plugin-watchdog", move || h.watchdog());
    }

    fn launch(&self, uuid: &str) {
        let mut inner = self.inner.lock();
        if inner.procs.get_mut(uuid).is_some_and(|c| matches!(c.try_wait(), Ok(None))) {
            return;
        }
        let Some(p) = inner.plugins.get(uuid) else { return };
        let (name, folder, dir, code, lang) =
            (p.name(), p.folder.clone(), p.dir.clone(), p.code.clone(), p.lang.clone());
        let log = std::fs::File::create(self.logdir.join(format!("{folder}.log")));
        let out = || log.as_ref().ok().and_then(|f| f.try_clone().ok()).map_or(Stdio::null(), Stdio::from);
        let low = code.to_lowercase();
        let child = if low.ends_with(".js") {
            let Some(node) = node_exe() else {
                self.log(&format!("Node.js fehlt - Plugin {name} kann nicht starten"));
                return;
            };
            Command::new(node)
                .arg(dir.join(&code))
                .args(["127.0.0.1", &self.port.to_string(), &lang])
                .current_dir(&dir)
                .env_remove("NoDefaultCurrentDirectoryInExePath")
                .stdin(Stdio::null())
                .stdout(out())
                .stderr(out())
                .creation_flags(win::CREATE_NO_WINDOW)
                .spawn()
        } else if low.ends_with(".html") || low.ends_with(".htm") {
            let Some(edge) = win::edge() else {
                self.log(&format!("Microsoft Edge fehlt - Plugin {name} kann nicht starten"));
                return;
            };
            let q = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("address", "127.0.0.1")
                .append_pair("port", &self.port.to_string())
                .append_pair("language", &lang)
                .append_pair("uuid", uuid)
                .append_pair("softwareVersion", SOFTWARE_VERSION)
                .finish();
            let url = format!("http://127.0.0.1:{}/plugins/{}/{code}?{q}", self.http_port, enc(&folder));
            Command::new(edge)
                .args(["--headless=new", "--disable-gpu", "--no-first-run"])
                .arg(format!("--user-data-dir={}", self.edge_profile.display()))
                .arg(url)
                .stdin(Stdio::null())
                .stdout(out())
                .stderr(out())
                .creation_flags(win::CREATE_NO_WINDOW)
                .spawn()
        } else {
            self.log(&format!("Plugin-Typ nicht unterstützt: {code}"));
            return;
        };
        match child {
            Ok(c) => {
                if let Some(j) = &self.job {
                    j.assign(&c);
                }
                inner.procs.insert(uuid.to_string(), c);
                self.log(&format!("Plugin gestartet: {name}"));
            }
            Err(e) => self.log(&format!("Plugin {name} startet nicht: {e}")),
        }
    }

    fn watchdog(self: Arc<Self>) {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let mut restart = Vec::new();
            {
                let mut inner = self.inner.lock();
                let dead: Vec<(String, Option<i32>)> = inner
                    .procs
                    .iter_mut()
                    .filter_map(|(u, c)| match c.try_wait() {
                        Ok(Some(st)) => Some((u.clone(), st.code())),
                        _ => None,
                    })
                    .collect();
                for (u, code) in dead {
                    inner.procs.remove(&u);
                    let n = inner.tries.entry(u.clone()).or_insert(0);
                    if *n < 5 {
                        // crashed: restart a few times
                        *n += 1;
                        let n = *n;
                        if let Some(p) = inner.plugins.get(&u) {
                            self.log(&format!(
                                "Plugin {} beendet (Code {}) - Neustart {n}/5, Log: logs/{}.log",
                                p.name(),
                                code.map_or("?".into(), |c| c.to_string()),
                                p.folder
                            ));
                        }
                        restart.push(u);
                    }
                }
            }
            for u in restart {
                self.launch(&u);
            }
        }
    }

    pub fn stop_all(&self) {
        let mut inner = self.inner.lock();
        for (_, mut c) in inner.procs.drain() {
            let _ = c.kill();
        }
    }

    /// Stop a plugin and wait, so its files can be replaced. Returns whether it was running.
    pub fn stop(&self, uuid: &str) -> bool {
        let child = self.inner.lock().procs.remove(uuid);
        let Some(mut c) = child else { return false };
        let _ = c.kill();
        for _ in 0..100 {
            if !matches!(c.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(300)); // Windows releases file handles a moment after exit
        true
    }

    /// Install a .ulanziPlugin zip (replacing an older copy, which keeps running if this fails).
    pub fn install_zip(&self, data: &[u8], uuid: Option<&str>) -> anyhow::Result<(String, String)> {
        let running = uuid.map(|u| (u.to_string(), self.stop(u)));
        let path = match extract_plugin_zip(data, &self.install_root) {
            Ok(p) => p,
            Err(e) => {
                if let Some((u, true)) = running {
                    self.launch(&u); // keep the old version working
                }
                return Err(e);
            }
        };
        let p = Plugin::load(&path)?;
        let (u, name, version) = (p.uuid.clone(), p.name(), p.manifest["Version"].as_str().unwrap_or("").to_string());
        self.stop(&u);
        {
            let mut inner = self.inner.lock();
            for a in p.actions.keys() {
                inner.by_action.insert(a.clone(), u.clone());
            }
            inner.tries.remove(&u);
            inner.plugins.insert(u.clone(), p);
            if inner.removed.remove(&u) {
                self.save_removed(&inner.removed);
            }
        }
        self.img_cache.lock().clear();
        self.launch(&u);
        Ok((name, version))
    }

    /// Uninstall a plugin Deck Studio installed: stop it and delete its folder. A copy in Ulanzi Studio's
    /// folder (if any) is left alone but no longer loaded (`removed`). Returns the plugin's name.
    pub fn uninstall(&self, uuid: &str) -> anyhow::Result<String> {
        let (dir, name) = {
            let inner = self.inner.lock();
            let p = inner.plugins.get(uuid).ok_or_else(|| anyhow!(i18n::tr("Plugin ist nicht installiert")))?;
            if !p.dir.starts_with(&self.install_root) {
                bail!(i18n::tr("Dieses Plugin gehört zu Ulanzi Studio und wird dort deinstalliert"));
            }
            (p.dir.clone(), p.name())
        };
        let was_running = self.stop(uuid);
        // move it aside first: a failed delete must never leave a half plugin behind
        let mut old = dir.clone().into_os_string();
        old.push(".old");
        let old = PathBuf::from(old);
        let _ = std::fs::remove_dir_all(&old);
        if let Err(e) = std::fs::rename(&dir, &old) {
            if was_running {
                self.launch(uuid);
            }
            bail!(i18n::trf!("Plugin-Ordner ist noch in Benutzung: {}", e));
        }
        let _ = std::fs::remove_dir_all(&old);
        {
            let mut inner = self.inner.lock();
            if let Some(p) = inner.plugins.shift_remove(uuid) {
                for a in p.actions.keys() {
                    if inner.by_action.get(a).is_some_and(|u| u == uuid) {
                        inner.by_action.remove(a);
                    }
                }
            }
            inner.tries.remove(uuid);
            inner.removed.insert(uuid.to_string());
            self.save_removed(&inner.removed);
        }
        self.img_cache.lock().clear();
        Ok(name)
    }

    fn save_removed(&self, removed: &HashSet<String>) {
        let mut v: Vec<&String> = removed.iter().collect();
        v.sort();
        if let Err(e) = crate::config::write_atomic(&self.removed_path, json!(v).to_string().as_bytes(), false) {
            self.log(&format!("plugins_removed.json: {e}"));
        }
    }

    // ---------- sending ----------
    fn send(&self, conn: Option<u64>, msg: &Value) {
        if let Some(tx) = conn.and_then(|c| self.conns.lock().get(&c).cloned()) {
            let _ = tx.send(msg.to_string());
        }
    }

    fn main_conn(&self, a_uuid: &str) -> Option<u64> {
        let inner = self.inner.lock();
        let p = inner.by_action.get(a_uuid)?;
        inner.ws_of.get(p).copied()
    }

    fn to_main(&self, a_uuid: &str, msg: &Value) {
        self.send(self.main_conn(a_uuid), msg);
    }

    fn msg(cmd: &str, a: &Value, key: &str, extra: Value) -> Value {
        let param = if a["param"].is_object() { a["param"].clone() } else { json!({}) };
        let mut m = json!({"cmd": cmd, "uuid": a["plugin"], "key": key, "actionid": a["actionid"], "param": param});
        if let (Some(m), Some(e)) = (m.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                m.insert(k.clone(), v.clone());
            }
        }
        m
    }

    // ---------- lifecycle driven by Studio ----------
    /// (key, action) of plugin actions on the now visible page.
    pub fn on_page(&self, acts: &[(String, Value)]) {
        let mut out = Vec::new();
        let mut now = HashSet::new();
        {
            let mut inner = self.inner.lock();
            for (key, a) in acts {
                let aid = sget(a, "actionid").to_string();
                now.insert(aid.clone());
                let was_active = inner.active.contains(&aid);
                let inst = inner.inst.entry(aid.clone()).or_default();
                inst.key = key.clone();
                inst.uuid = sget(a, "plugin").to_string();
                if !inst.added {
                    inst.added = true;
                    out.push((
                        inst.uuid.clone(),
                        Self::msg(
                            "add",
                            a,
                            key,
                            json!({"controller": "Keypad", "device": DEVICE, "isInMultiAction": false, "multiActionState": 0}),
                        ),
                    ));
                }
                if !was_active {
                    out.push((inst.uuid.clone(), Self::msg("setactive", a, key, json!({"active": true}))));
                }
            }
            for aid in inner.active.difference(&now) {
                if let Some(i) = inner.inst.get(aid).filter(|i| !i.uuid.is_empty()) {
                    out.push((
                        i.uuid.clone(),
                        json!({"cmd": "setactive", "uuid": i.uuid, "key": i.key, "actionid": aid, "active": false, "param": {}}),
                    ));
                }
            }
            inner.active = now;
        }
        for (u, m) in out {
            self.to_main(&u, &m);
        }
    }

    pub fn key_event(&self, key: &str, a: &Value, pressed: bool) {
        let extra = json!({"isInMultiAction": false, "multiActionState": 0});
        let u = sget(a, "plugin");
        if pressed {
            self.to_main(u, &Self::msg("keydown", a, key, extra.clone()));
            self.to_main(u, &Self::msg("run", a, key, extra));
        } else {
            self.to_main(u, &Self::msg("keyup", a, key, extra));
        }
    }

    pub fn removed(&self, acts: &[Value]) {
        let mut by_plugin: IndexMap<String, Vec<Value>> = IndexMap::new();
        {
            let mut inner = self.inner.lock();
            for a in acts {
                let aid = sget(a, "actionid");
                let u = sget(a, "plugin").to_string();
                let key = inner.inst.get(aid).map(|i| i.key.clone()).unwrap_or_default();
                by_plugin.entry(u.clone()).or_default().push(json!({"uuid": u, "key": key, "actionid": aid}));
                inner.inst.remove(aid);
                inner.active.remove(aid);
            }
        }
        for (u, lst) in by_plugin {
            self.to_main(&u, &json!({"cmd": "clear", "uuid": u, "param": lst}));
        }
    }

    /// `fixed`: the key keeps the plugin's base look; its state and images (setState/setImage) are ignored.
    pub fn appearance(&self, a: &Value, fixed: bool) -> Appearance {
        let (mut png, text, mut state, img, base) = {
            let inner = self.inner.lock();
            let mut inst = inner.inst.get(sget(a, "actionid")).cloned().unwrap_or_default();
            if fixed {
                inst.state = 0;
                inst.png = None;
            }
            // the manifest image of a state
            let look = |state: i64| {
                let p = inner.by_action.get(sget(a, "plugin")).and_then(|u| inner.plugins.get(u))?;
                let act = p.actions.get(sget(a, "plugin")).cloned().unwrap_or_else(|| json!({}));
                let states = act["States"].as_array().cloned().unwrap_or_default();
                let st = if states.is_empty() {
                    json!({})
                } else {
                    states[(state.max(0) as usize).min(states.len() - 1)].clone()
                };
                let src = [sget(&st, "Image"), sget(&act, "Icon")].into_iter().find(|s| !s.is_empty())?;
                Some((p.dir.clone(), src.to_string()))
            };
            let img = if inst.png.is_none() { look(inst.state) } else { None };
            let base = if inst.png.is_some() { look(0) } else { None };
            (inst.png, inst.text, inst.state, img, base)
        };
        let render = |ck: (PathBuf, String)| {
            if let Some(v) = self.img_cache.lock().get(&ck) {
                return v.clone();
            }
            let v = images::render_image_str(&ck.1, Some(&ck.0), images::ICON);
            self.img_cache.lock().insert(ck, v.clone());
            v
        };
        let mut default = img.and_then(render);
        // a toggle that switches back by setting its base image (setImage instead of setState) shows no image
        // of its own: the key gets its own picture back (e.g. the wallpaper tile), as after setState 0
        if let Some(b) = base.and_then(render).filter(|b| png.as_ref() == Some(b)) {
            png = None;
            state = 0;
            default = Some(b);
        }
        Appearance { png, text, state, default }
    }

    // ---------- incoming ----------
    async fn connection(self: Arc<Self>, ws: WebSocket) {
        let id = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = unbounded_channel::<String>();
        self.conns.lock().insert(id, tx);
        let (mut sink, mut stream) = ws.split();
        let writer = tokio::spawn(async move {
            while let Some(m) = rx.recv().await {
                if sink.send(Message::Text(m.into())).await.is_err() {
                    break;
                }
            }
        });
        let mut role: Option<Role> = None;
        while let Some(Ok(m)) = stream.next().await {
            let text = match m {
                Message::Text(t) => t.to_string(),
                Message::Binary(b) => String::from_utf8_lossy(&b).into_owned(),
                Message::Close(_) => break,
                _ => continue,
            };
            let Ok(msg) = serde_json::from_str::<Value>(&text) else { continue };
            let h = self.clone();
            let r = role.clone();
            // handlers do file and image work: keep them off the async workers
            let new_role = tokio::task::spawn_blocking(move || h.handle(id, r, msg)).await.ok().flatten();
            if new_role.is_some() {
                role = new_role;
            }
        }
        writer.abort();
        self.conns.lock().remove(&id);
        let mut inner = self.inner.lock();
        match role {
            Some(Role::Main(u)) if inner.ws_of.get(&u) == Some(&id) => {
                inner.ws_of.remove(&u);
            }
            Some(Role::Pi(aid)) if inner.pis.get(&aid) == Some(&id) => {
                inner.pis.remove(&aid);
            }
            _ => {}
        }
    }

    /// One message; returns the connection's role when it just introduced itself.
    fn handle(self: &Arc<Self>, conn: u64, role: Option<Role>, msg: Value) -> Option<Role> {
        let cmd = sget(&msg, "cmd").to_string();
        if cmd == "connected" {
            return Some(self.on_connected(conn, &msg));
        }
        let echo = ["add", "run", "keydown", "keyup", "setactive", "clear", "paramfromapp"];
        if msg.get("code").is_some() && msg["cmdType"] != "REQUEST" && echo.contains(&cmd.as_str()) {
            return None; // plugin echoing a host event back
        }
        if let Err(e) = self.dispatch(conn, role, &msg) {
            self.log(&format!("Plugin-Nachricht {cmd} fehlgeschlagen: {e}"));
        }
        None
    }

    /// The UI loaded a property inspector page for this key. Ulanzi SDK inspectors connect with only their
    /// action UUID, so this is how their connection is matched to the key.
    pub fn pi_opened(&self, action_uuid: &str, actionid: &str) {
        self.inner.lock().pi_hint.insert(action_uuid.to_string(), actionid.to_string());
    }

    fn on_connected(self: &Arc<Self>, conn: u64, msg: &Value) -> Role {
        let u = sget(msg, "uuid").to_string();
        let mut aid = sget(msg, "actionid").to_string();
        let st = self.studio();
        // the main service connects with the plugin UUID, an inspector with an action UUID. Taking an
        // inspector for the main service cut the running plugin off: no key events, settings never reached it.
        let pi_uuid = {
            let inner = self.inner.lock();
            !inner.plugins.contains_key(&u) && inner.by_action.contains_key(&u)
        };
        if aid.is_empty() && pi_uuid {
            let hint = self.inner.lock().pi_hint.get(&u).cloned();
            aid = hint.or_else(|| st.as_ref().and_then(|s| s.sole_instance(&u))).unwrap_or_default();
        }
        if pi_uuid && aid.is_empty() {
            self.log(&format!("Plugin-Einstellungen ohne Taste verbunden: {u}"));
            return Role::Pi(aid);
        }
        if !aid.is_empty() {
            // property inspector
            self.inner.lock().pis.insert(aid.clone(), conn);
            let found = st.as_ref().and_then(|s| s.find_action(&aid));
            let (key, a) = match &found {
                Some((_, k, a)) => (k.clone(), a.clone()),
                None => (String::new(), json!({"plugin": u, "actionid": aid, "param": {}})),
            };
            let key = Some(sget(msg, "key")).filter(|k| !k.is_empty()).map(str::to_string).unwrap_or(key);
            self.send(Some(conn), &Self::msg("paramfromapp", &a, &key, json!({})));
            return Role::Pi(aid);
        }
        let puid = {
            let mut inner = self.inner.lock();
            let puid = inner.plugins.contains_key(&u).then(|| u.clone());
            if let Some(p) = &puid {
                inner.ws_of.insert(p.clone(), conn);
                // replay instances of the visible page
                let active: Vec<String> = inner.active.drain().collect();
                for aid in active {
                    if let Some(i) = inner.inst.get_mut(&aid) {
                        i.added = false;
                    }
                }
            }
            puid
        };
        match puid {
            Some(p) => {
                let name = self.inner.lock().plugins.get(&p).map(Plugin::name).unwrap_or_default();
                self.log(&format!("Plugin verbunden: {name}"));
                if let Some(s) = st {
                    s.refresh_plugins();
                }
                Role::Main(p)
            }
            None => {
                self.log(&format!("Unbekanntes Plugin verbunden: {u}"));
                Role::Main(u)
            }
        }
    }

    fn plugin_dir(&self, a_uuid: &str) -> Option<PathBuf> {
        let inner = self.inner.lock();
        let u = inner.by_action.get(a_uuid).cloned().unwrap_or_else(|| a_uuid.to_string());
        inner.plugins.get(&u).map(|p| p.dir.clone())
    }

    fn dispatch(self: &Arc<Self>, conn: u64, role: Option<Role>, msg: &Value) -> anyhow::Result<()> {
        let cmd = sget(msg, "cmd");
        let aid = sget(msg, "actionid").to_string();
        let from_pi = matches!(role, Some(Role::Pi(_)));
        let st = self.studio().ok_or_else(|| anyhow!("Studio beendet"))?;
        match cmd {
            "state" => {
                for s in msg["param"]["statelist"].as_array().into_iter().flatten() {
                    self.apply_state(&st, s);
                }
            }
            "paramfromplugin" | "setSettings" => {
                let settings = if cmd == "paramfromplugin" { msg["param"].clone() } else { msg["settings"].clone() };
                if !aid.is_empty() && !settings.is_null() {
                    st.set_action_param(&aid, settings.clone());
                }
                let target =
                    if from_pi { self.main_conn(sget(msg, "uuid")) } else { self.inner.lock().pis.get(&aid).copied() };
                let mut fwd = if cmd == "paramfromplugin" {
                    msg.clone()
                } else {
                    json!({"cmd": "didReceiveSettings", "uuid": msg["uuid"], "key": msg["key"], "actionid": aid, "settings": settings})
                };
                fwd.as_object_mut().map(|o| o.remove("code"));
                self.send(target, &fwd);
            }
            "getSettings" => {
                let settings =
                    st.find_action(&aid).map(|f| f.2["param"].clone()).filter(|p| !p.is_null()).unwrap_or(json!({}));
                let reply = json!({"cmd": "didReceiveSettings", "uuid": msg["uuid"], "key": msg["key"], "actionid": aid, "settings": settings});
                self.send(Some(conn), &reply);
            }
            "setGlobalSettings" | "getGlobalSettings" => {
                let u = sget(msg, "uuid").to_string();
                let (puid, targets, value) = {
                    let mut inner = self.inner.lock();
                    let puid =
                        inner.by_action.get(&u).cloned().or_else(|| inner.plugins.contains_key(&u).then(|| u.clone()));
                    let key = puid.clone().unwrap_or_else(|| u.clone());
                    if cmd == "setGlobalSettings" {
                        let s = if msg["settings"].is_null() { json!({}) } else { msg["settings"].clone() };
                        inner.globals.insert(key.clone(), s);
                        let _ = std::fs::write(&self.globals_path, Value::Object(inner.globals.clone()).to_string());
                    }
                    let value = inner.globals.get(&key).cloned().unwrap_or(json!({}));
                    let targets: Vec<u64> = if cmd == "getGlobalSettings" {
                        vec![conn]
                    } else {
                        let p_actions: HashSet<String> = puid
                            .as_ref()
                            .and_then(|p| inner.plugins.get(p))
                            .map(|p| p.actions.keys().cloned().collect())
                            .unwrap_or_default();
                        let mut t: Vec<u64> =
                            puid.as_ref().and_then(|p| inner.ws_of.get(p).copied()).into_iter().collect();
                        t.extend(
                            inner
                                .pis
                                .iter()
                                .filter(|(a, _)| inner.inst.get(*a).is_some_and(|i| p_actions.contains(&i.uuid)))
                                .map(|(_, c)| *c),
                        );
                        t
                    };
                    (puid, targets, value)
                };
                let _ = puid;
                let reply = json!({"cmd": "didReceiveGlobalSettings", "uuid": u, "settings": value});
                for t in targets {
                    self.send(Some(t), &reply);
                }
            }
            "sendToPlugin" => self.send(self.main_conn(sget(msg, "uuid")), msg),
            "sendToPropertyInspector" => {
                let c = self.inner.lock().pis.get(&aid).copied();
                self.send(c, msg);
            }
            "toast" => {
                let t = [&msg["msg"], &msg["message"]]
                    .into_iter()
                    .find_map(|v| v.as_str().filter(|s| !s.is_empty()))
                    .unwrap_or("");
                st.emit("toast", json!({"text": t}));
            }
            "logMessage" => self.log(&format!("[{}] {}", sget(msg, "uuid"), msg["message"])),
            "showAlert" => st.emit("toast", json!({"text": format!("⚠ {}", sget(msg, "uuid"))})),
            "hotkey" => {
                let k = match &msg["keylist"] {
                    Value::String(s) => s.clone(),
                    v => v.to_string(),
                };
                actions::hotkey(&k.replace(' ', "+")).map_err(|e| anyhow!(e))?;
            }
            "openurl" => win::shell_open(&self.local_url(msg), None)?,
            "openview" => self.open_view(msg)?,
            "selectdialog" => {
                let h = self.clone();
                let m = msg.clone();
                spawn("selectdialog", move || h.select_dialog(conn, &m));
            }
            "setState" | "setTitle" | "setImage" => self.apply_v3(&st, cmd, &msg["param"]),
            "setFeedbackLayout" | "setFeedback" => {} // dial devices only
            other => self.log(&format!("Plugin-Befehl nicht unterstützt: {other}")),
        }
        Ok(())
    }

    fn apply_state(&self, st: &Arc<Studio>, s: &Value) {
        let aid = sget(s, "actionid").to_string();
        if aid.is_empty() {
            return;
        }
        let t = s["type"].as_i64().unwrap_or(-1);
        let base = {
            let inner = self.inner.lock();
            let u = Some(sget(s, "uuid"))
                .filter(|u| !u.is_empty())
                .map(str::to_string)
                .or_else(|| inner.inst.get(&aid).map(|i| i.uuid.clone()));
            drop(inner);
            u.and_then(|u| self.plugin_dir(&u))
        };
        let png = match t {
            1..=4 => {
                let field = ["data", "path", "gifdata", "gifpath"][(t - 1) as usize];
                s[field]
                    .as_str()
                    .filter(|x| !x.is_empty())
                    .map(|src| images::render_image_str(src, base.as_deref(), images::ICON))
            }
            _ => None,
        };
        {
            let mut inner = self.inner.lock();
            let inst = inner.inst.entry(aid.clone()).or_default();
            if t == 0 {
                inst.state = s["state"].as_i64().or_else(|| s["state"].as_str()?.parse().ok()).unwrap_or(0);
                inst.png = None;
            } else if let Some(p) = png {
                inst.png = p;
            }
            let txt = s.get("textData").or_else(|| s.get("textdata"));
            if !s["showtext"].is_null() || txt.is_some() {
                let show = s["showtext"].as_bool().unwrap_or(true);
                inst.text =
                    Some(if show { txt.and_then(Value::as_str).unwrap_or("").to_string() } else { String::new() });
            }
        }
        st.plugin_key_changed(&aid);
    }

    fn apply_v3(&self, st: &Arc<Studio>, cmd: &str, prm: &Value) {
        let aid = sget(prm, "actionid").to_string();
        if aid.is_empty() {
            return;
        }
        let png = if cmd == "setImage" {
            let ic = match &prm["icons"] {
                Value::Array(a) if !a.is_empty() => a[0].clone(),
                v @ Value::Object(_) => v.clone(),
                _ => json!({}),
            };
            let src = ic["source"].as_str().unwrap_or("path").to_string();
            let data = [sget(&ic, "data"), sget(&ic, "path")].into_iter().find(|s| !s.is_empty()).map(str::to_string);
            Some((ic, src, data))
        } else {
            None
        };
        let rendered = png.as_ref().and_then(|(_, src, data)| {
            (src != "clear" && src != "state")
                .then(|| {
                    data.as_ref().map(|d| {
                        images::render_image_str(d, self.plugin_dir(sget(prm, "uuid")).as_deref(), images::ICON)
                    })
                })
                .flatten()
        });
        {
            let mut inner = self.inner.lock();
            let inst = inner.inst.entry(aid.clone()).or_default();
            match cmd {
                "setState" => {
                    inst.state = prm["state"].as_i64().unwrap_or(0);
                    inst.png = None;
                }
                "setTitle" => inst.text = Some(sget(prm, "text").to_string()),
                _ => {
                    let (ic, src, _) = png.expect("setImage");
                    if prm["clear"].as_bool().unwrap_or(false) || src == "clear" {
                        inst.png = None;
                    } else if src == "state" {
                        inst.state = ic["index"].as_i64().unwrap_or(0);
                        inst.png = None;
                    } else if let Some(r) = rendered {
                        inst.png = r;
                    }
                }
            }
        }
        st.plugin_key_changed(&aid);
    }

    fn local_url(&self, msg: &Value) -> String {
        let mut url = sget(msg, "url").to_string();
        let folder = self
            .plugin_dir(sget(msg, "uuid"))
            .and_then(|d| d.file_name().map(|f| f.to_string_lossy().into_owned()))
            .unwrap_or_default();
        if msg["local"].as_bool().unwrap_or(false) || !(url.starts_with("http://") || url.starts_with("https://")) {
            let rel = url.trim_start_matches(['.', '/']);
            url = format!("http://127.0.0.1:{}/plugins/{}/{rel}", self.http_port, enc(&folder));
        }
        if let Some(q) = msg["param"].as_object().filter(|q| !q.is_empty()) {
            let mut s = url::form_urlencoded::Serializer::new(String::new());
            for (k, v) in q {
                s.append_pair(k, &v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()));
            }
            url = format!("{url}{}{}", if url.contains('?') { "&" } else { "?" }, s.finish());
        }
        url
    }

    fn open_view(&self, msg: &Value) -> anyhow::Result<()> {
        let url = self.local_url(msg);
        let (w, h) = (msg["width"].as_i64().unwrap_or(600), msg["height"].as_i64().unwrap_or(500));
        match win::edge() {
            Some(edge) => {
                Command::new(edge).arg(format!("--app={url}")).arg(format!("--window-size={w},{h}")).spawn()?;
            }
            None => win::shell_open(&url, None)?,
        }
        Ok(())
    }

    fn select_dialog(&self, conn: u64, msg: &Value) {
        let mut d = rfd::FileDialog::new();
        let path = if msg["type"] == "folder" {
            d.pick_folder()
        } else {
            let flt = sget(msg, "filter");
            if let (Some(a), Some(b)) = (flt.find('('), flt.rfind(')')) {
                let exts: Vec<String> = flt[a + 1..b]
                    .split_whitespace()
                    .map(|p| p.trim_start_matches("*.").trim_start_matches('*').to_string())
                    .filter(|e| !e.is_empty() && e != ".*")
                    .collect();
                if !exts.is_empty() {
                    let name = flt[..a].trim();
                    d = d.add_filter(if name.is_empty() { i18n::tr("Dateien") } else { name }, &exts);
                }
            }
            d.pick_file()
        };
        let mut reply = msg.clone();
        reply["cmdType"] = json!("REQUEST");
        reply["code"] = json!(0);
        reply["path"] = json!(path.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default());
        self.send(Some(conn), &reply);
    }
}

fn enc(s: &str) -> String {
    percent_encoding::utf8_percent_encode(s, percent_encoding::NON_ALPHANUMERIC).to_string()
}

/// axum handler for the plugin WebSocket (any path).
pub async fn ws_handler(State(h): State<Arc<PluginHost>>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    // only plugins (no Origin) and our own pages may connect
    if let Some(origin) = headers.get("origin").and_then(|o| o.to_str().ok()) {
        let ok = [format!("http://127.0.0.1:{}", h.http_port), format!("http://localhost:{}", h.http_port)];
        if !ok.iter().any(|o| o == origin) && origin != "null" {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    ws.max_message_size(32 << 20).on_upgrade(move |s| h.connection(s))
}

// ---------------------------------------------------------------- plugin package install
/// Extract a .ulanziPlugin zip (folder at root or manifest at root) safely; returns the plugin folder.
pub fn extract_plugin_zip(data: &[u8], target_root: &Path) -> anyhow::Result<PathBuf> {
    let mut z = zip::ZipArchive::new(Cursor::new(data))?;
    let names: Vec<String> = z.file_names().map(str::to_string).collect();
    let mut mans: Vec<&String> =
        names.iter().filter(|n| n.ends_with("manifest.json") && !n.contains("__MACOSX")).collect();
    mans.sort_by_key(|n| n.matches('/').count());
    let man_name = mans.first().ok_or_else(|| anyhow!(i18n::tr("Kein manifest.json im Plugin-Paket")))?.to_string();
    let prefix = man_name[..man_name.len() - "manifest.json".len()].to_string();
    let mut mb = Vec::new();
    z.by_name(&man_name)?.read_to_end(&mut mb)?;
    let man: Value = serde_json::from_slice(mb.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&mb))?;
    let mut folder = if prefix.is_empty() {
        format!("{}.ulanziPlugin", Some(sget(&man, "UUID")).filter(|u| !u.is_empty()).unwrap_or("plugin"))
    } else {
        prefix.trim_end_matches('/').rsplit('/').next().unwrap_or("plugin").to_string()
    };
    if !folder.ends_with(".ulanziPlugin") {
        folder.push_str(".ulanziPlugin");
    }
    if folder.contains(['\\', ':']) || folder.starts_with('.') {
        bail!(i18n::trf!("Unsicherer Ordnername im Paket: {}", folder));
    }
    std::fs::create_dir_all(target_root)?;
    let dest = target_root.join(&folder);
    let tmp = target_root.join(format!("{folder}.tmp"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    for n in &names {
        if !n.starts_with(&prefix) || n.ends_with('/') || n.contains("__MACOSX") {
            continue;
        }
        let Some(out) = paths::inside(&tmp, &n[prefix.len()..]) else {
            let _ = std::fs::remove_dir_all(&tmp);
            bail!(i18n::trf!("Unsicherer Pfad im Paket: {}", n));
        };
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p)?;
        }
        let mut b = Vec::new();
        z.by_name(n)?.read_to_end(&mut b)?;
        std::fs::write(&out, b)?;
    }
    // swap folders instead of deleting in place: a failed delete must never leave a half plugin behind
    let old = target_root.join(format!("{folder}.old"));
    let _ = std::fs::remove_dir_all(&old);
    if dest.is_dir()
        && let Err(e) = std::fs::rename(&dest, &old)
    {
        let _ = std::fs::remove_dir_all(&tmp);
        bail!(i18n::trf!("Plugin-Ordner ist noch in Benutzung: {}", e));
    }
    std::fs::rename(&tmp, &dest)?;
    let _ = std::fs::remove_dir_all(&old);
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut buf);
        for (n, d) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(d).unwrap();
        }
        z.finish().unwrap();
        buf.into_inner()
    }

    #[test]
    fn extracts_and_blocks_traversal() {
        let root = std::env::temp_dir().join(format!("deckd-plg-{}", uuid::Uuid::new_v4()));
        let ok = zip_of(&[
            ("com.x.ulanziPlugin/manifest.json", br#"{"UUID":"com.x"}"#),
            ("com.x.ulanziPlugin/a/b.js", b"1"),
        ]);
        let d = extract_plugin_zip(&ok, &root).unwrap();
        assert!(d.join("a").join("b.js").is_file());
        // replacing works and leaves no .old/.tmp behind
        extract_plugin_zip(&ok, &root).unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        let bad = zip_of(&[("manifest.json", br#"{"UUID":"com.y"}"#), ("../evil.txt", b"x")]);
        assert!(extract_plugin_zip(&bad, &root).is_err());
        assert!(!root.parent().unwrap().join("evil.txt").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("deckd-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A plugin folder `<root>/<uuid>.ulanziPlugin` with the given manifest.
    fn plugin_dir(root: &Path, uuid: &str, manifest: &str) -> PathBuf {
        let d = root.join(format!("{uuid}.ulanziPlugin"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("manifest.json"), manifest).unwrap();
        d
    }

    #[test]
    fn extract_names_and_rejects() {
        let root = temp_dir("plgzip");
        // manifest at the root: the folder is named after the UUID
        let d = extract_plugin_zip(&zip_of(&[("manifest.json", br#"{"UUID":"com.flat"}"#), ("a.js", b"1")]), &root)
            .unwrap();
        assert_eq!(d.file_name().unwrap(), "com.flat.ulanziPlugin");
        assert!(d.join("a.js").is_file());
        // the shallowest manifest wins, __MACOSX is ignored, a folder without the suffix gets it
        let d = extract_plugin_zip(
            &zip_of(&[
                ("__MACOSX/com.n/manifest.json", b"{}"),
                ("com.n/manifest.json", br#"{"UUID":"com.n"}"#),
                ("com.n/sub/manifest.json", b"{}"),
            ]),
            &root,
        )
        .unwrap();
        assert_eq!(d.file_name().unwrap(), "com.n.ulanziPlugin");
        assert!(d.join("sub").join("manifest.json").is_file());
        assert!(!root.join("__MACOSX").exists());
        assert!(extract_plugin_zip(&zip_of(&[("readme.txt", b"x")]), &root).is_err(), "no manifest");
        assert!(extract_plugin_zip(&zip_of(&[("manifest.json", b"not json")]), &root).is_err());
        assert!(extract_plugin_zip(b"not a zip", &root).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loads_manifest() {
        let root = temp_dir("plgload");
        // BOM, no UUID (taken from the folder), Windows code path, actions without UUID skipped
        let d = plugin_dir(
            &root,
            "com.a",
            "\u{feff}{\"Name\":\"A\",\"CodePath\":\"app.js\",\"CodePathWin\":\"win.js\",
              \"Actions\":[{\"UUID\":\"com.a.one\",\"Name\":\"One\"},{\"Name\":\"no id\"},{\"UUID\":\"\"}]}",
        );
        let p = Plugin::load(&d).unwrap();
        assert_eq!(p.uuid, "com.a");
        assert_eq!(p.code, "win.js");
        assert_eq!(p.actions.keys().collect::<Vec<_>>(), ["com.a.one"]);
        assert_eq!(p.name(), "A");
        assert_eq!(p.action_name("com.a.one"), "One");
        assert_eq!(p.action_name("com.a.unknown"), "com.a.unknown");

        // texts of the plugin's own translation win (both shapes of "Actions" occur)
        std::fs::write(d.join("de_DE.json"), r#"{"Name":"A deutsch","Actions":{"com.a.one":{"Name":"Eins"}}}"#)
            .unwrap();
        std::fs::write(d.join("en.json"), r#"{"Name":"A english","Actions":[{"UUID":"com.a.one","Name":"Uno"}]}"#)
            .unwrap();
        let p = Plugin::load(&d).unwrap();
        let (name, action) = if i18n::get() == i18n::Lang::En { ("A english", "Uno") } else { ("A deutsch", "Eins") };
        assert_eq!(p.name(), name);
        assert_eq!(p.action_name("com.a.one"), action);

        let b = plugin_dir(&root, "com.b", r#"{"UUID":"com.real","CodePath":"b.js"}"#);
        let p = Plugin::load(&b).unwrap();
        assert_eq!((p.uuid.as_str(), p.code.as_str(), p.name()), ("com.real", "b.js", "com.real".into()));
        assert!(Plugin::load(&plugin_dir(&root, "com.broken", "{")).is_err());
        assert!(Plugin::load(&root.join("missing")).is_err());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn uninstall_keeps_plugin_away() {
        let data = temp_dir("plgdata");
        let (own, ulanzi) = (data.join("plugins"), data.join("ulanzi"));
        let manifest = |u: &str| format!(r#"{{"UUID":"{u}","CodePath":"app.js","Actions":[{{"UUID":"{u}.act"}}]}}"#);
        plugin_dir(&own, "com.mine", &manifest("com.mine"));
        plugin_dir(&ulanzi, "com.mine", &manifest("com.mine")); // the same plugin in Ulanzi Studio's folder
        plugin_dir(&ulanzi, "com.theirs", &manifest("com.theirs"));
        plugin_dir(&own, "com.nocode", r#"{"UUID":"com.nocode"}"#); // no code: not loaded
        std::fs::create_dir_all(own.join("com.half.ulanziPlugin.tmp")).unwrap();
        let host = || PluginHost::build(Weak::new(), &data, vec![own.clone(), ulanzi.clone()], data.clone(), 0, 0);

        let h = host();
        let uuids = || h.inner.lock().plugins.keys().cloned().collect::<Vec<_>>();
        assert_eq!(uuids(), ["com.mine", "com.theirs"]);
        assert_eq!(h.inner.lock().plugins["com.mine"].dir, own.join("com.mine.ulanziPlugin"), "own folder first");
        assert_eq!(h.plugin_of("com.mine.act").map(|(u, _)| u).as_deref(), Some("com.mine"));

        assert!(h.uninstall("com.theirs").is_err(), "Ulanzi Studio's plugins are uninstalled there");
        assert!(h.uninstall("com.none").is_err());
        h.uninstall("com.mine").unwrap();
        assert!(!own.join("com.mine.ulanziPlugin").exists());
        assert!(!own.join("com.mine.ulanziPlugin.old").exists());
        assert!(ulanzi.join("com.mine.ulanziPlugin").exists(), "Ulanzi Studio's copy stays");
        assert_eq!(uuids(), ["com.theirs"]);
        assert!(h.plugin_of("com.mine.act").is_none());

        // a restart does not bring the copy in Ulanzi Studio's folder back
        let h2 = host();
        assert_eq!(h2.inner.lock().plugins.keys().collect::<Vec<_>>(), ["com.theirs"]);
        std::fs::remove_dir_all(data).unwrap();
    }
}
