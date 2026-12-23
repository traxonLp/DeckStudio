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

/// Right end of a row with nothing to do. `ok`: the check went through.
fn status(ok: bool) -> impl IntoView {
    if ok {
        view! { <span class="st"><i class="fa-solid fa-check"></i> {tr("Aktuell")}</span> }.into_any()
    } else {
        view! { <span class="st">{tr("Nicht geprüft")}</span> }.into_any()
    }
}

/// Link that unfolds the details of a row.
fn more(open: RwSignal<bool>, label: &'static str) -> impl IntoView {
    view! {
        <button class="lnk" aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|o| *o = !*o)>
            {label}
        </button>
    }
}

/// GitHub release notes: headings, paragraphs and list items, without the Markdown marks.
fn notes_view(md: &str) -> impl IntoView {
    md.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|l| {
            let text = l.trim_start_matches(['#', '-', '*', ' ']).replace("**", "").replace('`', "");
            if l.starts_with('#') { view! { <h5>{text}</h5> }.into_any() } else { view! { <p>{text}</p> }.into_any() }
        })
        .collect_view()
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
    // so does what is unfolded, and whether plugins are being updated
    let (open_app, open_plugins, open_studio) = (RwSignal::new(false), RwSignal::new(false), RwSignal::new(false));
    let plugins_busy = RwSignal::new(false);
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
        plugins_busy.set(true);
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
            plugins_busy.try_set(false);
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
                <div class="u-hd">
                    <div class="nm grow">"Updates"</div>
                    <button class="icon" aria-label=tr("Schließen") on:click=move |_| close()><i class="fa-solid fa-xmark"></i></button>
                </div>
                {spinner(tr("Prüfe Deck Studio, Plugins, Ulanzi Studio und D200-Firmware …"))}
            }
            .into_any();
        }
        let (app, studio, fw, dl) = (&v["app"], &v["studio"], &v["firmware"], &v["download"]);
        let checking = v["checking"].as_bool().unwrap_or(false);
        let checked = v["checked"].as_f64().unwrap_or(0.0);
        let err = s(&v, "error").to_string();
        // deckd reports what it could not check as "<part>: <error>; …"
        let ok = |part: &str| status(!err.contains(&format!("{part}: ")));

        // ---- Deck Studio
        let ar = &app["release"];
        let ver = s(app, "current").to_string();
        let new_ver = s(ar, "version").to_string();
        let available = app["available"].as_bool().unwrap_or(false);
        // an experimental build on the stable channel: the stable release is older, going there is an own step
        let switch = app["switch"].as_bool().unwrap_or(false);
        let has_asset = !ar["asset"].is_null();
        let notes = s(ar, "notes").to_string();
        let app_row = view! {
            <div class="u-row" class:hot=available || switch>
                <i class="ic fa-solid fa-download"></i>
                <div>
                    <div class="n">"Deck Studio"</div>
                    <div class="v">
                        {if switch {
                            trf!("{} · aktuelle stabile Version: {}", ver, new_ver).into_any()
                        } else if available {
                            view! { {ver} " → " <b>{new_ver.clone()}</b> }.into_any()
                        } else {
                            ver.into_any()
                        }}
                        {(available && !notes.is_empty()).then(|| more(open_app, tr("Was ist neu?")))}
                    </div>
                    {((available || switch) && !has_asset).then(|| view! {
                        <div class="v warn">{trf!("Dem Release {} fehlt der Installer.", new_ver)}</div>
                    })}
                    {(s(&app["job"], "state") == "error").then(|| view! {
                        <div class="v warn">{s(&app["job"], "error").to_string()}</div>
                    })}
                </div>
                {if available || switch {
                    view! {
                        <ConfirmButton
                            label=if switch { tr("Zu Stable wechseln") } else { tr("Aktualisieren") }
                            confirm=tr("Installieren & neu starten?")
                            class="primary"
                            disabled=Signal::derive(move || !has_asset)
                            armed=arm_app
                            on=move || run("/api/updates/app")
                        />
                    }
                    .into_any()
                } else {
                    status(!ar.is_null() && !err.contains("Deck Studio: ")).into_any()
                }}
                {available.then(|| view! {
                    <div class="u-more" class:hidden=move || !open_app.get()>{notes_view(&notes)}</div>
                })}
            </div>
        };

        // ---- plugins
        let plugins = v["plugins"].as_array().cloned().unwrap_or_default();
        let n_plugins = plugins.len();
        let plugin_list = plugins
            .into_iter()
            .map(|p| {
                let uuid = s(&p, "uuid").to_string();
                let one = uuid.clone();
                view! {
                    <div class="pl">
                        <span class="grow">
                            {s(&p, "name").to_string()}
                            <span class="v">
                                {format!(
                                    " {} → {}{}",
                                    [s(&p, "installed"), "?"].into_iter().find(|x| !x.is_empty()).unwrap_or("?"),
                                    s(&p, "available"),
                                    if p["builtin"] == true { tr(" · ersetzt die Ulanzi-Studio-Kopie") } else { "" },
                                )}
                            </span>
                        </span>
                        <button class="lnk" on:click=move |_| st.info.set(Some(InfoWhat::Plugin(uuid.clone())))>"Details"</button>
                        {(n_plugins > 1).then(|| view! {
                            <button
                                class="lnk"
                                disabled=move || plugins_busy.get()
                                on:click=move |_| update_plugins(json!([one.clone()]))
                            >
                                {tr("Aktualisieren")}
                            </button>
                        })}
                    </div>
                }
            })
            .collect_view();
        let plugin_row = view! {
            <div class="u-row" class:hot=n_plugins != 0>
                <i class="ic fa-solid fa-puzzle-piece"></i>
                <div>
                    <div class="n">"Plugins"</div>
                    <div class="v">
                        {move || match n_plugins {
                            0 => trf!("{} installiert", st.plugins.with(|p| p["plugins"].as_array().map_or(0, Vec::len))),
                            1 => tr("1 Update").to_string(),
                            n => trf!("{} Updates", n),
                        }}
                        {(n_plugins != 0).then(|| more(open_plugins, tr("Anzeigen")))}
                    </div>
                </div>
                {if n_plugins == 0 {
                    ok("Marketplace").into_any()
                } else {
                    view! {
                        <button disabled=move || plugins_busy.get() on:click=move |_| update_plugins(Value::Null)>
                            {move || plugins_busy.get().then(|| view! { <i class="fa-solid fa-circle-notch spin"></i> })}
                            {tr("Aktualisieren")}
                        </button>
                    }
                    .into_any()
                }}
                {(n_plugins != 0).then(|| view! {
                    <div class="u-more" class:hidden=move || !open_plugins.get()>{plugin_list}</div>
                })}
            </div>
        };

        // ---- Ulanzi Studio
        let st_inst = s(studio, "installed").to_string();
        let st_avail = s(studio, "available").to_string();
        let has_studio = !st_inst.is_empty();
        let st_notes = de_ent(s(studio, "notes"));
        let dl_state = s(dl, "state").to_string();
        let loading = dl_state == "loading";
        let progress = (!dl.is_null()).then(|| {
            let (done, total) = (dl["done"].as_f64().unwrap_or(0.0), dl["total"].as_f64().unwrap_or(0.0));
            match dl_state.as_str() {
                "loading" => view! {
                    <div class="u-sub">
                        <div class="bar2"><i style=pct(done, total)></i></div>
                        {if total > 0.0 { format!("{} / {}", mb(done), mb(total)) } else { mb(done) }}
                    </div>
                }
                .into_any(),
                "error" => view! { <div class="u-sub warn">{s(dl, "error").to_string()}</div> }.into_any(),
                _ => view! { <div class="u-sub">{tr("Installer gestartet – bitte dort bestätigen.")}</div> }.into_any(),
            }
        });
        let studio_row = view! {
            <div class="u-row" class:hot=!st_avail.is_empty()>
                <i class="ic fa-solid fa-desktop"></i>
                <div>
                    <div class="n">"Ulanzi Studio"</div>
                    <div class="v">
                        {if !has_studio {
                            tr("Nicht installiert, nur für Firmware-Updates nötig").into_any()
                        } else if st_avail.is_empty() {
                            st_inst.into_any()
                        } else {
                            view! { {st_inst} " → " <b>{st_avail.clone()}</b> }.into_any()
                        }}
                        {(!st_avail.is_empty() && !st_notes.is_empty()).then(|| more(open_studio, tr("Was ist neu?")))}
                    </div>
                </div>
                {if !st_avail.is_empty() {
                    view! {
                        <ConfirmButton
                            label=match dl_state.as_str() {
                                "loading" => tr("Lädt …"),
                                "started" => tr("Installer erneut starten"),
                                _ => tr("Aktualisieren"),
                            }
                            confirm=tr("Herunterladen & starten?")
                            class=""
                            disabled=Signal::derive(move || loading)
                            armed=arm_studio
                            on=move || run("/api/updates/studio")
                        />
                    }
                    .into_any()
                } else if has_studio {
                    ok("Ulanzi Studio").into_any()
                } else {
                    ().into_any()
                }}
                {progress}
                {(!st_avail.is_empty()).then(|| view! {
                    <div class="u-more txt" class:hidden=move || !open_studio.get()>{st_notes}</div>
                })}
            </div>
        };

        // ---- D200 firmware (only Ulanzi Studio writes it)
        let needed = fw["needed"].as_bool().unwrap_or(false);
        let dev_ver = s(&fw["device"], "version").to_string();
        let bundled = s(&fw["bundled"], "app").to_string();
        let fw_new =
            [s(&fw["online"], "version"), &bundled].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string();
        let fw_known = !dev_ver.is_empty();
        let check_fw = move || {
            spawn_local(async move {
                match api::post("/api/updates/firmware", &json!({})).await {
                    Ok(r) if r["error"].is_string() => st.toast(s(&r, "error"), true, None),
                    Err(e) => st.toast(&e, true, None),
                    Ok(_) => st.log(tr("Ulanzi Studio gestartet (Firmware-Prüfung)"), false, true, None),
                }
            });
        };
        let fw_button = move |label: &'static str, class: &'static str| {
            view! {
                <ConfirmButton
                    label=label
                    confirm=tr("Ulanzi Studio starten?")
                    class=class
                    disabled=Signal::derive(move || !has_studio)
                    armed=arm_fw
                    on=check_fw
                />
            }
        };
        let fw_row = view! {
            <div class="u-row" class:hot=needed>
                <i class="ic fa-solid fa-microchip"></i>
                <div>
                    <div class="n">{tr("D200-Firmware")}</div>
                    <div class="v">
                        {match (fw_known, needed) {
                            (true, true) => view! { {dev_ver} " → " <b>{fw_new}</b> }.into_any(),
                            (true, false) => dev_ver.into_any(),
                            (false, true) => view! { {tr("Neu:")} " " <b>{fw_new}</b> }.into_any(),
                            (false, false) => tr("Das Gerät meldet keine Version").into_any(),
                        }}
                        {(!needed && has_studio).then(|| fw_button(tr("Über Ulanzi Studio prüfen"), "lnk"))}
                    </div>
                </div>
                {if needed {
                    fw_button(tr("Aktualisieren"), "").into_any()
                } else if fw_known {
                    ok("Firmware").into_any()
                } else {
                    ().into_any()
                }}
                <div class="u-sub" class:hidden=move || !(needed || arm_fw.get())>
                    {tr("Ulanzi Studio spielt die Firmware auf. Deck Studio gibt das D200 solange frei. Ziehe das Gerät dabei nicht ab.")}
                </div>
            </div>
        };

        let experimental = app["experimental"].as_bool().unwrap_or(false);
        let backup = s(app, "backup").to_string();
        let title = match v["count"].as_u64().unwrap_or(0) {
            0 if err.is_empty() && !switch => tr("Alles aktuell").to_string(),
            0 => "Updates".to_string(),
            1 => tr("1 Update").to_string(),
            n => trf!("{} Updates", n),
        };
        view! {
            <div class="u-hd">
                <div class="grow">
                    <div class="nm">{title}</div>
                    <div class="au">
                        {if checking { tr("Prüfe …").to_string() } else { trf!("Zuletzt geprüft: {}", date_time(checked)) }}
                    </div>
                </div>
                <button disabled=checking title=tr("Prüft auch von selbst alle 6 Stunden") on:click=check_now>
                    <i class="fa-solid fa-arrows-rotate" class:spin=checking></i>
                    {tr("Jetzt prüfen")}
                </button>
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| close()><i class="fa-solid fa-xmark"></i></button>
            </div>
            {(!err.is_empty()).then(|| view! { <div class="u-err warn">{tr("Nicht alles erreichbar: ")} {err.clone()}</div> })}
            <div class="u-list">{app_row} {plugin_row} {studio_row} {fw_row}</div>
            <div class="u-set">
                <div class="s">
                    <span>{tr("Plugins automatisch aktualisieren")}</span>
                    <Switch
                        on=Signal::derive(move || st.cfg.with(|c| c["auto_update_plugins"] != false))
                        disabled=Signal::derive(|| false)
                        title=tr("Plugins automatisch aktualisieren")
                        toggle=move |on: bool| st.edit(|c| c["auto_update_plugins"] = json!(on))
                    />
                </div>
                <div class="s">
                    <span>
                        {tr("Experimentelle Versionen")}
                        <small>{tr("neue Funktionen früher, mit möglichen Fehlern")}</small>
                    </span>
                    <Switch
                        on=Signal::derive(move || experimental)
                        disabled=Signal::derive(move || switching.get())
                        title=tr("Experimentelle Versionen")
                        toggle=set_channel
                    />
                </div>
            </div>
            {(!backup.is_empty()).then(|| view! {
                <div class="u-ft">
                    <span>{tr("Läuft etwas nicht?")}</span>
                    <ConfirmButton
                        label=trf!("Zurück zu {}", backup)
                        confirm=tr("Zurück & neu starten?")
                        class="lnk"
                        armed=arm_back
                        on=move || run("/api/updates/app/rollback")
                    />
                </div>
            })}
        }
        .into_any()
    };
    view! {
        <Modal class="info upd" on_close=close>
            {body}
        </Modal>
    }
}
