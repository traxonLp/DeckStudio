//! Experiments: settings that are still being tried out, all off by default. Kept in the config under `experiments`.
//! Only experimental versions (`2.8.0-experimental.1`) have the tab. What has proved itself gets a normal place.

use i18n::tr;
use leptos::prelude::*;

use crate::market::Modal;
use crate::store::{Over, use_store};

/// Is this an experimental version?
pub const SHOWN: bool = !env!("CARGO_PKG_VERSION_PRE").is_empty();

#[component]
pub fn Experiments() -> impl IntoView {
    let st = use_store();
    let close = move || st.over.set(Over::None);
    view! {
        <Modal class="info upd" on_close=close>
            <div class="hd">
                <div style="flex:1;min-width:0">
                    <div class="nm">{tr("Experimente")}</div>
                    <div class="au">{tr("Noch in Erprobung, jederzeit wieder abschaltbar")}</div>
                </div>
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| close()><i class="fa-solid fa-xmark"></i></button>
            </div>
            // one `.row2` with a Switch per experiment
            <div class="sec" style="padding-top:12px">
                <div class="note">{tr("Zurzeit gibt es keine Experimente.")}</div>
            </div>
        </Modal>
    }
}
