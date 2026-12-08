//! Wallpaper library (in the page pane) and what the generator (generator.rs) does with a finished wallpaper:
//! keep it in the library, put it on a page.

use i18n::{tr, trf};
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsValue;

use crate::api;
use crate::model::{self, s};
use crate::store::{Store, use_store};

fn err(e: String) -> Value {
    json!({ "error": e })
}

/// Put a wallpaper of the library on a page (its 14 tiles become the key images).
pub async fn apply(st: Store, dir: &str, name: &str, page: &str) -> Value {
    st.flush().await; // deckd must have the page before it changes it
    let r = api::post("/api/wallpapers/apply", &json!({"dir": dir, "page": page})).await.unwrap_or_else(err);
    if let Some(e) = r["error"].as_str() {
        st.toast(&trf!("Wallpaper: {}", e), true, None);
        return r;
    }
    st.reload().await;
    st.sweep();
    st.load_wallpapers().await;
    let label = st.cfg.with_untracked(|c| model::page_label(c, page, 0, false));
    st.log(&trf!("Wallpaper „{}“ auf {} gelegt", name, label), false, true, None);
    r
}

/// Into the library: a generator ZIP (`body`), or the images of a deck page (`page`). With `dir` the wallpaper
/// of that folder is replaced (edit in the generator).
pub async fn save(st: Store, body: Option<JsValue>, name: &str, page: Option<&str>, dir: Option<&str>) -> Value {
    st.flush().await;
    let mut q = format!("name={}", api::enc(name));
    if let Some(p) = page {
        q += &format!("&page={}", api::enc(p));
    }
    if let Some(d) = dir {
        q += &format!("&dir={}", api::enc(d));
    }
    let body = body.unwrap_or_else(|| JsValue::from_str(""));
    let r = api::post_raw(&format!("/api/wallpapers/save?{q}"), body).await.unwrap_or_else(err);
    if r.get("error").is_none() {
        if !r["pages"].is_null() {
            st.reload().await; // an edit re-tiled the pages that use it
        }
        st.load_wallpapers().await;
    }
    r
}

#[component]
pub fn Library() -> impl IntoView {
    let st = use_store();
    let g = crate::generator::use_gen();
    let armed: RwSignal<Option<String>> = RwSignal::new(None);
    let del_armed: RwSignal<Option<String>> = RwSignal::new(None);
    let busy: RwSignal<Option<String>> = RwSignal::new(None);
    let card = move |w: Value| {
        let dir = s(&w, "dir").to_string();
        let name = s(&w, "name").to_string();
        let editable = w["editable"].as_bool().unwrap_or(false);
        let tiles = w["tiles"].as_u64().unwrap_or(0);
        let src = format!("/wallpapers/{}/preview.png?h={}", api::enc(&dir), s(&w, "hash"));
        let d = dir.clone();
        let cur = Memo::new(move |_| {
            let pg = st.page.get();
            st.cfg.with(|c| s(&c["pages"][&pg], "wallpaper") == d)
        });
        let title = {
            let (name, d) = (name.clone(), dir.clone());
            move || {
                let _ = &d;
                trf!(
                    "{} · {}/14 Tasten{}{}",
                    name,
                    tiles,
                    if cur.get() { tr(" · liegt auf dieser Seite") } else { "" },
                    if editable { "" } else { tr(" · nicht im Generator erstellt, nicht bearbeitbar") }
                )
            }
        };
        let (d1, d2, d3, d4, d5) = (dir.clone(), dir.clone(), dir.clone(), dir.clone(), dir.clone());
        let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
        let click = move |_| {
            if busy.get_untracked().is_some() {
                return;
            }
            let pg = st.page.get_untracked();
            let empty = st.cfg.with_untracked(|c| {
                model::keys().iter().all(|k| s(&c["pages"][&pg]["keys"][k.as_str()], "icon").is_empty())
            });
            // two steps, like delete: it replaces the images of this page (unless it has none yet)
            if !empty && armed.get_untracked().as_deref() != Some(&d1) {
                armed.set(Some(d1.clone()));
                let d = d1.clone();
                set_timeout(
                    move || {
                        armed.update(|a| {
                            if a.as_deref() == Some(&d) {
                                *a = None
                            }
                        })
                    },
                    std::time::Duration::from_secs(3),
                );
                return;
            }
            armed.set(None);
            busy.set(Some(d1.clone()));
            let (d, n) = (d1.clone(), n1.clone());
            spawn_local(async move {
                apply(st, &d, &n, &pg).await;
                busy.set(None);
            });
        };
        let del = move |e: ev::MouseEvent| {
            e.stop_propagation();
            if del_armed.get_untracked().as_deref() != Some(&d2) {
                del_armed.set(Some(d2.clone()));
                set_timeout(move || del_armed.set(None), std::time::Duration::from_secs(3));
                return;
            }
            del_armed.set(None);
            let (d, n) = (d2.clone(), n2.clone());
            spawn_local(async move {
                match api::post("/api/wallpapers/delete", &json!({"dir": d})).await {
                    Ok(r) if r["error"].is_string() => st.toast(s(&r, "error"), true, None),
                    Err(e) => st.toast(&e, true, None),
                    Ok(_) => st.toast(&trf!("Wallpaper „{}“ gelöscht", n), false, None),
                }
                if g.edit.get_untracked().is_some_and(|(e, _)| e == d) {
                    g.set_edit(None);
                }
                st.load_wallpapers().await;
            });
        };
        view! {
            <div
                class="wp"
                class:cur=move || cur.get()
                class:arm=move || armed.get().as_deref() == Some(&d3)
                class:busy=move || busy.get().as_deref() == Some(&d4)
                title=title
                on:click=click
            >
                <img loading="lazy" alt="" src=src />
                <span>{move || if cur.get() { "● " } else { "" }} {n3.clone()}</span>
                <b class="go">
                    {move || if busy.get().is_some() { tr("Überträgt …") } else { tr("Nochmal klicken: auf diese Seite legen") }}
                </b>
                {editable.then(|| {
                    let (d, n) = (dir.clone(), name.clone());
                    view! {
                        <button
                            class="e"
                            title=tr("Im Generator bearbeiten")
                            on:click=move |e: ev::MouseEvent| {
                                e.stop_propagation();
                                let (d, n) = (d.clone(), n.clone());
                                spawn_local(crate::generator::edit(st, g, d, n));
                            }
                        >
                            <i class="fa-solid fa-pen"></i>
                        </button>
                    }
                })}
                <button
                    class="x"
                    class:arm=move || del_armed.get().as_deref() == Some(&d5)
                    title=tr("Aus der Bibliothek löschen")
                    on:click=del
                >
                    {
                        let d = dir.clone();
                        move || {
                            if del_armed.get().as_deref() == Some(&d) {
                                tr("Löschen?").into_any()
                            } else {
                                view! { <i class="fa-solid fa-xmark"></i> }.into_any()
                            }
                        }
                    }
                </button>
            </div>
        }
    };
    let keep = move |_| {
        let (p, pg) = (st.profile.get_untracked(), st.page.get_untracked());
        let name = st.cfg.with_untracked(|c| {
            let n = s(&c["pages"][&pg], "name").trim().to_string();
            if n.is_empty() {
                format!("{} {}", s(&c["profiles"][&p], "name"), model::page_label(c, &pg, 0, false))
            } else {
                n
            }
        });
        spawn_local(async move {
            let r = save(st, None, &name, Some(&pg), None).await;
            if let Some(e) = r["error"].as_str() {
                st.toast(&trf!("Fehler: {}", e), true, None);
            } else if r["new"].as_bool().unwrap_or(false) {
                st.toast(&trf!("Als Wallpaper gespeichert · {}", s(&r, "name")), false, None);
            } else {
                st.toast(&trf!("Schon in der Bibliothek · {}", s(&r, "name")), false, None);
            }
        });
    };
    view! {
        <div class="grp">"Wallpaper"</div>
        <div class="wps" id="wpList">
            {move || {
                let ws = st.wallpapers.get();
                if ws.is_empty() {
                    view! {
                        <p class="hint">{tr("Noch keine Wallpaper. „Neu im Generator“ gestalten oder diese Seite speichern.")}</p>
                    }
                        .into_any()
                } else {
                    ws.into_iter().map(card).collect_view().into_any()
                }
            }}
        </div>
        <p class="hint" style="margin:0">
            {tr("Klick legt das Wallpaper auf diese Seite. Beschriftungen und Aktionen der Tasten bleiben erhalten.")}
        </p>
        <div class="row">
            <button
                class="primary"
                on:click=move |_| {
                    st.preferred.set_value(Some(st.page.get_untracked()));
                    st.generator.set(true);
                }
            >
                <i class="fa-solid fa-wand-magic-sparkles"></i>
                {tr(" Neu im Generator")}
            </button>
            <button title=tr("Die Bilder dieser Seite als Wallpaper in der Bibliothek ablegen") on:click=keep>
                <i class="fa-solid fa-folder-plus"></i>
                {tr(" Seite speichern")}
            </button>
        </div>
    }
}

/// Generator ZIP -> library -> page `target` ("new" = a new page of the current profile). The result carries
/// `wallpaper: {dir, name}`, so further changes in the generator update that wallpaper.
/// " · animiert (24 Frames, 10 fps, 420 KB)" for a save whose picture was animated, else "".
pub fn anim_note(r: &Value) -> String {
    let a = &r["animated"];
    if !a.is_object() {
        return String::new();
    }
    let n = |k: &str| a[k].as_f64().unwrap_or(0.0);
    trf!(" · animiert ({} Frames, {} fps, {} KB)", n("frames"), n("fps"), n("kb"))
}

pub async fn deck_apply(st: Store, target: String, zip: JsValue, name: &str, dir: Option<&str>) -> Value {
    let w = save(st, Some(zip), name, None, dir).await;
    if let Some(e) = w["error"].as_str() {
        st.toast(&trf!("Generator: {}", e), true, None);
        return w;
    }
    let p = st.profile.get_untracked();
    let id = if target == "new" || target.is_empty() {
        let mut id = String::new();
        st.cfg.update(|c| {
            id = model::new_page(c, &p, false);
            if let Some(a) = c["profiles"][&p]["pages"].as_array_mut() {
                a.push(json!(id));
            }
        });
        st.save_now().await;
        id
    } else {
        st.flush().await;
        target
    };
    let mut r = api::post("/api/wallpapers/apply", &json!({"dir": s(&w, "dir"), "page": id})).await.unwrap_or_else(err);
    if let Some(e) = r["error"].as_str() {
        st.toast(&trf!("Generator: {}", e), true, None);
        return r;
    }
    st.reload().await;
    st.generator.set(false);
    st.goto(p, Some(id.clone()));
    st.sweep();
    let label = st.cfg.with_untracked(|c| model::page_label(c, &id, 0, false));
    let extra = if w["new"].as_bool().unwrap_or(false) {
        tr(" · in der Bibliothek gespeichert")
    } else if w["updated"].as_bool().unwrap_or(false) {
        tr(" · in der Bibliothek aktualisiert")
    } else {
        ""
    };
    let extra = format!("{extra}{}", anim_note(&w));
    st.log(&trf!("Wallpaper „{}“ auf {} gelegt{}", s(&w, "name"), label, extra), false, true, None);
    r["wallpaper"] = json!({"dir": s(&w, "dir"), "name": s(&w, "name")});
    r
}
