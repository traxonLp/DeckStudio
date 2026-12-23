//! Updates: Deck Studio itself (with rollback), plugins, Ulanzi Studio and the D200 firmware. Ported from
//! the former studio.html (openUpd).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use gloo_timers::future::TimeoutFuture;
use i18n::{tr, trf};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;
use crate::market::{Modal, spinner};
use crate::model::s;
use crate::panel::ConfirmButton;
use crate::select::Switch;
use crate::store::{InfoWhat, Over, Store, use_store};

fn mb(b: f64) -> String {
    format!("{:.0} MB", b / 1_048_576.0)
}

fn kb(b: f64) -> String {
    format!("{} KB", (b / 1024.0).ceil())
}

fn pct(done: f64, total: f64) -> String {
    let p = if total > 0.0 { (done / total * 100.0).min(100.0) } else { 0.0 };
    format!("width:{p}%")
}

/// "&amp;" etc. from Ulanzi's release notes
fn de_ent(t: &str) -> String {
    t.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
}

fn date_time(secs: f64) -> String {
    String::from(js_sys::Date::new(&(secs * 1000.0).into()).to_locale_string(i18n::get().locale(), &JsValue::UNDEFINED))
}

use wasm_bindgen::JsValue;

thread_local! {
    static RESTART_WAIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// After an app update: wait until the new deckd answers, then load its page.
fn wait_restart(st: Store, to: String) {
    if RESTART_WAIT.with(|w| w.replace(true)) {
        return;
    }
    st.toast(tr("Deck Studio startet neu …"), false, None);
    spawn_local(async move {
        let mut down = false;
        for _ in 0..120 {
            TimeoutFuture::new(1000).await;
            match api::get("/api/about").await {
                Ok(a) if s(&a, "version") == to || down => {
                    let _ = window().location().reload();
                    return;
                }
                Ok(_) => {}
                Err(_) => down = true,
            }
        }
        RESTART_WAIT.with(|w| w.set(false));
        st.toast(tr("Deck Studio meldet sich nicht zurück – Konsole prüfen"), true, None);
    });
}

/// Where a Deck Studio update stands: step (0 download, 1 verify, 2 install, 3 restart) and whether it failed
/// there. deckd checks the signature right after the download, still in "loading"; `down`: deckd is gone,
/// so the installer has stopped it and the new version is on its way.
fn run_step(job: &Value, down: bool) -> (usize, bool) {
    let (done, total) = (job["done"].as_f64().unwrap_or(0.0), job["total"].as_f64().unwrap_or(0.0));
    let at = |state: &str, down: bool| match state {
        "loading" | "" => usize::from(total > 0.0 && done >= total),
        "installing" => 2,
        _ if down => 3,
        _ => 2,
    };
    match s(job, "state") {
        "error" => (at(s(job, "failed"), false), true),
        state => (at(state, down), false),
    }
}

/// The screen while Deck Studio updates itself: four steps, progress, what happens to the D200. Built once
/// and updated in place (the dialog polls every second; a rebuild would restart the animations).
fn run_view(
    st: Store,
    u: RwSignal<Value>,
    hide_err: RwSignal<bool>,
    retry: impl Fn() + Copy + Send + Sync + 'static,
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> AnyView {
    let job = Memo::new(move |_| u.with(|v| v["app"]["job"].clone()));
    let pos = Memo::new(move |_| run_step(&job.get(), st.conn.with(|c| c.down)));
    let failed = move || pos.get().1;
    let (from, repo) = u.with_untracked(|v| (s(&v["app"], "current").to_string(), s(&v["app"], "repo").to_string()));
    let to = move || format!("v{}", job.with(|j| s(j, "to").to_string()));
    let prog = Memo::new({
        let from = from.clone();
        move |_| {
            let (done, total) = job.with(|j| (j["done"].as_f64().unwrap_or(0.0), j["total"].as_f64().unwrap_or(0.0)));
            match pos.get() {
                (_, true) => (trf!("Nichts installiert – v{} läuft weiter", from), String::new(), 100.0, false),
                (0, _) => {
                    let p = if total > 0.0 { (done / total * 100.0).min(100.0) } else { 0.0 };
                    let size = if total > 0.0 { format!("{} / {}", kb(done), kb(total)) } else { kb(done) };
                    (size, format!("{p:.0} %"), p, false)
                }
                (1, _) => (tr("Download fertig · Signatur wird geprüft").into(), "100 %".into(), 100.0, false),
                (2, _) => (tr("Setup läuft – Deck Studio wird kurz beendet").into(), String::new(), 100.0, true),
                _ => (tr("Warte, bis Deck Studio wieder antwortet …").into(), String::new(), 100.0, true),
            }
        }
    });
    let steps = [
        (tr("Herunterladen"), trf!("DeckStudio-Setup.exe von github.com/{}", repo)),
        (tr("Prüfen"), tr("SHA-256 von GitHub und Signatur des Installers").into()),
        (tr("Installieren"), tr("Das Setup ersetzt die Programmdateien, kein Klick nötig").into()),
        (tr("Neu starten"), tr("Deck Studio und das D200 verbinden sich neu").into()),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (name, detail))| {
        let kind = move || match pos.get() {
            (at, _) if i < at => "done",
            (at, true) if i == at => "err",
            (at, false) if i == at => "on",
            _ => "todo",
        };
        view! {
            <div class=move || format!("stp {}", kind())>
                <div class="no">
                    {move || if kind() == "done" {
                        view! { <i class="fa-solid fa-check"></i> }.into_any()
                    } else {
                        format!("{:02}", i + 1).into_any()
                    }}
                </div>
                <div style="min-width:0">
                    <div class="t">{name}</div>
                    <div class="d">{detail}</div>
                </div>
                <span class="s">
                    {move || match kind() {
                        "done" => "OK",
                        "on" => tr("läuft"),
                        "err" => tr("Fehler"),
                        _ => tr("wartet"),
                    }}
                </span>
            </div>
        }
    })
    .collect_view();
    // 0: can be hidden (download, check), 1: nothing to press (deckd is about to stop), 2: failed
    let buttons = Memo::new(move |_| match pos.get() {
        (_, true) => 2,
        (at, _) if at < 2 => 0,
        _ => 1,
    });
    view! {
        <div class="run">
            <div class="hd">
                <div class="ico" class:err=failed>
                    {move || if failed() {
                        view! { <i class="fa-solid fa-triangle-exclamation"></i> }.into_any()
                    } else {
                        view! { <i class="fa-solid fa-circle-notch spin"></i> }.into_any()
                    }}
                </div>
                <div style="flex:1;min-width:0">
                    <div class="au" style="margin:0 0 6px">{tr("System-Update")}</div>
                    <div class="nm" class:warn=failed>
                        {move || match pos.get() {
                            (_, true) => tr("Update gestoppt"),
                            (3, _) => tr("Neustart"),
                            _ => tr("Update läuft"),
                        }}
                    </div>
                    <div class="vers">
                        "Deck Studio " <span class="was">{format!("v{from}")}</span> " → " <b class="new">{to}</b>
                    </div>
                </div>
                <span class="pill" class:err=failed>
                    {move || match pos.get() {
                        (_, true) => tr("Fehler").to_string(),
                        (at, _) => trf!("Schritt {} von 4", at + 1),
                    }}
                </span>
            </div>
            <div class="sec" style="padding-top:16px">
                <h4><span class="t">{tr("Ablauf")}</span></h4>
                {steps}
                <div class="prog">
                    <span>{move || prog.get().0}</span>
                    <b>{move || prog.get().1}</b>
                </div>
                <div class="bar2" class:err=failed>
                    <i class:flow=move || prog.get().3 style=move || format!("width:{}%", prog.get().2)></i>
                </div>
                <Show when=failed>
                    <div class="errbox">{move || job.with(|j| s(j, "error").to_string())}</div>
                </Show>
                <div class="notes note">
                    {trf!(
                        "Das D200 ist während der Installation ein paar Sekunden getrennt. Profile, Bilder und Plugins bleiben unberührt. Startet die neue Version nicht sauber, geht Deck Studio nach Möglichkeit von selbst auf v{} zurück.",
                        from
                    )}
                </div>
            </div>
            <div class="ft">
                <span class="note grow">
                    {move || match pos.get() {
                        (_, true) => tr("Details stehen im Log."),
                        (0 | 1, _) => tr("Läuft im Hintergrund weiter, auch wenn du das Fenster ausblendest."),
                        (2, _) => tr("Das Setup-Fenster zeigt den Fortschritt. Bitte nichts schließen."),
                        _ => tr("Die Seite lädt von selbst neu, sobald Deck Studio antwortet."),
                    }}
                </span>
                {move || match buttons.get() {
                    0 => view! { <button on:click=move |_| close()>{tr("Ausblenden")}</button> }.into_any(),
                    2 => view! {
                        <button on:click=move |_| hide_err.set(true)>{tr("Schließen")}</button>
                        <button
                            class="primary"
                            on:click=move |_| {
                                hide_err.set(false);
                                retry();
                            }
                        >
                            {tr("Erneut versuchen")}
                        </button>
                    }
                    .into_any(),
                    _ => ().into_any(),
                }}
            </div>
        </div>
    }
    .into_any()
}

#[component]
pub fn Updates() -> impl IntoView {
    let st = use_store();
    let u: RwSignal<Value> = RwSignal::new(Value::Null);
    let alive = Arc::new(AtomicBool::new(true));
    let refresh = move |check: bool| async move {
        let r = if check { api::post("/api/updates/check", &json!({})).await } else { api::get("/api/updates").await };
        if let Ok(r) = r {
            st.upd_n.set(r["count"].as_u64().unwrap_or(0));
            if s(&r["app"]["job"], "state") == "restarting" {
                wait_restart(st, s(&r["app"]["job"], "to").to_string());
            }
            // polled every second: rebuild the dialog only when something changed
            if u.try_with_untracked(|v| *v != r) == Some(true) {
                u.try_set(r);
            }
        }
    };
    // the body is rebuilt on every change (download progress …): the confirm steps live out here
    let (arm_app, arm_back, arm_studio, arm_fw) =
        (RwSignal::new(false), RwSignal::new(false), RwSignal::new(false), RwSignal::new(false));
    {
        // while open: refresh every second (checks, downloads and installs report progress here)
        let alive = alive.clone();
        spawn_local(async move {
            let mut asked = false;
            while alive.load(Relaxed) {
                refresh(false).await;
                let (checked, checking) = u
                    .try_with_untracked(|v| {
                        (v["checked"].as_f64().unwrap_or(0.0) > 0.0, v["checking"].as_bool().unwrap_or(false))
                    })
                    .unwrap_or((true, true));
                if !checked && !checking && !asked {
                    asked = true; // first check runs ~20 s after start: don't wait for it
                    refresh(true).await;
                }
                TimeoutFuture::new(1000).await;
            }
        });
    }
    on_cleanup({
        let alive = alive.clone();
        move || alive.store(false, Relaxed)
    });
    let close = move || st.over.set(Over::None);
    let check_now = move |_| {
        u.update(|v| v["checking"] = json!(true));
        spawn_local(async move { refresh(true).await });
    };
    let run = move |path: &'static str| {
        spawn_local(async move {
            st.flush().await; // don't lose an edit that is still waiting to be saved
            match api::post(path, &json!({})).await {
                Ok(r) if r["error"].is_string() => st.toast(s(&r, "error"), true, None),
                Err(e) => st.toast(&e, true, None),
                Ok(_) => {}
            }
            refresh(false).await;
        });
    };
    // on: get experimental versions too. deckd reads the channel from the config, so save it first
    let switching = RwSignal::new(false);
    let set_channel = move |on: bool| {
        switching.set(true);
        st.edit(|c| c["update_channel"] = json!(if on { "experimental" } else { "stable" }));
        spawn_local(async move {
            st.save_now().await;
            match api::post("/api/updates/app/check", &json!({})).await {
                Ok(r) if r["error"].is_string() => st.toast(s(&r, "error"), true, None),
                Err(e) => st.toast(&e, true, None),
                Ok(_) => {}
            }
            refresh(false).await;
            switching.try_set(false);
        });
    };
    let update_plugins = move |uuids: Value| {
        spawn_local(async move {
            let r = api::post("/api/updates/plugins", &json!({ "uuids": uuids }))
                .await
                .unwrap_or_else(|e| json!({ "error": e }));
            if let Some(e) = r["error"].as_str() {
                st.toast(e, true, None);
            }
            for f in r["failed"].as_array().into_iter().flatten() {
                st.toast(f.as_str().unwrap_or(tr("Update fehlgeschlagen")), true, None);
            }
            refresh(false).await;
            TimeoutFuture::new(1500).await;
            st.load_plugins().await;
        });
    };
    // a Deck Studio update runs (or failed and was not closed yet): it gets the whole dialog
    let hide_err = RwSignal::new(false);
    let running = Memo::new(move |_| {
        u.with(|v| match s(&v["app"]["job"], "state") {
            "loading" | "installing" | "restarting" => true,
            "error" => !hide_err.get(),
            _ => false,
        })
    });
    let body = move || {
        if running.get() {
            return run_view(st, u, hide_err, move || run("/api/updates/app"), close);
        }
        let v = u.get();
        if v.is_null() || v["checked"].as_f64().unwrap_or(0.0) == 0.0 {
            return view! {
                <div class="hd">
                    <div class="nm" style="flex:1">"UPDATES"</div>
                    <button class="icon" aria-label=tr("Schließen") on:click=move |_| close()><i class="fa-solid fa-xmark"></i></button>
                </div>
                {spinner(tr("Prüfe Deck Studio, Plugins, Ulanzi Studio und D200-Firmware …"))}
            }
            .into_any();
        }
        let studio = &v["studio"];
        let fw = &v["firmware"];
        let dl = &v["download"];
        let bund = &fw["bundled"];
        let dev = &fw["device"];
        let app = &v["app"];
        let ar = &app["release"];
        let aj = &app["job"];
        let aj_state = s(aj, "state").to_string();
        let a_busy = matches!(aj_state.as_str(), "loading" | "installing" | "restarting");
        let checking = v["checking"].as_bool().unwrap_or(false);
        let checked = v["checked"].as_f64().unwrap_or(0.0);
        let available = app["available"].as_bool().unwrap_or(false);
        // an experimental build on the stable channel: the stable release is older, going there is an own step
        let switch = app["switch"].as_bool().unwrap_or(false);
        let experimental = app["experimental"].as_bool().unwrap_or(false);
        let has_release = !ar.is_null();
        let plugins = v["plugins"].as_array().cloned().unwrap_or_default();
        let st_inst = s(studio, "installed").to_string();
        let st_avail = s(studio, "available").to_string();
        let fact = |k: &'static str, val: String, cls: &'static str| {
            view! { <div><span>{k}</span><b class=cls style="font-weight:500">{val}</b></div> }
        };
        let ver = s(app, "current").to_string();
        let next = {
            let d = js_sys::Date::new(&((checked + 6.0 * 3600.0) * 1000.0).into());
            trf!("{}:{} Uhr", format!("{:02}", d.get_hours()), format!("{:02}", d.get_minutes()))
        };
        let fw_bundled = if s(bund, "app").is_empty() {
            "–".to_string()
        } else {
            let sys = s(bund, "system");
            format!("App {}{}", s(bund, "app"), if sys.is_empty() { String::new() } else { format!(" · System {sys}") })
        };
        let online = &fw["online"];
        let facts = view! {
            <div class="facts">
                {fact(
                    "Deck Studio",
                    format!("v{ver}{}", if available { format!(" → {}", s(ar, "version")) } else if has_release && !switch { tr(" · aktuell").into() } else { String::new() }),
                    if available { "new" } else if has_release && !switch { "ok2" } else { "" },
                )}
                {fact(
                    tr("Plugin-Updates"),
                    if plugins.is_empty() { tr("alles aktuell").into() } else { trf!("{} verfügbar", plugins.len()) },
                    if plugins.is_empty() { "ok2" } else { "new" },
                )}
                {fact(
                    "Ulanzi Studio",
                    if st_inst.is_empty() {
                        tr("nicht installiert").into()
                    } else {
                        format!("v{st_inst}{}", if st_avail.is_empty() { tr(" · aktuell").into() } else { format!(" → {st_avail}") })
                    },
                    if !st_avail.is_empty() { "new" } else if !st_inst.is_empty() { "ok2" } else { "" },
                )}
                {fact(tr("D200-Firmware (Gerät)"), [s(dev, "version"), tr("meldet keine Version")].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string(), "")}
                {fact(tr("Firmware in Ulanzi Studio"), fw_bundled, "")}
                {fact(
                    "Firmware online",
                    if online.is_null() { tr("nichts Neueres").into() } else { trf!("neu: {}", s(online, "version")) },
                    if online.is_null() { "ok2" } else { "new" },
                )}
                {fact(tr("Nächste Prüfung"), next, "")}
            </div>
        };
        // ---- Deck Studio
        let app_sec = if available || switch {
            let title = s(ar, "title");
            let head = format!(
                "{}{}{}",
                if !title.is_empty() && title != format!("v{}", s(ar, "version")) {
                    title.to_string()
                } else {
                    format!("Version {}", s(ar, "version"))
                },
                ar["asset"]["size"].as_f64().map(|b| format!(" · {}", kb(b))).unwrap_or_default(),
                ar["published"]
                    .as_str()
                    .map(|p| format!(
                        " · {}",
                        String::from(
                            js_sys::Date::new(&p.into())
                                .to_locale_date_string(i18n::get().locale(), &JsValue::UNDEFINED)
                        )
                    ))
                    .unwrap_or_default(),
            );
            let notes = s(ar, "notes").to_string();
            let has_asset = !ar["asset"].is_null();
            let to = s(ar, "version").to_string();
            let btn_label = match aj_state.as_str() {
                "loading" => tr("Lädt …"),
                "installing" => tr("Installiert …"),
                "restarting" => tr("Startet neu …"),
                _ if switch => tr("Zu Stable wechseln"),
                _ => tr("Jetzt aktualisieren"),
            };
            view! {
                {switch.then(|| view! {
                    <div class="note">
                        {trf!("Du nutzt die experimentelle Version {}. Die aktuelle stabile ist {}. Du kannst jetzt zurückwechseln oder auf die nächste stabile Version warten.", ver, to)}
                    </div>
                })}
                <div class="note">{head}</div>
                {(!notes.is_empty()).then(|| view! { <div class="notes txt note">{notes}</div> })}
                <div style="display:flex;gap:8px;align-items:center">
                    <span class="note" style="flex:1">
                        {if has_asset {
                            trf!(
                                "Lädt den Installer von github.com/{}, prüft die Signatur und installiert Deck Studio {}. Das D200 ist dabei ein paar Sekunden getrennt, deine Daten bleiben unberührt.",
                                s(app, "repo"),
                                to
                            )
                            .into_any()
                        } else {
                            view! { <span class="warn">{trf!("Dem Release {} fehlt der Installer.", to)}</span> }.into_any()
                        }}
                    </span>
                    <ConfirmButton
                        label=btn_label
                        confirm=tr("Installieren & neu starten?")
                        class="primary"
                        disabled=Signal::derive(move || a_busy || !has_asset)
                        armed=arm_app
                        on=move || run("/api/updates/app")
                    />
                </div>
            }
                .into_any()
        } else {
            view! {
                <div class="note" class:ok2=has_release>
                    {if has_release { trf!("Deck Studio {} ist die neueste Version.", ver) } else { tr("Konnte nicht prüfen (siehe oben).").into() }}
                </div>
            }
                .into_any()
        };
        let job = (!aj.is_null()).then(|| {
            let (done, total) = (aj["done"].as_f64().unwrap_or(0.0), aj["total"].as_f64().unwrap_or(0.0));
            let line = match aj_state.as_str() {
                "error" => view! { <span class="warn">{s(aj, "error").to_string()}</span> }.into_any(),
                "restarting" => view! {
                    <i class="fa-solid fa-circle-notch spin"></i>
                    "\u{a0}" {tr("Deck Studio startet neu, die Seite lädt danach von selbst …")}
                }
                .into_any(),
                "installing" => trf!("Installiere {} …", s(aj, "to")).into_any(),
                _ => format!("{}{}", kb(done), if total > 0.0 { format!(" / {}", kb(total)) } else { String::new() })
                    .into_any(),
            };
            view! {
                {(aj_state == "loading").then(|| view! { <div class="bar2"><i style=pct(done, total)></i></div> })}
                <div class="note" style="margin-top:4px">{line}</div>
            }
        });
        let channel = view! {
            <div class="row2" style="margin-top:8px">
                <div style="flex:1;min-width:0">
                    <b>{tr("Experimentelle Versionen")}</b>
                    <div class="note">
                        {tr("Neue Funktionen früher testen. Diese Versionen können Fehler haben. Aus: nur stabile Versionen.")}
                    </div>
                </div>
                <Switch
                    on=Signal::derive(move || experimental)
                    disabled=Signal::derive(move || a_busy || switching.get())
                    title=tr("Experimentelle Versionen")
                    toggle=set_channel
                />
            </div>
        };
        let backup = s(app, "backup").to_string();
        let rollback = (!backup.is_empty() && !a_busy).then(|| {
            view! {
                <div style="display:flex;gap:8px;align-items:center;margin-top:8px">
                    <span class="note" style="flex:1">
                        {trf!("Version {} ist gesichert. Läuft etwas nicht, geht es damit zurück.", backup)}
                    </span>
                    <ConfirmButton
                        label=trf!("Zurück zu {}", backup)
                        confirm=tr("Zurück & neu starten?")
                        icon="clock-rotate-left"
                        class=""
                        armed=arm_back
                        on=move || run("/api/updates/app/rollback")
                    />
                </div>
            }
        });
        // ---- plugins
        let n_plugins = plugins.len();
        let plugin_rows = if plugins.is_empty() {
            view! { <div class="note ok2">{tr("Alle installierten Plugins sind auf dem Stand des Marketplace.")}</div> }
                .into_any()
        } else {
            plugins
                .into_iter()
                .map(|p| {
                    let uuid = s(&p, "uuid").to_string();
                    let u2 = uuid.clone();
                    let busy = RwSignal::new(false);
                    view! {
                        <div class="row2">
                            {(!s(&p, "icon").is_empty()).then(|| view! { <img src=s(&p, "icon").to_string() referrerpolicy="no-referrer" /> })}
                            <div style="flex:1">
                                <div style="color:#fff">{s(&p, "name").to_string()}</div>
                                <div class="v">
                                    {[s(&p, "installed"), "?"].into_iter().find(|x| !x.is_empty()).unwrap_or("?").to_string()}
                                    " → "
                                    <b>{s(&p, "available").to_string()}</b>
                                    {p["builtin"].as_bool().unwrap_or(false).then_some(tr(" · ersetzt die Ulanzi-Studio-Kopie"))}
                                </div>
                            </div>
                            <button class="i" title="Details" on:click=move |_| st.info.set(Some(InfoWhat::Plugin(uuid.clone())))>
                                <i class="fa-solid fa-info"></i>
                            </button>
                            <button
                                disabled=move || busy.get()
                                on:click=move |_| {
                                    busy.set(true);
                                    update_plugins(json!([u2.clone()]));
                                }
                            >
                                {move || if busy.get() { view! { <i class="fa-solid fa-circle-notch spin"></i> {tr(" Lädt")} }.into_any() } else { tr("Aktualisieren").into_any() }}
                            </button>
                        </div>
                    }
                })
                .collect_view()
                .into_any()
        };
        let auto = v["auto_plugins"].as_bool().unwrap_or(false);
        // ---- Ulanzi Studio
        let dl_state = s(dl, "state").to_string();
        let studio_sec = if !st_avail.is_empty() {
            let title = de_ent(if s(studio, "title").is_empty() { "" } else { s(studio, "title") });
            let head = format!(
                "{}{}",
                if title.is_empty() { format!("Version {st_avail}") } else { title },
                studio["size"].as_f64().map(|b| format!(" · {}", mb(b))).unwrap_or_default()
            );
            let notes = de_ent(s(studio, "notes"));
            let label = match dl_state.as_str() {
                "loading" => tr("Lädt …"),
                "started" => tr("Installer erneut starten"),
                _ => tr("Herunterladen & installieren"),
            };
            let loading = dl_state == "loading";
            let progress = (!dl.is_null()).then(|| {
                let (done, total) = (dl["done"].as_f64().unwrap_or(0.0), dl["total"].as_f64().unwrap_or(0.0));
                let line = match dl_state.as_str() {
                    "loading" => {
                        format!("{}{}", mb(done), if total > 0.0 { format!(" / {}", mb(total)) } else { String::new() })
                            .into_any()
                    }
                    "error" => view! { <span class="warn">{s(dl, "error").to_string()}</span> }.into_any(),
                    _ => tr("Installer gestartet – bitte dort bestätigen.").into_any(),
                };
                view! {
                    <div class="bar2"><i style=pct(done, total)></i></div>
                    <div class="note" style="margin-top:4px">{line}</div>
                }
            });
            view! {
                <div class="note">{head}</div>
                {(!notes.is_empty()).then(|| view! { <div class="notes txt note">{notes}</div> })}
                <div style="display:flex;gap:8px;align-items:center">
                    <span class="note" style="flex:1">
                        {tr("Lädt den offiziellen Installer von cdn.ulanzistudio.com, prüft die MD5-Summe und startet ihn. Neue Versionen bringen auch neue D200-Firmware und Plugins mit.")}
                    </span>
                    <ConfirmButton
                        label=label
                        confirm=tr("Herunterladen & starten?")
                        class="primary"
                        disabled=Signal::derive(move || loading)
                        armed=arm_studio
                        on=move || run("/api/updates/studio")
                    />
                </div>
                {progress}
            }
                .into_any()
        } else {
            view! {
                <div class="note" class:ok2=!st_inst.is_empty()>
                    {if st_inst.is_empty() {
                        tr("Ulanzi Studio ist nicht installiert – es wird nur für Firmware-Updates gebraucht.").to_string()
                    } else {
                        trf!("Ulanzi Studio {} ist die neueste Version.", st_inst)
                    }}
                </div>
            }
            .into_any()
        };
        let needed = fw["needed"].as_bool().unwrap_or(false);
        let has_studio = !st_inst.is_empty();
        let bund_txt = format!(
            "({} / {})",
            [s(bund, "app"), "?"].into_iter().find(|x| !x.is_empty()).unwrap_or("?"),
            [s(bund, "system"), "?"].into_iter().find(|x| !x.is_empty()).unwrap_or("?")
        );
        let err = s(&v, "error").to_string();
        view! {
            <div class="hd">
                <div style="width:72px;height:72px;display:flex;align-items:center;justify-content:center;border:1px solid var(--line);font-size:26px">
                    <i class="fa-solid fa-rotate" class:spin=checking></i>
                </div>
                <div style="flex:1">
                    <div class="nm">"UPDATES"</div>
                    <div class="au">
                        {if checking { tr("Prüfe …").to_string() } else { trf!("Zuletzt geprüft: {}", date_time(checked)) }}
                        {tr(" · automatisch alle 6 Stunden")}
                    </div>
                </div>
                <button disabled=checking on:click=check_now>
                    <i class="fa-solid fa-arrows-rotate"></i>
                    "\u{a0}" {tr("Jetzt prüfen")}
                </button>
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| close()><i class="fa-solid fa-xmark"></i></button>
            </div>
            {(!err.is_empty()).then(|| view! {
                <div class="sec" style="padding-top:12px"><div class="note warn">{tr("Nicht alles erreichbar: ")} {err}</div></div>
            })}
            {facts}
            <div class="sec">
                <h4><span class="t">"Deck Studio"</span></h4>
                {app_sec}
                {job}
                {rollback}
                {channel}
            </div>
            <div class="sec">
                <h4><span class="t">"Plugins"</span></h4>
                {plugin_rows}
                <div style="display:flex;align-items:center;gap:10px;margin-top:8px">
                    <label style="margin:0;flex:1">
                        <input
                            type="checkbox"
                            prop:checked=auto
                            on:change=move |e| {
                                let on = event_target_checked(&e);
                                st.edit(|c| c["auto_update_plugins"] = json!(on));
                            }
                        />
                        " "
                        <span>{tr("Plugin-Updates automatisch installieren")}</span>
                    </label>
                    {(n_plugins > 1).then(|| view! {
                        <button class="primary" on:click=move |_| update_plugins(Value::Null)>{tr("Alle aktualisieren")}</button>
                    })}
                </div>
            </div>
            <div class="sec">
                <h4><span class="t">"Ulanzi Studio"</span></h4>
                {studio_sec}
            </div>
            <div class="sec">
                <h4><span class="t">{tr("D200-Firmware")}</span></h4>
                <div class="note">
                    {needed.then(|| view! { <span class="new">{tr("Für dein D200 gibt es neuere Firmware.")}</span> " " })}
                    {tr("Die Firmware spielt Ulanzi Studio selbst auf. Es bringt sie mit ")}
                    {bund_txt}
                    {tr(", prüft beim Verbinden die Version des Geräts und aktualisiert sie bei Bedarf. Deck Studio gibt das D200 frei, solange Ulanzi Studio läuft, und übernimmt es danach wieder. Ziehe das Gerät während des Updates nicht ab.")}
                </div>
                <div style="display:flex;justify-content:flex-end;margin-top:8px">
                    <ConfirmButton
                        label=tr("Firmware über Ulanzi Studio prüfen")
                        confirm=tr("Ulanzi Studio starten? Gibt das D200 frei")
                        icon="microchip"
                        class=""
                        disabled=Signal::derive(move || !has_studio)
                        armed=arm_fw
                        on=move || {
                            spawn_local(async move {
                                match api::post("/api/updates/firmware", &json!({})).await {
                                    Ok(r) if r["error"].is_string() => st.toast(s(&r, "error"), true, None),
                                    Err(e) => st.toast(&e, true, None),
                                    Ok(_) => st.log(tr("Ulanzi Studio gestartet (Firmware-Prüfung)"), false, true, None),
                                }
                            });
                        }
                    />
                </div>
            </div>
        }
            .into_any()
    };
    view! {
        <Modal class="info upd" on_close=close>
            {body}
        </Modal>
    }
}
