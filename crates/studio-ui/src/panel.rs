//! Right panel: key editor (text, style, action, plugin settings), page and profile.

use i18n::{Lang, tr, trf};
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use crate::api;
use crate::model::{self, WIDE, s};
use crate::select::{Select, opts};
use crate::store::{Pane, Store, use_store};

/// Back to the key's wallpaper tile (`wall`), or no image without one.
fn restore_wall(k: &mut Value) {
    match k.get("wall").and_then(Value::as_str).filter(|w| !w.is_empty()).map(str::to_string) {
        Some(w) => k["icon"] = json!(w),
        None => {
            k.as_object_mut().map(|o| o.remove("icon"));
        }
    }
}

/// "Entfernen": an own image gives way to the wallpaper tile; the tile itself is removed for good.
fn remove_icon(k: &mut Value) {
    if k.get("icon") == k.get("wall") {
        k.as_object_mut().map(|o| o.remove("wall"));
    }
    restore_wall(k);
}

/// Two clicks to confirm (embedded webviews often swallow window.confirm).
#[component]
pub fn ConfirmButton(
    #[prop(into)] label: String,
    #[prop(into)] confirm: String,
    #[prop(optional)] icon: Option<&'static str>,
    #[prop(into, optional)] disabled: Signal<bool>,
    /// CSS class, "danger" if not given
    #[prop(optional)]
    class: Option<&'static str>,
    /// Pass one owned by the parent when the button sits in a view that is rebuilt while armed
    /// (otherwise the confirmation step is lost with every rebuild).
    #[prop(optional)]
    armed: Option<RwSignal<bool>>,
    on: impl Fn() + 'static,
) -> impl IntoView {
    let armed = armed.unwrap_or_else(|| RwSignal::new(false));
    view! {
        <button
            class=class.unwrap_or("danger")
            class:arm=move || armed.get()
            disabled=move || disabled.get()
            on:click=move |_| {
                if armed.get_untracked() {
                    armed.set(false);
                    on();
                } else {
                    armed.set(true);
                    set_timeout(move || _ = armed.try_set(false), std::time::Duration::from_secs(3));
                }
            }
        >
            {move || {
                if armed.get() {
                    confirm.clone().into_any()
                } else {
                    view! {
                        {icon.map(|i| view! { <i class=format!("fa-solid fa-{i}")></i> " " })}
                        {label.clone()}
                    }
                        .into_any()
                }
            }}
        </button>
    }
}

#[component]
pub fn Panel() -> impl IntoView {
    let st = use_store();
    let tab = move |p: Pane, label: String| {
        view! {
            <button class="tab" class:on=move || st.pane.get() == p role="tab" on:click=move |_| st.pane.set(p)>
                {label}
            </button>
        }
    };
    let used = move || {
        let pg = st.page.get();
        st.cfg.with(|c| model::used(c, &pg))
    };
    let plug = move || {
        st.plugins.with(|p| {
            let a = p["plugins"].as_array().cloned().unwrap_or_default();
            format!("{}/{}", a.iter().filter(|x| x["connected"].as_bool().unwrap_or(false)).count(), a.len())
        })
    };
    view! {
        <aside id="panel">
            <div class="tabs" id="panelTabs" role="tablist">
                {move || tab(Pane::Key, trf!("Taste {}", model::key_no(&st.key.get())))}
                {tab(Pane::Page, tr("Seite").into())}
                {tab(Pane::Prof, tr("Profil").into())}
            </div>
            <Show when=move || st.pane.get() == Pane::Key>
                <KeyPane />
            </Show>
            <Show when=move || st.pane.get() == Pane::Page>
                <PagePane />
            </Show>
            <Show when=move || st.pane.get() == Pane::Prof>
                <ProfilePane />
            </Show>
            <div class="pfoot">
                <span>{tr("Belegt ")} <b>{move || format!("{:02}/14", used())}</b></span>
                <span>"Plugins " <b>{plug}</b></span>
                <span>
                    {move || {
                        let c = st.conn.get();
                        if c.connected {
                            view! { "SN " <b>{c.serial}</b> }.into_any()
                        } else if c.blocked {
                            tr("von Ulanzi Studio belegt").into_any()
                        } else {
                            tr("kein Gerät").into_any()
                        }
                    }}
                </span>
            </div>
        </aside>
    }
}

/// The selected key's JSON (Null if empty).
fn key_val(st: Store) -> Memo<Value> {
    Memo::new(move |_| {
        let (pg, k) = (st.page.get(), st.key.get());
        st.cfg.with(|c| c["pages"][&pg]["keys"][&k].clone())
    })
}

/// Edit the selected key (created if missing).
pub fn edit_key(st: Store, f: impl FnOnce(&mut Value)) {
    let (pg, k) = (st.page.get_untracked(), st.key.get_untracked());
    st.edit(|c| {
        let v = &mut c["pages"][&pg]["keys"][&k];
        if !v.is_object() {
            *v = json!({});
        }
        f(v);
    });
}

fn action_summary(st: Store, v: &Value) -> String {
    let a = &v["action"];
    let t = s(a, "type");
    if t.is_empty() {
        return tr("Keine Aktion").into();
    }
    if model::is_face(a, &st.key.get()) {
        let id = s(a, "face");
        let name = if id.is_empty() {
            tr("Standard-Uhr").to_string()
        } else {
            st.faces
                .with(|l| l.iter().find(|f| f["id"] == id).map(|f| s(f, "name").to_string()))
                .unwrap_or_else(|| id.to_string())
        };
        return format!("{} › {name}", tr("Eigene Anzeige"));
    }
    if t == "plugin" {
        return match st.plugin_action(s(a, "plugin")) {
            Some((p, act)) => format!("{} › {}", s(&p, "name"), s(&act, "name")),
            None => tr("Plugin fehlt").into(),
        };
    }
    let (name, det) = action_parts(st, a);
    if det.is_empty() { name } else { format!("{name} › {det}") }
}

/// Name of a built-in action and what it is set to.
pub fn action_parts(st: Store, a: &Value) -> (String, String) {
    let t = s(a, "type");
    let ut = model::ui_type(a);
    let name = model::action_name(&ut).to_string();
    let det = match t {
        "hotkey" if ut == "media" => model::media_name(s(a, "keys")).to_string(),
        "multi" => match model::steps(a).iter().filter(|x| s(x, "type") != "wait").count() {
            1 => tr("1 Schritt").to_string(),
            n => trf!("{} Schritte", n),
        },
        "folder" => st.cfg.with(|c| {
            let pg = s(a, "page");
            if c["pages"].get(pg).is_some() { model::folder_name(c, pg, false) } else { String::new() }
        }),
        "profile" => st.cfg.with(|c| s(&c["profiles"][s(a, "profile")], "name").to_string()),
        "brightness" => {
            let v = a["value"].as_i64().unwrap_or(10);
            if a["mode"] == "set" { trf!("auf {} %", v) } else { format!("{v:+} %") }
        }
        "game" => s(a, "name").to_string(),
        "open" => s(a, "path").rsplit(['\\', '/']).next().unwrap_or("").to_string(),
        _ => model::needed_field(t).map_or(String::new(), |f| s(a, f).replace('\n', " ")),
    };
    (name, det)
}

#[component]
fn KeyPane() -> impl IntoView {
    let st = use_store();
    let v = key_val(st);
    let file_input: NodeRef<leptos::html::Input> = NodeRef::new();
    let name = move || {
        let k = st.key.get();
        let t = s(&v.get(), "text").replace('\n', " ").trim().to_string();
        if !t.is_empty() {
            t
        } else if k == WIDE {
            trf!("{} · Fenster", trf!("Taste {}", model::key_no(&k)))
        } else {
            trf!("Taste {}", model::key_no(&k))
        }
    };
    // own clock: a snapshot of the design, reloaded once deckd has the edited config (save_soon)
    let clock_sig = RwSignal::new(0usize);
    Effect::new(move |_| {
        let v = v.get();
        let a = &v["action"];
        let h = (s(a, "face").to_string() + &a["settings"].to_string())
            .bytes()
            .fold(5381usize, |h, b| h.wrapping_mul(33) ^ b as usize)
            ^ a["seconds"].as_bool().unwrap_or(false) as usize;
        set_timeout(move || clock_sig.set(h), std::time::Duration::from_millis(800));
    });
    // like the key itself (deck.rs): swap the picture in once it is decoded, it can change every second
    let clock_url = RwSignal::new(String::new());
    let shows_face = Memo::new(move |_| model::is_face(&v.get()["action"], &st.key.get()));
    Effect::new(move |_| {
        if !shows_face.get() {
            clock_url.set(String::new());
            return;
        }
        let (page, key) = (st.page.get(), st.key.get());
        let url = format!("/api/clock.png?page={page}&key={key}&s={}&p={}", clock_sig.get(), st.face_tick.get());
        let Ok(img) = web_sys::HtmlImageElement::new() else { return };
        img.set_src(&url);
        spawn_local(async move {
            let ok = wasm_bindgen_futures::JsFuture::from(img.decode()).await.is_ok();
            // another key may have been selected meanwhile
            if ok && st.key.get_untracked() == key && st.page.get_untracked() == page {
                clock_url.try_set(url);
            }
        });
    });
    let prev = move || {
        let v = v.get();
        let a = &v["action"];
        if model::is_face(a, &st.key.get()) {
            format!(
                "background-image:url({});background-size:contain;background-repeat:no-repeat;background-position:center",
                clock_url.get()
            )
        } else if !s(&v, "icon").is_empty() {
            format!("background-image:url(/icons/{})", s(&v, "icon"))
        } else if s(&v["action"], "type") == "plugin" {
            format!(
                "background-image:url(/api/plugin-key.png?page={}&key={}&t={})",
                st.page.get(),
                st.key.get(),
                st.bust.get()
            )
        } else {
            String::new()
        }
    };
    let font = move |p: &str| {
        let v = v.get();
        v["font"].get(p).cloned().or_else(|| st.cfg.with(|c| c["font"].get(p).cloned())).unwrap_or(Value::Null)
    };
    let set_font = move |p: &'static str, val: Value| {
        let base = st.cfg.with_untracked(|c| c["font"].clone());
        edit_key(st, |k| {
            let mut f = base.as_object().cloned().unwrap_or_default();
            if let Some(o) = k["font"].as_object() {
                f.extend(o.clone());
            }
            f.insert(p.into(), val);
            k["font"] = Value::Object(f);
        });
    };
    let pick = Callback::new(move |t: String| {
        let pid = st.profile.get_untracked();
        if let Some(au) = t.strip_prefix("plugin:") {
            let name = st.plugin_action(au).map(|(_, a)| s(&a, "name").to_string()).unwrap_or_default();
            edit_key(st, |k| {
                k["action"] =
                    json!({"type": "plugin", "plugin": au, "name": name, "actionid": model::uuid(), "param": {}});
                // an own image would hide the plugin's look; the wallpaper tile stays (the plugin draws over it)
                restore_wall(k);
                k.as_object_mut().map(|o| o.remove("icons"));
            });
            spawn_local(async move { st.save_now().await });
            return;
        }
        let (pg, key) = (st.page.get_untracked(), st.key.get_untracked());
        st.edit(|c| {
            let new_folder = (t == "folder").then(|| model::new_page(c, &pid, true));
            let k = &mut c["pages"][&pg]["keys"][&key];
            if !k.is_object() {
                *k = json!({});
            }
            match t.as_str() {
                "" => {
                    k.as_object_mut().map(|o| o.remove("action"));
                }
                "media" => k["action"] = json!({"type": "hotkey", "keys": "Play_Pause"}),
                "multi" => k["action"] = model::new_multi(k["action"].take()),
                "smallwindow" => k["action"] = json!({"type": "smallwindow", "mode": 1}),
                // the wide key shows an own display as its small window
                "face" if key == WIDE => k["action"] = json!({"type": "smallwindow", "mode": 3}),
                _ => k["action"] = json!({"type": t}),
            }
            if let Some(id) = new_folder {
                k["action"]["page"] = json!(id);
                if s(k, "text").is_empty() {
                    k["text"] = json!(tr("Ordner"));
                }
            }
        });
    });
    let is_multi = Memo::new(move |_| s(&v.get()["action"], "type") == "multi");
    let running = move || {
        let id = (st.page.get(), st.key.get());
        is_multi.get() && st.multi.with(|m| m.get(&id).is_some_and(|r| r.running))
    };
    let nothing_to_test = move || {
        let v = v.get();
        let a = &v["action"];
        s(a, "type").is_empty() || (is_multi.get() && model::steps(a).is_empty())
    };
    view! {
        <div class="pane" id="paneKey">
            <div class="khead">
                <div id="iconPrev" style=prev>
                    {move || (!prev().is_empty()).then(|| view! { <span></span> })}
                </div>
                <div style="display:flex;flex-direction:column;gap:3px;min-width:0;flex:1">
                    <span id="keyName">{name}</span>
                    <span id="keySum">{move || action_summary(st, &v.get())}</span>
                    // an own display draws the whole key: its own image would not be seen
                    <Show
                        when=move || !model::is_face(&v.get()["action"], &st.key.get())
                        fallback=|| view! { <span class="hint" style="margin:0">{tr("Das Bild zeichnet die Anzeige.")}</span> }
                    >
                        <div class="links">
                            <a class="lnk" on:click=move |_| { if let Some(i) = file_input.get() { i.click(); } }>
                                {tr("Bild ersetzen")}
                            </a>
                            <a class="lnk" on:click=move |_| st.over.set(crate::store::Over::Packs)>{tr("Icon-Paket")}</a>
                            <Show when=move || !s(&v.get(), "icon").is_empty()>
                                <a class="lnk" on:click=move |_| edit_key(st, remove_icon)>
                                    {tr("Entfernen")}
                                </a>
                            </Show>
                        </div>
                    </Show>
                    <input
                        type="file"
                        accept="image/*"
                        class="hidden"
                        node_ref=file_input
                        on:change=move |e| {
                            let inp: web_sys::HtmlInputElement = event_target(&e);
                            if let Some(f) = inp.files().and_then(|f| f.get(0)) {
                                crate::deck::set_icon(f);
                            }
                            inp.set_value("");
                        }
                    />
                </div>
            </div>
            <div class="grp">{tr("Beschriftung")}</div>
            <label>
                <span>"Text"</span>
                <textarea
                    rows="2"
                    prop:value=move || s(&v.get(), "text").to_string()
                    on:input=move |e| {
                        let t = event_target_value(&e);
                        edit_key(st, |k| k["text"] = json!(t));
                    }
                ></textarea>
            </label>
            <div class="stil">
                <span class="lbl" style="width:72px;flex-shrink:0">{tr("Stil")}</span>
                <Select
                    aria_label=tr("Position")
                    value=Signal::derive(move || font("Align").as_str().unwrap_or("bottom").to_string())
                    options=opts(&[("bottom", tr("Unten")), ("center", tr("Mitte")), ("top", tr("Oben"))])
                    on_change=move |v: String| set_font("Align", json!(v))
                />
                <input
                    type="number"
                    min="6"
                    max="40"
                    aria-label=tr("Schriftgröße")
                    prop:value=move || font("Size").as_i64().unwrap_or(10).to_string()
                    on:input=move |e| {
                        if let Ok(n) = event_target_value(&e).parse::<i64>()
                            && (6..=40).contains(&n)
                        {
                            set_font("Size", json!(n));
                        }
                    }
                />
                <input
                    type="color"
                    aria-label=tr("Schriftfarbe")
                    prop:value=move || model::color_hex(font("Color").as_u64())
                    on:input=move |e| {
                        let h = event_target_value(&e);
                        if let Ok(n) = u64::from_str_radix(h.trim_start_matches('#'), 16) {
                            set_font("Color", json!(n));
                        }
                    }
                />
            </div>
            <div class="grp">{tr("Aktion")}</div>
            <ActionPicker v=v on_pick=pick />
            <ActionFields v=v />
            // outside ActionFields, which is built anew on every change of the key
            {move || is_multi.get().then(|| view! { <crate::steps::Steps v=v /> })}
            <div class="row">
                <button
                    disabled=nothing_to_test
                    on:click=move |_| {
                        let key = st.key.get_untracked();
                        spawn_local(async move {
                            st.save_pending().await;
                            api::post_bg("/api/press", json!({"key": key}));
                        });
                        st.flash.update(|f| *f = (st.key.get_untracked(), f.1 + 1));
                    }
                >
                    {move || {
                        if running() {
                            view! { <i class="fa-solid fa-stop"></i> {tr("Stoppen")} }.into_any()
                        } else {
                            view! { <i class="fa-solid fa-play"></i> {tr("Testen")} }.into_any()
                        }
                    }}
                </button>
                <ConfirmButton
                    label=tr("Taste leeren")
                    confirm=tr("Wirklich leeren?")
                    icon="eraser"
                    on=move || {
                        let (pg, k) = (st.page.get_untracked(), st.key.get_untracked());
                        st.edit(|c| {
                            c["pages"][&pg]["keys"].as_object_mut().map(|o| o.remove(&k));
                        });
                        st.toast(&trf!("Taste {} geleert", model::key_no(&k)), false, None);
                    }
                />
            </div>
            <PropertyInspector v=v />
        </div>
    }
}

/// Icon of an action in the picker: Font Awesome or a plugin's image.
#[derive(Clone, PartialEq)]
enum Ic {
    Fa(&'static str),
    Img(String),
}

fn ic_view(ic: Ic) -> AnyView {
    match ic {
        Ic::Fa(n) => view! { <i class=format!("fa-solid fa-{n}")></i> }.into_any(),
        Ic::Img(src) => view! { <img src=src alt="" /> }.into_any(),
    }
}

/// URL of a file of an installed plugin; manifest icons often leave out the ".png".
fn plugin_file(folder: &str, rel: &str) -> Option<String> {
    if rel.is_empty() {
        return None;
    }
    let ext = rel.rsplit('/').next().is_some_and(|f| f.contains('.'));
    Some(format!("/plugins/{}/{}{}", api::enc(folder), rel, if ext { "" } else { ".png" }))
}

fn builtin_icon(id: &str) -> &'static str {
    match id {
        "" => "ban",
        "smallwindow" => "window-restore",
        _ => model::action_icon(id).unwrap_or("square"),
    }
}

/// One entry of the picker.
#[derive(Clone)]
struct Choice {
    id: String,
    name: String,
    hint: String,
    ic: Ic,
}

/// The action of a key: a card showing the current one, opening into search, sources and a tile grid.
#[component]
pub fn ActionPicker(
    v: Memo<Value>,
    on_pick: Callback<String>,
    /// Pick a new step of a multi action: no card, the parent opens the list with this signal.
    #[prop(optional)]
    add: Option<RwSignal<bool>>,
) -> impl IntoView {
    let st = use_store();
    let adding = add.is_some();
    let open = add.unwrap_or_else(|| RwSignal::new(false));
    let query = RwSignal::new(String::new());
    // None: everything, Some(""): built in, Some(uuid): one plugin
    let src = RwSignal::new(None::<String>);
    let search: NodeRef<leptos::html::Input> = NodeRef::new();
    Effect::new(move |_| {
        st.key.track();
        st.page.track();
        open.set(false);
    });
    Effect::new(move |_| {
        if open.get() {
            query.set(String::new());
            src.set(None);
            if let Some(i) = search.get() {
                let _ = i.focus();
            }
        }
    });
    let sel = move || {
        let a = v.get()["action"].clone();
        if s(&a, "type") == "plugin" { format!("plugin:{}", s(&a, "plugin")) } else { model::ui_type(&a) }
    };
    let cur = move || {
        let a = v.get()["action"].clone();
        if s(&a, "type") == "plugin" {
            match st.plugin_action(s(&a, "plugin")) {
                Some((p, act)) => (
                    plugin_file(s(&p, "folder"), s(&act, "icon")).map_or(Ic::Fa("puzzle-piece"), Ic::Img),
                    s(&act, "name").to_string(),
                    s(&p, "name").to_string(),
                ),
                None => (Ic::Fa("puzzle-piece"), s(&a, "name").to_string(), tr("Plugin fehlt").to_string()),
            }
        } else {
            let id = model::ui_type(&a);
            let name = model::ACTIONS.iter().find(|(i, _)| *i == id).map_or("", |(_, n)| tr(n));
            let name = if id.is_empty() { tr("Keine Aktion") } else { name };
            (Ic::Fa(builtin_icon(&id)), name.to_string(), tr("Eingebaut").to_string())
        }
    };
    let close_pick = move |id: String| {
        open.set(false);
        if adding || id != sel() {
            on_pick.run(id);
        }
    };
    // sections: (key, title, icon, starting, choices)
    let sections = move || {
        let q = query.get().to_lowercase();
        let hit = |c: &Choice, extra: &str| {
            q.is_empty() || c.name.to_lowercase().contains(&q) || extra.to_lowercase().contains(&q)
        };
        let mut out = Vec::new();
        let builtin: Vec<Choice> = model::ACTIONS
            .iter()
            .filter(|(id, _)| !adding || model::is_step(id))
            .map(|(id, n)| Choice {
                id: id.to_string(),
                name: if id.is_empty() { tr("Keine").to_string() } else { tr(n).to_string() },
                hint: String::new(),
                ic: Ic::Fa(builtin_icon(id)),
            })
            .filter(|c| hit(c, tr("Eingebaut")))
            .collect();
        out.push((String::new(), tr("Eingebaut").to_string(), Ic::Fa("cube"), false, builtin));
        if adding {
            return out;
        }
        st.plugins.with(|p| {
            for pl in p["plugins"].as_array().into_iter().flatten() {
                let folder = s(pl, "folder");
                let name = s(pl, "name");
                let acts: Vec<Choice> = pl["actions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|a| Choice {
                        id: format!("plugin:{}", s(a, "uuid")),
                        name: s(a, "name").to_string(),
                        hint: s(a, "tooltip").to_string(),
                        ic: plugin_file(folder, s(a, "icon")).map_or(Ic::Fa("puzzle-piece"), Ic::Img),
                    })
                    .filter(|c| hit(c, name))
                    .collect();
                out.push((
                    s(pl, "uuid").to_string(),
                    name.to_string(),
                    plugin_file(folder, s(pl, "icon")).map_or(Ic::Fa("puzzle-piece"), Ic::Img),
                    !pl["connected"].as_bool().unwrap_or(false),
                    acts,
                ));
            }
        });
        out
    };
    let chip = move |key: Option<String>, label: String, ic: Ic, n: usize| {
        let k2 = key.clone();
        view! {
            <button class="chip" class:on=move || src.get() == key on:click=move |_| src.set(k2.clone())>
                {ic_view(ic)}
                <span>{label}</span>
                <em>{n}</em>
            </button>
        }
    };
    view! {
        <div class="apick" class:adding=adding class:open=move || open.get()>
            {(!adding).then(|| view! { <button class="acur" aria-expanded=move || open.get().to_string() on:click=move |_| open.update(|o| *o = !*o)>
                <span class="aic">{move || ic_view(cur().0)}</span>
                <span class="atx">
                    <small>{tr("Aktion")} " · " {move || cur().2}</small>
                    <b>{move || cur().1}</b>
                </span>
                <i class="fa-solid fa-chevron-down car"></i>
            </button> })}
            <Show when=move || open.get()>
                <div class="apop">
                    <div class="aq">
                        <i class="fa-solid fa-magnifying-glass"></i>
                        <input
                            node_ref=search
                            placeholder=tr("Aktion suchen …")
                            prop:value=move || query.get()
                            on:input=move |e| query.set(event_target_value(&e))
                            on:keydown=move |e: ev::KeyboardEvent| {
                                if e.key() == "Escape" {
                                    open.set(false);
                                } else if e.key() == "Enter" {
                                    let f = src.get_untracked();
                                    if let Some(c) = sections()
                                        .into_iter()
                                        .filter(|x| f.as_ref().is_none_or(|k| *k == x.0))
                                        .flat_map(|x| x.4)
                                        .next()
                                    {
                                        close_pick(c.id);
                                    }
                                }
                            }
                        />
                    </div>
                    {(!adding).then(|| view! { <div class="achips">
                        {move || {
                            let secs = sections();
                            let all = secs.iter().map(|x| x.4.len()).sum();
                            let mut v = vec![chip(None, tr("Alle").into(), Ic::Fa("border-all"), all)];
                            v.extend(secs.into_iter().map(|(k, t, ic, _, c)| chip(Some(k), t, ic, c.len())));
                            v.collect_view()
                        }}
                    </div> })}
                    <div class="abody">
                        {move || {
                            let f = src.get();
                            let cur_id = if adding { "-".to_string() } else { sel() };
                            let secs: Vec<_> = sections()
                                .into_iter()
                                .filter(|x| f.as_ref().is_none_or(|k| *k == x.0) && !x.4.is_empty())
                                .collect();
                            if secs.is_empty() {
                                return view! { <p class="aempty">{tr("Keine Treffer")}</p> }.into_any();
                            }
                            secs.into_iter()
                                .map(|(_, title, ic, starting, choices)| {
                                    let n = choices.len();
                                    view! {
                                        <section>
                                            <h5>
                                                {ic_view(ic)}
                                                <span>{title}</span>
                                                {starting.then(|| view! { <em class="boot">{tr("startet …")}</em> })}
                                                <small>{format!("{n:02}")}</small>
                                            </h5>
                                            <div class="atiles">
                                                {choices
                                                    .into_iter()
                                                    .enumerate()
                                                    .map(|(i, c)| {
                                                        let on = c.id == cur_id;
                                                        let id = c.id.clone();
                                                        view! {
                                                            <button
                                                                class="atile"
                                                                class:on=on
                                                                title=c.hint
                                                                style=format!("--i:{i}")
                                                                on:click=move |_| close_pick(id.clone())
                                                            >
                                                                <span class="aic">{ic_view(c.ic)}</span>
                                                                <span class="an">{c.name}</span>
                                                            </button>
                                                        }
                                                    })
                                                    .collect_view()}
                                            </div>
                                        </section>
                                    }
                                })
                                .collect_view()
                                .into_any()
                        }}
                    </div>
                </div>
            </Show>
        </div>
    }
}

/// Fields of the selected action type. With `step` those of a step of the key's multi action, `v` is then
/// `{"action": <step>}`.
#[component]
pub fn ActionFields(v: Memo<Value>, #[prop(optional)] step: Option<usize>) -> impl IntoView {
    let st = use_store();
    let set = move |f: &'static str, val: Value| {
        edit_key(st, |k| match step {
            None => k["action"][f] = val,
            Some(i) => {
                if let Some(a) = k.pointer_mut(&format!("/action/actions/{i}")) {
                    a[f] = val;
                }
            }
        })
    };
    let own_display = Memo::new(move |_| step.is_none() && model::is_face(&v.get()["action"], &st.key.get()));
    let text_field = move |label: &'static str, f: &'static str, ph: &'static str| {
        view! {
            <label>
                <span>{label}</span>
                <input
                    placeholder=ph
                    prop:value=move || s(&v.get()["action"], f).to_string()
                    on:input=move |e| set(f, json!(event_target_value(&e)))
                />
            </label>
        }
    };
    let hint = |t: &'static str| view! { <p class="hint" style="margin:0">{t}</p> };
    let recording = RwSignal::new(false);
    let record = move |_| {
        recording.set(true);
        let handle: StoredValue<Option<WindowListenerHandle>, LocalStorage> = StoredValue::new_local(None);
        let h = window_event_listener(ev::keydown, move |e: web_sys::KeyboardEvent| {
            e.prevent_default();
            if matches!(e.key().as_str(), "Control" | "Shift" | "Alt" | "Meta") {
                return;
            }
            let mut parts = Vec::new();
            if e.ctrl_key() {
                parts.push("Ctrl".to_string());
            }
            if e.shift_key() {
                parts.push("Shift".into());
            }
            if e.alt_key() {
                parts.push("Alt".into());
            }
            if e.meta_key() {
                parts.push("Win".into());
            }
            let code = e.code();
            let mut k = code.trim_start_matches("Key").trim_start_matches("Digit").replace("Arrow", "");
            if let Some(n) = k.strip_prefix("Numpad") {
                k = format!("NumPad{n}");
            }
            parts.push(if k.chars().count() == 1 { k.to_uppercase() } else { k });
            set("keys", json!(parts.join("+")));
            recording.set(false);
            handle.update_value(|h| {
                if let Some(h) = h.take() {
                    h.remove();
                }
            });
        });
        handle.set_value(Some(h));
    };
    view! {
        {move || {
            let a = v.get()["action"].clone();
            let t = model::ui_type(&a);
            match t.as_str() {
                "hotkey" => view! {
                    {text_field(tr("Tasten"), "keys", "Ctrl+Shift+S")}
                    <div class="row">
                        <button on:click=record>{move || if recording.get() { tr("Drücke Kombination …") } else { tr("Aufnehmen") }}</button>
                    </div>
                    {hint(tr("z. B. Win+Shift+S, Ctrl+F2, Alt+NumPad 1, F13"))}
                }
                    .into_any(),
                "media" => {
                    let cur = s(&a, "keys").replace("Volumn", "Volume");
                    view! {
                        <label>
                            <span>{tr("Taste")}</span>
                            <Select
                                value=cur
                                options={model::MEDIA.iter().map(|(m, n)| (m.to_string(), tr(n).to_string())).collect::<Vec<_>>()}
                                on_change=move |v: String| set("keys", json!(v))
                            />
                        </label>
                    }
                        .into_any()
                }
                "open" => view! {
                    {text_field(tr("Pfad"), "path", "C:\\…\\app.exe --arg")}
                    {hint(tr("Programm (mit Argumenten), Datei, Ordner, .url/.lnk oder Kurzname wie chrome, calc."))}
                }
                    .into_any(),
                "game" => view! { <crate::games::GameField a=a step=step /> }.into_any(),
                "website" => text_field("URL", "url", "").into_any(),
                "command" => text_field(tr("Befehl"), "command", "").into_any(),
                "text" => view! {
                    <label>
                        <span>"Text"</span>
                        <textarea
                            rows="3"
                            prop:value=move || s(&v.get()["action"], "text").to_string()
                            on:input=move |e| set("text", json!(event_target_value(&e)))
                        ></textarea>
                    </label>
                }
                    .into_any(),
                "folder" => {
                    let pid = st.profile.get_untracked();
                    let (fs, cur) = st.cfg.with_untracked(|c| {
                        (
                            model::folders(c, &pid)
                                .into_iter()
                                .map(|id| { let l = model::page_label(c, &id, 0, false); (id, l) })
                                .collect::<Vec<_>>(),
                            s(&a, "page").to_string(),
                        )
                    });
                    let exists = st.cfg.with_untracked(|c| c["pages"].get(&cur).is_some());
                    let open = cur.clone();
                    view! {
                        <label>
                            <span>{tr("Ziel")}</span>
                            <Select
                                value=cur
                                options={
                                    let mut v = vec![(String::new(), tr("– neu anlegen –").to_string())];
                                    v.extend(fs);
                                    v
                                }
                                on_change=move |mut val: String| {
                                if val.is_empty() {
                                    let pid = st.profile.get_untracked();
                                    st.cfg.update(|c| val = model::new_page(c, &pid, true));
                                    if step.is_none() {
                                        edit_key(st, |k| {
                                            if s(k, "text").is_empty() {
                                                k["text"] = json!(tr("Ordner"));
                                            }
                                        });
                                    }
                                }
                                set("page", json!(val));
                            }
                            />
                        </label>
                        {exists.then(|| view! {
                            <div class="row">
                                <button on:click=move |_| st.goto(st.profile.get_untracked(), Some(open.clone()))>
                                    <i class="fa-solid fa-folder-open"></i> {tr(" Ordner öffnen")}
                                </button>
                            </div>
                        })}
                    }
                        .into_any()
                }
                "profile" => {
                    let cur = s(&a, "profile").to_string();
                    let ps: Vec<(String, String)> = st.cfg.with_untracked(|c| {
                        c["profiles"].as_object().map(|o| o.iter().map(|(id, p)| (id.clone(), s(p, "name").to_string())).collect()).unwrap_or_default()
                    });
                    view! {
                        <label>
                            <span>{tr("Profil")}</span>
                            <Select
                                value=cur
                                options={
                                    let mut v = vec![(String::new(), "–".to_string())];
                                    v.extend(ps);
                                    v
                                }
                                on_change=move |v: String| set("profile", json!(v))
                            />
                        </label>
                    }
                        .into_any()
                }
                "brightness" => {
                    let set_mode = s(&a, "mode") == "set";
                    view! {
                        <label>
                            <span>{tr("Modus")}</span>
                            <Select
                                value={if set_mode { "set" } else { "step" }.to_string()}
                                options=opts(&[("step", tr("+/- Schritt")), ("set", tr("Fester Wert"))])
                                on_change=move |v: String| set("mode", json!(v))
                            />
                        </label>
                        <label>
                            <span>{tr("Wert")}</span>
                            <input
                                type="number"
                                min="-100"
                                max="100"
                                prop:value=a["value"].as_i64().unwrap_or(10).to_string()
                                on:input=move |e| {
                                    if let Ok(n) = event_target_value(&e).parse::<i64>() {
                                        set("value", json!(n));
                                    }
                                }
                            />
                        </label>
                    }
                        .into_any()
                }
                "smallwindow" => {
                    let cur = a["mode"].as_i64().unwrap_or(1);
                    view! {
                        <label>
                            <span>{tr("Anzeige")}</span>
                            <Select
                                value=cur.to_string()
                                options={model::SMALL.iter().map(|(m, n)| (m.to_string(), tr(n).to_string())).collect::<Vec<_>>()}
                                on_change=move |v: String| set("mode", json!(v.parse::<i64>().unwrap_or(1)))
                            />
                        </label>
                        {(cur == 0).then(|| crate::gpu::select(st))}
                        {(cur == 2).then(|| hint(tr("Bei „Hintergrundbild“ wird das Bild der Taste gezeigt (breit, 2 Felder).")))}
                    }
                        .into_any()
                }
                "plugin" => {
                    match st.plugin_action(s(&a, "plugin")) {
                        Some((p, act)) => {
                            let state = if p["connected"].as_bool().unwrap_or(false) { tr("verbunden") } else { tr("startet …") };
                            let no_pi = if s(&act, "pi").is_empty() { tr(" · keine Einstellungen") } else { "" };
                            let look = move || {
                                let k = v.get();
                                if k["keep_icon"].as_bool().unwrap_or(false) {
                                    "own"
                                } else if k["fixed_look"].as_bool().unwrap_or(false) {
                                    "fixed"
                                } else {
                                    "plugin"
                                }
                            };
                            view! {
                                <p class="hint" style="margin:0">
                                    {tr("Plugin ")} <b>{s(&p, "name").to_string()}</b> " " {s(&p, "version").to_string()} " · " {state} {no_pi}
                                </p>
                                <label>
                                    <span>{tr("Darstellung")}</span>
                                    <Select
                                        value=Signal::derive(move || look().to_string())
                                        options=opts(&[
                                            ("plugin", tr("Vom Plugin (wechselt mit dem Status)")),
                                            ("fixed", tr("Fest, ohne Umschalten")),
                                            ("own", tr("Eigenes Bild behalten")),
                                        ])
                                        on_change=move |mode: String| {
                                            edit_key(st, |k| {
                                                if let Some(o) = k.as_object_mut() {
                                                    o.remove("keep_icon");
                                                    o.remove("fixed_look");
                                                }
                                                match mode.as_str() {
                                                    "own" => k["keep_icon"] = json!(true),
                                                    "fixed" => k["fixed_look"] = json!(true),
                                                    _ => {}
                                                }
                                            });
                                        }
                                    />
                                </label>
                                {move || match look() {
                                    "own" => Some(hint(tr("Bild und Text des Plugins ausblenden, die Taste zeigt ihr eigenes Bild (z. B. das Wallpaper).")).into_any()),
                                    "fixed" => Some(hint(tr("Die Taste wechselt ihr Bild nicht, wenn das Plugin umschaltet (z. B. Stummschalten bei Discord). Ohne eigenes Bild bleibt das Grundbild des Plugins.")).into_any()),
                                    _ => None,
                                }}
                            }
                                .into_any()
                        }
                        None => view! {
                            <p class="hint" style="margin:0">
                                {tr("Plugin ")} <b>{s(&a, "plugin").to_string()}</b> {tr(" ist nicht installiert. Im Marketplace suchen und installieren.")}
                            </p>
                        }
                            .into_any(),
                    }
                }
                _ => ().into_any(),
            }
        }}
        // own display: outside the block above, which is built anew on every change of the key; this one
        // only when "own clock" is switched on or off, so its fields keep focus while typing
        {move || own_display.get().then(|| crate::faces::fields(st, v))}
    }
}

/// The plugin's settings page (property inspector), talking to deckd's plugin WebSocket.
#[component]
fn PropertyInspector(v: Memo<Value>) -> impl IntoView {
    let st = use_store();
    let src = Memo::new(move |_| {
        let a = v.get()["action"].clone();
        if s(&a, "type") != "plugin" || s(&a, "actionid").is_empty() {
            return None;
        }
        let (p, act) = st.plugin_action(s(&a, "plugin"))?;
        let pi = s(&act, "pi");
        if pi.is_empty() {
            return None;
        }
        let port = st.plugins.with(|x| x["port"].as_u64().unwrap_or(0));
        let q = [
            ("address", "127.0.0.1".to_string()),
            ("port", port.to_string()),
            ("language", if i18n::get() == Lang::En { "en" } else { "de_DE" }.into()),
            ("uuid", s(&a, "plugin").into()),
            ("actionid", s(&a, "actionid").into()),
            ("key", st.key.get()),
            ("controller", "Keypad".into()),
            ("device", "D200".into()),
            ("softwareVersion", "3.4.16".into()),
            ("isInMultiAction", "false".into()),
            ("multiActionState", "0".into()),
        ]
        .iter()
        .map(|(k, v)| format!("{k}={}", api::enc(v)))
        .collect::<Vec<_>>()
        .join("&");
        Some(format!("/plugins/{}/{}?{q}", api::enc(s(&p, "folder")), pi))
    });
    let on_load = |e: ev::Event| {
        // thin scrollbars and the colours of the app (style.css --panel, --field, --line) instead of the
        // grey of the plugin's own stylesheet
        let css = concat!(
            "::-webkit-scrollbar{width:4px;height:4px}::-webkit-scrollbar-thumb{background:rgba(255,255,255,.38)}::-webkit-scrollbar-track,::-webkit-scrollbar-corner{background:transparent}",
            "html,body{background:#0b0b0b}",
            "input:not([type=checkbox]):not([type=radio]):not([type=range]):not([type=color]),select,textarea,button",
            "{background-color:#0e0e0e;border:1px solid rgba(255,255,255,.16);border-radius:0;color:#e8e8e8}",
        );
        let doc =
            e.target().and_then(|t| t.dyn_into::<web_sys::HtmlIFrameElement>().ok()).and_then(|f| f.content_document());
        if let Some(d) = doc
            && let (Some(h), Ok(style)) = (d.head(), d.create_element("style"))
        {
            style.set_text_content(Some(css));
            let _ = h.append_child(&style);
            // the plugin's dropdowns in the style of the app
            if let Ok(js) = d.create_element("script") {
                js.set_text_content(Some(include_str!("pi_select.js")));
                let _ = h.append_child(&js);
            }
        }
    };
    view! {
        {move || src.get().map(|u| view! { <iframe id="pi" src=u on:load=on_load></iframe> })}
    }
}

#[component]
fn PagePane() -> impl IntoView {
    let st = use_store();
    let info = Memo::new(move |_| {
        let (p, pg) = (st.profile.get(), st.page.get());
        st.cfg.with(|c| {
            let main = model::profile_pages(c, &p);
            let i = main.iter().position(|x| *x == pg);
            let placeholder = if i.is_none() { model::folder_name(c, &pg, true) } else { model::page_default(c, &pg) };
            let kind = match i {
                None => tr("Ordner (über eine Taste erreichbar)").to_string(),
                Some(i) => trf!("Seite {} von {}", i + 1, main.len()),
            };
            (
                s(&c["pages"][&pg], "name").to_string(),
                placeholder,
                kind,
                model::used(c, &pg),
                i.is_some() && main.len() < 2,
            )
        })
    });
    let delete = move || {
        let (p, pg) = (st.profile.get_untracked(), st.page.get_untracked());
        let label = st.cfg.with_untracked(|c| model::page_label(c, &pg, 0, false));
        st.cfg.update(|c| {
            c["pages"].as_object_mut().map(|o| o.remove(&pg));
            if let Some(a) = c["profiles"][&p]["pages"].as_array_mut() {
                a.retain(|x| x != &json!(pg));
            }
        });
        st.goto(p, None);
        st.toast(&trf!("{} gelöscht", label), false, None);
    };
    view! {
        <div class="pane" id="panePage">
            <div class="grp">{tr("Seite")}</div>
            <label>
                <span>"Name"</span>
                <input
                    placeholder=move || info.get().1
                    prop:value=move || info.get().0
                    on:input=move |e| {
                        let v = event_target_value(&e).trim().to_string();
                        let pg = st.page.get_untracked();
                        st.edit(|c| {
                            if v.is_empty() {
                                c["pages"][&pg].as_object_mut().map(|o| o.remove("name"));
                            } else {
                                c["pages"][&pg]["name"] = json!(v);
                            }
                        });
                    }
                />
            </label>
            <dl class="kv" style="margin:0">
                <dt>{tr("Art")}</dt>
                <dd>{move || info.get().2}</dd>
                <dt>{tr("Belegt")}</dt>
                <dd>{move || trf!("{}/14 Tasten", info.get().3)}</dd>
            </dl>
            <div class="row">
                <ConfirmButton label=tr("Seite löschen") confirm=tr("Wirklich löschen?") disabled=Signal::derive(move || info.get().4) on=delete />
            </div>
            <p class="hint" style="margin:0">
                {tr("Neue Seiten mit ")} <b>"+"</b> {tr(" im Seitenstreifen unten, Reihenfolge dort per Ziehen ändern.")}
            </p>
            <crate::wallpaper::Library />
        </div>
    }
}

#[component]
fn ProfilePane() -> impl IntoView {
    let st = use_store();
    let prof = Memo::new(move |_| {
        let p = st.profile.get();
        st.cfg.with(|c| {
            (
                s(&c["profiles"][&p], "name").to_string(),
                s(&c["profiles"][&p], "app").to_string(),
                s(c, "default_profile") == p,
                c["profiles"].as_object().map_or(0, |o| o.len()),
            )
        })
    });
    let add = move |_| {
        let pid = model::uuid();
        st.cfg.update(|c| {
            c["profiles"][&pid] = json!({"name": tr("Neues Profil"), "app": "", "pages": []});
            let page = model::new_page(c, &pid, false);
            c["profiles"][&pid]["pages"] = json!([page]);
        });
        st.goto(pid, None);
        st.toast(tr("Profil angelegt – Namen rechts eintragen"), false, None);
    };
    let export = move |_| {
        let (pid, name) = (st.profile.get_untracked(), prof.get_untracked().0);
        spawn_local(async move {
            // the file is written from deckd's config: send what is still only here first
            st.flush().await;
            match api::get_bytes(&format!("/api/profiles/export?profile={}", api::enc(&pid))).await {
                Ok(data) => {
                    api::download(&data, "application/zip", &format!("{}.deckprofile", model::file_stem(&name)))
                }
                Err(e) => st.log(&trf!("Export fehlgeschlagen: {}", e), true, true, None),
            }
        });
    };
    let delete = move || {
        let pid = st.profile.get_untracked();
        let name = st.cfg.with_untracked(|c| s(&c["profiles"][&pid], "name").to_string());
        st.cfg.update(|c| {
            if let Some(o) = c["pages"].as_object_mut() {
                o.retain(|_, p| s(p, "profile") != pid);
            }
            c["profiles"].as_object_mut().map(|o| o.remove(&pid));
            if s(c, "default_profile") == pid {
                let first = c["profiles"].as_object().and_then(|o| o.keys().next().cloned()).unwrap_or_default();
                c["default_profile"] = json!(first);
            }
            // keys elsewhere that switched to this profile now point nowhere
            if let Some(pages) = c["pages"].as_object_mut() {
                for p in pages.values_mut() {
                    if let Some(ks) = p["keys"].as_object_mut() {
                        for k in ks.values_mut() {
                            if s(&k["action"], "type") == "profile" && s(&k["action"], "profile") == pid {
                                k.as_object_mut().map(|o| o.remove("action"));
                            }
                        }
                    }
                }
            }
        });
        let def = st.cfg.with_untracked(|c| s(c, "default_profile").to_string());
        st.goto(def, None);
        st.toast(&trf!("Profil „{}“ gelöscht", name), false, None);
    };
    view! {
        <div class="pane" id="paneProf">
            <div class="grp">{tr("Profil")}</div>
            <label>
                <span>"Name"</span>
                <input
                    prop:value=move || prof.get().0
                    on:input=move |e| {
                        let (v, p) = (event_target_value(&e), st.profile.get_untracked());
                        st.edit(|c| c["profiles"][&p]["name"] = json!(v));
                    }
                />
            </label>
            <label>
                <span>{tr("App (auto)")}</span>
                <input
                    placeholder="C:\\…\\app.exe – optional"
                    prop:value=move || prof.get().1
                    on:change=move |e| {
                        let v = event_target_value(&e).trim().trim_matches('"').to_string();
                        let p = st.profile.get_untracked();
                        st.edit(|c| c["profiles"][&p]["app"] = json!(v));
                    }
                />
            </label>
            <crate::games::AppOfGame
                app=Signal::derive(move || prof.get().1)
                on_pick=move |v: String| {
                    let p = st.profile.get_untracked();
                    st.edit(|c| c["profiles"][&p]["app"] = json!(v));
                }
            />
            <p class="hint" style="margin:0">
                {tr("Mit App-Pfad schaltet das Deck automatisch auf dieses Profil, solange die App im Vordergrund ist.")}
            </p>
            <div class="row">
                <button
                    disabled=move || prof.get().2
                    on:click=move |_| {
                        let p = st.profile.get_untracked();
                        st.edit(|c| c["default_profile"] = json!(p));
                        st.toast(&trf!("Start-Profil: {}", prof.get_untracked().0), false, None);
                    }
                >
                    {tr("Als Start-Profil")}
                </button>
                <ConfirmButton label=tr("Löschen") confirm=tr("Wirklich löschen?") disabled=Signal::derive(move || prof.get().3 < 2) on=delete />
            </div>
            <div class="grp">{tr("Datei")}</div>
            <div class="row">
                <button on:click=export>
                    <i class="fa-solid fa-file-export"></i> {tr(" Exportieren")}
                </button>
                // the file input and its handler live in the rail's import menu
                <button on:click=move |_| crate::rail::click_input("fileUlanzi")>
                    <i class="fa-solid fa-file-import"></i> {tr(" Importieren")}
                </button>
            </div>
            <p class="hint" style="margin:0">
                {tr("Exportieren speichert das Profil mit Seiten, Bildern und eigenen Anzeigen als .deckprofile. Importieren übernimmt ein Profil aus einer .deckprofile- oder .ulanziDeckProfile-Datei. Plugin-Einstellungen sind enthalten – vor dem Teilen prüfen.")}
            </p>
            <div class="grp">{tr("Neu")}</div>
            <div class="row">
                <button on:click=add>
                    <i class="fa-solid fa-plus"></i> {tr(" Neues Profil")}
                </button>
            </div>
            <p class="hint" style="margin:0">{tr("Profile wechselst du oben über die Auswahl.")}</p>
        </div>
    }
}
