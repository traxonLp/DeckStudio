//! The installed games (crates/deckd/src/games.rs): the choice for the action "Spiel starten" and for the program of a
//! profile.

use i18n::{tr, trf};
use leptos::ev;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

use crate::api;
use crate::model::{self, WIDE, s};
use crate::select::Select;
use crate::store::{Store, use_store};

/// Read the list again, a game may have been installed meanwhile.
fn load(st: Store) {
    spawn_local(async move {
        let r = api::get("/api/games").await.unwrap_or_else(|e| json!({"error": e}));
        if st.games.with_untracked(|g| *g != r) {
            st.games.set(r);
        }
    });
}

fn picture(id: &str) -> String {
    format!("/api/games/picture?id={}", api::enc(id))
}

/// The games that match `q` in the order of the list, by source.
fn by_source(r: &Value, q: &str) -> Vec<(String, Vec<Value>)> {
    let q = q.trim().to_lowercase();
    let mut out: Vec<(String, Vec<Value>)> = Vec::new();
    for g in r["games"].as_array().into_iter().flatten() {
        let source = s(g, "source");
        if !s(g, "name").to_lowercase().contains(&q) && !source.to_lowercase().contains(&q) {
            continue;
        }
        match out.iter_mut().find(|(n, _)| n == source) {
            Some((_, l)) => l.push(g.clone()),
            None => out.push((source.to_string(), vec![g.clone()])),
        }
    }
    out
}

/// Put the game's picture on a key. `by_hand`: also over an image of the user's own.
fn fetch_icon(st: Store, page: String, key: String, game: String, by_hand: bool) {
    spawn_local(async move {
        let r = api::post("/api/games/icon", &json!({"id": game, "wide": key == WIDE})).await;
        match r {
            Ok(r) if r["icon"].is_string() => {
                // the key may show something else by now
                let same = st.cfg.with_untracked(|c| s(&c["pages"][&page]["keys"][&key]["action"], "game") == game);
                if same {
                    st.edit(|c| model::set_game_icon(&mut c["pages"][&page]["keys"][&key], s(&r, "icon"), by_hand));
                }
            }
            // not every game has a picture: only an answer to a click
            Ok(r) if by_hand => st.toast(&trf!("Bild: {}", s(&r, "error")), true, None),
            Err(e) if by_hand => st.toast(&trf!("Bild: {}", e), true, None),
            _ => {}
        }
    });
}

/// A game with its picture, or a gamepad without one.
#[component]
fn Pic(id: String) -> impl IntoView {
    let missing = RwSignal::new(id.is_empty());
    view! {
        <span class="aic">
            {move || {
                if missing.get() {
                    view! { <i class="fa-solid fa-gamepad"></i> }.into_any()
                } else {
                    view! { <img src=picture(&id) alt="" loading="lazy" on:error=move |_| missing.set(true) /> }.into_any()
                }
            }}
        </span>
    }
}

/// The game of an action: a card with the current one, opening into search and tiles. `step`: of a multi action.
#[component]
pub fn GameField(a: Value, step: Option<usize>) -> impl IntoView {
    let st = use_store();
    let (cur, name) = (s(&a, "game").to_string(), s(&a, "name").to_string());
    let open = RwSignal::new(cur.is_empty());
    let query = RwSignal::new(String::new());
    load(st);

    let pick = {
        let cur = cur.clone();
        move |g: &Value| {
            open.set(false);
            let id = s(g, "id").to_string();
            if id == cur {
                return;
            }
            let (page, key) = (st.page.get_untracked(), st.key.get_untracked());
            st.edit(|c| model::set_game(&mut c["pages"][&page]["keys"][&key], step, &id, s(g, "name")));
            if step.is_none() {
                fetch_icon(st, page, key, id, false);
            }
        }
    };
    let pick = StoredValue::new_local(pick);
    let missing = {
        let cur = cur.clone();
        move || {
            !cur.is_empty()
                && st.games.with(|r| r["games"].as_array().is_some_and(|l| l.iter().all(|g| s(g, "id") != cur)))
        }
    };
    let tiles = {
        let cur = cur.clone();
        move || {
            let secs = st.games.with(|r| by_source(r, &query.get()));
            if secs.is_empty() {
                let t = st.games.with(|r| {
                    if r["error"].is_string() {
                        s(r, "error").to_string()
                    } else if r.is_null() {
                        tr("Suche Spiele …").to_string()
                    } else if r["games"].as_array().is_none_or(Vec::is_empty) {
                        tr("Keine Spiele gefunden").to_string()
                    } else {
                        tr("Keine Treffer").to_string()
                    }
                });
                return view! { <p class="aempty">{t}</p> }.into_any();
            }
            secs.into_iter()
                .map(|(source, games)| {
                    let n = games.len();
                    let cur = cur.clone();
                    view! {
                        <section>
                            <h5><span>{source}</span><small>{format!("{n:02}")}</small></h5>
                            <div class="atiles">
                                {games
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, g)| {
                                        let (id, name) = (s(&g, "id").to_string(), s(&g, "name").to_string());
                                        let (on, title) = (id == cur, name.clone());
                                        view! {
                                            <button
                                                class="atile"
                                                class:on=on
                                                title=title
                                                style=format!("--i:{i}")
                                                on:click=move |_| pick.with_value(|p| p(&g))
                                            >
                                                <Pic id=id />
                                                <span class="an">{name}</span>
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
        }
    };
    let tiles = StoredValue::new_local(tiles);
    let game = cur.clone();
    view! {
        <div class="apick games" class:open=move || open.get()>
            <button
                class="acur"
                aria-expanded=move || open.get().to_string()
                on:click=move |_| {
                    open.update(|o| *o = !*o);
                    if open.get_untracked() {
                        load(st);
                    }
                }
            >
                <Pic id=cur.clone() />
                <span class="atx">
                    <small>{tr("Spiel")}</small>
                    <b>{if name.is_empty() { tr("Spiel wählen").to_string() } else { name }}</b>
                </span>
                <i class="fa-solid fa-chevron-down car"></i>
            </button>
            <Show when=move || open.get()>
                <div class="apop">
                    <div class="aq">
                        <i class="fa-solid fa-magnifying-glass"></i>
                        <input
                            placeholder=tr("Spiel suchen …")
                            prop:value=move || query.get()
                            on:input=move |e| query.set(event_target_value(&e))
                            on:keydown=move |e: ev::KeyboardEvent| {
                                if e.key() == "Escape" {
                                    open.set(false);
                                } else if e.key() == "Enter" {
                                    let first = st
                                        .games
                                        .with_untracked(|r| by_source(r, &query.get_untracked()))
                                        .into_iter()
                                        .flat_map(|x| x.1)
                                        .next();
                                    if let Some(g) = first {
                                        pick.with_value(|p| p(&g));
                                    }
                                }
                            }
                        />
                    </div>
                    <div class="abody">{move || tiles.with_value(|t| t())}</div>
                </div>
            </Show>
        </div>
        {move || missing().then(|| view! {
            <p class="hint" style="margin:0">{tr("Dieses Spiel ist auf diesem PC nicht installiert.")}</p>
        })}
        {(step.is_none() && !game.is_empty()).then(|| view! {
            <div class="row">
                <button on:click=move |_| {
                    fetch_icon(st, st.page.get_untracked(), st.key.get_untracked(), game.clone(), true)
                }>
                    <i class="fa-solid fa-image"></i> {tr("Bild des Spiels")}
                </button>
            </div>
        })}
        <p class="hint" style="margin:0">
            {tr("Spiele aus Steam, Epic Games, GOG, RecompLauncher und Prism Launcher. Läuft das Spiel schon, kommt es in den Vordergrund.")}
        </p>
    }
}

/// Choose a game as the program that switches to a profile. Nothing without games.
#[component]
pub fn AppOfGame(#[prop(into)] app: Signal<String>, #[prop(into)] on_pick: Callback<String>) -> impl IntoView {
    let st = use_store();
    load(st);
    let list = Memo::new(move |_| {
        st.games.with(|r| {
            let games = r["games"].as_array().into_iter().flatten();
            games
                .filter(|g| !s(g, "app").is_empty())
                .map(|g| (s(g, "app").to_string(), s(g, "name").to_string()))
                .collect::<Vec<_>>()
        })
    });
    let known = Signal::derive(move || {
        let app = app.get();
        if list.with(|l| l.iter().any(|(a, _)| *a == app)) { app } else { String::new() }
    });
    move || {
        (!list.with(Vec::is_empty)).then(|| {
            view! {
                <label>
                    <span>{tr("oder Spiel")}</span>
                    <Select
                        value=known
                        options=Signal::derive(move || {
                            let mut v = vec![(String::new(), "–".to_string())];
                            v.extend(list.get());
                            v
                        })
                        on_change=on_pick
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
    fn search_by_name_or_source() {
        let r = json!({"games": [
            {"id": "steam:1", "name": "Among Us", "source": "Steam"},
            {"id": "steam:2", "name": "Brotato", "source": "Steam"},
            {"id": "gog:1", "name": "Witch", "source": "GOG"},
        ]});
        let n = |q: &str| by_source(&r, q).into_iter().map(|(s, l)| (s, l.len())).collect::<Vec<_>>();
        assert_eq!(n(""), [("Steam".to_string(), 2), ("GOG".to_string(), 1)]);
        assert_eq!(n(" among "), [("Steam".to_string(), 1)]);
        assert_eq!(n("gog"), [("GOG".to_string(), 1)]);
        assert!(n("x").is_empty() && by_source(&Value::Null, "").is_empty());
    }
}
