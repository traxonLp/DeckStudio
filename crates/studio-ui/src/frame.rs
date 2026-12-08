//! Title bar and border of the app window. DeckStudio.exe opens a window without a system frame
//! (crates/studio/src/main.rs) and sets `window.deckFrame`; in a browser the page has no title bar.
//! The buttons call the window commands that crates/studio/capabilities/window.json allows.

use i18n::tr;
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::time::Duration;
use wasm_bindgen::JsCast;

use crate::model;
use crate::store::use_store;

/// Is the page shown in the app window?
pub fn in_app() -> bool {
    js_sys::Reflect::get(&window(), &"deckFrame".into()).is_ok_and(|v| v.is_truthy())
}

/// Runs a Tauri window command (`plugin:window|<cmd>`) and returns its result.
async fn window_cmd(cmd: &str) -> Option<wasm_bindgen::JsValue> {
    let ipc = js_sys::Reflect::get(&window(), &"__TAURI_INTERNALS__".into()).ok()?;
    let invoke: js_sys::Function = js_sys::Reflect::get(&ipc, &"invoke".into()).ok()?.dyn_into().ok()?;
    let promise: js_sys::Promise = invoke.call1(&ipc, &format!("plugin:window|{cmd}").into()).ok()?.dyn_into().ok()?;
    wasm_bindgen_futures::JsFuture::from(promise).await.ok()
}

fn run(cmd: &'static str) {
    spawn_local(async move {
        window_cmd(cmd).await;
    });
}

fn body_class(name: &str, on: bool) {
    if let Some(b) = document().body() {
        let _ = b.class_list().toggle_with_force(name, on);
    }
}

#[component]
pub fn TitleBar() -> impl IntoView {
    let st = use_store();
    let max = RwSignal::new(false);
    // maximized: square window without border (main.rs drops the cut corner)
    let check_max = move || {
        spawn_local(async move {
            let m = window_cmd("is_maximized").await.and_then(|v| v.as_bool()).unwrap_or(false);
            max.set(m);
            body_class("maxed", m);
        })
    };
    check_max();
    let _ = window_event_listener(ev::resize, move |_| check_max());
    // inactive window: dimmer title bar and border; focus in an iframe of the page still counts as active
    let check_focus = || set_timeout(|| body_class("blurred", !document().has_focus().unwrap_or(true)), Duration::ZERO);
    check_focus();
    let _ = window_event_listener(ev::focus, move |_| check_focus());
    let _ = window_event_listener(ev::blur, move |_| check_focus());

    let crumb = move || {
        let (p, pg) = (st.profile.get(), st.page.get());
        st.cfg
            .with(|c| {
                if c.is_null() || p.is_empty() {
                    return String::new();
                }
                let name = model::s(&c["profiles"][&p], "name").trim().to_string();
                let page = if model::profile_pages(c, &p).contains(&pg) {
                    model::page_label(c, &pg, 0, false)
                } else {
                    model::folder_name(c, &pg, false)
                };
                if name.is_empty() { page } else { format!("{name} › {page}") }
            })
            .to_uppercase()
    };
    let connected = move || st.conn.with(|c| c.connected);
    view! {
        <header id="titlebar" data-tauri-drag-region="deep">
            <div class="tb-mid">
                <span class="tb-name">"DECK STUDIO"</span>
                <span class="barcode"></span>
                <span class="tb-crumb">{crumb}</span>
                <span class="tb-rule"></span>
                <span class="pill" class:bad=move || !connected()>
                    {move || if connected() { tr("D200 · verbunden") } else { tr("D200 · getrennt") }}
                </span>
            </div>
            <div class="tb-ctl">
                <button class="wc" title=tr("Minimieren") aria-label=tr("Minimieren") on:click=|_| run("minimize")>
                    <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M0 5.5H10"/></svg>
                </button>
                <button
                    class="wc"
                    title=move || if max.get() { tr("Wiederherstellen") } else { tr("Maximieren") }
                    aria-label=move || if max.get() { tr("Wiederherstellen") } else { tr("Maximieren") }
                    on:click=|_| run("toggle_maximize")
                >
                    <svg viewBox="0 0 10 10" aria-hidden="true">
                        <path d=move || if max.get() { "M.5 2.5H7.5V9.5H.5Z M2.5 2.5V.5H9.5V7.5H7.5" } else { "M.5 .5H9.5V9.5H.5Z" }/>
                    </svg>
                </button>
                <button class="wc x" title=tr("Schließen") aria-label=tr("Schließen") on:click=|_| run("close")>
                    <svg viewBox="0 0 10 10" aria-hidden="true"><path d="M.5 .5L9.5 9.5M9.5 .5L.5 9.5"/></svg>
                </button>
            </div>
        </header>
        <span class="tick l"></span>
        <span class="tick r"></span>
    }
}
