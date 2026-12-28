//! Own displays (wide key: mode 3 of the small window, other keys: action `face`): the installed
//! displays of the key's size to choose from, the settings of the chosen one, the state of its data
//! sources, import and export. Reference for authors: WATCHFACES.md.

use std::time::Duration;

use i18n::{tr, trf};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;
use crate::model::{self, WIDE, s};
use crate::panel::edit_key;
use crate::select::{Select, Switch};
use crate::store::Store;

/// Install a `.deckface` or an SVG and show it on the selected key if it has the key's size. A display with
/// the same id is replaced only after the question in the key panel (`face_ask`).
pub fn import(st: Store, f: web_sys::File, replace: bool) {
    spawn_local(async move {
        let q = format!("/api/faces/import?name={}{}", api::enc(&f.name()), if replace { "&replace=1" } else { "" });
        match api::post_raw(&q, f.clone()).await {
            Ok(r) if r["error"] == "exists" => {
                let v = |k| Some(s(&r, k)).filter(|v| !v.is_empty()).unwrap_or("–").to_string();
                let msg = trf!(
                    "„{}“ ist schon installiert ({}). Durch {} ersetzen?",
                    s(&r, "name"),
                    v("installed"),
                    v("version")
                );
                // the question is part of the own-display fields: make sure the key shows them
                let wide = st.key.get_untracked() == WIDE;
                edit_key(st, |k| own_display(k, wide));
                st.face_ask.set(Some((f, msg)));
            }
            Ok(r) if r["error"].is_null() && r["id"].is_string() => {
                st.face_ask.set(None);
                st.face_bust.update(|n| *n += 1);
                st.load_faces().await;
                let id = s(&r, "id");
                let size =
                    st.faces.with_untracked(|l| l.iter().find(|f| f["id"] == id).map(|f| s(f, "size").to_string()));
                match size.as_deref() {
                    Some("wide") if st.key.get_untracked() != WIDE => st.toast(
                        tr("Anzeige installiert. Sie ist für die breite Taste gemacht und passt nicht auf diese Taste."),
                        true,
                        None,
                    ),
                    Some("key") if st.key.get_untracked() == WIDE => st.toast(
                        tr("Anzeige installiert. Sie ist für normale Tasten gemacht und passt nicht auf die breite Taste."),
                        true,
                        None,
                    ),
                    _ => {
                        use_face(st, id);
                        st.toast(tr("Anzeige übernommen."), false, None);
                    }
                }
            }
            Ok(r) => st.toast(&trf!("Anzeige: {}", s(&r, "error")), true, None),
            Err(e) => st.toast(&trf!("Anzeige: {}", e), true, None),
        }
    });
}

/// First click: arm `key` for 3 seconds (false). Second click within that time: true.
fn confirmed(armed: RwSignal<Option<String>>, key: &str) -> bool {
    if armed.get_untracked().as_deref() == Some(key) {
        armed.set(None);
        return true;
    }
    armed.set(Some(key.to_string()));
    let key = key.to_string();
    set_timeout(
        move || {
            let _ = armed.try_update(|a| {
                if a.as_deref() == Some(&key) {
                    *a = None
                }
            });
        },
        Duration::from_secs(3),
    );
    false
}

/// Icon, title and one line of explanation of an entry under "Bearbeiten und weitergeben".
fn tool(icon: &str, title: &'static str, text: &'static str) -> impl IntoView + use<> {
    view! {
        <i class=format!("fa-solid {icon}")></i>
        <span><b>{title}</b><small>{text}</small></span>
    }
}

/// Does a JSON list contain this text?
fn has(list: &Value, x: &str) -> bool {
    list.as_array().is_some_and(|l| l.iter().any(|v| v == x))
}

/// Give a display its second view (a press on the key switches), or take it away (None).
fn set_alt(st: Store, id: String, svg: Option<web_sys::File>) {
    spawn_local(async move {
        let q = format!("/api/faces/alt?id={}", api::enc(&id));
        let r = match svg {
            Some(f) => api::post_raw(&q, f).await,
            None => api::post_raw(&q, "").await,
        };
        match r {
            Ok(r) if r["error"].is_null() => {
                st.load_faces().await;
                st.face_tick.update(|n| *n = n.wrapping_add(1));
            }
            Ok(r) => st.toast(&trf!("Anzeige: {}", s(&r, "error")), true, None),
            Err(e) => st.toast(&trf!("Anzeige: {}", e), true, None),
        }
    });
}

/// The key's action becomes "own display" (on the wide key: its small window), keeping it if it is one
/// already.
fn own_display(k: &mut Value, wide: bool) {
    if !model::is_face(&k["action"], if wide { WIDE } else { "" }) {
        k["action"] = if wide { json!({"type": "smallwindow", "mode": 3}) } else { json!({"type": "face"}) };
    }
}

/// Show display `id` on the selected key ("" = the built-in clock). The values of another display go.
fn use_face(st: Store, id: &str) {
    let wide = st.key.get_untracked() == WIDE;
    edit_key(st, |k| {
        own_display(k, wide);
        if s(&k["action"], "face") == id {
            return;
        }
        if let Some(o) = k["action"].as_object_mut() {
            o.remove("settings");
            if id.is_empty() {
                o.remove("face");
            } else {
                o.insert("face".into(), json!(id));
            }
        }
    });
}

/// A value as text for an input (strings as they are, numbers and the rest as JSON).
fn text_of(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(t) => t.clone(),
        v => v.to_string(),
    }
}

/// Fields for the own display of the selected key. `v`: the key.
pub fn fields(st: Store, v: Memo<Value>) -> impl IntoView {
    let size = Memo::new(move |_| model::face_size(&st.key.get()));
    if !st.faces_loaded.get_value() {
        spawn_local(async move { st.load_faces().await });
    }
    let face = Memo::new(move |_| s(&v.get()["action"], "face").to_string());
    let cur = Memo::new(move |_| {
        let id = face.get();
        st.faces.with(|l| l.iter().find(|f| f["id"] == id.as_str()).cloned())
    });
    // only the id: the list reloads when the local-network switch changes, the status lines should not
    let with_sources = Memo::new(move |_| {
        cur.with(|f| {
            f.as_ref()
                .filter(|f| f["sources"].as_array().is_some_and(|a| !a.is_empty()))
                .map(|f| (s(f, "id").to_string(), f["hosts"].as_array().is_some_and(|h| !h.is_empty())))
        })
    });
    let file_input: NodeRef<leptos::html::Input> = NodeRef::new();
    let alt_input: NodeRef<leptos::html::Input> = NodeRef::new();
    let shows_load = Memo::new(move |_| cur.with(|f| f.as_ref().is_some_and(|f| has(&f["sensors"], "system"))));
    let has_alt = Memo::new(move |_| cur.with(|f| f.as_ref().is_some_and(|f| f["alt"] == true)));
    let del_armed = RwSignal::new(None::<String>);
    // no display has this id (ids have no spaces)
    const ALT: &str = "second view";
    let alt_armed = move || del_armed.get().as_deref() == Some(ALT);

    let tile = move |f: Value| {
        let id = s(&f, "id").to_string();
        let broken = f.get("error").is_some_and(|e| !e.is_null());
        let name = s(&f, "name").to_string();
        let used = f["used"].as_u64().unwrap_or(0);
        let hosts: Vec<String> =
            f["hosts"].as_array().into_iter().flatten().filter_map(|h| h.as_str().map(str::to_string)).collect();
        let title = if broken {
            s(&f, "error").to_string()
        } else {
            let mut t = name.clone();
            for part in [s(&f, "version"), s(&f, "author")] {
                if !part.is_empty() {
                    t += &format!(" · {part}");
                }
            }
            if !hosts.is_empty() {
                t += &format!("\n{}", trf!("Ruft ab: {}", hosts.join(", ")));
            }
            t
        };
        let del_title =
            if used > 0 { trf!("Löschen (auf {} Tasten benutzt)", used) } else { tr("Löschen").to_string() };
        let src = format!("/api/faces/preview.png?id={}&b={}", api::enc(&id), st.face_bust.get_untracked());
        let (id_cur, id_pick, id_arm, id_del, id_lbl) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let del = move |e: leptos::ev::MouseEvent| {
            e.stop_propagation();
            if !confirmed(del_armed, &id_del) {
                return;
            }
            let id = id_del.clone();
            spawn_local(async move {
                match api::post("/api/faces/delete", &json!({"id": id})).await {
                    Ok(r) if r["error"].is_null() => {
                        if face.get_untracked() == id {
                            use_face(st, "");
                        }
                        st.load_faces().await;
                    }
                    Ok(r) => st.toast(&trf!("Anzeige: {}", s(&r, "error")), true, None),
                    Err(e) => st.toast(&trf!("Anzeige: {}", e), true, None),
                }
            });
        };
        view! {
            <div
                class="wp"
                class:cur=move || face.get() == id_cur
                class:broken=broken
                title=title
                on:click=move |_| {
                    if !broken {
                        use_face(st, &id_pick);
                    }
                }
            >
                <img loading="lazy" alt="" src=src />
                <span>{name}</span>
                <button
                    class="x"
                    class:arm=move || del_armed.get().as_deref() == Some(&id_arm)
                    title=del_title
                    on:click=del
                >
                    {move || {
                        if del_armed.get().as_deref() == Some(&id_lbl) {
                            tr("Löschen?").into_any()
                        } else {
                            view! { <i class="fa-solid fa-xmark"></i> }.into_any()
                        }
                    }}
                </button>
            </div>
        }
    };

    let fits = move |f: &Value| f.get("error").is_some_and(|e| !e.is_null()) || s(f, "size") == size.get();
    view! {
        <div class="wps faces" class:key=move || size.get() == "key">
            <div class="wp" class:cur=move || face.get().is_empty() on:click=move |_| use_face(st, "")>
                <img loading="lazy" alt="" src=move || format!("/api/faces/preview.png?id=&size={}", size.get()) />
                <span>{tr("Standard-Uhr")}</span>
            </div>
            // only displays of the key's size (and broken ones, so they can be deleted)
            {move || st.faces.get().into_iter().filter(fits).map(tile).collect_view()}
            <div
                class="wp add"
                title=move || if size.get() == "key" {
                    tr(".deckface oder SVG (196 × 196), auch per Drag & Drop auf die Taste")
                } else {
                    tr(".deckface oder SVG, auch per Drag & Drop auf die breite Taste")
                }
                on:click=move |_| { if let Some(i) = file_input.get() { i.click(); } }
            >
                <div class="plus"><i class="fa-solid fa-plus"></i></div>
                <span>{tr("Anzeige laden")}</span>
            </div>
            {move || {
                // read the list first: that is what makes this follow it
                let none = !st.faces.with(|l| l.iter().any(fits)) && st.faces_loaded.get_value();
                none.then(|| {
                    let t = if size.get() == "key" {
                        tr("Noch keine Anzeige für normale Tasten installiert. Eine .deckface auf die Taste ziehen oder „Anzeige laden“.")
                    } else {
                        tr("Noch keine Anzeige für die breite Taste installiert. Eine .deckface auf die Taste ziehen oder „Anzeige laden“.")
                    };
                    view! { <p class="hint">{t}</p> }
                })
            }}
        </div>
        {move || st.face_ask.get().map(|(_, msg)| {
            view! {
                <p class="hint" style="margin:0">{msg}</p>
                <div class="row">
                    <button on:click=move |_| {
                        if let Some((f, _)) = st.face_ask.get_untracked() {
                            import(st, f, true);
                        }
                    }>{tr("Ersetzen")}</button>
                    <button on:click=move |_| st.face_ask.set(None)>{tr("Abbrechen")}</button>
                </div>
            }
        })}
        {move || cur.get().map(|f| about(&f))}
        <label>
            <span>{tr("Sekunden anzeigen")}</span>
            <input
                type="checkbox"
                prop:checked=move || v.get()["action"]["seconds"].as_bool().unwrap_or(false)
                on:change=move |e| {
                    let on = event_target_checked(&e);
                    edit_key(st, |k| k["action"]["seconds"] = json!(on));
                }
            />
        </label>
        {move || cur.with(Option::is_some).then(|| view! {
            <label>
                <span>{tr("Zweite Ansicht")}</span>
                <button
                    title=tr("SVG wählen. Ein Druck auf die Taste wechselt dann zwischen den beiden Ansichten.")
                    on:click=move |_| { if let Some(i) = alt_input.get() { i.click(); } }
                >
                    {move || if has_alt.get() { tr("Ersetzen …") } else { tr("SVG laden …") }}
                </button>
                {move || has_alt.get().then(|| view! {
                    <button
                        class="icon"
                        class:arm=alt_armed
                        title=tr("Zweite Ansicht entfernen")
                        on:click=move |_| {
                            if confirmed(del_armed, ALT) {
                                set_alt(st, face.get_untracked(), None);
                            }
                        }
                    >
                        {move || if alt_armed() {
                            tr("Entfernen?").into_any()
                        } else {
                            view! { <i class="fa-solid fa-xmark"></i> }.into_any()
                        }}
                    </button>
                })}
            </label>
        })}
        {move || has_alt.get().then(|| view! {
            <p class="hint" style="margin:0">{tr("Ein Druck auf die Taste wechselt zwischen den beiden Ansichten.")}</p>
        })}
        {move || cur.get().map(|f| settings_form(st, v, &f))}
        {move || shows_load.get().then(|| crate::gpu::select(st))}
        {move || with_sources.get().map(|(id, net)| sources(st, id, net))}
        // everything for making and passing on displays; rarely needed, so folded away
        <details class="tools">
            <summary class="grp">
                <i class="fa-solid fa-chevron-right"></i>
                {tr("Bearbeiten und weitergeben")}
            </summary>
            {move || {
                let id = face.get();
                (!id.is_empty()).then(|| {
                    let open = id.clone();
                    view! {
                        <a
                            class="mi"
                            href=move || format!("/api/faces/export?page={}&key={}", api::enc(&st.page.get()), st.key.get())
                            download=format!("{id}.deckface")
                        >
                            {tool("fa-download", tr("Als .deckface speichern"), tr("Zum Weitergeben, mit den Einstellungen dieser Taste"))}
                        </a>
                        <a class="mi" on:click=move |_| api::post_bg("/api/faces/open", json!({"id": open.clone()}))>
                            {tool("fa-folder-open", tr("Ordner öffnen"), tr("Dateien dieser Anzeige bearbeiten"))}
                        </a>
                    }
                })
            }}
            <a class="mi" href=move || format!("/api/faces/skeleton.deckface?size={}", size.get()) download=tr("meine-anzeige.deckface")>
                {tool("fa-file-circle-plus", tr("Gerüst herunterladen"), tr("Leere .deckface für eine eigene Anzeige"))}
            </a>
            <a class="mi" href=move || format!("/api/clock-template.svg?size={}", size.get()) download=tr("uhr-vorlage.svg")>
                {tool("fa-file-code", tr("Vorlage herunterladen"), tr("Die Standard-Uhr als SVG"))}
            </a>
            <p class="hint">{tr("Aufbau und Platzhalter stehen in WATCHFACES.md.")}</p>
        </details>
        <input
            type="file"
            accept=".deckface,.svg,image/svg+xml"
            class="hidden"
            node_ref=file_input
            on:change=move |e| {
                let inp: web_sys::HtmlInputElement = event_target(&e);
                if let Some(f) = inp.files().and_then(|f| f.get(0)) {
                    import(st, f, false);
                }
                inp.set_value("");
            }
        />
        <input
            type="file"
            accept=".svg,image/svg+xml"
            class="hidden"
            node_ref=alt_input
            on:change=move |e| {
                let inp: web_sys::HtmlInputElement = event_target(&e);
                if let Some(f) = inp.files().and_then(|f| f.get(0)) {
                    set_alt(st, face.get_untracked(), Some(f));
                }
                inp.set_value("");
            }
        />
    }
}

/// What the chosen display does: hosts it fetches from, problems in its face.json.
fn about(f: &Value) -> impl IntoView + use<> {
    let hosts: Vec<&str> = f["hosts"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let hosts = (!hosts.is_empty()).then(|| trf!("Ruft ab: {}", hosts.join(", ")));
    let problems: Vec<&str> = f["problems"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let problems = (!problems.is_empty()).then(|| problems.join(" · "));
    // the same text either way (only the colour changes), so the switch below does not move when it is clicked
    let local: Vec<&str> = f["local_hosts"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let local = (!local.is_empty()).then(|| {
        (
            trf!("Fragt Geräte im lokalen Netz ab ({}), siehe „Lokales Netz“ unten.", local.join(", ")),
            f["local"] != true,
        )
    });
    view! {
        {hosts.map(|h| view! { <p class="hint" style="margin:0">{h}</p> })}
        {local.map(|(l, warn)| view! { <p class="hint" class:warn=warn style="margin:0">{l}</p> })}
        {problems.map(|p| view! { <p class="hint warn" style="margin:0">{p}</p> })}
    }
}

/// One field per setting of the display. Values go into the key (`action.settings`); an empty field means
/// the display's default.
fn settings_form(st: Store, v: Memo<Value>, f: &Value) -> impl IntoView + use<> {
    let defs = f["settings"].as_array().cloned().unwrap_or_default();
    (!defs.is_empty()).then(|| {
        view! {
            <div class="grp">{tr("Einstellungen")}</div>
            {defs.into_iter().map(|d| setting_field(st, v, d)).collect_view()}
        }
    })
}

fn setting_field(st: Store, v: Memo<Value>, d: Value) -> impl IntoView {
    let id = s(&d, "id").to_string();
    let label = d["label"].as_str().filter(|l| !l.trim().is_empty()).unwrap_or(&id).to_string();
    let ty = d["type"].as_str().unwrap_or("text").to_string();
    let default = if matches!(ty.as_str(), "file" | "secret") { String::new() } else { text_of(&d["default"]) };
    let id_get = id.clone();
    let val = move || text_of(&v.get()["action"]["settings"][&id_get]);
    // Copy, so every handler below can take it
    let id_set = StoredValue::new(id.clone());
    let set = move |x: Option<Value>| {
        let id = id_set.get_value();
        edit_key(st, |k| match x {
            Some(x) => k["action"]["settings"][&id] = x,
            None => {
                if let Some(o) = k["action"]["settings"].as_object_mut() {
                    o.remove(&id);
                }
            }
        });
    };
    let input = match ty.as_str() {
        "number" => view! {
            <input
                type="number"
                placeholder=default
                min=text_of(&d["min"])
                max=text_of(&d["max"])
                step=Some(text_of(&d["step"])).filter(|s| !s.is_empty()).unwrap_or_else(|| "any".into())
                prop:value=val
                on:input=move |e| {
                    let t = event_target_value(&e);
                    if t.trim().is_empty() {
                        set(None);
                    } else if let Ok(n) = t.trim().parse::<f64>() {
                        set(Some(if n.fract() == 0.0 && n.abs() < 1e15 { json!(n as i64) } else { json!(n) }));
                    }
                }
            />
        }
        .into_any(),
        "select" => {
            let opts: Vec<(Value, String)> = d["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| match o.get("value") {
                    Some(val) => (val.clone(), o["label"].as_str().map_or_else(|| text_of(val), str::to_string)),
                    None => (o.clone(), text_of(o)),
                })
                .collect();
            let opts2 = opts.clone();
            let cur = text_of(&v.get_untracked()["action"]["settings"][&id]);
            let cur = if cur.is_empty() { default.clone() } else { cur };
            let at = opts.iter().position(|(val, _)| text_of(val) == cur).unwrap_or(0).to_string();
            let list: Vec<(String, String)> =
                opts.into_iter().enumerate().map(|(i, (_, l))| (i.to_string(), l)).collect();
            view! {
                <Select
                    value=at
                    options=list
                    on_change=move |i: String| {
                        if let Some((val, _)) = i.parse::<usize>().ok().and_then(|i| opts2.get(i)) {
                            set(Some(val.clone()));
                        }
                    }
                />
            }
            .into_any()
        }
        "color" => {
            let fallback = if default.is_empty() { "#ffffff".to_string() } else { default };
            view! {
                <input
                    type="color"
                    prop:value=move || Some(val()).filter(|c| !c.is_empty()).unwrap_or_else(|| fallback.clone())
                    on:input=move |e| set(Some(json!(event_target_value(&e))))
                />
            }
            .into_any()
        }
        // a token: stored in the key like every value, shown as dots, never exported
        "secret" => view! {
            <input
                type="password"
                autocomplete="off"
                prop:value=val
                on:input=move |e| {
                    let t = event_target_value(&e);
                    set((!t.is_empty()).then(|| json!(t)));
                }
            />
        }
        .into_any(),
        "file" => view! {
            <input
                placeholder=tr("Pfad zur Datei")
                prop:value=val
                on:input=move |e| {
                    let t = event_target_value(&e);
                    set((!t.trim().is_empty()).then(|| json!(t.trim())));
                }
            />
            <button
                class="icon"
                title=tr("Datei wählen")
                on:click=move |_| {
                    spawn_local(async move {
                        if let Ok(r) = api::post("/api/pick-file", &json!({})).await
                            && let Some(p) = r["path"].as_str()
                        {
                            set(Some(json!(p)));
                        }
                    })
                }
            >
                <i class="fa-solid fa-folder-open"></i>
            </button>
        }
        .into_any(),
        _ => view! {
            <input
                placeholder=default
                prop:value=val
                on:input=move |e| {
                    let t = event_target_value(&e);
                    set((!t.is_empty()).then(|| json!(t)));
                }
            />
        }
        .into_any(),
    };
    view! {
        <label title=id>
            <span>{label}</span>
            {input}
        </label>
    }
}

/// One line per data source of the key's display ("poe.ninja · vor 3 min"), reloaded every few seconds
/// while shown, and "Jetzt abrufen".
/// Allow the display to reach the local network (router, NAS, Home Assistant …). The choice is per display, for
/// every key that shows it; deckd enforces it when fetching (crates/deckd/src/datasrc.rs).
fn local_switch(st: Store, id: String, reload: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let on = Memo::new({
        let id = id.clone();
        move |_| st.faces.with(|l| l.iter().any(|f| f["id"] == id.as_str() && f["local"] == true))
    });
    let busy = RwSignal::new(false);
    let id = StoredValue::new(id);
    let toggle = move |want: bool| {
        busy.set(true);
        spawn_local(async move {
            match api::post("/api/faces/local", &json!({"id": id.get_value(), "on": want})).await {
                Ok(_) => st.load_faces().await,
                Err(e) => st.toast(&e, true, None),
            }
            busy.try_set(false);
            reload();
        });
    };
    view! {
        <label>
            <span>{tr("Lokales Netz")}</span>
            <Switch
                on=on.into()
                disabled=busy.into()
                title=tr("Diese Anzeige darf Geräte im lokalen Netz abfragen (Router, NAS, localhost …)")
                toggle=toggle
            />
        </label>
        <p class="hint" style="margin:0">
            {tr("Gilt für alle Tasten mit dieser Anzeige. Nur für Anzeigen freigeben, denen du vertraust.")}
        </p>
    }
}

/// `net`: the display fetches something (else there is no network to allow).
fn sources(st: Store, id: String, net: bool) -> impl IntoView {
    let status = RwSignal::new(Value::Null);
    let load = move || {
        spawn_local(async move {
            let q =
                format!("/api/faces/status?page={}&key={}", api::enc(&st.page.get_untracked()), st.key.get_untracked());
            if let Ok(r) = api::get(&q).await {
                status.set(r);
            }
        })
    };
    // the first look waits for the editor's last change to reach deckd (save_soon)
    set_timeout(load, Duration::from_millis(900));
    if let Ok(h) = set_interval_with_handle(load, Duration::from_secs(5)) {
        on_cleanup(move || h.clear());
    }
    let refresh = move |_| {
        spawn_local(async move {
            let body = json!({"page": st.page.get_untracked(), "key": st.key.get_untracked()});
            let _ = api::post("/api/faces/refresh", &body).await;
            gloo_timers::future::TimeoutFuture::new(1500).await;
            load();
        })
    };
    // sources that read this computer are always fresh, only the others can be fetched on request
    let fetches = Memo::new(move |_| {
        status.with(|v| v["sources"].as_array().is_some_and(|l| l.iter().any(|x| x["sensor"].is_null())))
    });
    let row = |src: &Value| {
        let what = match (src["host"].as_str(), src["sensor"].as_str()) {
            (Some(h), _) => h.to_string(),
            (_, Some("system")) => tr("Auslastung dieses PCs").to_string(),
            (_, Some("media")) => tr("Medienwiedergabe").to_string(),
            (_, Some("game")) => tr("laufendes Spiel").to_string(),
            _ if src["file"] == true => tr("lokale Datei").to_string(),
            _ => String::new(),
        };
        let name = if what.is_empty() { s(src, "id").to_string() } else { format!("{} · {what}", s(src, "id")) };
        let (state, bad) = if let Some(e) = src["error"].as_str() {
            (e.to_string(), true)
        } else if src["busy"] == true {
            (tr("lädt …").to_string(), false)
        } else if src["sensor"].is_string() {
            ("live".to_string(), false)
        } else {
            match src["age"].as_u64() {
                Some(0) | None => (tr("gerade eben").to_string(), false),
                Some(m) => (trf!("vor {} min", m), false),
            }
        };
        view! {
            <div class="src">
                <b>{name}</b>
                <span class:warn=bad title=state.clone()>{state.clone()}</span>
            </div>
        }
    };
    view! {
        <div class="grp">
            {tr("Datenquellen")}
            {move || fetches.get().then(|| view! {
                <button class="icon" title=tr("Jetzt abrufen") on:click=refresh>
                    <i class="fa-solid fa-rotate"></i>
                </button>
            })}
        </div>
        // above the status lines: those change height while loading, the switch must not move under the pointer
        {net.then(|| local_switch(st, id, load))}
        <div class="srcs">
            {move || status.with(|v| v["sources"].as_array().into_iter().flatten().map(row).collect_view())}
        </div>
    }
}
