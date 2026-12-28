//! The core: config, device, current page, key presses, actions, profile auto switch.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use d200_hid::{Callbacks, D200, KeyView};
use d200_proto::{self as p, KEYS, SMALL_BACKGROUND, SMALL_CLOCK, SMALL_STATS, SMALL_WINDOW, kname, parse_kname};
use parking_lot::{Mutex, RwLock};
use serde_json::{Map, Value, json};

use crate::paths::Paths;
use crate::plugins::PluginHost;
use crate::wallpapers::{self as wp, Tiles};
use crate::{actions as act, config, images, importer, market, win};

pub fn now() -> f64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Small window mode of our own (not a firmware mode): a clock drawn by Deck Studio, sent to the
/// device as the wide key's background image (see clock.rs).
pub const SMALL_OWN_CLOCK: i64 = 3;

/// How long the D200 is left alone with a new page. It needs a moment to build it; a partial update that comes in
/// meanwhile replaces it: the old page stays visible and only the updated keys change.
const PAGE_SETTLE: Duration = Duration::from_millis(500);

/// What is left of `PAGE_SETTLE` at `now`, for a page sent at `sent`.
fn settle_left(sent: Option<Instant>, now: Instant) -> Option<Duration> {
    PAGE_SETTLE.checked_sub(now.saturating_duration_since(sent?)).filter(|d| !d.is_zero())
}

/// Does this action show an own display on `key` (the wide key: small window mode 3, a normal key: type
/// `face`)? Returns whether it shows seconds.
fn face_action(a: &Value, key: (u8, u8)) -> Option<bool> {
    let own = if key == SMALL_WINDOW {
        a["type"] == "smallwindow" && int(&a["mode"]) == Some(SMALL_OWN_CLOCK)
    } else {
        a["type"] == "face"
    };
    own.then(|| a["seconds"].as_bool().unwrap_or(false))
}

/// The display size (face.json `size`) that fits a key.
fn face_size(key: (u8, u8)) -> &'static str {
    if key == SMALL_WINDOW { "wide" } else { "key" }
}

pub fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().name(name.into()).spawn(f).expect("spawn thread");
}

#[derive(Debug)]
pub enum ConfigError {
    Conflict(u64),
    Invalid(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Conflict(_) => f.write_str("conflict"),
            ConfigError::Invalid(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for ConfigError {}

struct State {
    cfg: Value,
    profile: String,
    page: String,
    stack: Vec<String>,
    auto_profile: Option<String>,
    events: VecDeque<Value>,
    seq: u64,
    cfg_rev: u64,
    devlog: VecDeque<Value>,
    devseq: u64,
    dirty: BTreeSet<String>,
    /// own displays switched to their second view: (page, key). Not saved, a restart begins with the first
    alt: BTreeSet<(String, String)>,
}

/// Multi actions that are running: (page, key) -> set to true to stop it.
type Runs = HashMap<(String, String), Arc<AtomicBool>>;

type PngCacheKey = (PathBuf, Option<SystemTime>, bool);

pub struct Studio {
    pub paths: Paths,
    st: Mutex<State>,
    dev: RwLock<Option<Arc<D200>>>,
    png_cache: Mutex<HashMap<PngCacheKey, Option<Vec<u8>>>>,
    /// Key images as WebP: SHA-1 of a key's PNG -> what is sent instead (None: the PNG is smaller)
    webp_cache: Mutex<HashMap<[u8; 20], Option<Vec<u8>>>>,
    runs: Mutex<Runs>,
    pub plugins: OnceLock<Arc<PluginHost>>,
    pub updates: OnceLock<Arc<crate::updates::Updater>>,
    save_gen: AtomicU64,
    dirty_pending: AtomicBool,
    /// What each key of the current page shows on the device (`view_hash`). Partial updates leave out
    /// unchanged keys: the D200 shows a key black when an update sends it the image it already shows.
    shown: Mutex<HashMap<(u8, u8), u64>>,
    /// When the last whole page went out. Held while key images are put together and sent, so that page and
    /// partial updates can not overtake each other.
    page_sent: Mutex<Option<Instant>>,
    pub blocked: AtomicBool,
    pub paused: AtomicBool,
    /// Called when the process should end (tray "Beenden", /api/shutdown, installer).
    pub on_shutdown: OnceLock<Box<dyn Fn() + Send + Sync>>,
    pub warning: Mutex<Option<String>>,
    /// latest event seq, for the UI's live connection (/api/live) to wake up
    changes: tokio::sync::watch::Sender<u64>,
    /// data sources of own displays
    pub data: Arc<crate::datasrc::Hub>,
    /// installed own displays (.deckface)
    pub faces: crate::faces::Faces,
}

fn pages_of(cfg: &Value, profile: &str) -> Vec<String> {
    cfg["profiles"][profile]["pages"]
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Does this action open folder `page`, itself or as a step of a multi action?
fn opens_folder(a: &Value, page: &str) -> bool {
    match sget(a, "type") {
        "folder" => sget(a, "page") == page,
        "multi" => a["actions"].as_array().into_iter().flatten().any(|s| opens_folder(s, page)),
        _ => false,
    }
}

/// Longest pause in a multi action, in seconds.
const MAX_PAUSE: f64 = 60.0;

/// Seconds from the config, a number or a text.
fn seconds(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).filter(|s| s.is_finite())
}

/// Sleep that ends early once `stop` is set.
fn pause(secs: f64, stop: &AtomicBool) {
    let end = Instant::now() + Duration::from_secs_f64(secs.clamp(0.0, MAX_PAUSE));
    while !stop.load(Ordering::Relaxed) {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::sleep(left.min(Duration::from_millis(50)));
    }
}

/// The page that opens folder `page` (a normal page before another folder, else the profile's first page).
/// None for a normal page: it is in the profile's list, nothing is above it.
fn parent_page(cfg: &Value, profile: &str, page: &str) -> Option<String> {
    let pages = pages_of(cfg, profile);
    if pages.iter().any(|p| p == page) {
        return None;
    }
    iter_actions(cfg)
        .into_iter()
        .filter(|(from, _, a)| opens_folder(a, page) && from != page && sget(&cfg["pages"][from], "profile") == profile)
        .map(|(from, ..)| from)
        .min_by_key(|from| !pages.contains(from))
        .or_else(|| pages.first().cloned())
}

/// Fingerprint of what a key shows: image, text and font.
fn view_hash(v: &KeyView) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.png.hash(&mut h);
    v.text.hash(&mut h);
    v.font.as_ref().map(|f| Value::Object(f.clone()).to_string()).hash(&mut h);
    h.finish()
}

pub fn sget<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// (page_id, key, action) for every configured action.
pub fn iter_actions(cfg: &Value) -> Vec<(String, String, Value)> {
    let mut out = Vec::new();
    for (pid, page) in cfg["pages"].as_object().into_iter().flatten() {
        for (k, v) in page["keys"].as_object().into_iter().flatten() {
            if let Some(a) = v.get("action").filter(|a| a.as_object().is_some_and(|o| !o.is_empty())) {
                out.push((pid.clone(), k.clone(), a.clone()));
            }
        }
    }
    out
}

fn for_each_action_mut(cfg: &mut Value, mut f: impl FnMut(&mut Value)) {
    for page in cfg["pages"].as_object_mut().into_iter().flatten().map(|(_, v)| v) {
        for v in page["keys"].as_object_mut().into_iter().flatten().map(|(_, v)| v) {
            if let Some(a) = v.get_mut("action").filter(|a| a.is_object()) {
                f(a);
            }
        }
    }
}

/// Own designs used to be stored in the key action (`svg`, `sources`). Now they are displays in the
/// faces folder and the action names one (`face`); the setting values stay in the action.
fn migrate_inline_designs(cfg: &mut Value, faces: &crate::faces::Faces) -> bool {
    let mut changed = false;
    for_each_action_mut(cfg, |a| {
        if a.get("svg").is_none() {
            return;
        }
        let svg = sget(a, "svg").to_string();
        if !svg.trim().is_empty() {
            let values = a["settings"].as_object().cloned().unwrap_or_default();
            match faces.install_inline(&svg, &a["sources"], &values) {
                Ok(id) => a["face"] = json!(id),
                Err(e) => {
                    tracing::error!("Eigenes Design nicht übernommen: {e}");
                    return;
                }
            }
        }
        if let Some(o) = a.as_object_mut() {
            o.remove("svg");
            o.remove("sources");
        }
        changed = true;
    });
    changed
}

fn is_plugin(a: &Value) -> bool {
    a["type"] == "plugin"
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).or_else(|| v.as_str()?.trim().parse().ok())
}

impl Studio {
    pub fn new(paths: Paths) -> anyhow::Result<Arc<Studio>> {
        paths.ensure()?;
        let (mut cfg, warning) = config::load(&paths.config);
        if let Some(w) = &warning {
            tracing::warn!("{w}");
        }
        let faces = crate::faces::Faces::new(paths.faces.clone());
        if migrate_inline_designs(&mut cfg, &faces)
            && let Err(e) = config::save(&paths.config, &cfg)
        {
            tracing::error!("config.json speichern fehlgeschlagen: {e}");
        }
        let profile = sget(&cfg, "default_profile").to_string();
        let page = pages_of(&cfg, &profile).first().cloned().unwrap_or_default();
        Ok(Arc::new(Studio {
            paths,
            st: Mutex::new(State {
                cfg,
                profile,
                page,
                stack: Vec::new(),
                auto_profile: None,
                events: VecDeque::new(),
                seq: 0,
                cfg_rev: 0,
                devlog: VecDeque::new(),
                devseq: 0,
                dirty: BTreeSet::new(),
                alt: BTreeSet::new(),
            }),
            dev: RwLock::new(None),
            png_cache: Mutex::new(HashMap::new()),
            webp_cache: Mutex::new(HashMap::new()),
            runs: Mutex::new(HashMap::new()),
            plugins: OnceLock::new(),
            updates: OnceLock::new(),
            save_gen: AtomicU64::new(0),
            dirty_pending: AtomicBool::new(false),
            shown: Mutex::new(HashMap::new()),
            page_sent: Mutex::new(None),
            blocked: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            on_shutdown: OnceLock::new(),
            warning: Mutex::new(warning),
            changes: tokio::sync::watch::Sender::new(0),
            data: crate::datasrc::Hub::new(),
            faces,
        }))
    }

    pub fn start(self: &Arc<Self>) {
        let s = self.clone();
        spawn("device", move || s.device_loop());
        let s = self.clone();
        spawn("app-watch", move || s.app_watch());
        let s = self.clone();
        spawn("stats", move || s.stats_loop());
        let s = self.clone();
        spawn("clock", move || s.clock_loop());
        self.data.start();
    }

    pub fn plugins(&self) -> Option<&Arc<PluginHost>> {
        self.plugins.get()
    }

    pub fn dev(&self) -> Option<Arc<D200>> {
        self.dev.read().clone()
    }

    pub fn log(&self, text: &str) {
        tracing::info!("{text}");
    }

    /// log + event for the editor's log panel
    pub fn log_ui(&self, text: &str) {
        self.log(text);
        self.emit("log", json!({"text": text}));
    }

    // ---------- config ----------
    pub fn cfg(&self) -> Value {
        self.st.lock().cfg.clone()
    }

    pub fn cfg_get(&self, f: impl FnOnce(&Value) -> Value) -> Value {
        f(&self.st.lock().cfg)
    }

    fn save_now(&self) {
        let cfg = self.st.lock().cfg.clone();
        if let Err(e) = config::save(&self.paths.config, &cfg) {
            tracing::error!("config.json speichern fehlgeschlagen: {e}");
        }
    }

    /// Debounced save (plugin settings change often).
    fn save_soon(self: &Arc<Self>) {
        let generation = self.save_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let s = self.clone();
        spawn("save", move || {
            std::thread::sleep(Duration::from_millis(500));
            if s.save_gen.load(Ordering::SeqCst) == generation {
                s.save_now();
            }
        });
    }

    /// Write pending changes right away (logoff, shutdown, update).
    pub fn flush(&self) {
        self.save_gen.fetch_add(1, Ordering::SeqCst);
        self.save_now();
    }

    pub fn set_config(
        self: &Arc<Self>,
        mut cfg: Value,
        base: Option<u64>,
        by: Option<String>,
    ) -> Result<u64, ConfigError> {
        config::validate(&cfg).map_err(ConfigError::Invalid)?;
        migrate_inline_designs(&mut cfg, &self.faces);
        let new_ids: BTreeSet<String> =
            iter_actions(&cfg).iter().filter(|a| is_plugin(&a.2)).map(|a| sget(&a.2, "actionid").to_string()).collect();
        let (rev, gone, brightness) = {
            let mut s = self.st.lock();
            if base.is_some_and(|b| b != s.cfg_rev) {
                return Err(ConfigError::Conflict(s.cfg_rev));
            }
            // plugin settings are owned by the server (plugins/PIs write them) - never take the editor's stale copy
            let params: HashMap<String, Value> = iter_actions(&s.cfg)
                .into_iter()
                .filter(|a| is_plugin(&a.2) && !sget(&a.2, "actionid").is_empty())
                .map(|a| (sget(&a.2, "actionid").to_string(), a.2.get("param").cloned().unwrap_or(Value::Null)))
                .collect();
            for_each_action_mut(&mut cfg, |a| {
                if let Some(p) = params.get(sget(a, "actionid")).filter(|_| is_plugin(a)) {
                    a["param"] = p.clone();
                }
            });
            let gone: Vec<Value> = iter_actions(&s.cfg)
                .into_iter()
                .filter(|a| is_plugin(&a.2) && !new_ids.contains(sget(&a.2, "actionid")))
                .map(|a| a.2)
                .collect();
            let brightness = (s.cfg["brightness"] != cfg["brightness"]).then(|| int(&cfg["brightness"]).unwrap_or(80));
            s.cfg = cfg;
            s.cfg_rev += 1;
            let rev = s.cfg_rev;
            if s.cfg["profiles"].get(&s.profile).is_none() {
                s.profile = sget(&s.cfg, "default_profile").to_string();
                s.stack.clear();
            }
            let page_ok = s.cfg["pages"].get(&s.page).is_some_and(|pg| pg["profile"] == s.profile.as_str());
            if !page_ok {
                s.page = pages_of(&s.cfg, &s.profile).first().cloned().unwrap_or_default();
                s.stack.clear();
            }
            (rev, gone, brightness)
        };
        self.flush();
        if let (Some(b), Some(d)) = (brightness, self.dev()) {
            let _ = d.set_brightness(b);
        }
        if let Some(ph) = self.plugins().filter(|_| !gone.is_empty()) {
            ph.removed(&gone);
        }
        self.emit("config", json!({"rev": rev, "by": by}));
        self.render();
        Ok(rev)
    }

    pub fn emit(&self, kind: &str, kw: Value) {
        let mut s = self.st.lock();
        if kind == "face" {
            // can come every second: only the last one counts, it must not push the others out
            s.events.retain(|e| e["kind"] != "face");
        }
        s.seq += 1;
        let mut e = json!({"seq": s.seq, "t": now(), "kind": kind});
        if let (Some(e), Some(kw)) = (e.as_object_mut(), kw.as_object()) {
            for (k, v) in kw {
                e.insert(k.clone(), v.clone());
            }
        }
        s.events.push_back(e);
        while s.events.len() > 200 {
            s.events.pop_front();
        }
        self.changes.send_replace(s.seq);
    }

    /// Wakes up when an event was added.
    pub fn changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub fn trace(&self, dir: &str, cmd: Option<u16>, text: &str) {
        let mut s = self.st.lock();
        s.devseq += 1;
        let row = json!({"seq": s.devseq, "t": now(), "dir": dir, "cmd": cmd.map(|c| format!("0x{c:04X}")),
                         "text": text, "ka": cmd == Some(p::CMD_SMALL_WINDOW)});
        s.devlog.push_back(row);
        while s.devlog.len() > 600 {
            s.devlog.pop_front();
        }
    }

    pub fn devlog(&self, since: u64) -> Value {
        let s = self.st.lock();
        let rows: Vec<&Value> = s.devlog.iter().filter(|r| r["seq"].as_u64().unwrap_or(0) > since).collect();
        json!({"rows": rows, "seq": s.devseq})
    }

    pub fn devlog_clear(&self) {
        self.st.lock().devlog.clear();
    }

    // ---------- device ----------
    fn device_loop(self: Arc<Self>) {
        let mut warned = false;
        loop {
            let ulanzi = win::is_running("ulanzideck.exe");
            let blocked = ulanzi || self.paused.load(Ordering::Relaxed);
            self.blocked.store(ulanzi, Ordering::Relaxed);
            let cur = self.dev();
            if blocked {
                if let Some(d) = cur {
                    let why = if ulanzi { i18n::tr("Ulanzi Studio läuft") } else { i18n::tr("Pausiert") };
                    self.log(&format!("{why} - gebe das D200 frei."));
                    self.trace("warn", None, &i18n::trf!("{} – Gerät freigegeben", why));
                    *self.dev.write() = None;
                    d.close();
                }
            } else if cur.as_ref().is_none_or(|d| !d.alive()) {
                if let Some(d) = cur {
                    *self.dev.write() = None;
                    d.close();
                }
                match self.open_device() {
                    Ok(d) => {
                        warned = false;
                        let serial = d.serial.clone().unwrap_or_default();
                        self.log(&format!("D200 verbunden ({serial})"));
                        self.trace("in", None, &i18n::trf!("Verbunden · USB 2207:0019 · SN {}", serial));
                        *self.dev.write() = Some(d.clone());
                        self.emit("connected", json!({"serial": serial}));
                        let (b, font) = {
                            let s = self.st.lock();
                            (
                                int(&s.cfg["brightness"]).unwrap_or(80),
                                s.cfg["font"].as_object().cloned().unwrap_or_default(),
                            )
                        };
                        let _ = d.set_brightness(b);
                        let _ = d.set_label_style(&font);
                        self.render();
                    }
                    Err(e) => {
                        if !warned {
                            self.log(&format!("D200 nicht verfügbar: {e}"));
                            warned = true;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    }

    fn open_device(self: &Arc<Self>) -> d200_hid::Result<Arc<D200>> {
        let (a, b, c) = (Arc::downgrade(self), Arc::downgrade(self), Arc::downgrade(self));
        let cb = Callbacks {
            on_button: Some(Box::new(move |k, down| {
                if let Some(s) = a.upgrade() {
                    s.on_button(k, down)
                }
            })),
            on_info: Some(Box::new(move |i| {
                if let Some(s) = b.upgrade() {
                    s.emit("info", json!({"text": i}))
                }
            })),
            log: Some(Box::new(|t| tracing::info!("{t}"))),
            trace: Some(Box::new(move |d, cmd, t| {
                if let Some(s) = c.upgrade() {
                    s.trace(d, cmd, t)
                }
            })),
        };
        D200::open(cb).map(Arc::new)
    }

    /// Own displays: redraw their keys at every full minute (or second) while the page shows them, and
    /// when one of their data sources has something new. Unchanged pictures are not sent (`flush_dirty`).
    fn clock_loop(self: Arc<Self>) {
        use chrono::Timelike;
        let mut data_ver = self.data.version();
        let mut last_minute = chrono::Local::now().minute();
        loop {
            let ms = u64::from(chrono::Local::now().timestamp_subsec_millis()).min(999);
            std::thread::sleep(Duration::from_millis(1000 - ms + 20));
            let v = self.data.version();
            let new_data = std::mem::replace(&mut data_ver, v) != v;
            // not `second() == 0`: sending can take longer than a second and would skip it
            let m = chrono::Local::now().minute();
            let minute = std::mem::replace(&mut last_minute, m) != m;
            let due: Vec<String> = self
                .page_keys(None)
                .iter()
                .filter_map(|(k, v)| {
                    let seconds = face_action(&v["action"], parse_kname(k)?)?;
                    (seconds || new_data || minute).then(|| k.clone())
                })
                .collect();
            if new_data {
                // the editor's preview (perhaps of another page) runs on its own clock, it needs to hear of new data
                self.emit("face", json!({}));
            }
            if !due.is_empty() && self.dev().is_some() {
                self.st.lock().dirty.extend(due);
                self.flush_dirty();
            }
        }
    }

    /// The own display of this action on `key`, as of now. A display that is missing, has the wrong size
    /// or can not be drawn falls back to the built-in clock (and is logged once, not every second). `alt`: its
    /// second view, if it has one.
    fn face_png(&self, a: &Value, seconds: bool, key: (u8, u8), alt: bool) -> Option<Vec<u8>> {
        static BAD: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
        let en = i18n::get() == i18n::Lang::En;
        let now = chrono::Local::now();
        let size = face_size(key);
        let empty = Map::new();
        let values = a["settings"].as_object().unwrap_or(&empty);
        let face = match sget(a, "face") {
            "" => Ok(None),
            id => self.faces.get(id).and_then(|f| match f.size() {
                s if s == size => Ok(Some(f)),
                "wide" => Err(i18n::trf!("Anzeige „{}“ ist für die breite Taste, nicht für normale Tasten", id)),
                _ => Err(i18n::trf!("Anzeige „{}“ ist für normale Tasten, nicht für die breite", id)),
            }),
        };
        let render = |face: Option<&crate::faces::Face>| {
            let settings = face.map_or_else(|| values.clone(), |f| f.settings(values));
            let mut data = face
                .map(|f| self.data.values(&f.sources, &settings, self.faces.local_allowed(&f.id)))
                .unwrap_or_default();
            for (k, v) in settings {
                data.insert(format!("setting.{k}"), v);
            }
            let svg = face.map(|f| f.alt.as_deref().filter(|_| alt).unwrap_or(&f.svg));
            let dir = face.map(|f| f.dir.as_path());
            crate::clock::png(size, svg, dir, &now, seconds, en, &data)
        };
        face.map_err(anyhow::Error::msg)
            .and_then(|f| render(f.as_deref()))
            .or_else(|e| {
                let e = e.to_string();
                let mut bad = BAD.lock();
                if bad.len() > 100 {
                    bad.clear();
                }
                if bad.insert(e.clone()) {
                    self.log(&format!("Eigene Anzeige nicht darstellbar, zeige Standard-Uhr: {e}"));
                }
                render(None)
            })
            .ok()
    }

    /// Picture of an installed display for the selection: its preview.png, else the design with the
    /// default settings and no data (browsing the selection fetches nothing). `id` "" is the built-in
    /// clock in `size` (`wide` or `key`).
    pub fn face_preview(&self, id: &str, size: &str) -> anyhow::Result<Vec<u8>> {
        let en = i18n::get() == i18n::Lang::En;
        if id.is_empty() {
            return crate::clock::png(size, None, None, &chrono::Local::now(), false, en, &HashMap::new());
        }
        let f = self.faces.get(id).map_err(anyhow::Error::msg)?;
        if let Ok(p) = std::fs::read(f.dir.join("preview.png")) {
            return Ok(p);
        }
        let mut data: HashMap<String, Value> =
            f.settings(&Map::new()).into_iter().map(|(k, v)| (format!("setting.{k}"), v)).collect();
        // known sources without data: their fields show the fallback ("–"), not the raw placeholder
        for src in &f.sources {
            data.insert(format!("{}.@ok", src.id), json!(0));
        }
        crate::clock::png(f.size(), Some(&f.svg), Some(&f.dir), &chrono::Local::now(), false, en, &data)
    }

    /// The installed displays, each with `used`: how many keys show it.
    pub fn faces_list(&self) -> Value {
        let cfg = self.cfg();
        let used: Vec<String> = iter_actions(&cfg).into_iter().map(|a| sget(&a.2, "face").to_string()).collect();
        let mut list = self.faces.list();
        for f in &mut list {
            f["used"] = json!(used.iter().filter(|u| f["id"] == u.as_str()).count());
        }
        Value::Array(list)
    }

    /// The display an action names and the settings it sees.
    fn face_of(&self, a: &Value) -> anyhow::Result<(Arc<crate::faces::Face>, Map<String, Value>)> {
        let f = self.faces.get(sget(a, "face")).map_err(anyhow::Error::msg)?;
        let settings = f.settings(a["settings"].as_object().unwrap_or(&Map::new()));
        Ok((f, settings))
    }

    /// The display of a key and the settings it sees.
    fn key_face(&self, page_id: &str, key: &str) -> anyhow::Result<(Arc<crate::faces::Face>, Map<String, Value>)> {
        let keys = self.page_keys(Some(page_id));
        self.face_of(keys.get(key).map_or(&Value::Null, |k| &k["action"]))
    }

    /// State of the data sources of a key's display (editor: one line per source).
    pub fn face_status(&self, page_id: &str, key: &str) -> Value {
        match self.key_face(page_id, key) {
            Ok((f, settings)) => {
                let local = self.faces.local_allowed(&f.id);
                json!({"sources": self.data.status_of(&f.sources, &settings, local), "local": local, "problems": f.problems})
            }
            Err(e) => json!({"sources": [], "error": e.to_string()}),
        }
    }

    /// "Jetzt abrufen" for the display of an action (a press on its key).
    fn refresh_face(&self, a: &Value) {
        if let Ok((f, settings)) = self.face_of(a) {
            self.data.refresh(&f.sources, &settings, self.faces.local_allowed(&f.id));
        }
    }

    /// "Jetzt abrufen" for a key's display.
    pub fn face_refresh(&self, page_id: &str, key: &str) -> anyhow::Result<()> {
        let (f, settings) = self.key_face(page_id, key)?;
        self.data.refresh(&f.sources, &settings, self.faces.local_allowed(&f.id));
        Ok(())
    }

    /// The display of a key as a `.deckface` (ZIP), with the key's settings as defaults.
    pub fn export_face(&self, page_id: &str, key: &str) -> anyhow::Result<Vec<u8>> {
        let keys = self.page_keys(Some(page_id));
        let a = keys.get(key).map_or(&Value::Null, |k| &k["action"]);
        let id = sget(a, "face");
        if id.is_empty() {
            anyhow::bail!(i18n::tr("Diese Taste zeigt keine eigene Anzeige."));
        }
        let empty = Map::new();
        self.faces.export(id, a["settings"].as_object().unwrap_or(&empty))
    }

    /// Does the display on this key show its second view?
    fn alt_on(&self, page: Option<&str>, key: &str) -> bool {
        let s = self.st.lock();
        let page = page.unwrap_or(&s.page).to_string();
        s.alt.contains(&(page, key.to_string()))
    }

    /// A press on a key of the current page: switch its display to the other view, if it has two.
    fn toggle_alt(&self, key: &str, a: &Value) {
        if !self.face_of(a).is_ok_and(|(f, _)| f.alt.is_some()) {
            return;
        }
        {
            let mut s = self.st.lock();
            let k = (s.page.clone(), key.to_string());
            if !s.alt.remove(&k) {
                s.alt.insert(k);
            }
            s.dirty.insert(key.to_string());
        }
        self.emit("face", json!({}));
        self.flush_dirty();
    }

    /// The own display of a page's key (editor preview).
    pub fn face_key_png(&self, page_id: &str, key: &str) -> Option<Vec<u8>> {
        let ck = parse_kname(key)?;
        let keys = self.page_keys(Some(page_id));
        let a = &keys.get(key)?["action"];
        self.face_png(a, face_action(a, ck)?, ck, self.alt_on(Some(page_id), key))
    }

    fn stats_loop(self: Arc<Self>) {
        use crate::sensors;
        let mut cpu = win::CpuMeter::new();
        let mut gpu = sensors::GpuMeter::default();
        cpu.sample();
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let c = cpu.sample();
            let m = win::memory_load();
            let dev = self.dev();
            // the GPU counters cost more than the others: only while something shows them
            let g = if dev.as_ref().is_some_and(|d| d.small().mode == SMALL_STATS) || sensors::wanted() {
                let want = self.cfg_get(|c| c["gpu"].clone());
                gpu.sample(want.as_str().unwrap_or(""))
            } else {
                gpu.stop();
                None
            };
            if let Some(d) = dev {
                d.update_small(|s| {
                    s.cpu = c.unwrap_or(s.cpu);
                    s.mem = m.unwrap_or(s.mem);
                    s.gpu = g.as_ref().map_or(s.gpu, |g| g.0);
                });
            }
            sensors::publish(sensors::Load { cpu: c, ram: m, gpu: g });
        }
    }

    pub fn icon_png(&self, name: Option<&str>, wide: bool) -> Option<Vec<u8>> {
        let name = name.filter(|n| !n.is_empty())?;
        let base = std::path::Path::new(name).file_name()?;
        let path = self.paths.icons.join(base);
        let meta = std::fs::metadata(&path).ok().filter(|m| m.is_file())?;
        let key = (path.clone(), meta.modified().ok(), wide);
        if let Some(v) = self.png_cache.lock().get(&key) {
            return v.clone();
        }
        // go by the content, not the extension: Ulanzi profiles contain SVGs and JPEGs saved as .png
        // animated GIFs and WebPs stay animated (the device plays them), everything else becomes PNG
        let png = std::fs::read(&path).ok().and_then(|data| {
            if images::is_svg(&data) {
                images::render_image(&data, images::ICON)
            } else if wide && crate::anim::is_animated_webp(&data) {
                crate::anim::key_webp(&data, |_, _| true, crate::anim::WEBP_MAX_WIDE, image::RgbaImage::clone).ok()
            } else if wide && images::is_animated_gif(&data) {
                images::key_gif(&data, |_, _| true, images::GIF_MAX_WIDE, image::RgbaImage::clone).ok()
            } else if wide {
                if data.starts_with(b"\x89PNG\r\n\x1a\n") { Some(data) } else { images::as_png(&data).ok() }
            } else {
                images::to_key_image(&data, images::ICON).ok()
            }
        });
        if png.is_none() {
            // one unreadable icon must not stop the whole page from being sent
            self.log(&format!("Icon nicht lesbar, Taste bleibt ohne Bild: {}", base.to_string_lossy()));
        }
        let mut c = self.png_cache.lock();
        if c.len() > 2000 {
            c.clear();
        }
        c.insert(key, png.clone());
        png
    }

    pub fn page_keys(&self, page_id: Option<&str>) -> Map<String, Value> {
        let s = self.st.lock();
        let pid = page_id.unwrap_or(&s.page).to_string();
        s.cfg["pages"][&pid]["keys"].as_object().cloned().unwrap_or_default()
    }

    /// What goes to the device for a key image: stills as WebP, unless turned off. Part of `key_view`, so `shown`
    /// compares what is really sent: two PNGs can become the same WebP. The setting was an experiment in 2.7.0 and
    /// keeps its place in the config, so a choice made there still counts.
    fn wire_image(&self, png: Vec<u8>) -> Vec<u8> {
        use sha1::{Digest, Sha1};
        if self.cfg_get(|c| c["experiments"]["webp"].clone()) == false {
            return png;
        }
        let key: [u8; 20] = Sha1::digest(&png).into();
        if let Some(v) = self.webp_cache.lock().get(&key) {
            return v.clone().unwrap_or(png);
        }
        let webp = crate::anim::still_webp(&png);
        let mut c = self.webp_cache.lock();
        // a display with seconds adds a picture every second
        if c.len() > 500 {
            c.clear();
        }
        c.insert(key, webp.clone());
        webp.unwrap_or(png)
    }

    fn key_view(&self, k: &Value, c: u8, r: u8) -> KeyView {
        let a = k.get("action").cloned().unwrap_or(Value::Null);
        let mut png = self.icon_png(k.get("icon").and_then(Value::as_str), (c, r) == SMALL_WINDOW);
        let mut text = sget(k, "text").to_string();
        if is_plugin(&a) && self.plugins().is_some() {
            (png, text) = self.plugin_visual(k, &a, png, text);
        }
        if let Some(seconds) = face_action(&a, (c, r)) {
            png = self.face_png(&a, seconds, (c, r), self.alt_on(None, &kname(c, r)));
        }
        let png = png.map(|p| self.wire_image(p));
        KeyView { png, text, font: k.get("font").and_then(Value::as_object).cloned() }
    }

    /// Send the current page to the device.
    pub fn render(&self) {
        let Some(dev) = self.dev() else { return };
        let mut page_sent = self.page_sent.lock();
        let (keys, idx, n, font) = {
            let s = self.st.lock();
            let pages = pages_of(&s.cfg, &s.profile);
            let idx = pages.iter().position(|x| *x == s.page).unwrap_or(0);
            let keys = s.cfg["pages"][&s.page]["keys"].as_object().cloned().unwrap_or_default();
            (keys, idx, pages.len(), s.cfg["font"].as_object().cloned())
        };
        let mut out = Vec::new();
        let mut small_mode = SMALL_CLOCK;
        for &(c, r) in &KEYS {
            let k = keys.get(&kname(c, r)).cloned().unwrap_or_else(|| json!({}));
            let a = k.get("action").cloned().unwrap_or(Value::Null);
            let mut v = self.key_view(&k, c, r);
            if a["type"] == "page.indicator" {
                v.text = format!("{}/{}", idx + 1, n);
            }
            if (c, r) == SMALL_WINDOW {
                if face_action(&a, (c, r)).is_some() {
                    small_mode = SMALL_BACKGROUND;
                } else if a["type"] == "smallwindow" {
                    small_mode = int(&a["mode"]).unwrap_or(SMALL_CLOCK);
                } else if k.get("icon").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
                    small_mode = SMALL_BACKGROUND;
                }
            }
            out.push(((c, r), v));
        }
        self.sync_plugins(&keys);
        dev.update_small(|s| s.mode = small_mode);
        let shown = dev.set_page(&out, font.as_ref(), false);
        *self.shown.lock() = match &shown {
            Ok(_) => out.iter().map(|(ck, v)| (*ck, view_hash(v))).collect(),
            Err(_) => HashMap::new(),
        };
        *page_sent = shown.is_ok().then(Instant::now);
        drop(page_sent);
        match shown {
            Ok(n) => {
                let page = self.st.lock().page.clone();
                self.emit("render", json!({"page": page, "bytes": n}));
            }
            Err(e) => self.log(&format!("Senden fehlgeschlagen: {e}")),
        }
    }

    // ---------- plugins ----------
    fn plugin_visual(&self, k: &Value, a: &Value, png: Option<Vec<u8>>, text: String) -> (Option<Vec<u8>>, String) {
        let Some(ph) = self.plugins() else { return (png, text) };
        if k["keep_icon"].as_bool().unwrap_or(false) {
            // the key keeps its own image and text (e.g. a wallpaper tile); the plugin only acts
            return (png, text);
        }
        let ap = ph.appearance(a, k["fixed_look"].as_bool().unwrap_or(false));
        let icons = k.get("icons").and_then(Value::as_array).cloned().unwrap_or_default();
        let state_icon = (ap.state > 0)
            .then(|| icons.get(ap.state as usize))
            .flatten()
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let png = if ap.png.is_some() {
            ap.png
        } else if let Some(ic) = state_icon {
            self.icon_png(Some(ic), false)
        } else if ap.state > 0 || png.is_none() {
            ap.default.or(png)
        } else {
            png
        };
        (png, ap.text.unwrap_or(text))
    }

    fn sync_plugins(&self, keys: &Map<String, Value>) {
        if let Some(ph) = self.plugins() {
            let acts: Vec<(String, Value)> = keys
                .iter()
                .filter_map(|(k, v)| {
                    let a = v.get("action")?;
                    (is_plugin(a) && !sget(a, "actionid").is_empty()).then(|| (k.clone(), a.clone()))
                })
                .collect();
            ph.on_page(&acts);
        }
    }

    /// A plugin (re)connected: replay add/setactive for the visible page.
    pub fn refresh_plugins(&self) {
        self.sync_plugins(&self.page_keys(None));
    }

    pub fn find_action(&self, actionid: &str) -> Option<(String, String, Value)> {
        iter_actions(&self.st.lock().cfg).into_iter().find(|a| sget(&a.2, "actionid") == actionid)
    }

    /// actionid of the only key that uses this plugin action, if exactly one does.
    pub fn sole_instance(&self, action_uuid: &str) -> Option<String> {
        let all = iter_actions(&self.st.lock().cfg);
        let mut ids = all.iter().filter(|a| is_plugin(&a.2) && sget(&a.2, "plugin") == action_uuid);
        let one = ids.next()?;
        ids.next().is_none().then(|| sget(&one.2, "actionid").to_string()).filter(|a| !a.is_empty())
    }

    pub fn set_action_param(self: &Arc<Self>, actionid: &str, param: Value) {
        let mut found = false;
        {
            let mut s = self.st.lock();
            for_each_action_mut(&mut s.cfg, |a| {
                if !found && sget(a, "actionid") == actionid {
                    a["param"] = param.clone();
                    found = true;
                }
            });
        }
        if found {
            self.emit("param", json!({"actionid": actionid}));
            self.save_soon();
        }
    }

    pub fn plugin_key_changed(self: &Arc<Self>, actionid: &str) {
        let Some((page, key, _)) = self.find_action(actionid) else { return };
        {
            let mut s = self.st.lock();
            if page != s.page {
                return;
            }
            s.dirty.insert(key.clone());
        }
        if !self.dirty_pending.swap(true, Ordering::SeqCst) {
            let s = self.clone();
            spawn("flush-dirty", move || {
                std::thread::sleep(Duration::from_millis(120));
                s.flush_dirty();
            });
        }
        self.emit("plugin_key", json!({"key": key}));
    }

    /// Send the changed keys of the current page, once the device is done with the page itself (`PAGE_SETTLE`).
    fn flush_dirty(&self) {
        let sending = loop {
            let sent = self.page_sent.lock();
            let Some(left) = settle_left(*sent, Instant::now()) else { break sent };
            // not while holding the lock: another page change must not wait for this
            drop(sent);
            std::thread::sleep(left);
        };
        let (dirty, keys, font, partial) = {
            let mut s = self.st.lock();
            self.dirty_pending.store(false, Ordering::SeqCst);
            let d = std::mem::take(&mut s.dirty);
            let keys = s.cfg["pages"][&s.page]["keys"].as_object().cloned().unwrap_or_default();
            (d, keys, s.cfg["font"].as_object().cloned(), s.cfg["partial_updates"].as_bool().unwrap_or(true))
        };
        let Some(dev) = self.dev() else { return };
        if dirty.is_empty() {
            return;
        }
        if !partial {
            drop(sending); // render takes it itself
            self.render();
            return;
        }
        let views: Vec<_> = dirty
            .iter()
            .filter_map(|key| {
                let (c, r) = parse_kname(key)?;
                let k = keys.get(key).cloned().unwrap_or_else(|| json!({}));
                let v = self.key_view(&k, c, r);
                let h = view_hash(&v);
                Some((((c, r), v), h))
            })
            .collect();
        let (out, hashes): (Vec<_>, Vec<_>) = {
            let shown = self.shown.lock();
            views.into_iter().filter(|((ck, _), h)| shown.get(ck) != Some(h)).unzip()
        };
        if out.is_empty() {
            return;
        }
        match dev.set_page(&out, font.as_ref(), true) {
            Ok(_) => self.shown.lock().extend(out.iter().map(|(ck, _)| *ck).zip(hashes)),
            Err(e) => {
                self.shown.lock().clear();
                self.log(&format!("Plugin-Update fehlgeschlagen: {e}"));
            }
        }
    }

    /// PNG of a plugin key as the device would show it (for the editor preview).
    pub fn plugin_visual_for_ui(&self, page_id: &str, key: &str) -> Option<Vec<u8>> {
        let k = self.page_keys(Some(page_id)).get(key).cloned()?;
        let a = k.get("action").cloned()?;
        if !is_plugin(&a) {
            return None;
        }
        self.plugins()?;
        let icon = self.icon_png(k.get("icon").and_then(Value::as_str), false);
        self.plugin_visual(&k, &a, icon, String::new()).0
    }

    // ---------- navigation ----------
    /// `folder`: the page is opened from the current one, "back" returns there. Any other jump (the app, a profile
    /// change) has no way back of its own; `back` then looks up who opens the folder.
    pub fn goto(&self, profile: Option<&str>, page: Option<&str>, folder: bool) {
        let (pr, pg) = {
            let mut s = self.st.lock();
            let mut page = page.filter(|p| !p.is_empty()).map(str::to_string);
            if let Some(profile) = profile.filter(|p| !p.is_empty())
                && s.cfg["profiles"].get(profile).is_some()
                && profile != s.profile
            {
                s.profile = profile.to_string();
                s.stack.clear();
                if page.is_none() {
                    page = pages_of(&s.cfg, profile).first().cloned();
                }
            }
            if let Some(page) = page.filter(|p| s.cfg["pages"].get(p).is_some()) {
                if folder {
                    let cur = s.page.clone();
                    s.stack.push(cur);
                } else if page != s.page {
                    s.stack.clear();
                }
                s.page = page;
            }
            (s.profile.clone(), s.page.clone())
        };
        self.emit("page", json!({"profile": pr, "page": pg}));
        self.render();
    }

    pub fn step_page(&self, d: i64) {
        let nxt = {
            let mut s = self.st.lock();
            let pages = pages_of(&s.cfg, &s.profile);
            if pages.is_empty() {
                return;
            }
            let mut cur = s.stack.first().cloned().unwrap_or_else(|| s.page.clone());
            // in a folder without a way back: count from the page it belongs to (folders can open each other)
            for _ in 0..16 {
                let Some(p) = parent_page(&s.cfg, &s.profile, &cur) else { break };
                cur = p;
            }
            let i = pages.iter().position(|x| *x == cur).unwrap_or(0) as i64;
            s.stack.clear();
            pages[(i + d).rem_euclid(pages.len() as i64) as usize].clone()
        };
        self.goto(None, Some(&nxt), false);
    }

    /// Out of a folder: to the page it was opened from, or, when the app jumped into it, to the page it belongs to.
    pub fn back(&self) {
        let (pr, pg) = {
            let mut s = self.st.lock();
            let mut prev = None;
            while let Some(p) = s.stack.pop() {
                // deleted meanwhile: one further up
                if p != s.page && s.cfg["pages"].get(&p).is_some() {
                    prev = Some(p);
                    break;
                }
            }
            let Some(prev) = prev.or_else(|| parent_page(&s.cfg, &s.profile, &s.page)) else { return };
            s.page = prev;
            (s.profile.clone(), s.page.clone())
        };
        self.emit("page", json!({"profile": pr, "page": pg}));
        self.render();
    }

    // ---------- buttons ----------
    fn on_button(self: &Arc<Self>, key: (u8, u8), pressed: bool) {
        let k = kname(key.0, key.1);
        self.emit("button", json!({"key": k, "pressed": pressed}));
        let a = self.page_keys(None).get(&k).and_then(|v| v.get("action").cloned()).unwrap_or(Value::Null);
        if is_plugin(&a) {
            if let Some(ph) = self.plugins().filter(|_| !sget(&a, "actionid").is_empty()) {
                ph.key_event(&k, &a, pressed);
            }
        } else if pressed {
            self.press(&k);
        }
    }

    pub fn press(self: &Arc<Self>, key: &str) {
        let a = self.page_keys(None).get(key).and_then(|v| v.get("action").cloned()).unwrap_or(Value::Null);
        if is_plugin(&a) {
            if let Some(ph) = self.plugins().filter(|_| !sget(&a, "actionid").is_empty()).cloned() {
                ph.key_event(key, &a, true);
                let key = key.to_string();
                spawn("plugin-keyup", move || {
                    std::thread::sleep(Duration::from_millis(150));
                    ph.key_event(&key, &a, false);
                });
            }
            return;
        }
        if sget(&a, "type") == "multi" {
            self.press_multi(key, a);
            return;
        }
        let s = self.clone();
        let key = key.to_string();
        spawn("action", move || {
            if parse_kname(&key).is_some_and(|ck| face_action(&a, ck).is_some()) {
                s.toggle_alt(&key, &a);
            }
            s.run_action(&a)
        });
    }

    /// Run the steps of a multi action; pressing the key again while it runs stops it. The UI follows it
    /// with the "multi" events.
    fn press_multi(self: &Arc<Self>, key: &str, a: Value) {
        let id = (self.st.lock().page.clone(), key.to_string());
        let stop = Arc::new(AtomicBool::new(false));
        {
            let mut runs = self.runs.lock();
            if let Some(running) = runs.get(&id) {
                running.store(true, Ordering::Relaxed);
                return;
            }
            runs.insert(id.clone(), stop.clone());
        }
        let s = self.clone();
        spawn("multi", move || {
            let (page, key) = &id;
            s.run_steps(&a, &stop, &|step, error| {
                s.emit("multi", json!({"page": page, "key": key, "step": step, "error": error}));
            });
            s.runs.lock().remove(&id);
            let stopped = stop.load(Ordering::Relaxed);
            s.emit("multi", json!({"page": page, "key": key, "end": true, "stopped": stopped}));
            s.emit("action", json!({"type": "multi"}));
        });
    }

    /// The steps of a multi action one after another. A failed step is reported, the others still run.
    /// `on_step` is called when a step starts and again with the error if it fails.
    fn run_steps(self: &Arc<Self>, a: &Value, stop: &AtomicBool, on_step: &dyn Fn(usize, Option<&str>)) {
        let delay = seconds(&a["delay"]).unwrap_or(0.1);
        let steps = a["actions"].as_array().map_or(&[][..], Vec::as_slice);
        for (i, step) in steps.iter().enumerate() {
            if stop.load(Ordering::Relaxed) {
                return;
            }
            on_step(i, None);
            if let Err(e) = self.exec(step, stop) {
                self.action_failed(sget(step, "type"), &e);
                on_step(i, Some(&e));
            }
            if i + 1 < steps.len() && sget(step, "type") != "wait" {
                pause(delay, stop);
            }
        }
    }

    pub fn run_action(self: &Arc<Self>, a: &Value) {
        let t = sget(a, "type");
        match self.exec(a, &AtomicBool::new(false)) {
            Ok(()) => self.emit("action", json!({"type": t})),
            Err(e) => self.action_failed(t, &e),
        }
    }

    fn action_failed(&self, t: &str, e: &str) {
        self.log(&format!("Aktion {t} fehlgeschlagen: {e}"));
        // the editor has the names of the actions
        self.emit("error", json!({"action": t, "text": e}));
    }

    fn exec(self: &Arc<Self>, a: &Value, stop: &AtomicBool) -> Result<(), String> {
        match sget(a, "type") {
            "hotkey" => act::hotkey(sget(a, "keys"))?,
            "open" => act::open_target(sget(a, "path"))?,
            "game" => crate::games::start(sget(a, "game"), sget(a, "name"))?,
            "website" => act::open_url(sget(a, "url"))?,
            "text" => act::type_text(sget(a, "text"))?,
            "command" => act::run_command(sget(a, "command"))?,
            "page.next" => self.step_page(1),
            "page.prev" => self.step_page(-1),
            "page.back" => self.back(),
            "folder" => self.goto(None, Some(sget(a, "page")), true),
            "profile" => self.goto(Some(sget(a, "profile")), None, false),
            "brightness" => {
                let v = int(&a["value"]).unwrap_or(10);
                let b = {
                    let mut s = self.st.lock();
                    let cur = int(&s.cfg["brightness"]).unwrap_or(80);
                    let b = if a["mode"] == "set" { v } else { cur + v }.clamp(0, 100);
                    s.cfg["brightness"] = json!(b);
                    b
                };
                self.flush();
                if let Some(d) = self.dev() {
                    d.set_brightness(b).map_err(|e| e.to_string())?;
                }
            }
            "multi" => self.run_steps(a, stop, &|_, _| ()),
            // a pause between the steps of a multi action; older versions skip the unknown type
            "wait" => pause(seconds(&a["seconds"]).unwrap_or(1.0), stop),
            // pressing a key with an own display fetches its data now
            "face" => self.refresh_face(a),
            "smallwindow" if int(&a["mode"]) == Some(SMALL_OWN_CLOCK) => self.refresh_face(a),
            "smallwindow" => {
                // pressing the small window toggles clock <-> stats (not persisted)
                if let Some(d) = self.dev() {
                    let m = if d.small().mode == SMALL_CLOCK { SMALL_STATS } else { SMALL_CLOCK };
                    d.set_small_mode(m).map_err(|e| e.to_string())?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    // ---------- profile auto switch ----------
    fn app_watch(self: Arc<Self>) {
        let me = std::env::current_exe().ok();
        let studio_exe = crate::paths::exe_dir().join("DeckStudio.exe");
        let mut last = String::new();
        loop {
            std::thread::sleep(Duration::from_millis(800));
            let Some(exe_path) = win::foreground_exe() else { continue };
            if me.as_deref().is_some_and(|m| win::same_file(m, &exe_path)) || win::same_file(&studio_exe, &exe_path) {
                continue;
            }
            let exe = exe_path.to_string_lossy().to_lowercase().replace('/', "\\");
            // only react when the foreground app changes: a profile picked by hand stays,
            // even while the bound app is still in front
            if exe == last {
                continue;
            }
            last = exe.clone();
            // with the `\` at the end, so that `Game` is not also `Game 2`
            let dir_of = |p: &str| p.rfind('\\').map(|i| p[..=i].to_string()).unwrap_or_default();
            let (matched, cur, auto, def) = {
                let s = self.st.lock();
                let mut m = None;
                for (pid, pr) in s.cfg["profiles"].as_object().into_iter().flatten() {
                    let app = sget(pr, "app").to_lowercase().replace('/', "\\");
                    let app = app.split(" --").next().unwrap_or("").to_string();
                    if !app.is_empty() && (exe == app || dir_of(&exe).starts_with(&dir_of(&app))) {
                        m = Some((pid.clone(), sget(pr, "name").to_string()));
                        break;
                    }
                }
                (m, s.profile.clone(), s.auto_profile.clone(), sget(&s.cfg, "default_profile").to_string())
            };
            let base = exe_path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            match matched {
                Some((pid, name)) if pid != cur => {
                    self.st.lock().auto_profile = Some(pid.clone());
                    self.emit("log", json!({"text": i18n::trf!("Profil automatisch: {} ({} im Vordergrund)", name, base), "toast": true}));
                    self.goto(Some(&pid), None, false);
                }
                None if auto.as_deref() == Some(cur.as_str()) => {
                    self.st.lock().auto_profile = None;
                    let name = self.cfg_get(|c| c["profiles"][&def]["name"].clone());
                    let text = i18n::trf!("Profil automatisch zurück: {}", name.as_str().unwrap_or(""));
                    self.emit("log", json!({"text": text, "toast": true}));
                    self.goto(Some(&def), None, false);
                }
                _ => {}
            }
        }
    }

    // ---------- imports ----------
    pub fn import_ulanzi(self: &Arc<Self>, data: Option<&[u8]>) -> anyhow::Result<Vec<String>> {
        let mut cfg = self.cfg();
        let ids = match data {
            Some(d) => importer::import_ulanzi_file(&mut cfg, &self.paths.icons, d)?,
            None => importer::import_ulanzi_folder(&mut cfg, &self.paths.icons, &importer::ulanzi_profiles())?,
        };
        self.set_config(cfg, None, None)?;
        Ok(ids)
    }

    /// A profile file: our own `.deckprofile`, else a `.ulanziDeckProfile`.
    pub fn import_profile_file(self: &Arc<Self>, data: &[u8]) -> anyhow::Result<Value> {
        if !crate::profilefile::is_deckprofile(data) {
            return Ok(json!({"profiles": self.import_ulanzi(Some(data))?}));
        }
        let mut cfg = self.cfg();
        let ph = self.plugins();
        let r = crate::profilefile::import(&mut cfg, data, &self.paths.icons, &self.faces, |a| {
            ph.is_some_and(|ph| ph.plugin_of(a).is_some())
        })?;
        self.set_config(cfg, None, None)?;
        self.log(&format!("Profil importiert: {}", r.name));
        Ok(json!({"profiles": [r.profile], "name": r.name, "missing_plugins": r.missing_plugins, "risky": r.risky}))
    }

    pub fn export_profile(&self, pid: &str) -> anyhow::Result<Vec<u8>> {
        let ph = self.plugins();
        crate::profilefile::export(&self.cfg(), pid, &self.paths.icons, &self.faces, |a| {
            ph.and_then(|ph| ph.plugin_of(a))
        })
    }

    /// -> (keys set, {"frames", "fps", "kb"} if the picture is animated)
    pub fn import_generator_zip(
        self: &Arc<Self>,
        data: &[u8],
        page_id: &str,
    ) -> anyhow::Result<(usize, Option<Value>)> {
        let (mut tiles, proj) = wp::read_zip(data)?;
        let animated = match &proj {
            Some(p) => crate::anim::animate_tiles(&mut tiles, p)?,
            None => None,
        };
        Ok((self.apply_tiles(&tiles, page_id, None)?, animated))
    }

    /// Tiles {key_XX_rRcC.png: png, or .webp: animated} -> icons of one page. Labels and actions of the keys stay.
    /// wallpaper: library folder the tiles come from; the page remembers it, so an edit of it updates the page.
    pub fn apply_tiles(
        self: &Arc<Self>,
        files: &Tiles,
        page_id: &str,
        wallpaper: Option<&str>,
    ) -> anyhow::Result<usize> {
        let mut cfg = self.cfg();
        let page = cfg["pages"].get_mut(page_id).ok_or_else(|| anyhow::anyhow!(i18n::tr("Seite nicht gefunden")))?;
        match wallpaper {
            Some(w) => page["wallpaper"] = json!(w),
            None => {
                page.as_object_mut().map(|o| o.remove("wallpaper"));
            }
        }
        if !page["keys"].is_object() {
            page["keys"] = json!({});
        }
        let mut n = 0;
        for (name, data) in files {
            let Some((c, r)) = wp::key_of(name) else { continue };
            let fname = images::save_icon(&self.paths.icons, data, (c, r) == SMALL_WINDOW)?;
            let keys = page["keys"].as_object_mut().expect("keys object");
            let k = keys.entry(kname(c, r)).or_insert_with(|| json!({}));
            k["icon"] = json!(fname);
            // the tile stays remembered: a plugin or an own image on the key does not lose it for good
            k["wall"] = json!(fname);
            if (c, r) == SMALL_WINDOW {
                k["action"] = json!({"type": "smallwindow", "mode": SMALL_BACKGROUND});
            }
            n += 1;
        }
        self.set_config(cfg, None, None)?;
        Ok(n)
    }

    /// Into the library. With d (edited in the generator) the wallpaper is replaced and every page that uses
    /// it gets the new tiles - except keys whose image was changed by hand since.
    pub fn save_wallpaper(
        self: &Arc<Self>,
        files: &Tiles,
        name: &str,
        project: Option<&[u8]>,
        d: Option<&str>,
    ) -> anyhow::Result<Value> {
        let root = &self.paths.wallpapers;
        let Some(d) = d else { return wp::save(root, files, name, project, None) };
        // by key, not file name: an edit may turn a still wallpaper into an animated one (.png -> .webp)
        let icons = |tiles: &Tiles| -> HashMap<(u8, u8), String> {
            tiles
                .iter()
                .filter_map(|(f, data)| {
                    let k = wp::key_of(f)?;
                    Some((k, images::save_icon(&self.paths.icons, data, k == SMALL_WINDOW).ok()?))
                })
                .collect()
        };
        let old = icons(&wp::load(root, d)?);
        let mut res = wp::save(root, files, name, project, Some(d))?;
        let new = icons(files);
        let mut cfg = self.cfg();
        let mut n = 0;
        for pg in cfg["pages"].as_object_mut().into_iter().flatten().map(|(_, v)| v) {
            if pg["wallpaper"] != d {
                continue;
            }
            if !pg["keys"].is_object() {
                pg["keys"] = json!({});
            }
            for &(c, r) in &KEYS {
                let f = (c, r);
                let kn = kname(c, r);
                let mut k = pg["keys"].get(&kn).cloned().filter(Value::is_object).unwrap_or_else(|| json!({}));
                if old.get(&f) == new.get(&f) {
                    continue; // tile unchanged
                }
                // image and remembered tile each only where still the old tile (not changed or removed by hand)
                for field in ["icon", "wall"] {
                    if k.get(field).and_then(Value::as_str) != old.get(&f).map(String::as_str) {
                        continue;
                    }
                    match new.get(&f) {
                        Some(x) => k[field] = json!(x),
                        None => {
                            k.as_object_mut().map(|o| o.remove(field));
                        }
                    }
                }
                pg["keys"][&kn] = k;
            }
            n += 1;
        }
        if n > 0 {
            self.set_config(cfg, None, None)?;
        }
        res["pages"] = json!(n);
        Ok(res)
    }

    /// The icons of a page as wallpaper tiles (keys without an image are left out).
    pub fn page_tiles(&self, page_id: &str) -> Tiles {
        let keys = self.page_keys(Some(page_id));
        let mut files = Tiles::new();
        for &(c, r) in &KEYS {
            let icon = keys.get(&kname(c, r)).and_then(|k| k.get("icon")).and_then(Value::as_str);
            if let Some(png) = self.icon_png(icon, (c, r) == SMALL_WINDOW) {
                files.insert(wp::tile_name(c, r, &png), png);
            }
        }
        files
    }

    pub fn save_icon(&self, data: &[u8], crop_wide: bool) -> anyhow::Result<String> {
        images::save_icon(&self.paths.icons, data, crop_wide)
    }

    // ---------- marketplace ----------
    /// {"plugins": {uuid: version}, "icons": [item ids], "profiles": [item ids]}
    pub fn installed_market(&self) -> Value {
        let mut plugins = Map::new();
        if let Some(ph) = self.plugins() {
            for (u, v) in ph.versions() {
                plugins.insert(u, v);
            }
        }
        let mut icons = Vec::new();
        for e in std::fs::read_dir(&self.paths.iconpacks).into_iter().flatten().flatten() {
            let meta =
                std::fs::read(e.path().join("meta.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
            if let Some(m) = meta {
                icons.push(m["id"].clone());
            }
        }
        let profiles = self.cfg_get(|c| c.get("market_profiles").cloned().unwrap_or_else(|| json!([])));
        json!({"plugins": plugins, "icons": icons, "profiles": profiles})
    }

    pub fn market_install(self: &Arc<Self>, id: i64) -> anyhow::Result<Value> {
        let it = market::item(id)?;
        let data = market::download(id)?;
        match it["kind"].as_str() {
            Some("plugin") => {
                let ph = self.plugins().ok_or_else(|| anyhow::anyhow!(i18n::tr("Plugin-Host läuft nicht")))?;
                let (name, version) = ph.install_zip(&data, it["uuid"].as_str())?;
                self.log(&format!("Plugin installiert: {name} {version}"));
                Ok(json!({"ok": true, "kind": "plugin", "name": name}))
            }
            Some("profile") => {
                let ids = self.import_ulanzi(Some(&data))?;
                {
                    let mut s = self.st.lock();
                    if !s.cfg["market_profiles"].is_array() {
                        s.cfg["market_profiles"] = json!([]);
                    }
                    s.cfg["market_profiles"].as_array_mut().expect("array").push(json!(id));
                }
                self.flush();
                Ok(json!({"ok": true, "kind": "profile", "profiles": ids}))
            }
            Some("icons") => {
                let name = it["name"].as_str().unwrap_or("icons");
                let safe: String = name
                    .chars()
                    .map(|c| if c.is_alphanumeric() || "_- ".contains(c) { c } else { '_' })
                    .take(40)
                    .collect();
                let safe = Some(safe.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "icons".into());
                let n = market::extract_icon_pack(
                    &data,
                    &self.paths.iconpacks.join(format!("{id}-{safe}")),
                    &json!({"id": id, "name": name, "author": it["author"]}),
                )?;
                Ok(json!({"ok": true, "kind": "icons", "count": n}))
            }
            _ => anyhow::bail!(i18n::tr("Unbekannter Typ")),
        }
    }

    pub fn plugin_uninstall(&self, uuid: &str) -> anyhow::Result<Value> {
        let ph = self.plugins().ok_or_else(|| anyhow::anyhow!(i18n::tr("Plugin-Host läuft nicht")))?;
        let name = ph.uninstall(uuid)?;
        // an update waiting for it would install it again
        if let Some(u) = self.updates.get() {
            u.forget_plugin(uuid);
        }
        self.log(&i18n::trf!("Plugin deinstalliert: {}", name));
        Ok(json!({"ok": true, "name": name}))
    }

    pub fn iconpacks(&self) -> Value {
        let mut dirs: Vec<_> =
            std::fs::read_dir(&self.paths.iconpacks).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
        dirs.sort();
        let mut out = Vec::new();
        for d in dirs {
            let path = self.paths.iconpacks.join(&d);
            let meta =
                std::fs::read(path.join("meta.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
            let Some(meta) = meta else { continue };
            let d = d.to_string_lossy().into_owned();
            let mut files: Vec<String> = std::fs::read_dir(&path)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|f| market::IMG.iter().any(|e| f.to_lowercase().ends_with(e)))
                .collect();
            files.sort();
            let icons: Vec<String> = files.iter().map(|f| format!("{d}/{f}")).collect();
            out.push(json!({"name": meta.get("name").cloned().unwrap_or_else(|| json!(d)), "dir": d, "icons": icons}));
        }
        Value::Array(out)
    }

    pub fn state(&self, since: u64) -> Value {
        self.state_with(since, true)
    }

    /// State and the events after `since`; the (large) config only `with_config`.
    pub fn state_with(&self, since: u64, with_config: bool) -> Value {
        let dev = self.dev();
        let small = dev.as_ref().map(|d| {
            let m = d.small();
            json!({"mode": m.mode, "cpu": m.cpu, "mem": m.mem, "gpu": m.gpu})
        });
        let s = self.st.lock();
        let events: Vec<&Value> = s.events.iter().filter(|e| e["seq"].as_u64().unwrap_or(0) > since).collect();
        json!({
            "connected": dev.as_ref().is_some_and(|d| d.alive()), "serial": dev.as_ref().and_then(|d| d.serial.clone()),
            "blocked": self.blocked.load(Ordering::Relaxed), "paused": self.paused.load(Ordering::Relaxed),
            "profile": s.profile, "page": s.page, "stack": s.stack,
            "config": if with_config { s.cfg.clone() } else { Value::Null }, "rev": s.cfg_rev,
            "events": events, "seq": s.seq, "small": small,
        })
    }

    pub fn about(&self) -> Value {
        let dev = self.dev();
        json!({"version": crate::VERSION, "data": self.paths.data.to_string_lossy(), "language": i18n::get().code(),
               "autostart": crate::autostart::enabled(),
               "connected": dev.as_ref().is_some_and(|d| d.alive()), "serial": dev.as_ref().and_then(|d| d.serial.clone()),
               "blocked": self.blocked.load(Ordering::Relaxed), "paused": self.paused.load(Ordering::Relaxed),
               "info": dev.and_then(|d| d.info()), "warning": *self.warning.lock()})
    }

    pub fn set_paused(&self, on: bool) {
        self.paused.store(on, Ordering::Relaxed);
        self.emit("paused", json!({"paused": on}));
    }

    /// Save, stop plugins, release the device. Safe to call more than once.
    pub fn stop(&self) {
        self.flush();
        if let Some(ph) = self.plugins() {
            ph.stop_all();
        }
        if let Some(d) = self.dev.write().take() {
            d.close();
        }
    }

    pub fn shutdown(&self) {
        self.stop();
        if let Some(f) = self.on_shutdown.get() {
            f();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_display_actions() {
        let wide = json!({"type": "smallwindow", "mode": 3, "seconds": true});
        let face = json!({"type": "face", "face": "x"});
        assert_eq!(face_action(&wide, SMALL_WINDOW), Some(true));
        assert_eq!(face_action(&wide, (0, 0)), None, "small window modes mean nothing on a normal key");
        assert_eq!(face_action(&face, (0, 0)), Some(false));
        assert_eq!(face_action(&face, SMALL_WINDOW), None);
        assert_eq!(face_action(&json!({"type": "smallwindow", "mode": 1}), SMALL_WINDOW), None);
        assert_eq!((face_size(SMALL_WINDOW), face_size((1, 1))), ("wide", "key"));
    }

    #[test]
    fn multi_action_runs_and_stops() {
        let dir = std::env::temp_dir().join(format!("deckd-multi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = Studio::new(Paths::resolve(Some(dir.clone()))).unwrap();
        let page = st.st.lock().page.clone();
        let events =
            || -> Vec<Value> { st.st.lock().events.iter().filter(|e| e["kind"] == "multi").cloned().collect() };
        let set = |a: Value| {
            let mut s = st.st.lock();
            s.events.clear();
            s.cfg["pages"][&page]["keys"]["0_0"] = json!({"action": a});
        };
        let wait_end = || {
            let t = Instant::now();
            while !events().iter().any(|e| e["end"] == true) {
                assert!(t.elapsed() < Duration::from_secs(5), "no end: {:?}", events());
                std::thread::sleep(Duration::from_millis(5));
            }
            events()
        };
        // a failed step does not hold up the others
        set(json!({"type": "multi", "delay": 0, "actions": [
            {"type": "wait", "seconds": 0},
            {"type": "hotkey", "keys": "Nope"},
            {"type": "multi", "actions": [{"type": "wait", "seconds": 0}]},
            {"type": "wait", "seconds": 0}
        ]}));
        st.press("0_0");
        let e = wait_end();
        let steps: Vec<_> = e.iter().filter_map(|e| Some((e["step"].as_u64()?, e["error"].is_string()))).collect();
        assert_eq!(steps, [(0, false), (1, false), (1, true), (2, false), (3, false)]);
        assert_eq!(e.last().unwrap()["stopped"], false);
        // the second press stops the first instead of starting another run
        set(json!({"type": "multi", "actions": [{"type": "wait", "seconds": 30}, {"type": "wait"}]}));
        st.press("0_0");
        st.press("0_0");
        let e = wait_end();
        assert_eq!(e.last().unwrap()["stopped"], true);
        assert!(e.iter().all(|e| e["step"] != 1));
        assert!(st.runs.lock().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn partial_updates_wait_for_a_new_page() {
        let sent = Instant::now();
        let left = |ms| settle_left(Some(sent), sent + Duration::from_millis(ms));
        assert_eq!(settle_left(None, sent), None, "no page sent yet");
        assert_eq!(left(0), Some(PAGE_SETTLE));
        assert_eq!(left(200), Some(PAGE_SETTLE - Duration::from_millis(200)));
        assert_eq!((left(500), left(5000)), (None, None));
    }

    #[test]
    fn webp_changes_only_what_is_sent() {
        let dir = std::env::temp_dir().join(format!("deckd-webp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = Studio::new(Paths::resolve(Some(dir.clone()))).unwrap();
        std::fs::create_dir_all(&st.paths.icons).unwrap();
        // grainy like a photo, with a see-through corner
        let img = image::RgbaImage::from_fn(196, 196, |x, y| {
            let grain = ((x * 7919 + y * 104_729) ^ (x * y * 31)) % 24;
            let v = (x / 2 + y / 2 + grain) as u8;
            image::Rgba([v, v / 2 + 40, 220 - v, if x + y < 40 { 0 } else { 255 }])
        });
        let png = images::encode_png(&img);
        std::fs::write(st.paths.icons.join("a.png"), &png).unwrap();
        let sent = || st.key_view(&json!({"icon": "a.png"}), 0, 0).png.unwrap();
        let webp = sent(); // on by default
        assert!(crate::anim::is_webp(&webp) && webp.len() < png.len());
        let back = images::decode(&webp).unwrap().to_rgba8();
        assert_eq!((back.dimensions(), back.get_pixel(5, 5)[3], back.get_pixel(150, 150)[3]), ((196, 196), 0, 255));
        assert_eq!(sent(), webp, "the same bytes from the cache");
        assert_eq!(st.icon_png(Some("a.png"), false).unwrap(), png, "the editor keeps the PNG");
        // a regular pattern is smaller as PNG and stays one
        let plain = images::encode_png(&image::RgbaImage::from_fn(196, 196, |x, y| {
            let v = ((x * x / 90 + y * 3) % 256) as u8;
            image::Rgba([v, (y + 20) as u8, 255 - v, 255])
        }));
        assert_eq!(st.wire_image(plain.clone()), plain);
        // already WebP or GIF: untouched
        assert_eq!(st.wire_image(webp.clone()), webp);
        assert_eq!(st.wire_image(b"GIF89a".to_vec()), b"GIF89a");
        st.st.lock().cfg["experiments"]["webp"] = json!(false);
        assert_eq!(sent(), png, "turned off");
        st.st.lock().cfg["experiments"]["webp"] = json!(true);
        assert_eq!(sent(), webp);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Pages a and b; a opens folder f, f opens folder g; nobody opens folder h.
    #[test]
    fn back_leaves_a_folder_however_it_was_entered() {
        let dir = std::env::temp_dir().join(format!("deckd-back-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = Studio::new(Paths::resolve(Some(dir.clone()))).unwrap();
        let open = |p: &str| json!({"action": {"type": "folder", "page": p}});
        {
            let mut s = st.st.lock();
            s.cfg = json!({
                "default_profile": "p",
                "profiles": {"p": {"name": "P", "pages": ["a", "b"]}},
                "pages": {
                    "a": {"profile": "p", "keys": {"0_0": open("f")}},
                    "b": {"profile": "p", "keys": {"0_0": {"action": {"type": "multi", "actions": [{"type": "folder", "page": "i"}]}}}},
                    "f": {"profile": "p", "keys": {"0_0": open("g")}},
                    "g": {"profile": "p", "keys": {"0_0": open("f")}},
                    "h": {"profile": "p", "keys": {}},
                    "i": {"profile": "p", "keys": {}}
                }
            });
            (s.profile, s.page) = ("p".into(), "a".into());
        }
        let page = || st.st.lock().page.clone();
        let back = || {
            st.back();
            page()
        };
        // on the deck: folder by folder and back the same way
        st.goto(None, Some("f"), true);
        st.goto(None, Some("g"), true);
        assert_eq!((back(), back(), back()), ("f".into(), "a".into(), "a".into()));
        // the app jumps into a folder: back leads to the page it belongs to
        st.goto(Some("p"), Some("f"), false);
        assert_eq!(back(), "a");
        st.goto(Some("p"), Some("g"), false);
        assert_eq!((back(), back()), ("f".into(), "a".into()));
        st.goto(Some("p"), Some("h"), false);
        assert_eq!(back(), "a", "a folder nobody opens: the first page");
        st.goto(Some("p"), Some("i"), false);
        assert_eq!(back(), "b", "opened by a step of a multi action");
        // the way back of an earlier visit does not count after a jump
        st.goto(None, Some("f"), true);
        st.goto(Some("p"), Some("b"), false);
        assert_eq!(back(), "b", "a normal page has nothing above it");
        // opened from b, although it belongs to a; the same page again (a save in the app) changes nothing
        st.goto(None, Some("f"), true);
        st.goto(Some("p"), Some("f"), false);
        assert_eq!(back(), "b");
        // next page from inside a folder counts from the page it belongs to
        st.goto(Some("p"), Some("g"), false);
        st.step_page(1);
        assert_eq!(page(), "b");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inline_designs_become_displays() {
        let root = std::env::temp_dir().join(format!("deckd-migrate-{}", std::process::id()));
        let faces = crate::faces::Faces::new(root.clone());
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="432" height="196"><text>{HH}</text></svg>"#;
        let mut cfg = json!({"pages": {"p1": {"keys": {
            "3_2": {"action": {"type": "smallwindow", "mode": 3, "svg": svg, "settings": {"league": "Settlers"},
                "sources": [{"id": "poe", "url": "https://poe.ninja/x?l={setting.league}"}]}},
            "0_0": {"action": {"type": "smallwindow", "mode": 3, "svg": ""}},
            "1_0": {"action": {"type": "hotkey"}}
        }}}});
        assert!(migrate_inline_designs(&mut cfg, &faces));
        let a = &cfg["pages"]["p1"]["keys"]["3_2"]["action"];
        let id = sget(a, "face");
        assert!(id.starts_with("custom-") && a.get("svg").is_none() && a.get("sources").is_none());
        assert_eq!(a["settings"]["league"], "Settlers");
        let f = faces.get(id).unwrap();
        assert_eq!(f.sources.len(), 1);
        assert_eq!(f.settings(&Map::new()).len(), 0, "the value stays in the key");
        assert_eq!(cfg["pages"]["p1"]["keys"]["0_0"]["action"], json!({"type": "smallwindow", "mode": 3}));
        assert!(!migrate_inline_designs(&mut cfg, &faces), "nothing left to do");
        let _ = std::fs::remove_dir_all(&root);
    }
}
