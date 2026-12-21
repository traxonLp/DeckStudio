//! Which graphics card the GPU load is measured on (crates/deckd/src/sensors.rs). Only a question on computers with
//! more than one, typically integrated graphics beside a dedicated card.

use i18n::{tr, trf};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;
use crate::model::s;
use crate::select::Select;
use crate::store::Store;

/// (id, name), first the automatic choice (id ""). Empty with fewer than two cards.
fn options(r: &Value) -> Vec<(String, String)> {
    let list: Vec<&Value> = r["gpus"].as_array().into_iter().flatten().collect();
    if list.len() < 2 {
        return Vec::new();
    }
    let auto = list.iter().find(|g| g["id"] == r["auto"]).map_or("", |g| s(g, "name"));
    let mut out = vec![(String::new(), trf!("Automatisch ({})", auto))];
    out.extend(list.iter().map(|g| {
        let name = s(g, "name").to_string();
        let name = if g["integrated"] == true { trf!("{} (integriert)", name) } else { name };
        (s(g, "id").to_string(), name)
    }));
    out
}

/// The selection, or nothing with a single card. The choice holds for the whole app (`gpu` in the config).
pub fn select(st: Store) -> impl IntoView {
    let opts = RwSignal::new(Vec::<(String, String)>::new());
    spawn_local(async move {
        if let Ok(r) = api::get("/api/gpus").await {
            opts.try_set(options(&r));
        }
    });
    move || {
        let list = opts.get();
        (!list.is_empty()).then(|| {
            let cur = st.cfg.with(|c| s(c, "gpu").to_string());
            // a card that is no longer there: deckd uses the automatic choice, show that
            let cur = if list.iter().any(|(id, _)| *id == cur) { cur } else { String::new() };
            view! {
                <label>
                    <span>{tr("Grafikkarte")}</span>
                    <Select
                        value=cur
                        options=list
                        on_change=move |id: String| {
                            st.edit(|c| {
                                if !id.is_empty() {
                                    c["gpu"] = json!(id);
                                } else if let Some(o) = c.as_object_mut() {
                                    o.remove("gpu");
                                }
                            });
                        }
                    />
                </label>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_only_with_two_cards() {
        let igpu = json!({"id": "a", "name": "Radeon Graphics", "integrated": true});
        let card = json!({"id": "b", "name": "RX 9070 XT", "integrated": false});
        assert!(options(&json!({"gpus": [card], "auto": "b"})).is_empty());
        assert!(options(&json!({})).is_empty());
        let o = options(&json!({"gpus": [igpu, card], "auto": "b"}));
        assert_eq!(o.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["", "a", "b"]);
        assert!(o[0].1.contains("RX 9070 XT") && o[1].1.len() > "Radeon Graphics".len() && o[2].1 == "RX 9070 XT");
    }
}
