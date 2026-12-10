//! What the UI keeps between starts (generator design, tour seen), stored by deckd (`/api/ui-state`,
//! deckd/src/uistate.rs) instead of localStorage: the page's origin carries deckd's port, and on another port
//! (8200 taken) localStorage starts empty. Loaded once before the app mounts; what earlier versions kept in
//! localStorage is taken over.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use leptos::prelude::window;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;

/// the keys earlier versions kept in localStorage
const LEGACY: [&str; 4] = ["d200", "d200-edit", "d200-wpname", "deckstudio.tour"];

#[derive(Default)]
struct State {
    /// None: deckd did not answer, so nothing is written (it would replace what is stored)
    values: Option<HashMap<String, String>>,
    /// keys with a write on the way, and what to write after it (the latest value only)
    busy: HashSet<String>,
    next: HashMap<String, Option<String>>,
}

thread_local! {
    static ST: RefCell<State> = RefCell::default();
}

async fn fetch() -> Option<HashMap<String, String>> {
    let r = gloo_net::http::Request::get("/api/ui-state").send().await.ok().filter(|r| r.ok())?;
    let v: Value = r.json().await.ok()?;
    Some(v.as_object()?.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect())
}

pub async fn load() {
    let Some(mut values) = fetch().await else { return };
    if let Some(ls) = window().local_storage().ok().flatten() {
        for k in LEGACY {
            let Some(v) = ls.get_item(k).ok().flatten() else { continue };
            if !values.contains_key(k) {
                if api::post("/api/ui-state", &json!({"key": k, "value": v})).await.is_err() {
                    continue;
                }
                values.insert(k.to_string(), v);
            }
            let _ = ls.remove_item(k);
        }
    }
    ST.with_borrow_mut(|s| s.values = Some(values));
}

/// deckd answered: what `get` gives is what is stored.
pub fn loaded() -> bool {
    ST.with_borrow(|s| s.values.is_some())
}

pub fn get(k: &str) -> Option<String> {
    ST.with_borrow(|s| s.values.as_ref()?.get(k).cloned())
}

/// Set a key (`None` removes it); written in the background, in order.
pub fn set(k: &str, v: Option<String>) {
    let start = ST.with_borrow_mut(|s| {
        let Some(values) = s.values.as_mut() else { return false };
        match &v {
            Some(v) => values.insert(k.to_string(), v.clone()),
            None => values.remove(k),
        };
        if s.busy.contains(k) {
            s.next.insert(k.to_string(), v.clone());
            false
        } else {
            s.busy.insert(k.to_string())
        }
    });
    if !start {
        return;
    }
    let k = k.to_string();
    spawn_local(async move {
        let mut v = v;
        loop {
            let _ = api::post("/api/ui-state", &json!({"key": k, "value": v})).await;
            let more = ST.with_borrow_mut(|s| {
                let n = s.next.remove(&k);
                if n.is_none() {
                    s.busy.remove(&k);
                }
                n
            });
            match more {
                Some(n) => v = n,
                None => break,
            }
        }
    });
}
