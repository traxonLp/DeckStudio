//! Marketplace (plugins, profiles, icon packs), icon packs for a key, and the info card of a plugin or
//! marketplace item. Ported from the former studio.html.

use i18n::{Lang, tr, trf};
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use crate::api;
use crate::model::{self, WIDE, s};
use crate::panel::ConfirmButton;
use crate::select::{Select, opts};
use crate::store::{InfoWhat, Over, Store, use_store};

/// Dark backdrop with a box; a click on the backdrop closes it.
#[component]
pub fn Modal(
    #[prop(into)] class: String,
    #[prop(optional, into)] style: String,
    on_close: impl Fn() + 'static,
    children: Children,
) -> impl IntoView {
    view! {
        <div
            class="modal"
            style=style
            on:click=move |e: ev::MouseEvent| {
                if e.target() == e.current_target() {
                    on_close();
                }
            }
        >
            <div class=format!("box frame {class}")>{children()}</div>
        </div>
    }
}

pub fn spinner(text: &'static str) -> impl IntoView {
    view! { <p class="hint"><i class="fa-solid fa-circle-notch spin"></i> "\u{a0} " {text}</p> }
}

fn safe_url(u: &str) -> bool {
    let l = u.to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// 12345 -> "12.345"
fn thousands(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(if i18n::get() == Lang::En { ',' } else { '.' });
        }
        out.push(c);
    }
    out
}

fn installed(m: &Value, x: &Value) -> Option<String> {
    let inst = &m["installed"];
    match s(x, "kind") {
        "plugin" => inst["plugins"][s(x, "uuid")].as_str().map(str::to_string),
        "icons" => inst["icons"].as_array()?.contains(&x["id"]).then(String::new),
        _ => inst["profiles"].as_array()?.contains(&x["id"]).then(String::new),
    }
}

pub async fn load_market(st: Store, force: bool) {
    let r = api::get(if force { "/api/market?force=1" } else { "/api/market" }).await;
    st.market.set(r.unwrap_or_else(|e| json!({ "error": e })));
}

/// Install a marketplace item; true when it worked.
async fn install(st: Store, id: Value, name: String) -> bool {
    let r = api::post("/api/market/install", &json!({ "id": id })).await.unwrap_or_else(|e| json!({ "error": e }));
    if let Some(e) = r["error"].as_str() {
        st.toast(&trf!("Installieren: {}", e), true, None);
        return false;
    }
    let msg = match s(&r, "kind") {
        "plugin" => trf!("Plugin installiert: {}", s(&r, "name")),
        "icons" => trf!("{} Icons installiert: {}", name, r["count"].as_u64().unwrap_or(0)),
        _ => trf!("Profil importiert: {}", name),
    };
    st.log(&msg, false, true, None);
    if !st.market.with_untracked(Value::is_null) {
        load_market(st, false).await;
    }
    match s(&r, "kind") {
        "plugin" => {
            gloo_timers::future::TimeoutFuture::new(1500).await;
            st.load_plugins().await;
        }
        "profile" => st.reload().await,
        _ => {}
    }
    true
}

/// Uninstall a plugin Deck Studio installed; true when it worked.
async fn uninstall(st: Store, uuid: String) -> bool {
    let r =
        api::post("/api/plugins/uninstall", &json!({ "uuid": uuid })).await.unwrap_or_else(|e| json!({ "error": e }));
    if let Some(e) = r["error"].as_str() {
        st.toast(&trf!("Deinstallieren: {}", e), true, None);
        return false;
    }
    st.log(&trf!("Plugin deinstalliert: {}", s(&r, "name")), false, true, None);
    if !st.market.with_untracked(Value::is_null) {
        load_market(st, false).await;
    }
    st.load_plugins().await;
    true
}

#[component]
pub fn Market() -> impl IntoView {
    let st = use_store();
    let kind = RwSignal::new("plugin");
    let q = RwSignal::new(String::new());
    let sort = RwSignal::new("popular".to_string());
    if st.market.with_untracked(|m| m.is_null() || m.get("error").is_some()) {
        st.market.set(Value::Null);
        spawn_local(load_market(st, false));
    }
    let items = Memo::new(move |_| {
        st.market.with(|m| {
            let ql = q.get().to_lowercase();
            let k = kind.get();
            let mut v: Vec<(Value, Option<String>)> = m["items"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|x| s(x, "kind") == k)
                .filter(|x| {
                    ql.is_empty()
                        || format!("{} {} {} {}", s(x, "name"), s(x, "author"), s(x, "overview"), s(x, "category"))
                            .to_lowercase()
                            .contains(&ql)
                })
                .map(|x| (x.clone(), installed(m, x)))
                .collect();
            match sort.get().as_str() {
                "name" => v.sort_by_key(|(x, _)| s(x, "name").to_lowercase()),
                "updated" => v.sort_by(|(a, _), (b, _)| b["updated"].to_string().cmp(&a["updated"].to_string())),
                _ => v.sort_by(|(a, _), (b, _)| {
                    b["popular"].as_f64().unwrap_or(0.0).total_cmp(&a["popular"].as_f64().unwrap_or(0.0))
                }),
            }
            v
        })
    });
    // every installed plugin (Ulanzi Studio's too), with its marketplace item when there is one
    let mine = Memo::new(move |_| {
        let ql = q.get().to_lowercase();
        let list = st.plugins.with(|p| p["plugins"].as_array().cloned().unwrap_or_default());
        let mut v: Vec<(Value, Value)> = st.market.with(|m| {
            let items = m["items"].as_array();
            list.into_iter()
                .map(|pl| {
                    let mk = items
                        .and_then(|a| a.iter().find(|x| s(x, "kind") == "plugin" && s(x, "uuid") == s(&pl, "uuid")))
                        .cloned()
                        .unwrap_or(Value::Null);
                    (pl, mk)
                })
                .filter(|(pl, mk)| {
                    ql.is_empty()
                        || format!("{} {} {} {}", s(pl, "name"), s(pl, "author"), s(pl, "uuid"), s(mk, "overview"))
                            .to_lowercase()
                            .contains(&ql)
                })
                .collect()
        });
        v.sort_by_key(|(pl, _)| s(pl, "name").to_lowercase());
        v
    });
    let tab = move |k: &'static str, label: &'static str| {
        view! {
            <button class="tab" class:on=move || kind.get() == k on:click=move |_| kind.set(k)>
                {label}
            </button>
        }
    };
    let card = move |n: usize, x: Value, have: Option<String>| {
        let upd = s(&x, "kind") == "plugin"
            && have.as_deref().is_some_and(|h| !s(&x, "version").is_empty() && h != s(&x, "version"));
        let state: RwSignal<&'static str> = RwSignal::new("");
        let status = match &have {
            Some(h) if upd => format!("Update {h} → {}", s(&x, "version")),
            Some(_) => tr("installiert").into(),
            None => String::new(),
        };
        let label = if upd {
            tr("Aktualisieren")
        } else if have.is_some() {
            tr("Neu installieren")
        } else {
            tr("Installieren")
        };
        let ver = if s(&x, "version").is_empty() { String::new() } else { format!(" · v{}", s(&x, "version")) };
        let id = x["id"].clone();
        let info_id = x["id"].as_i64().unwrap_or(0);
        let name = s(&x, "name").to_string();
        view! {
            <div class="card" style=format!("--i:{n}")>
                <div class="top">
                    <img src=s(&x, "icon").to_string() loading="lazy" referrerpolicy="no-referrer" />
                    <div>
                        <div class="nm">{s(&x, "name").to_string()}</div>
                        <div class="au">{format!("{} · {}{ver}", s(&x, "author"), s(&x, "category"))}</div>
                    </div>
                </div>
                <div class="ov">{s(&x, "overview").to_string()}</div>
                <div class="ft">
                    <span class="ok">{status}</span>
                    <span class="row">
                        <button class="i" title="Details" on:click=move |_| st.info.set(Some(InfoWhat::Market(info_id)))>
                            <i class="fa-solid fa-info"></i>
                        </button>
                        <button
                            class="inst"
                            disabled=move || state.get() == "loading"
                            on:click=move |_| {
                                state.set("loading");
                                let (id, name) = (id.clone(), name.clone());
                                spawn_local(async move {
                                    let ok = install(st, id, name).await;
                                    state.set(if ok { "" } else { "error" });
                                });
                            }
                        >
                            {move || match state.get() {
                                "loading" => view! { <i class="fa-solid fa-circle-notch spin"></i> {tr(" Lade")} }.into_any(),
                                "error" => tr("Fehler").into_any(),
                                _ => label.into_any(),
                            }}
                        </button>
                    </span>
                </div>
            </div>
        }
    };
    let mine_card = move |n: usize, pl: Value, mk: Value| {
        let icon = if !s(&mk, "icon").is_empty() {
            s(&mk, "icon").to_string()
        } else if !s(&pl, "icon").is_empty() {
            format!("/plugins/{}/{}", api::enc(s(&pl, "folder")), s(&pl, "icon"))
        } else {
            String::new()
        };
        let have = s(&pl, "version").to_string();
        let upd = !s(&mk, "version").is_empty() && have != s(&mk, "version");
        let ver = if have.is_empty() { String::new() } else { format!(" · v{have}") };
        let origin = if pl["builtin"].as_bool().unwrap_or(false) {
            "Ulanzi Studio"
        } else if mk.is_null() {
            tr("nicht im Marketplace")
        } else {
            "Marketplace"
        };
        let running = if pl["connected"].as_bool().unwrap_or(false) {
            tr("läuft, verbunden")
        } else if pl["running"].as_bool().unwrap_or(false) {
            tr("läuft, nicht verbunden")
        } else {
            tr("gestoppt")
        };
        let status = if upd { format!("Update {have} → {}", s(&mk, "version")) } else { String::new() };
        let uuid = s(&pl, "uuid").to_string();
        let state: RwSignal<&'static str> = RwSignal::new("");
        let id = mk["id"].clone();
        let name = s(&pl, "name").to_string();
        view! {
            <div class="card" style=format!("--i:{n}")>
                <div class="top">
                    {(!icon.is_empty()).then(|| view! { <img src=icon loading="lazy" referrerpolicy="no-referrer" /> })}
                    <div>
                        <div class="nm">{s(&pl, "name").to_string()}</div>
                        <div class="au">{format!("{}{ver}", s(&pl, "author"))}</div>
                    </div>
                </div>
                <div class="ov">{format!("{origin} · {running}")}</div>
                <div class="ft">
                    <span class="ok">{status}</span>
                    <span class="row">
                        <button class="i" title="Details" on:click=move |_| st.info.set(Some(InfoWhat::Plugin(uuid.clone())))>
                            <i class="fa-solid fa-info"></i>
                        </button>
                        {upd.then(|| view! {
                            <button
                                class="inst"
                                disabled=move || state.get() == "loading"
                                on:click=move |_| {
                                    state.set("loading");
                                    let (id, name) = (id.clone(), name.clone());
                                    spawn_local(async move {
                                        let ok = install(st, id, name).await;
                                        state.set(if ok { "" } else { "error" });
                                    });
                                }
                            >
                                {move || match state.get() {
                                    "loading" => view! { <i class="fa-solid fa-circle-notch spin"></i> {tr(" Lade")} }.into_any(),
                                    "error" => tr("Fehler").into_any(),
                                    _ => tr("Aktualisieren").into_any(),
                                }}
                            </button>
                        })}
                    </span>
                </div>
            </div>
        }
    };
    view! {
        <Modal class="" on_close=move || st.over.set(Over::None)>
            <div class="bar">
                <b class="ttl">"Marketplace"</b>
                <span class="barcode" style="margin-right:6px"></span>
                {tab("plugin", "Plugins")}
                {tab("profile", tr("Profile"))}
                {tab("icons", "Icons")}
                {tab("installed", tr("Installiert"))}
                <input placeholder=tr("Suchen …") prop:value=move || q.get() on:input=move |e| q.set(event_target_value(&e)) />
                {move || (kind.get() != "installed").then(|| view! {
                    <Select
                        value=sort
                        options=opts(&[("popular", tr("Beliebt")), ("updated", tr("Neu")), ("name", "Name")])
                        on_change=move |v: String| sort.set(v)
                    />
                })}
                <button
                    class="icon"
                    title=tr("Katalog neu laden")
                    on:click=move |_| {
                        st.market.set(Value::Null);
                        spawn_local(load_market(st, true));
                        spawn_local(async move { st.load_plugins().await });
                    }
                >
                    <i class="fa-solid fa-arrows-rotate"></i>
                </button>
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| st.over.set(Over::None)>
                    <i class="fa-solid fa-xmark"></i>
                </button>
            </div>
            <div class="body">
                {move || {
                    if kind.get() == "installed" {
                        if st.plugins.with(|p| p["port"].is_null()) {
                            return view! { <p class="hint">{tr("Plugin-Host läuft nicht")}</p> }.into_any();
                        }
                        let v = mine.get();
                        if v.is_empty() {
                            return view! { <p class="hint">{tr("Nichts gefunden.")}</p> }.into_any();
                        }
                        return v.into_iter().enumerate().map(|(n, (pl, mk))| mine_card(n, pl, mk)).collect_view().into_any();
                    }
                    if st.market.with(Value::is_null) {
                        return spinner(tr("Lade Katalog …")).into_any();
                    }
                    if let Some(e) = st.market.with(|m| m["error"].as_str().map(str::to_string)) {
                        return view! { <p class="hint">{tr("Marketplace nicht erreichbar: ")} {e}</p> }.into_any();
                    }
                    let v = items.get();
                    if v.is_empty() {
                        return view! { <p class="hint">{tr("Nichts gefunden.")}</p> }.into_any();
                    }
                    v.into_iter().enumerate().map(|(n, (x, have))| card(n, x, have)).collect_view().into_any()
                }}
            </div>
        </Modal>
    }
}

#[component]
pub fn Packs() -> impl IntoView {
    let st = use_store();
    let packs: RwSignal<Option<Vec<Value>>> = RwSignal::new(None);
    let q = RwSignal::new(String::new());
    spawn_local(async move {
        let p = api::get("/api/iconpacks").await.ok().and_then(|v| v.as_array().cloned()).unwrap_or_default();
        packs.set(Some(p));
    });
    let pick = move |path: String| {
        let key = st.key.get_untracked();
        spawn_local(async move {
            let r = api::post("/api/icon/frompack", &json!({"path": path, "wide": key == WIDE}))
                .await
                .unwrap_or_else(|e| json!({ "error": e }));
            if let Some(e) = r["error"].as_str() {
                st.toast(e, true, None);
                return;
            }
            let page = st.page.get_untracked();
            st.edit(|c| {
                let k = &mut c["pages"][&page]["keys"][&key];
                if !k.is_object() {
                    *k = json!({});
                }
                k["icon"] = r["icon"].clone();
            });
            st.over.set(Over::None);
        });
    };
    view! {
        <Modal class="" on_close=move || st.over.set(Over::None)>
            <div class="bar">
                <b class="ttl">{move || trf!("Icon für Taste {}", model::key_no(&st.key.get()))}</b>
                <span class="barcode" style="margin-right:6px"></span>
                <input placeholder=tr("Dateiname filtern …") prop:value=move || q.get() on:input=move |e| q.set(event_target_value(&e)) />
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| st.over.set(Over::None)>
                    <i class="fa-solid fa-xmark"></i>
                </button>
            </div>
            <div class="body icongrid">
                {move || {
                    let Some(ps) = packs.get() else {
                        return view! { <p class="hint" style="grid-column:1/-1">{tr("Lade …")}</p> }.into_any();
                    };
                    if ps.is_empty() {
                        return view! {
                            <p class="hint" style="grid-column:1/-1">{tr("Noch keine Icon-Pakete. Im Marketplace unter „Icons“ installieren.")}</p>
                        }
                            .into_any();
                    }
                    let f = q.get().to_lowercase();
                    ps.into_iter()
                        .filter_map(|p| {
                            let icons: Vec<String> = p["icons"]
                                .as_array()?
                                .iter()
                                .filter_map(|i| i.as_str())
                                .filter(|i| i.to_lowercase().contains(&f))
                                .map(str::to_string)
                                .collect();
                            if icons.is_empty() {
                                return None;
                            }
                            let head = format!("{} ({})", s(&p, "name"), icons.len());
                            Some(view! {
                                <h3>{head}</h3>
                                {icons
                                    .into_iter()
                                    .take(400)
                                    .map(|i| {
                                        let src = format!("/iconpacks/{}", i.split('/').map(api::enc).collect::<Vec<_>>().join("/"));
                                        let title = i.rsplit('/').next().unwrap_or("").to_string();
                                        view! { <img loading="lazy" src=src title=title on:click=move |_| pick(i.clone()) /> }
                                    })
                                    .collect_view()}
                            })
                        })
                        .collect_view()
                        .into_any()
                }}
            </div>
        </Modal>
    }
}

/// Labels are German keys: show them with `tr`.
const KIND: [(&str, &str); 3] = [("plugin", "Plugin"), ("profile", "Profil"), ("icons", "Icon-Paket")];

#[component]
pub fn Info(what: InfoWhat) -> impl IntoView {
    let st = use_store();
    // (installed plugin, marketplace item) or an error
    let data: RwSignal<Option<Result<(Value, Value), String>>> = RwSignal::new(None);
    let bump = RwSignal::new(0u32);
    let w = what.clone();
    Effect::new(move |_| {
        bump.get();
        let w = w.clone();
        spawn_local(async move {
            let res = async {
                let mut mk = Value::Null;
                let mut inst = Value::Null;
                if let InfoWhat::Market(id) = &w {
                    mk = api::get(&format!("/api/market/item?id={id}")).await?;
                }
                let uuid = match &w {
                    InfoWhat::Plugin(u) => Some(u.clone()),
                    InfoWhat::Market(_) if s(&mk, "kind") == "plugin" => Some(s(&mk, "uuid").to_string()),
                    _ => None,
                };
                if let Some(u) = uuid {
                    let r = api::get(&format!("/api/plugin-info?uuid={}", api::enc(&u))).await?;
                    inst = r["installed"].clone();
                    if mk.is_null() {
                        mk = r["market"].clone();
                    }
                }
                if mk.get("error").is_some() {
                    mk = Value::Null;
                }
                Ok::<_, String>((inst, mk))
            }
            .await;
            data.set(Some(res));
        });
    });
    let close = move || st.info.set(None);
    let body = move || {
        let Some(res) = data.get() else { return spinner(tr("Lade Details …")).into_any() };
        let (inst, mk) = match res {
            Ok(x) => x,
            Err(e) => return view! { <p class="hint">{tr("Fehler: ")} {e}</p> }.into_any(),
        };
        let has_inst = !inst.is_null();
        let has_mk = !mk.is_null();
        let name = [s(&mk, "name"), s(&inst, "name")]
            .into_iter()
            .find(|x| !x.is_empty())
            .unwrap_or(tr("Unbekannt"))
            .to_string();
        let folder = api::enc(s(&inst, "folder"));
        let icon = if !s(&mk, "icon").is_empty() {
            s(&mk, "icon").to_string()
        } else if !s(&inst, "icon").is_empty() {
            format!("/plugins/{folder}/{}", s(&inst, "icon"))
        } else {
            String::new()
        };
        let upd = has_inst && !s(&mk, "version").is_empty() && s(&inst, "version") != s(&mk, "version");
        let kind = KIND.iter().find(|(k, _)| *k == s(&mk, "kind")).map_or("", |(_, l)| tr(l));
        let author =
            [s(&mk, "author"), s(&inst, "author")].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string();
        let sub = if has_mk { format!("{author} · {kind} · {}", s(&mk, "category")) } else { author };
        let fact = |k: &'static str, v: String| (!v.is_empty()).then(|| view! { <div><span>{k}</span>{v}</div> });
        let list = |v: &Value| {
            v.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default()
        };
        let installed_txt = if has_inst {
            format!(
                "{}{}",
                [s(&inst, "version"), "?"].into_iter().find(|x| !x.is_empty()).unwrap_or("?"),
                if upd { tr(" (Update verfügbar)") } else { "" }
            )
        } else if s(&mk, "kind") == "plugin" {
            tr("nein").into()
        } else {
            String::new()
        };
        let status = if !has_inst {
            String::new()
        } else if inst["connected"].as_bool().unwrap_or(false) {
            tr("läuft, verbunden").into()
        } else if inst["running"].as_bool().unwrap_or(false) {
            tr("läuft, nicht verbunden").into()
        } else {
            tr("gestoppt").into()
        };
        let popular = mk["popular"].as_u64().filter(|p| *p > 0).map(thousands).unwrap_or_default();
        let uuid = [s(&inst, "uuid"), s(&mk, "uuid")].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string();
        let banners: Vec<String> = mk["banner"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|b| b.as_str())
            .filter(|b| safe_url(b))
            .map(str::to_string)
            .collect();
        let overview =
            [s(&mk, "overview"), s(&inst, "description")].into_iter().find(|x| !x.is_empty()).unwrap_or("").to_string();
        let detail = s(&mk, "detail").to_string();
        let actions = inst["actions"].as_array().cloned().unwrap_or_default();
        let links: Vec<(String, String)> = mk["links"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l.as_str())
            .filter(|l| safe_url(l))
            .map(|l| (l.to_string(), web_sys::Url::new(l).map(|u| u.hostname()).unwrap_or_else(|_| l.to_string())))
            .collect();
        let other_installed = st.market.with_untracked(|m| {
            ["icons", "profiles"].iter().any(|k| m["installed"][k].as_array().is_some_and(|a| a.contains(&mk["id"])))
        });
        let inst_label = if upd {
            tr("Aktualisieren")
        } else if has_inst || (s(&mk, "kind") != "plugin" && other_installed) {
            tr("Neu installieren")
        } else {
            tr("Installieren")
        };
        let state: RwSignal<&'static str> = RwSignal::new("");
        let mk_id = mk["id"].clone();
        let mk_name = s(&mk, "name").to_string();
        let mk_kind = s(&mk, "kind").to_string();
        // only plugins Deck Studio installed: Ulanzi Studio's own copies are removed there
        let can_remove = has_inst && !inst["builtin"].as_bool().unwrap_or(false);
        let inst_uuid = s(&inst, "uuid").to_string();
        let removing = RwSignal::new(false);
        view! {
            <div class="hd">
                {(!icon.is_empty()).then(|| view! { <img src=icon referrerpolicy="no-referrer" /> })}
                <div style="flex:1">
                    <div class="nm">{name}</div>
                    <div class="au">{sub}</div>
                </div>
                <button class="icon" aria-label=tr("Schließen") on:click=move |_| close()>
                    <i class="fa-solid fa-xmark"></i>
                </button>
            </div>
            {(!banners.is_empty()).then(|| view! {
                <div class="banner">
                    {banners
                        .into_iter()
                        .map(|b| {
                            let u = b.clone();
                            view! {
                                <img
                                    src=b
                                    referrerpolicy="no-referrer"
                                    loading="lazy"
                                    on:click=move |_| { let _ = window().open_with_url_and_target(&u, "_blank"); }
                                />
                            }
                        })
                        .collect_view()}
                </div>
            })}
            <div class="facts">
                {fact(tr("Version Marketplace"), s(&mk, "version").to_string())}
                {fact(tr("Installiert"), installed_txt)}
                {fact("Status", status)}
                {fact(tr("Geräte"), list(&mk["device"]))}
                {fact(tr("Systeme"), list(&mk["os"]))}
                {fact(tr("Beliebtheit"), popular)}
                {fact(tr("Erschienen"), s(&mk, "created").to_string())}
                {fact(tr("Aktualisiert"), s(&mk, "updated").to_string())}
                {fact(tr("Plugin-ID"), uuid)}
                {fact(tr("Mind. Ulanzi Studio"), s(&inst, "software").to_string())}
            </div>
            {(!overview.is_empty()).then(|| view! {
                <div class="sec"><h4><span class="t">{tr("Kurzbeschreibung")}</span></h4><div class="txt">{overview}</div></div>
            })}
            {(!detail.is_empty()).then(|| view! {
                <div class="sec"><h4><span class="t">{tr("Beschreibung")}</span></h4><div class="txt">{detail}</div></div>
            })}
            {(!actions.is_empty()).then(|| {
                let n = actions.len();
                view! {
                    <div class="sec">
                        <h4><span class="t">{trf!("Aktionen ({})", n)}</span></h4>
                        <div class="acts">
                            {actions
                                .into_iter()
                                .map(|a| {
                                    let img = (!s(&a, "icon").is_empty()).then(|| view! { <img src=format!("/plugins/{folder}/{}", s(&a, "icon")) /> });
                                    let tip = (!s(&a, "tooltip").is_empty()).then(|| view! { <small>{s(&a, "tooltip").to_string()}</small> });
                                    view! { <div>{img}<span>{s(&a, "name").to_string()}{tip}</span></div> }
                                })
                                .collect_view()}
                        </div>
                    </div>
                }
            })}
            {has_inst.then(|| view! {
                <div class="sec">
                    <h4><span class="t">{tr("Ordner")}</span></h4>
                    <div class="txt" style="color:var(--muted);word-break:break-all">{s(&inst, "path").to_string()}</div>
                </div>
            })}
            <div class="ft">
                {links
                    .into_iter()
                    .enumerate()
                    .map(|(i, (u, host))| view! { {(i > 0).then_some(" · ")}<a href=u target="_blank" rel="noopener">{host}</a> })
                    .collect_view()}
                <span class="grow"></span>
                {can_remove.then(|| view! {
                    <ConfirmButton
                        label=tr("Deinstallieren")
                        confirm=tr("Wirklich deinstallieren?")
                        icon="trash-can"
                        disabled=Signal::derive(move || removing.get() || state.get() == "loading")
                        on=move || {
                            removing.set(true);
                            let u = inst_uuid.clone();
                            spawn_local(async move {
                                let ok = uninstall(st, u).await;
                                removing.set(false);
                                if ok && !has_mk {
                                    close();
                                } else if ok {
                                    bump.update(|b| *b += 1);
                                }
                            });
                        }
                    />
                })}
                {has_mk.then(|| view! {
                    <button
                        class="primary"
                        disabled=move || matches!(state.get(), "loading" | "done")
                        on:click=move |_| {
                            state.set("loading");
                            let (id, name, kind) = (mk_id.clone(), mk_name.clone(), mk_kind.clone());
                            spawn_local(async move {
                                let ok = install(st, id, name).await;
                                if !ok {
                                    state.set("error");
                                } else if kind == "plugin" {
                                    bump.update(|b| *b += 1);
                                } else {
                                    state.set("done");
                                }
                            });
                        }
                    >
                        {move || match state.get() {
                            "loading" => view! { <i class="fa-solid fa-circle-notch spin"></i> {tr(" Lade")} }.into_any(),
                            "error" => tr("Fehler").into_any(),
                            "done" => tr("Fertig").into_any(),
                            _ => inst_label.into_any(),
                        }}
                    </button>
                })}
            </div>
        }
            .into_any()
    };
    view! {
        <Modal class="info" style="z-index:11" on_close=close>
            {body}
        </Modal>
    }
}

/// Element under the mouse is inside `sel` (or is it).
pub fn inside(e: &ev::MouseEvent, sel: &str) -> bool {
    e.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest(sel).ok().flatten())
        .is_some()
}
