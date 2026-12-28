//! Left rail and its flyouts: import, protocol (app messages and the D200's USB traffic), about.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use gloo_timers::future::TimeoutFuture;
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use i18n::{Lang, tr, trf};

use crate::api;
use crate::model::s;
use crate::select::Switch;
use crate::store::{Over, Store, use_store};
use crate::wallpaper;

fn svg(paths: &'static str) -> impl IntoView {
    view! { <svg viewBox="0 0 18 18" aria-hidden="true" fill="none" stroke="currentColor" stroke-width="1.4" inner_html=paths></svg> }
}

/// Open a flyout, or close it when it is open. The import menu sits next to its rail button, the others
/// where the CSS puts them.
fn toggle_fly(st: Store, which: Over, e: &ev::MouseEvent) {
    if st.over.get_untracked() == which {
        st.over.set(Over::None);
        return;
    }
    if which == Over::Import
        && let Some(el) = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok())
    {
        let h = window().inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(800.0);
        st.fly_top.set(el.get_bounding_client_rect().top().min(h - 260.0));
    }
    st.info.set(None);
    st.over.set(which);
}

pub fn click_input(id: &str) {
    if let Some(i) = document().get_element_by_id(id).and_then(|e| e.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        i.click();
    }
}

fn input_file(e: &ev::Event) -> Option<web_sys::File> {
    let inp: web_sys::HtmlInputElement = event_target(e);
    let f = inp.files().and_then(|f| f.get(0));
    inp.set_value("");
    f
}

/// "Updates", with the number of open ones.
fn updates_label(st: Store) -> String {
    match st.upd_n.get() {
        0 => "Updates".to_string(),
        n => trf!("Updates · {} offen", n),
    }
}

#[component]
pub fn Rail() -> impl IntoView {
    let st = use_store();
    let over = move || st.over.get();
    let connected = move || st.conn.with(|c| c.connected);
    let unread = move || {
        let seen = st.log_seen.get();
        st.log.with(|l| l.iter().filter(|e| e.id > seen).count())
    };
    let about_tip = move || {
        let t = if connected() { tr("Über · verbunden") } else { tr("Über · getrennt") };
        if st.upd_n.get() == 0 { t.to_string() } else { format!("{t} · {}", updates_label(st)) }
    };
    let on_ulanzi_file = move |e: ev::Event| {
        let Some(f) = input_file(&e) else { return };
        spawn_local(async move {
            st.flush().await;
            match api::post_raw("/api/import/ulanzi", f).await {
                Ok(r) if r["error"].is_null() && r["name"].is_string() => {
                    // our own .deckprofile: say what it needs, then show it
                    st.log(&trf!("Profil „{}“ importiert", s(&r, "name")), false, true, None);
                    let missing: Vec<&str> =
                        r["missing_plugins"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                    if !missing.is_empty() {
                        st.log(&trf!("Fehlende Plugins (im Marketplace): {}", missing.join(", ")), true, true, None);
                    }
                    if let Some(n) = r["risky"].as_u64().filter(|n| *n > 0) {
                        st.log(
                            &trf!("{} Tasten starten Programme oder Befehle – bitte vor dem Drücken prüfen", n),
                            true,
                            true,
                            None,
                        );
                    }
                    st.reload().await;
                    if let Some(pid) = r["profiles"][0].as_str() {
                        st.goto(pid.to_string(), None);
                    }
                    return;
                }
                Ok(r) if r["error"].is_null() => {
                    let n = r["profiles"].as_array().map_or(0, Vec::len);
                    st.log(&trf!("Profil-Datei übernommen ({})", n), false, true, None);
                }
                Ok(r) => st.log(&trf!("Import fehlgeschlagen: {}", s(&r, "error")), true, true, None),
                Err(e) => st.log(&trf!("Import fehlgeschlagen: {}", e), true, true, None),
            }
            st.reload().await;
        });
    };
    let on_gen_file = move |e: ev::Event| {
        let Some(f) = input_file(&e) else { return };
        let fname = f.name();
        let base = fname.strip_suffix(".zip").or_else(|| fname.strip_suffix(".ZIP")).unwrap_or(&fname);
        let name = if base == "ulanzi-d200-keys" { String::new() } else { base.to_string() };
        spawn_local(async move {
            let w = wallpaper::save(st, Some(f.into()), &name, None, None).await;
            if let Some(e) = w["error"].as_str() {
                st.log(&trf!("Fehler: {}", e), true, true, None);
                return;
            }
            let page = st.page.get_untracked();
            wallpaper::apply(st, s(&w, "dir"), s(&w, "name"), &page).await;
        });
    };
    view! {
        <nav id="rail" aria-label=tr("Bereiche")>
            <img class="logo" src="/app/assets/logo.svg" alt="Deck Studio" title="Deck Studio" data-tauri-drag-region=""/>
            <button
                class="rb"
                class:on=move || over() == Over::None && !st.generator.get()
                aria-label="Deck"
                on:click=move |_| {
                    st.close_all();
                    st.generator.set(false);
                }
            >
                <span class="tip">"Deck"</span>
                {svg(r#"<rect x="2" y="4" width="4" height="4"/><rect x="7" y="4" width="4" height="4"/><rect x="12" y="4" width="4" height="4"/><rect x="2" y="10" width="4" height="4"/><rect x="7" y="10" width="9" height="4"/>"#)}
            </button>
            <button
                class="rb"
                class:on=move || over() == Over::Market
                id="rbMarket"
                aria-label="Marketplace"
                on:click=move |_| {
                    st.info.set(None);
                    st.over.set(Over::Market);
                }
            >
                <span class="tip">"Marketplace"</span>
                {svg(r#"<path d="M3 7h12l-1-3H4z"/><path d="M4 7v8h10V7"/><path d="M7 15v-4h4v4"/>"#)}
            </button>
            {crate::experiments::SHOWN.then(|| view! {
            <button
                class="rb"
                class:on=move || over() == Over::Exp
                id="rbExp"
                aria-label=tr("Experimente")
                on:click=move |_| {
                    st.info.set(None);
                    st.over.set(Over::Exp);
                }
            >
                <span class="tip">{tr("Experimente")}</span>
                {svg(r#"<path d="M6.5 3h5M7.5 3v5L3.5 15h11l-4-7V3"/><path d="M5.5 11.5h7"/>"#)}
            </button>
            })}
            <button id="rbImport" class="rb" class:on=move || over() == Over::Import aria-label=tr("Importieren") on:click=move |e| toggle_fly(st, Over::Import, &e)>
                <span class="tip">{tr("Importieren")}</span>
                {svg(r#"<path d="M9 3v8M5.5 7.5 9 11l3.5-3.5"/><path d="M3 12v3h12v-3"/>"#)}
            </button>
            <button
                class="rb"
                class:on=move || st.generator.get() && over() == Over::None
                id="rbGen"
                aria-label=tr("Wallpaper-Generator")
                on:click=move |_| {
                    st.close_all();
                    st.generator.set(true);
                }
            >
                <span class="tip">{tr("Wallpaper-Generator")}</span>
                {svg(r#"<path d="M3 15 12 6"/><path d="M12 2v3M10.5 3.5h3M15 7v2M14 8h2"/>"#)}
            </button>
            <span class="sp"></span>
            <button class="rb" class:on=move || over() == Over::Log aria-label=tr("Protokoll") on:click=move |e| toggle_fly(st, Over::Log, &e)>
                <span class="tip">{tr("Protokoll")}</span>
                {svg(r#"<path d="M3 5h12M3 9h12M3 13h8"/>"#)}
                <span class="cnt" class:hidden=move || unread() == 0>{move || unread().min(99)}</span>
            </button>
            <button id="rbAbout" class="rb" class:on=move || over() == Over::About aria-label=tr("Über Deck Studio") on:click=move |e| toggle_fly(st, Over::About, &e)>
                <span class="tip">{about_tip}</span>
                {svg(r#"<circle cx="9" cy="9" r="6.5"/><path d="M9 8v4.5M9 5.5v.5"/>"#)}
                <span class="dot" class:hidden=move || st.upd_n.get() == 0></span>
                <span id="connDot" class:off=move || !connected()></span>
            </button>
            // outside the flyouts: they close before the file dialog answers
            <input type="file" id="fileUlanzi" accept=".deckprofile,.ulanziDeckProfile,.zip" class="hidden" on:change=on_ulanzi_file />
            <input type="file" id="fileGen" accept=".zip" class="hidden" on:change=on_gen_file />
        </nav>
        <Show when=move || over() == Over::Import>
            <ImportFly />
        </Show>
        <Show when=move || over() == Over::Log>
            <LogFly />
        </Show>
        <Show when=move || over() == Over::About>
            <AboutFly />
        </Show>
    }
}

#[component]
fn ImportFly() -> impl IntoView {
    let st = use_store();
    let armed = RwSignal::new(false);
    let ulanzi = move |_| {
        if !armed.get_untracked() {
            armed.set(true);
            set_timeout(
                move || {
                    let _ = armed.try_set(false);
                },
                std::time::Duration::from_secs(4),
            );
            return;
        }
        st.over.set(Over::None);
        spawn_local(async move {
            st.flush().await;
            match api::post_raw("/api/import/ulanzi", "").await {
                Ok(r) if r["error"].is_null() => {
                    let n = r["profiles"].as_array().map_or(0, Vec::len);
                    st.log(&trf!("{} Profile übernommen", n), false, true, None);
                }
                Ok(r) => st.log(&trf!("Import fehlgeschlagen: {}", s(&r, "error")), true, true, None),
                Err(e) => st.log(&trf!("Import fehlgeschlagen: {}", e), true, true, None),
            }
            st.reload().await;
        });
    };
    view! {
        <div class="fly frame menu" id="flyImport" style=move || format!("top:{}px;bottom:auto", st.fly_top.get())>
            <button class="mi" class:arm=move || armed.get() on:click=ulanzi>
                <i class="fa-solid fa-file-import"></i>
                <span>
                    <b>{move || if armed.get() { tr("Nochmal klicken zum Übernehmen") } else { tr("Ulanzi-Profile") }}</b>
                    <small>
                        {move || {
                            if armed.get() {
                                tr("Gleichnamige Profile werden überschrieben")
                            } else {
                                tr("Alle Profile aus Ulanzi Studio übernehmen")
                            }
                        }}
                    </small>
                </span>
            </button>
            <button
                class="mi"
                on:click=move |_| {
                    st.over.set(Over::None);
                    click_input("fileUlanzi");
                }
            >
                <i class="fa-solid fa-box-archive"></i>
                <span><b>{tr("Profil-Datei")}</b><small>{tr(".deckprofile oder .ulanziDeckProfile importieren")}</small></span>
            </button>
            <button
                class="mi"
                on:click=move |_| {
                    st.over.set(Over::None);
                    click_input("fileGen");
                }
            >
                <i class="fa-solid fa-images"></i>
                <span><b>{tr("Generator-ZIP")}</b><small>{tr("Auf diese Seite legen und in der Wallpaper-Bibliothek speichern")}</small></span>
            </button>
        </div>
    }
}

fn dev_time(t: f64) -> String {
    let d = js_sys::Date::new(&(t * 1000.0).into());
    format!("{}.{:03}", String::from(d.to_locale_time_string(i18n::get().locale())), d.get_milliseconds())
}

fn dev_arrow(dir: &str) -> &'static str {
    match dir {
        "out" => "→",
        "in" => "←",
        _ => "!",
    }
}

#[component]
fn LogFly() -> impl IntoView {
    let st = use_store();
    let dev_tab = RwSignal::new(false);
    // everything shown counts as seen
    Effect::new(move |_| {
        let top = st.log.with(|l| l.first().map_or(0, |e| e.id));
        if st.log_seen.get_untracked() < top {
            st.log_seen.set(top);
        }
    });
    view! {
        <div class="fly frame" id="flyLog">
            <div class="fh">
                <b>{tr("Protokoll")}</b>
                <span class="barcode"></span>
                <span class="grow"></span>
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| st.over.set(Over::None)>
                    <i class="fa-solid fa-xmark"></i>
                </button>
            </div>
            <div class="tabs" id="logTabs">
                <button class="tab" class:on=move || !dev_tab.get() on:click=move |_| dev_tab.set(false)>{tr("Meldungen")}</button>
                <button class="tab" class:on=move || dev_tab.get() on:click=move |_| dev_tab.set(true)>{tr("Gerät (USB)")}</button>
            </div>
            <Show when=move || !dev_tab.get() fallback=|| view! { <DevLog /> }>
                <div id="lpApp">
                    <div id="appLog">
                        {move || {
                            let l = st.log.get();
                            if l.is_empty() {
                                return view! { <div style="border:none">{tr("Noch keine Meldungen.")}</div> }.into_any();
                            }
                            l.into_iter()
                                .map(|e| view! { <div><time>{e.at}</time><span class:err=e.err>{e.text}</span></div> })
                                .collect_view()
                                .into_any()
                        }}
                    </div>
                    <div class="ff">
                        <span class="lbl grow">{move || trf!("{} Einträge", st.log.with(Vec::len))}</span>
                        <button on:click=move |_| st.log.set(Vec::new())>{tr("Leeren")}</button>
                    </div>
                </div>
            </Show>
        </div>
    }
}

/// The D200's USB traffic (/api/devlog), live while shown. Newest first, like the messages.
#[component]
fn DevLog() -> impl IntoView {
    let rows: RwSignal<Vec<Value>> = RwSignal::new(Vec::new());
    let filter = RwSignal::new("all");
    let hide_ka = RwSignal::new(true);
    let copied = RwSignal::new(false);
    let list: NodeRef<leptos::html::Div> = NodeRef::new();
    let alive = Arc::new(AtomicBool::new(true));
    let shown = move |r: &Value| {
        let f = filter.get();
        let d = s(r, "dir");
        (f == "all" || d == f || (f == "in" && d == "warn")) && !(r["ka"].as_bool().unwrap_or(false) && hide_ka.get())
    };
    let to_top = move || {
        request_animation_frame(move || {
            if let Some(l) = list.get_untracked() {
                l.set_scroll_top(0);
            }
        })
    };
    {
        let alive = alive.clone();
        spawn_local(async move {
            let mut seq = 0u64;
            let mut first = true;
            while alive.load(Relaxed) {
                if let Ok(r) = api::get(&format!("/api/devlog?since={seq}")).await {
                    let new_seq = r["seq"].as_u64().unwrap_or(0);
                    if new_seq < seq {
                        rows.try_set(Vec::new()); // deckd restarted
                    }
                    let new = r["rows"].as_array().cloned().unwrap_or_default();
                    if !new.is_empty() || first {
                        // who scrolled down to read keeps the place, whatever comes in at the top
                        let read = list
                            .get_untracked()
                            .map(|l| (l.scroll_top(), l.scroll_height()))
                            .filter(|(top, _)| *top > 0);
                        rows.try_update(|v| {
                            v.extend(new);
                            let n = v.len();
                            if n > 600 {
                                v.drain(..n - 600);
                            }
                        });
                        if let Some((top, h)) = read {
                            request_animation_frame(move || {
                                if let Some(l) = list.get_untracked() {
                                    l.set_scroll_top(top + l.scroll_height() - h);
                                }
                            });
                        }
                    }
                    seq = new_seq;
                    first = false;
                }
                TimeoutFuture::new(400).await;
            }
        });
    }
    on_cleanup(move || alive.store(false, Relaxed));
    let text = move || {
        rows.with_untracked(|v| {
            v.iter()
                .rev()
                .filter(|r| shown(r))
                .map(|r| {
                    let arrow = match s(r, "dir") {
                        "out" => "->",
                        "in" => "<-",
                        _ => "!!",
                    };
                    let cmd = if s(r, "cmd").is_empty() { "      " } else { s(r, "cmd") };
                    format!("{} {arrow} {cmd} {}", dev_time(r["t"].as_f64().unwrap_or(0.0)), s(r, "text"))
                })
                .collect::<Vec<_>>()
                .join("\n")
        })
    };
    let copy = move |_| {
        let t = text();
        spawn_local(async move {
            let p = window().navigator().clipboard().write_text(&t);
            if wasm_bindgen_futures::JsFuture::from(p).await.is_ok() {
                copied.set(true);
                set_timeout(
                    move || {
                        let _ = copied.try_set(false);
                    },
                    std::time::Duration::from_millis(1400),
                );
            }
        });
    };
    let save = move |_| {
        let t = text() + "\n";
        let parts = js_sys::Array::of1(&t.into());
        let opts = web_sys::BlobPropertyBag::new();
        opts.set_type("text/plain");
        let Ok(blob) = web_sys::Blob::new_with_str_sequence_and_options(&parts, &opts) else { return };
        let Ok(url) = web_sys::Url::create_object_url_with_blob(&blob) else { return };
        if let Ok(a) =
            document().create_element("a").and_then(|a| a.dyn_into::<web_sys::HtmlAnchorElement>().map_err(Into::into))
        {
            let iso = String::from(js_sys::Date::new_0().to_iso_string());
            let stamp: String = iso.chars().take(19).map(|c| if c == ':' || c == 'T' { '-' } else { c }).collect();
            a.set_href(&url);
            a.set_download(&format!("d200-log-{stamp}.txt"));
            a.click();
        }
        set_timeout(
            move || {
                let _ = web_sys::Url::revoke_object_url(&url);
            },
            std::time::Duration::from_secs(1),
        );
    };
    let fbtn = move |f: &'static str, label: &'static str| {
        view! { <button class:sel=move || filter.get() == f on:click=move |_| { filter.set(f); to_top(); }>{label}</button> }
    };
    view! {
        <div class="apane" id="lpDev">
            <div class="lf">
                {fbtn("all", tr("Alle"))}
                {fbtn("out", tr("→ Gesendet"))}
                {fbtn("in", tr("← Empfangen"))}
                <label>
                    <input type="checkbox" prop:checked=move || hide_ka.get() on:change=move |e| hide_ka.set(event_target_checked(&e)) />
                    <span>{tr("Keep-alive aus")}</span>
                </label>
                <span class="livetag">"Live"</span>
            </div>
            <div id="devLog" node_ref=list>
                {move || {
                    let v: Vec<Value> = rows.with(|v| v.iter().rev().filter(|r| shown(r)).take(400).cloned().collect());
                    if v.is_empty() {
                        return view! { <div class="empty">{tr("Noch keine Nachrichten")}</div> }.into_any();
                    }
                    v.into_iter()
                        .map(|r| {
                            let dir = s(&r, "dir").to_string();
                            let t = s(&r, "text").to_string();
                            let title = t.clone();
                            view! {
                                <div class=format!("r {dir}") title=title>
                                    <time>{dev_time(r["t"].as_f64().unwrap_or(0.0))}</time>
                                    <span class="d">{dev_arrow(&dir)}</span>
                                    <span class="c">{s(&r, "cmd").to_string()}</span>
                                    <span class="x">{t}</span>
                                </div>
                            }
                        })
                        .collect_view()
                        .into_any()
                }}
            </div>
            <div class="row" style="margin-top:10px">
                <button on:click=copy>{move || if copied.get() { tr("Kopiert ✓") } else { tr("Kopieren") }}</button>
                <button on:click=save>{tr("Als Datei speichern")}</button>
                <button
                    class="danger"
                    on:click=move |_| {
                        api::post_bg("/api/devlog/clear", json!({}));
                        rows.set(Vec::new());
                    }
                >
                    {tr("Leeren")}
                </button>
            </div>
        </div>
    }
}

#[component]
fn AboutFly() -> impl IntoView {
    let st = use_store();
    let about: RwSignal<Value> = RwSignal::new(Value::Null);
    let fw: RwSignal<Value> = RwSignal::new(Value::Null);
    let alive = Arc::new(AtomicBool::new(true));
    {
        let alive = alive.clone();
        spawn_local(async move {
            while alive.load(Relaxed) {
                if let Ok(a) = api::get("/api/about").await {
                    about.try_set(a);
                }
                if let Ok(u) = api::get("/api/updates").await {
                    fw.try_set(u["firmware"].clone());
                }
                TimeoutFuture::new(2000).await;
            }
        });
    }
    on_cleanup(move || alive.store(false, Relaxed));
    let dev = move || {
        about.with(|a| {
            if a.is_null() {
                "–"
            } else if a["connected"].as_bool().unwrap_or(false) {
                tr("● D200 verbunden")
            } else if a["blocked"].as_bool().unwrap_or(false) {
                tr("○ von Ulanzi Studio belegt")
            } else {
                tr("○ nicht verbunden")
            }
        })
    };
    let firmware = move || {
        fw.with(|f| {
            let d = s(&f["device"], "version");
            let b = &f["bundled"];
            if !d.is_empty() {
                d.to_string()
            } else if !s(b, "app").is_empty() {
                trf!(
                    "App {} · System {} (laut Ulanzi Studio)",
                    s(b, "app"),
                    [s(b, "system"), "?"].into_iter().find(|x| !x.is_empty()).unwrap_or("?")
                )
            } else {
                tr("unbekannt").into()
            }
        })
    };
    let host = move || {
        st.plugins.with(|p| match p["port"].as_u64() {
            Some(port) => {
                let a = p["plugins"].as_array().cloned().unwrap_or_default();
                let on = a.iter().filter(|x| x["connected"].as_bool().unwrap_or(false)).count();
                trf!("ws://127.0.0.1:{} · {}/{} aktiv", port, on, a.len())
            }
            None => tr("nicht gestartet").into(),
        })
    };
    let or_dash = |v: &str| if v.is_empty() { "–".to_string() } else { v.to_string() };
    view! {
        <div class="fly frame" id="flyAbout">
            <div class="fh">
                <b>"Deck Studio"</b>
                <span class="barcode"></span>
                <span class="grow"></span>
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| st.over.set(Over::None)>
                    <i class="fa-solid fa-xmark"></i>
                </button>
                <span class="ver">{move || trf!("Version {} · lokal", about.with(|a| or_dash(s(a, "version"))))}</span>
            </div>
            <div class="apane" id="apInfo">
                <dl class="kv">
                    <dt>{tr("Gerät")}</dt>
                    <dd>{dev}</dd>
                    <dt>{tr("Seriennr.")}</dt>
                    <dd>{move || about.with(|a| or_dash(s(a, "serial")))}</dd>
                    <dt>"Firmware"</dt>
                    <dd>{firmware}</dd>
                    <dt>{tr("Plugin-Host")}</dt>
                    <dd>{host}</dd>
                    <dt>{tr("Daten")}</dt>
                    <dd style="color:var(--muted)">{move || about.with(|a| or_dash(s(a, "data")))}</dd>
                    <dt>{tr("Sprache")}</dt>
                    <dd><LangSwitch /></dd>
                    <dt>{tr("Autostart")}</dt>
                    <dd><AutostartSwitch about /></dd>
                    <dt>{tr("WebP-Bilder")}</dt>
                    <dd><WebpSwitch /></dd>
                </dl>
                <div class="row">
                    <button on:click=move |_| { let _ = window().open_with_url_and_target(manual(), "_blank"); }>{tr("Anleitung")}</button>
                    <button on:click=move |_| api::post_bg("/api/open-data", json!({}))>{tr("Datenordner")}</button>
                    <button class:primary=move || st.upd_n.get() != 0 on:click=move |_| st.over.set(Over::Upd)>{move || updates_label(st)}</button>
                    <button on:click=move |_| crate::tour::use_tour().start()>{tr("Tour starten")}</button>
                </div>
            </div>
        </div>
    }
}

/// The manual in the UI language (deckd serves both files from the repo root).
fn manual() -> &'static str {
    if i18n::get() == Lang::De { "/README_DECK.md" } else { "/README_DECK.en.md" }
}

/// Start Deck Studio with Windows (crates/deckd/src/autostart.rs). Shows what deckd reports; a click switches it.
#[component]
fn AutostartSwitch(about: RwSignal<Value>) -> impl IntoView {
    let st = use_store();
    let busy = RwSignal::new(false);
    let toggle = move |want: bool| {
        if busy.get_untracked() {
            return;
        }
        busy.set(true);
        spawn_local(async move {
            match api::post("/api/autostart", &json!({"on": want})).await {
                Ok(r) => about.update(|a| a["autostart"] = r["autostart"].clone()),
                Err(e) => st.toast(&trf!("Autostart: {}", e), true, None),
            }
            busy.try_set(false);
        });
    };
    view! {
        <Switch
            on=Signal::derive(move || about.with(|a| a["autostart"].as_bool().unwrap_or(false)))
            disabled=Signal::derive(move || busy.get() || about.with(Value::is_null))
            title=tr("Deck Studio mit Windows starten")
            toggle=toggle
        />
    }
}

/// Send key images to the deck as WebP: on unless turned off (deckd: `wire_image`).
#[component]
fn WebpSwitch() -> impl IntoView {
    let st = use_store();
    view! {
        <Switch
            on=Signal::derive(move || st.cfg.with(|c| c["experiments"]["webp"] != false))
            disabled=Signal::derive(|| false)
            title=tr("Tastenbilder als WebP senden: Seiten sind schneller auf dem Deck, bei kaum sichtbar geringerer Bildqualität. Gespeicherte Bilder bleiben unverändert.")
            toggle=move |on: bool| st.edit(|c| c["experiments"]["webp"] = json!(on))
        />
    }
}

/// Language of the app (chosen in the installer). deckd keeps it; the page reloads in the new language.
#[component]
fn LangSwitch() -> impl IntoView {
    let set = move |l: Lang| {
        if l == i18n::get() {
            return;
        }
        spawn_local(async move {
            if api::post("/api/language", &json!({"lang": l.code()})).await.is_ok() {
                let _ = window().location().reload();
            }
        });
    };
    view! {
        <span class="seg">
            {Lang::ALL
                .into_iter()
                .map(|l| view! { <button class:sel=move || i18n::get() == l on:click=move |_| set(l)>{l.name()}</button> })
                .collect_view()}
        </span>
    }
}
