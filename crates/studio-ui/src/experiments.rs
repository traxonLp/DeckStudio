//! Experiments: settings that are still being tried out, all off by default. Kept in the config under `experiments`.

use i18n::tr;
use leptos::prelude::*;
use serde_json::json;

use crate::market::Modal;
use crate::select::Switch;
use crate::store::{Over, use_store};

#[component]
pub fn Experiments() -> impl IntoView {
    let st = use_store();
    let close = move || st.over.set(Over::None);
    let webp = Signal::derive(move || st.cfg.with(|c| c["experiments"]["webp"] == true));
    view! {
        <Modal class="info upd" on_close=close>
            <div class="hd">
                <div style="flex:1;min-width:0">
                    <div class="nm">{tr("Experimente")}</div>
                    <div class="au">{tr("Noch in Erprobung, jederzeit wieder abschaltbar")}</div>
                </div>
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| close()><i class="fa-solid fa-xmark"></i></button>
            </div>
            <div class="sec" style="padding-top:12px">
                <h4><span class="t">{tr("Übertragung")}</span></h4>
                <div class="row2">
                    <div style="flex:1;min-width:0">
                        <b>{tr("Tastenbilder als WebP senden (Q90)")}</b>
                        <div class="note">
                            {tr("Seiten mit vielen Bildern sind schneller auf dem Deck, bei kaum sichtbar geringerer Bildqualität. Deine Bilder bleiben unverändert gespeichert, animierte Tasten sind nicht betroffen.")}
                        </div>
                    </div>
                    <Switch
                        on=webp
                        disabled=Signal::derive(|| false)
                        title=tr("Tastenbilder als WebP senden (Q90)")
                        toggle=move |on: bool| st.edit(|c| c["experiments"]["webp"] = json!(on))
                    />
                </div>
            </div>
        </Modal>
    }
}
