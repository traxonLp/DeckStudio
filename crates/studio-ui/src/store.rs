//! App state: the config being edited, what is shown, the device, plugins, messages. Saving and the
//! live state from deckd (WebSocket /api/live?since=…).

use i18n::{tr, trf};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use futures::lock::Mutex as AsyncMutex;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;
use crate::model::{self, s};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Key,
    Page,
    Prof,
}

/// Flyout or modal on top of the deck (one at a time; the info card can sit on top of a modal).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Over {
    None,
    Import,
    Log,
    About,
    Market,
    Upd,
    Exp,
    Packs,
}

impl Over {
    pub fn is_fly(self) -> bool {
        matches!(self, Over::Import | Over::Log | Over::About)
    }
}

/// What the info card shows: a marketplace item or an installed plugin.
#[derive(Clone, PartialEq)]
pub enum InfoWhat {
    Market(i64),
    Plugin(String),
}

#[derive(Clone, PartialEq)]
pub struct LogEntry {
    pub id: u32,
    pub at: String,
    pub text: String,
    pub err: bool,
    pub key: Option<&'static str>,
}

#[derive(Clone, Default, PartialEq)]
pub struct Conn {
    pub connected: bool,
    pub blocked: bool,
    pub down: bool,
    pub serial: String,
}

#[derive(Clone, PartialEq)]
pub struct Toast {
    pub id: u32,
    pub key: Option<&'static str>,
    pub text: String,
    pub err: bool,
}

/// How far a multi action is, from the "multi" events of deckd.
#[derive(Clone, PartialEq, Default)]
pub struct MultiRun {
    pub running: bool,
    pub step: Option<usize>,
    /// steps before this one are done
    pub done: usize,
    pub errors: HashMap<usize, String>,
    /// the steps were changed meanwhile, the numbers no longer fit
    pub stale: bool,
}

#[derive(Clone, Copy)]
pub struct Store {
    pub cfg: RwSignal<Value>,
    pub ready: RwSignal<bool>,
    pub profile: RwSignal<String>,
    pub page: RwSignal<String>,
    pub key: RwSignal<String>,
    pub pane: RwSignal<Pane>,
    pub conn: RwSignal<Conn>,
    /// page on the device
    pub live: RwSignal<String>,
    /// /api/plugins
    pub plugins: RwSignal<Value>,
    /// bumped when plugin key images change
    pub bust: RwSignal<u32>,
    pub pressed: RwSignal<Vec<String>>,
    pub flash: RwSignal<(String, u32)>,
    pub toasts: RwSignal<Vec<Toast>>,
    /// multi actions that run or ran last: (page, key)
    pub multi: RwSignal<HashMap<(String, String), MultiRun>>,
    /// bumped on every page sent to the device (scan animation)
    pub sent: RwSignal<u32>,
    pub over: RwSignal<Over>,
    /// top of the open flyout (next to its rail button)
    pub fly_top: RwSignal<f64>,
    pub info: RwSignal<Option<InfoWhat>>,
    /// the wallpaper generator is shown instead of deck + panel
    pub generator: RwSignal<bool>,
    pub log: RwSignal<Vec<LogEntry>>,
    /// newest log entry the user has seen (badge on the rail)
    pub log_seen: RwSignal<u32>,
    /// open updates (badge), bumped on the "updates" event
    pub upd_n: RwSignal<u64>,
    pub upd_bump: RwSignal<u32>,
    /// /api/games, Null until a list of games was shown
    pub games: RwSignal<Value>,
    /// /api/wallpapers
    pub wallpapers: RwSignal<Vec<Value>>,
    /// /api/faces (installed own displays), loaded when the wide key's panel first needs it
    pub faces: RwSignal<Vec<Value>>,
    pub faces_loaded: StoredValue<bool>,
    /// bumped after an import: preview images of displays load again
    pub face_bust: RwSignal<u32>,
    /// bumped by deckd when a display has new data or shows its other view: the keys load their picture again
    pub face_tick: RwSignal<u32>,
    /// a display with the same id is installed: the file and the question, until the user decides
    pub face_ask: RwSignal<Option<(web_sys::File, String)>, LocalStorage>,
    /// /api/market (Null until the marketplace is opened)
    pub market: RwSignal<Value>,
    /// page the generator offers first ("Neu im Generator", edit)
    pub preferred: StoredValue<Option<String>>,
    rev: StoredValue<u64>,
    dirty: StoredValue<bool>,
    save_gen: StoredValue<u64>,
    client: StoredValue<String>,
    next_id: StoredValue<u32>,
    saving: StoredValue<Rc<AsyncMutex<()>>, LocalStorage>,
}

impl Store {
    pub fn new() -> Store {
        Store {
            cfg: RwSignal::new(Value::Null),
            ready: RwSignal::new(false),
            profile: RwSignal::new(String::new()),
            page: RwSignal::new(String::new()),
            key: RwSignal::new("0_0".into()),
            pane: RwSignal::new(Pane::Key),
            conn: RwSignal::new(Conn::default()),
            live: RwSignal::new(String::new()),
            plugins: RwSignal::new(json!({"plugins": []})),
            bust: RwSignal::new(0),
            pressed: RwSignal::new(Vec::new()),
            flash: RwSignal::new((String::new(), 0)),
            toasts: RwSignal::new(Vec::new()),
            multi: RwSignal::new(HashMap::new()),
            sent: RwSignal::new(0),
            over: RwSignal::new(Over::None),
            fly_top: RwSignal::new(0.0),
            info: RwSignal::new(None),
            generator: RwSignal::new(false),
            log: RwSignal::new(Vec::new()),
            log_seen: RwSignal::new(0),
            upd_n: RwSignal::new(0),
            upd_bump: RwSignal::new(0),
            games: RwSignal::new(Value::Null),
            wallpapers: RwSignal::new(Vec::new()),
            faces: RwSignal::new(Vec::new()),
            faces_loaded: StoredValue::new(false),
            face_bust: RwSignal::new(0),
            face_tick: RwSignal::new(0),
            face_ask: RwSignal::new_local(None),
            market: RwSignal::new(Value::Null),
            preferred: StoredValue::new(None),
            rev: StoredValue::new(0),
            dirty: StoredValue::new(false),
            save_gen: StoredValue::new(0),
            client: StoredValue::new(model::uuid()),
            next_id: StoredValue::new(0),
            saving: StoredValue::new_local(Rc::new(AsyncMutex::new(()))),
        }
    }

    // ---------- editing + saving ----------

    /// Change the config and save it shortly after (several quick edits become one save).
    pub fn edit(&self, f: impl FnOnce(&mut Value)) {
        self.cfg.update(f);
        self.save_soon();
    }

    pub fn save_soon(&self) {
        let g = self.save_gen.get_value() + 1;
        self.save_gen.set_value(g);
        self.dirty.set_value(true);
        let st = *self;
        set_timeout(
            move || {
                if st.save_gen.get_value() == g {
                    spawn_local(async move { st.send().await });
                }
            },
            Duration::from_millis(350),
        );
    }

    /// Save now (the server must know new profiles/pages before it can switch to them).
    pub async fn save_now(&self) {
        self.save_gen.update_value(|g| *g += 1); // cancels a pending save_soon
        self.send().await;
    }

    /// Save what `save_soon` still holds back, so that deckd runs what is on the screen.
    pub async fn save_pending(&self) {
        if self.dirty.get_value() {
            self.save_now().await;
        }
    }

    /// Saves go out one after another with the revision they are based on; if another window changed the
    /// config in between, deckd answers "conflict" and this window reloads instead of overwriting it.
    async fn send(&self) {
        let lock = self.saving.get_value();
        let _g = lock.lock().await;
        self.dirty.set_value(false);
        let body = self.cfg.get_untracked();
        let path = format!("/api/config?rev={}&by={}", self.rev.get_value(), self.client.get_value());
        match api::post(&path, &body).await {
            Ok(r) => {
                if let Some(rev) = r["rev"].as_u64() {
                    self.rev.set_value(rev);
                }
                if s(&r, "error") == "conflict" {
                    self.toast(tr("In einem anderen Fenster geändert – neu geladen"), true, None);
                    self.reload().await;
                } else if let Some(e) = r["error"].as_str() {
                    self.toast(&trf!("Speichern fehlgeschlagen: {}", e), true, None);
                }
            }
            Err(e) => self.toast(&trf!("Speichern fehlgeschlagen: {}", e), true, None),
        }
    }

    /// Before asking deckd to change a page: it must have the config this window has.
    pub async fn flush(&self) {
        if self.dirty.get_value() {
            self.save_now().await;
        } else {
            let lock = self.saving.get_value();
            let _g = lock.lock().await;
        }
    }

    pub async fn reload(&self) {
        if let Ok(st) = api::get("/api/state").await {
            self.rev.set_value(st["rev"].as_u64().unwrap_or(0));
            self.cfg.set(st["config"].clone());
            self.fix_view();
        }
    }

    /// Keep profile/page valid after the config changed.
    pub fn fix_view(&self) {
        let cfg = self.cfg.get_untracked();
        let mut p = self.profile.get_untracked();
        if cfg["profiles"].get(&p).is_none() {
            p = s(&cfg, "default_profile").to_string();
            self.profile.set(p.clone());
        }
        let pg = self.page.get_untracked();
        if cfg["pages"].get(&pg).is_none_or(|x| s(x, "profile") != p) {
            self.page.set(model::profile_pages(&cfg, &p).into_iter().next().unwrap_or_default());
        }
    }

    pub fn goto(&self, profile: String, page: Option<String>) {
        let cfg = self.cfg.get_untracked();
        let page = page.unwrap_or_else(|| model::profile_pages(&cfg, &profile).into_iter().next().unwrap_or_default());
        self.profile.set(profile.clone());
        self.page.set(page.clone());
        let st = *self;
        spawn_local(async move {
            st.save_now().await;
            let _ = api::post("/api/goto", &json!({"profile": profile, "page": page})).await;
        });
    }

    // ---------- messages ----------

    pub fn toast(&self, text: &str, err: bool, key: Option<&'static str>) {
        let id = self.next_id.get_value() + 1;
        self.next_id.set_value(id);
        self.toasts.update(|ts| {
            if let Some(t) = key.and_then(|k| ts.iter_mut().find(|t| t.key == Some(k))) {
                t.text = text.to_string();
                t.id = id;
            } else {
                ts.insert(0, Toast { id, key, text: text.to_string(), err });
                ts.truncate(3);
            }
        });
        let toasts = self.toasts;
        set_timeout(move || toasts.update(|ts| ts.retain(|t| t.id != id)), Duration::from_secs(4));
    }

    /// Into the protocol (Protokoll flyout), and as a toast unless `toast` is false. With a key, a newer entry
    /// replaces the last one with the same key ("Seite gesendet").
    pub fn log(&self, text: &str, err: bool, toast: bool, key: Option<&'static str>) {
        let id = self.next_id.get_value() + 1;
        self.next_id.set_value(id);
        let at = String::from(js_sys::Date::new_0().to_locale_time_string(i18n::get().locale()));
        self.log.update(|l| {
            if let Some(first) = l.first_mut().filter(|f| key.is_some() && f.key == key) {
                first.text = text.to_string();
                first.at = at;
            } else {
                l.insert(0, LogEntry { id, at, text: text.to_string(), err, key });
                l.truncate(300);
            }
        });
        if toast {
            self.toast(text, err, key);
        }
    }

    /// Scan animation over the deck (a page went to the device).
    pub fn sweep(&self) {
        self.sent.update(|n| *n += 1);
    }

    pub fn close_all(&self) {
        self.over.set(Over::None);
        self.info.set(None);
    }

    // ---------- from deckd ----------

    pub async fn load_wallpapers(&self) {
        let w = api::get("/api/wallpapers").await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        self.wallpapers.set(w);
    }

    pub async fn load_faces(&self) {
        self.faces_loaded.set_value(true);
        let f = api::get("/api/faces").await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        self.faces.set(f);
    }

    pub async fn load_plugins(&self) {
        if let Ok(p) = api::get("/api/plugins").await {
            self.plugins.set(p);
        }
    }

    /// Plugin and action info for an action UUID.
    pub fn plugin_action(&self, uuid: &str) -> Option<(Value, Value)> {
        self.plugins.with(|p| {
            p["plugins"].as_array()?.iter().find_map(|pl| {
                pl["actions"].as_array()?.iter().find(|a| s(a, "uuid") == uuid).map(|a| (pl.clone(), a.clone()))
            })
        })
    }

    fn on_event(&self, e: &Value) {
        match s(e, "kind") {
            "config" => {
                if s(e, "by") != self.client.get_value() && e["rev"].as_u64().unwrap_or(0) > self.rev.get_value() {
                    self.save_gen.update_value(|g| *g += 1);
                    let st = *self;
                    spawn_local(async move { st.reload().await });
                }
            }
            "button" => {
                let k = s(e, "key").to_string();
                let down = e["pressed"].as_bool().unwrap_or(false);
                self.pressed.update(|p| {
                    p.retain(|x| *x != k);
                    if down {
                        p.push(k.clone());
                    }
                });
                if down {
                    self.log(&trf!("Taste {}", model::key_no(&k)), false, false, None);
                    self.flash.update(|f| *f = (k, f.1 + 1));
                }
            }
            "page" => {
                let (p, pg) = (s(e, "profile").to_string(), s(e, "page").to_string());
                self.live.set(pg.clone());
                let known =
                    self.cfg.with_untracked(|c| c["profiles"].get(&p).is_some() && c["pages"].get(&pg).is_some());
                let st = *self;
                if !known {
                    spawn_local(async move {
                        st.reload().await;
                        st.profile.set(p);
                        st.page.set(pg);
                        st.fix_view();
                    });
                } else if p != self.profile.get_untracked() || pg != self.page.get_untracked() {
                    self.profile.set(p);
                    self.page.set(pg);
                }
            }
            "connected" => self.log(&trf!("D200 verbunden: {}", s(e, "serial")), false, false, None),
            "error" => {
                let (t, a) = (s(e, "text"), s(e, "action"));
                let t = if a.is_empty() { t.to_string() } else { format!("{}: {t}", model::action_name(a)) };
                self.log(&trf!("Fehler: {}", t), true, true, None)
            }
            "toast" => self.log(&trf!("Plugin: {}", s(e, "text")), false, true, None),
            "info" => self.log(&trf!("Gerät: {}", s(e, "text")), false, false, None),
            "log" => {
                let t = s(e, "text");
                self.log(t, false, e["toast"].as_bool().unwrap_or(false), None);
            }
            "multi" => self.multi.update(|m| {
                let r = m.entry((s(e, "page").into(), s(e, "key").into())).or_default();
                if e["end"].as_bool().unwrap_or(false) {
                    if r.stale || e["stopped"].as_bool().unwrap_or(false) {
                        *r = MultiRun::default();
                    } else {
                        (r.running, r.step, r.done) = (false, None, usize::MAX);
                    }
                } else if let Some(i) = e["step"].as_u64().map(|i| i as usize) {
                    if !r.running {
                        *r = MultiRun { running: true, ..Default::default() };
                    }
                    (r.step, r.done) = (Some(i), i);
                    if let Some(t) = e["error"].as_str() {
                        r.errors.insert(i, t.to_string());
                    }
                }
            }),
            "plugin_key" => self.bust.update(|b| *b += 1),
            "face" => self.face_tick.update(|n| *n = n.wrapping_add(1)),
            // changed in another window (or this one): show this page in the new language
            // (events are replayed on load, so ask for the current language instead of trusting this one)
            "language" => spawn_local(async {
                if let Ok(a) = api::get("/api/about").await
                    && i18n::Lang::from_code(s(&a, "language")).is_some_and(|l| l != i18n::get())
                {
                    let _ = window().location().reload();
                }
            }),
            "updates" => {
                self.upd_n.set(e["count"].as_u64().unwrap_or(0));
                self.upd_bump.update(|b| *b += 1);
            }
            "render" => {
                let kb = e["bytes"].as_f64().unwrap_or(0.0) / 1024.0;
                self.log(&trf!("Seite gesendet · {} KB", format!("{kb:.0}")), false, true, Some("render"));
                self.sweep();
            }
            _ => {}
        }
    }

    /// One message of /api/live (or /api/state): device state and new events. The first one also sets up the
    /// config, profile and page.
    async fn apply_state(&self, s0: &Value, seq: &mut u64, was: &mut Option<bool>) {
        let st = *self;
        *seq = s0["seq"].as_u64().unwrap_or(*seq);
        if !st.ready.get_untracked() && s0["config"].is_object() {
            st.rev.set_value(s0["rev"].as_u64().unwrap_or(0));
            st.cfg.set(s0["config"].clone());
            st.profile.set(s(s0, "profile").into());
            st.page.set(s(s0, "page").into());
            st.fix_view();
            st.ready.set(true);
            st.load_plugins().await;
            st.load_wallpapers().await;
            if let Ok(u) = api::get("/api/updates").await {
                st.upd_n.set(u["count"].as_u64().unwrap_or(0));
            }
        }
        st.live.set(s(s0, "page").into());
        let c = Conn {
            connected: s0["connected"].as_bool().unwrap_or(false),
            blocked: s0["blocked"].as_bool().unwrap_or(false),
            down: false,
            serial: s(s0, "serial").into(),
        };
        let first = was.is_none();
        if was.is_some_and(|w| w != c.connected) {
            let t = if c.connected { trf!("D200 verbunden · {}", c.serial) } else { tr("D200 getrennt").into() };
            st.toast(&t, !c.connected, None);
        }
        *was = Some(c.connected);
        if st.conn.get_untracked() != c {
            st.conn.set(c);
        }
        for e in s0["events"].as_array().into_iter().flatten() {
            // events from before this window was opened: runs that are over
            if !(first && s(e, "kind") == "multi") {
                st.on_event(e);
            }
        }
    }

    /// deckd pushes state and events over a WebSocket (/api/live); it reconnects after deckd restarts.
    pub fn start(&self) {
        let st = *self;
        spawn_local(async move {
            let (mut seq, mut was) = (0u64, None);
            loop {
                if let Some(mut rx) = live_socket(seq) {
                    while let Some(text) = futures::StreamExt::next(&mut rx).await {
                        if let Ok(v) = serde_json::from_str::<Value>(&text) {
                            st.apply_state(&v, &mut seq, &mut was).await;
                        }
                    }
                }
                st.multi.update(HashMap::clear);
                st.conn.update(|c| {
                    c.connected = false;
                    c.down = true;
                });
                TimeoutFuture::new(1000).await;
                // deckd was restarted: it answers, but with a new token. Loading the page again sets its cookie.
                if let Ok(r) = gloo_net::http::Request::get("/api/about").send().await
                    && r.status() == 401
                {
                    let _ = window().location().reload();
                    return;
                }
            }
        });
        // plugins that are still starting: ask again
        spawn_local(async move {
            loop {
                TimeoutFuture::new(4000).await;
                let starting = st.plugins.with_untracked(|p| {
                    p["plugins"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|x| !x["connected"].as_bool().unwrap_or(false)))
                });
                if starting {
                    st.load_plugins().await;
                }
            }
        });
    }
}

/// Open /api/live; the stream ends when the connection closes.
fn live_socket(since: u64) -> Option<futures::channel::mpsc::UnboundedReceiver<String>> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::Closure;
    let loc = window().location();
    let scheme = if loc.protocol().ok()? == "https:" { "wss" } else { "ws" };
    let ws = web_sys::WebSocket::new(&format!("{scheme}://{}/api/live?since={since}", loc.host().ok()?)).ok()?;
    let (tx, rx) = futures::channel::mpsc::unbounded::<String>();
    let t = tx.clone();
    let on_msg = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |e: web_sys::MessageEvent| {
        if let Some(text) = e.data().as_string() {
            let _ = t.unbounded_send(text);
        }
    });
    let ws2 = ws.clone();
    // the closures live as long as the socket: dropped with the handlers when it closes
    let slot: Rc<std::cell::RefCell<Vec<Box<dyn std::any::Any>>>> = Rc::default();
    let keep = slot.clone();
    let on_close = Closure::<dyn FnMut()>::new(move || {
        tx.close_channel();
        ws2.set_onmessage(None);
        ws2.set_onclose(None);
        ws2.set_onerror(None);
        let keep = keep.clone();
        // freeing a closure while it runs is not allowed: later
        set_timeout(move || keep.borrow_mut().clear(), Duration::from_millis(0));
    });
    ws.set_onmessage(Some(on_msg.as_ref().unchecked_ref()));
    ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
    ws.set_onerror(Some(on_close.as_ref().unchecked_ref()));
    slot.borrow_mut().push(Box::new(on_msg));
    slot.borrow_mut().push(Box::new(on_close));
    Some(rx)
}

pub fn use_store() -> Store {
    expect_context::<Store>()
}
