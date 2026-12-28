//! Deck Studio UI in Leptos (Phase 4 of docs/RUST_PLAN.md), the look of the former studio.html; talks to
//! deckd over its HTTP API. The wallpaper generator draws with the wallpaper-render
//! crate (Phase 5).

mod api;
mod deck;
mod experiments;
mod faces;
mod frame;
mod games;
mod generator;
mod gpu;
mod market;
mod model;
mod panel;
mod rail;
mod select;
mod steps;
mod store;
mod tour;
mod uistate;
mod updates;
mod wallpaper;

use leptos::ev;
use leptos::prelude::*;

use crate::store::{Over, Store};

#[component]
fn App() -> impl IntoView {
    let st = Store::new();
    provide_context(st);
    st.start();
    provide_context(generator::Gen::new());
    provide_context(tour::Tour::new());
    // the boot animation of the CSS runs once
    set_timeout(
        || {
            if let Some(b) = document().body() {
                let _ = b.class_list().remove_1("boot");
            }
        },
        std::time::Duration::from_millis(1200),
    );
    Effect::new(move |_| {
        let fly = st.over.get().is_fly();
        if let Some(b) = document().body() {
            let _ = b.class_list().toggle_with_force("flyopen", fly);
        }
    });
    // a click outside closes the flyout
    let _ = window_event_listener(ev::mousedown, move |e| {
        if st.over.get_untracked().is_fly() && !market::inside(&e, ".fly") && !market::inside(&e, "#rail") {
            st.over.set(Over::None);
        }
    });
    let _ = window_event_listener(ev::keydown, move |e| {
        if e.key() != "Escape" {
            return;
        }
        if st.over.get_untracked().is_fly() {
            st.over.set(Over::None);
        } else if st.info.get_untracked().is_some() {
            st.info.set(None);
        } else if st.over.get_untracked() != Over::None {
            st.over.set(Over::None);
        } else {
            return;
        }
        // used up: the tour (tour.rs) stays open
        e.prevent_default();
    });
    let over = move || st.over.get();
    view! {
        {frame::in_app().then(|| view! { <frame::TitleBar /> })}
        <rail::Rail />
        <div id="main">
            <Show when=move || st.ready.get() fallback=|| view! { <div id="stage"><p class="hint">{i18n::tr("Verbinde mit deckd …")}</p></div> }>
                <deck::TopBar />
                <deck::Deck />
                <deck::Strip />
            </Show>
        </div>
        <generator::GenView />
        <Show when=move || st.ready.get()>
            <panel::Panel />
        </Show>
        <Show when=move || over() == Over::Market>
            <market::Market />
        </Show>
        <Show when=move || over() == Over::Packs>
            <market::Packs />
        </Show>
        <Show when=move || over() == Over::Upd>
            <updates::Updates />
        </Show>
        <Show when=move || over() == Over::Exp>
            <experiments::Experiments />
        </Show>
        {move || st.info.get().map(|w| view! { <market::Info what=w /> })}
        <tour::TourHost />
    }
}

fn main() {
    console_error_panic_hook_lite();
    // deckd writes the language into <html lang> when it serves the page
    if let Some(l) =
        document().document_element().and_then(|e| e.get_attribute("lang")).and_then(|l| i18n::Lang::from_code(&l))
    {
        i18n::set(l);
    }
    // in the app window (no system frame) the page draws title bar and border, see frame.rs
    if frame::in_app()
        && let Some(b) = document().body()
    {
        let _ = b.class_list().add_1("shell");
    }
    // the stored UI state first: the generator and the tour read it while they start (not leptos' spawn_local:
    // its executor is set up by the mount)
    wasm_bindgen_futures::spawn_local(async {
        uistate::load().await;
        leptos::mount::mount_to_body(App);
    });
}

/// Panics go to the browser console (without pulling in another crate).
fn console_error_panic_hook_lite() {
    std::panic::set_hook(Box::new(|info| {
        web_sys_console_error(&info.to_string());
    }));
}

fn web_sys_console_error(msg: &str) {
    let f = js_sys::Function::new_with_args("m", "console.error(m)");
    let _ = f.call1(&wasm_bindgen::JsValue::NULL, &msg.into());
}
