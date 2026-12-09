//! Top bar, the deck (14 keys) and the page strip.

use i18n::{tr, trf};
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::time::Duration;

use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use crate::api;
use crate::model::{self, WIDE, s};
use crate::store::{Pane, use_store};

#[component]
pub fn TopBar() -> impl IntoView {
    let st = use_store();
    let profiles = move || {
        st.cfg.with(|c| {
            let def = s(c, "default_profile").to_string();
            c["profiles"]
                .as_object()
                .map(|o| {
                    o.iter()
                        .map(|(id, p)| {
                            let n = s(p, "name").trim();
                            let mut label = if n.is_empty() { tr("(ohne Namen)").to_string() } else { n.to_string() };
                            if *id == def {
                                label += tr("  · Start");
                            }
                            if !s(p, "app").is_empty() {
                                label += "  · App";
                            }
                            (id.clone(), label)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    };
    let title = move || {
        let (p, pg) = (st.profile.get(), st.page.get());
        st.cfg
            .with(|c| {
                if model::profile_pages(c, &p).contains(&pg) {
                    model::page_label(c, &pg, 0, false)
                } else {
                    trf!("Ordner › {}", model::folder_name(c, &pg, false))
                }
            })
            .to_uppercase()
    };
    let bright = move || st.cfg.with(|c| c["brightness"].as_i64().unwrap_or(80));
    view! {
        <div class="topbar">
            <label>
                <span style="width:auto">{tr("Profil")}</span>
                <select on:change=move |e| st.goto(event_target_value(&e), None)>
                    {move || {
                        let cur = st.profile.get();
                        profiles()
                            .into_iter()
                            .map(|(id, label)| {
                                let sel = id == cur;
                                view! { <option value=id selected=sel>{label}</option> }
                            })
                            .collect_view()
                    }}
                </select>
            </label>
            <span class="sl">"/"</span>
            <span id="pageTitle">{title}</span>
            <span class="grow"></span>
            <label>
                <span style="width:auto">{tr("Helligkeit")}</span>
                <input
                    type="range"
                    min="0"
                    max="100"
                    prop:value=move || bright().to_string()
                    style=move || format!("--p:{}%", bright())
                    on:input=move |e| {
                        let v: i64 = event_target_value(&e).parse().unwrap_or(80);
                        st.edit(|c| c["brightness"] = json!(v));
                    }
                />
                <b>{move || bright().to_string()}</b>
            </label>
        </div>
    }
}

#[component]
pub fn Deck() -> impl IntoView {
    let st = use_store();
    let conn_text = move || {
        let c = st.conn.get();
        if c.connected {
            None
        } else if c.down {
            Some(tr("Server aus"))
        } else if c.blocked {
            Some(tr("Ulanzi Studio läuft – Gerät freigegeben"))
        } else {
            Some(tr("D200 getrennt"))
        }
    };
    let keys = model::keys();
    view! {
        <div id="stage">
            {move || conn_text().map(|t| view! { <span id="connWarn" class="pill bad">{t}</span> })}
            <div id="deckWrap" class:sending=move || st.sent.get() % 2 == 1>
                <div id="deck">
                    {keys.into_iter().map(|k| view! { <Key k=k /> }).collect_view()}
                </div>
                <div id="scan"></div>
            </div>
            <Toasts />
            <div id="hint">{tr("Klick wählt · Doppelklick testet")} <br /> {tr("Bild auf Taste ziehen = Icon")}</div>
        </div>
    }
}

/// The toasts of the store (deck view and generator).
#[component]
pub fn Toasts() -> impl IntoView {
    let st = use_store();
    view! {
        <div class="toasts" role="status" aria-live="polite">
            <For each=move || st.toasts.get() key=|t| (t.id, t.text.clone()) let:t>
                <div class="toast" class:err=t.err>
                    <b>{if t.err { "!" } else { "▸" }}</b>
                    <span>{t.text.clone()}</span>
                    <i class="life"></i>
                </div>
            </For>
        </div>
    }
}

#[component]
fn Key(k: String) -> impl IntoView {
    let st = use_store();
    let (c, r): (u8, u8) = {
        let mut it = k.split('_').map(|x| x.parse().unwrap_or(0));
        (it.next().unwrap_or(0), it.next().unwrap_or(0))
    };
    let kk = k.clone();
    let val = Memo::new(move |_| {
        let pg = st.page.get();
        st.cfg.with(|cfg| cfg["pages"][&pg]["keys"][&kk].clone())
    });
    let k2 = k.clone();
    let is_wide = k == WIDE;
    // own display (wide key: mode 3, other keys: type face): the preview is rendered by deckd, reloaded
    // every second or minute
    let k_face = k.clone();
    let clock = Memo::new(move |_| {
        let v = val.get();
        let a = &v["action"];
        model::is_face(a, &k_face).then(|| {
            let id = s(a, "face").to_string() + &a["settings"].to_string();
            let h = id.bytes().fold(5381u32, |h, b| h.wrapping_mul(33) ^ b as u32);
            (a["seconds"].as_bool().unwrap_or(false), h)
        })
    });
    let now = RwSignal::new(js_sys::Date::now() as u64 / 1000);
    let tick = move || {
        if clock.get_untracked().is_some() {
            now.set(js_sys::Date::now() as u64 / 1000);
        }
    };
    if let Ok(h) = set_interval_with_handle(tick, Duration::from_secs(1)) {
        on_cleanup(move || h.clear());
    }
    // the config reaches deckd a moment after an edit (save_soon): follow design changes with a delay
    let clock_sig = RwSignal::new(0u32);
    Effect::new(move |_| {
        if let Some((sec, h)) = clock.get() {
            let sig = h ^ sec as u32;
            set_timeout(move || clock_sig.set(sig), Duration::from_millis(800));
        }
    });
    let clock_tick = Memo::new(move |_| match clock.get() {
        Some((true, _)) => now.get(),
        Some((false, _)) => now.get() / 60,
        None => 0,
    });
    // swap in the next clock image only once it is decoded: a plain URL change shows an empty key meanwhile
    let clock_url = RwSignal::new(String::new());
    let k_url = k.clone();
    Effect::new(move |_| {
        if clock.get().is_none() {
            return;
        }
        let url =
            format!("/api/clock.png?page={}&key={k_url}&t={}&s={}", st.page.get(), clock_tick.get(), clock_sig.get());
        let Ok(img) = web_sys::HtmlImageElement::new() else { return };
        img.set_src(&url);
        spawn_local(async move {
            if wasm_bindgen_futures::JsFuture::from(img.decode()).await.is_ok() {
                clock_url.set(url);
            }
        });
    });
    let bg = move || {
        let v = val.get();
        if clock.get().is_some() {
            let u = clock_url.get();
            if u.is_empty() { String::new() } else { format!("url({u})") }
        } else if s(&v["action"], "type") == "plugin" && !v["keep_icon"].as_bool().unwrap_or(false) {
            format!("url(/api/plugin-key.png?page={}&key={}&t={})", st.page.get(), k2, st.bust.get())
        } else if !s(&v, "icon").is_empty() {
            format!("url(/icons/{})", s(&v, "icon"))
        } else {
            String::new()
        }
    };
    let text = move || {
        let v = val.get();
        let a = &v["action"];
        let mut t = s(&v, "text").to_string();
        if s(a, "type") == "page.indicator" {
            let (p, pg) = (st.profile.get(), st.page.get());
            let ps = st.cfg.with(|c| model::profile_pages(c, &p));
            t = format!("{}/{}", ps.iter().position(|x| *x == pg).map_or(1, |i| i + 1), ps.len());
        }
        if t.is_empty() || !v["font"]["ShowTitle"].as_bool().unwrap_or(true) {
            return None;
        }
        let f = &v["font"];
        let size = f["Size"].as_f64().or_else(|| st.cfg.with(|c| c["font"]["Size"].as_f64())).unwrap_or(10.0);
        let mut style = format!("font-size:{}px", (size * 1.05).round());
        if let Some(col) = f["Color"].as_u64() {
            style += &format!(";color:{}", model::color_hex(Some(col)));
        }
        let class = format!("t {}", f["Align"].as_str().unwrap_or("bottom"));
        Some(view! { <div class=class style=style>{t}</div> })
    };
    let small = move || {
        let v = val.get();
        let a = &v["action"];
        (is_wide && s(a, "type") == "smallwindow" && matches!(a["mode"].as_i64(), Some(0 | 1) | None)).then(|| {
            let t = if a["mode"].as_i64() == Some(0) {
                "CPU · RAM".to_string()
            } else {
                let d = js_sys::Date::new_0();
                format!("{:02}:{:02}", d.get_hours(), d.get_minutes())
            };
            view! { <div class="sw">{t}</div> }
        })
    };
    let icon = move || {
        let v = val.get();
        let a = &v["action"];
        let t = model::ui_type(a);
        let t = if t == "media" { "hotkey".to_string() } else { t };
        let known_plugin = t == "plugin" && st.plugin_action(s(a, "plugin")).is_some();
        // an own display shows itself: no action mark on top of it
        model::action_icon(&t)
            .filter(|_| !known_plugin && clock.get().is_none())
            .map(|i| view! { <i class=format!("a fa-solid fa-{i}")></i> })
    };
    let (k_sel, k_down, k_flash, k_click, k_dbl, k_drop) =
        (k.clone(), k.clone(), k.clone(), k.clone(), k.clone(), k.clone());
    let drop_over = RwSignal::new(false);
    let i = (c + r).to_string();
    view! {
        <div
            class="key"
            class:wide=is_wide
            class:sel=move || st.key.get() == k_sel
            class:down=move || st.pressed.with(|p| p.contains(&k_down))
            class:flash=move || st.flash.with(|f| f.0 == k_flash && f.1 > 0)
            class:drop=move || drop_over.get()
            data-k=k.clone()
            style=move || format!("--i:{i};background-image:{}", bg())
            on:click=move |_| {
                st.pane.set(Pane::Key);
                st.key.set(k_click.clone());
            }
            on:dblclick=move |_| api::post_bg("/api/press", json!({"key": k_dbl.clone()}))
            on:dragover=move |e: ev::DragEvent| {
                e.prevent_default();
                drop_over.set(true);
            }
            on:dragleave=move |_| drop_over.set(false)
            on:drop=move |e: ev::DragEvent| {
                e.prevent_default();
                drop_over.set(false);
                let file = e.data_transfer().and_then(|d| d.files()).and_then(|f| f.get(0));
                if let Some(f) = file {
                    // an own display (.deckface) becomes the key's display; anything else is the key's image
                    if f.name().to_lowercase().ends_with(".deckface") {
                        st.pane.set(Pane::Key);
                        st.key.set(k_drop.clone());
                        crate::faces::import(st, f, false);
                        return;
                    }
                    st.key.set(k_drop.clone());
                    set_icon(f);
                }
            }
        >
            {small}
            {text}
            {icon}
        </div>
    }
}

/// Upload an image for the selected key (deckd stores it under icons/ and answers with its name).
pub fn set_icon(file: web_sys::File) {
    let st = use_store();
    let key = st.key.get_untracked();
    let wide = key == WIDE;
    spawn_local(async move {
        let path = if wide { "/api/icon?wide=1" } else { "/api/icon" };
        match api::post_raw(path, file).await {
            Ok(r) if r["icon"].is_string() => {
                let page = st.page.get_untracked();
                st.edit(|c| {
                    let k = &mut c["pages"][&page]["keys"][&key];
                    if !k.is_object() {
                        *k = json!({});
                    }
                    k["icon"] = r["icon"].clone();
                    if wide && k.get("action").is_none() {
                        k["action"] = json!({"type": "smallwindow", "mode": 2});
                    }
                });
            }
            Ok(r) => st.toast(&trf!("Bild: {}", s(&r, "error")), true, None),
            Err(e) => st.toast(&trf!("Bild: {}", e), true, None),
        }
    });
}

#[component]
pub fn Strip() -> impl IntoView {
    let st = use_store();
    let order = Memo::new(move |_| {
        let p = st.profile.get();
        st.cfg.with(|c| {
            model::strip_order(c, &p)
                .into_iter()
                .map(|(id, d)| {
                    let label = model::page_label(c, &id, 0, false);
                    let cap = if d > 0 { format!("↳ {}", model::folder_name(c, &id, false)) } else { label.clone() };
                    let used = model::used(c, &id);
                    let cells: Vec<(bool, String, bool)> = model::keys()
                        .iter()
                        .map(|k| {
                            let v = &c["pages"][&id]["keys"][k.as_str()];
                            (k == WIDE, s(v, "icon").to_string(), model::has_content(v))
                        })
                        .collect();
                    (id, d, label, cap, used, cells)
                })
                .collect::<Vec<_>>()
        })
    });
    let drag: RwSignal<Option<String>> = RwSignal::new(None);
    let add_page = move |_| {
        let p = st.profile.get_untracked();
        let mut id = String::new();
        st.cfg.update(|c| {
            id = model::new_page(c, &p, false);
            if let Some(a) = c["profiles"][&p]["pages"].as_array_mut() {
                a.push(json!(id));
            }
        });
        st.pane.set(Pane::Page);
        st.goto(p, Some(id));
    };
    let wheel = move |e: ev::WheelEvent| {
        if e.delta_y().abs() > e.delta_x().abs()
            && let Some(el) = e.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        {
            el.set_scroll_left(el.scroll_left() + e.delta_y() as i32);
            e.prevent_default();
        }
    };
    view! {
        <div id="strip" role="list" aria-label=tr("Seiten") on:wheel=wheel>
            <For
                each=move || order.get().into_iter().enumerate()
                key=|(n, (id, d, label, cap, used, cells))| (*n, id.clone(), *d, label.clone(), cap.clone(), *used, cells.clone())
                let:item
            >
                {
                    let (n, (id, depth, label, cap, used, cells)) = item;
                    let title = format!("{label} · {used}/14{}", if depth > 0 { "" } else { tr(" · ziehen zum Sortieren") });
                    let (id_sel, id_live, id_click, id_drag, id_drop) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
                    let over = RwSignal::new(false);
                    let is_folder = depth > 0;
                    let draggable = if is_folder { "false" } else { "true" };
                    let on_drop = move |e: ev::DragEvent| {
                        e.prevent_default();
                        over.set(false);
                        if let Some(from) = drag.get_untracked() {
                            move_page(&from, &id);
                        }
                    };
                    view! {
                        <div
                            class="th"
                            class:folder=is_folder
                            class:sel=move || st.page.get() == id_sel
                            class:live=move || st.conn.with(|c| c.connected) && st.live.get() == id_live
                            class:drop=move || over.get()
                            role="listitem"
                            title=title
                            style=format!("--i:{n}")
                            draggable=draggable
                            on:click=move |_| st.goto(st.profile.get_untracked(), Some(id_click.clone()))
                            on:dragstart=move |_| drag.set(Some(id_drag.clone()))
                            on:dragend=move |_| drag.set(None)
                            on:dragover=move |e: ev::DragEvent| {
                                if !is_folder && drag.with_untracked(|d| d.as_ref().is_some_and(|d| *d != id_drop)) {
                                    e.prevent_default();
                                    over.set(true);
                                }
                            }
                            on:dragleave=move |_| over.set(false)
                            on:drop=on_drop
                        >
                            <div class="mini">
                                {cells
                                    .into_iter()
                                    .map(|(wide, icon, used)| {
                                        let style = if icon.is_empty() { String::new() } else { format!("background-image:url(/icons/{icon})") };
                                        view! { <i class:w=wide class:u=used && icon.is_empty() style=style></i> }
                                    })
                                    .collect_view()}
                            </div>
                            <span>{cap}</span>
                        </div>
                    }
                }
            </For>
            <button id="stripAdd" aria-label=tr("Seite hinzufügen") title=tr("Neue Seite") on:click=add_page><i class="fa-solid fa-plus"></i></button>
        </div>
    }
}

/// Drag a page onto another: it takes that page's place.
fn move_page(id: &str, onto: &str) {
    let st = use_store();
    let p = st.profile.get_untracked();
    st.edit(|c| {
        if let Some(ps) = c["profiles"][&p]["pages"].as_array_mut() {
            let from = ps.iter().position(|x| x == id);
            let to = ps.iter().position(|x| x == onto);
            if let (Some(f), Some(t)) = (from, to)
                && f != t
            {
                let v: Value = ps.remove(f);
                ps.insert(t, v);
            }
        }
    });
}
