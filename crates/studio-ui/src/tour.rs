//! First-run tour: a spotlight on one part of the app at a time with a short text; two steps ask the user to
//! try something (pick a key, move the brightness). Shown once (localStorage, marked when it starts, so closing
//! the app midway does not bring it back), skippable at every step, and started again from "Über Deck Studio".
//! The keyboard stays in the tour: focus on the main button, Tab only through the card and the lit part.

use std::time::Duration;

use i18n::tr;
use leptos::ev;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use crate::store::{Pane, use_store};

const SEEN: &str = "deckstudio.tour";

#[derive(Clone, Copy)]
pub struct Tour {
    pub step: RwSignal<Option<usize>>,
}

impl Tour {
    pub fn new() -> Tour {
        Tour { step: RwSignal::new(None) }
    }

    pub fn start(&self) {
        set_seen();
        self.step.set(Some(0));
    }
}

pub fn use_tour() -> Tour {
    expect_context::<Tour>()
}

/// Something to try: the step is done when `ev` ("click" / "change") happens inside `sel`.
struct Task {
    sel: &'static str,
    ev: &'static str,
    text: &'static str,
}

struct Step {
    /// what is lit up (None: a card in the middle)
    target: Option<&'static str>,
    /// the lit part can be used during the step
    open: bool,
    title: &'static str,
    text: &'static str,
    task: Option<Task>,
}

// one line per text: the i18n test only finds a text that starts on the line of its tr call
#[rustfmt::skip]
fn steps() -> Vec<Step> {
    vec![
        Step {
            target: None,
            open: false,
            title: tr("Willkommen bei Deck Studio"),
            text: tr("Eine kurze Tour durch die wichtigsten Stellen, in etwa einer Minute. Du kannst sie jederzeit überspringen und später unter „Über Deck Studio“ wieder starten."),
            task: None,
        },
        Step {
            target: Some("#deckWrap"),
            open: true,
            title: tr("Dein Deck"),
            text: tr("Die 14 Tasten deiner D200, so angeordnet wie auf dem Gerät. Ein Klick wählt eine Taste, ein Doppelklick löst sie zum Test aus. Ziehst du ein Bild auf eine Taste, wird es ihr Icon."),
            task: Some(Task { sel: "#deck .key", ev: "click", text: tr("Probier es aus: Klick eine Taste an") }),
        },
        Step {
            target: Some("#panel"),
            open: true,
            title: tr("Taste einrichten"),
            text: tr("Hier stellst du die gewählte Taste ein: Icon, Beschriftung, Stil und die Aktion, die sie auslöst. Die Reiter oben wechseln zu den Einstellungen der Seite und des Profils."),
            task: None,
        },
        Step {
            target: Some("#strip"),
            open: true,
            title: tr("Seiten"),
            text: tr("Ein Profil hat mehrere Seiten. Ein Klick wechselt die Seite, auch auf dem Gerät. Ziehen sortiert sie, + legt eine neue an."),
            task: None,
        },
        Step {
            target: Some(".topbar"),
            open: true,
            title: tr("Profil und Helligkeit"),
            text: tr("Oben wählst du das Profil und stellst die Helligkeit des Geräts ein."),
            task: Some(Task {
                sel: ".topbar input[type=range]",
                ev: "change",
                text: tr("Probier es aus: Verschieb die Helligkeit"),
            }),
        },
        Step {
            target: Some("#rbMarket"),
            open: false,
            title: "Marketplace",
            text: tr("Plugins für neue Aktionen und Icon-Pakete für deine Tasten, mit einem Klick installiert."),
            task: None,
        },
        Step {
            target: Some("#rbImport"),
            open: false,
            title: tr("Importieren"),
            text: tr("Übernimm deine Profile aus Ulanzi Studio oder importiere eine Profil-Datei."),
            task: None,
        },
        Step {
            target: Some("#rbGen"),
            open: false,
            title: "Wallpaper-Generator",
            text: tr("Gestalte ein Bild, das sich über alle Tasten zieht, und leg es direkt auf eine Seite."),
            task: None,
        },
        Step {
            target: Some("#rbAbout"),
            open: false,
            title: tr("Über Deck Studio"),
            text: tr("Verbindung zum Gerät, Firmware, Sprache und die Anleitung. Hier startest du auch diese Tour wieder."),
            task: None,
        },
        Step {
            target: None,
            open: false,
            title: tr("Alles bereit"),
            text: tr("Das war's. Viel Spaß mit deinem Deck!"),
            task: None,
        },
    ]
}

fn storage() -> Option<web_sys::Storage> {
    window().local_storage().ok().flatten()
}

fn seen() -> bool {
    storage().and_then(|s| s.get_item(SEEN).ok().flatten()).is_some()
}

fn set_seen() {
    if let Some(s) = storage() {
        let _ = s.set_item(SEEN, "1");
    }
}

fn viewport() -> (f64, f64) {
    let w = window();
    let f = |v: Result<wasm_bindgen::JsValue, _>| v.ok().and_then(|v| v.as_f64());
    (f(w.inner_width()).unwrap_or(1200.0), f(w.inner_height()).unwrap_or(800.0))
}

fn target_of(e: &web_sys::Event, sel: &str) -> bool {
    e.target()
        .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
        .and_then(|el| el.closest(sel).ok().flatten())
        .is_some()
}

/// A modal (market.rs) is above the tour: the keyboard belongs to it.
fn modal_open() -> bool {
    document().query_selector(".modal:not(.hidden)").ok().flatten().is_some()
}

const FOCUSABLE: &str = "button:not([disabled]), input:not([disabled]), select:not([disabled]), \
                         textarea:not([disabled]), a[href], [tabindex]:not([tabindex='-1'])";

/// What Tab goes through, in this order: the visible controls inside `scopes`.
fn focusables(scopes: &[web_sys::Element]) -> Vec<web_sys::HtmlElement> {
    let mut v = Vec::new();
    for s in scopes {
        let Ok(l) = s.query_selector_all(FOCUSABLE) else { continue };
        for k in 0..l.length() {
            if let Some(e) = l.item(k).and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok()) {
                let r = e.get_bounding_client_rect();
                if r.width() > 0.0 && r.height() > 0.0 {
                    v.push(e);
                }
            }
        }
    }
    v
}

/// Starts the tour on the first run, once deckd has answered and the boot animation is over.
#[component]
pub fn TourHost() -> impl IntoView {
    let st = use_store();
    let tour = use_tour();
    Effect::new(move |asked: Option<bool>| {
        if asked == Some(true) || !st.ready.get() {
            return asked.unwrap_or(false);
        }
        if !seen() {
            set_timeout(
                move || {
                    if tour.step.get_untracked().is_none() {
                        tour.start();
                    }
                },
                Duration::from_millis(1400),
            );
        }
        true
    });
    view! {
        <Show when=move || tour.step.get().is_some()>
            <TourView />
        </Show>
    }
}

#[component]
fn TourView() -> impl IntoView {
    let st = use_store();
    let tour = use_tour();
    let steps = StoredValue::new(steps());
    let n = steps.with_value(Vec::len);
    let hole: RwSignal<Option<(f64, f64, f64, f64)>> = RwSignal::new(None);
    let pos = RwSignal::new((0.0, 0.0));
    let placed = RwSignal::new(false);
    let done = RwSignal::new(false);
    let card: NodeRef<leptos::html::Div> = NodeRef::new();
    let cur = move || tour.step.get().unwrap_or(0).min(n - 1);

    let next_btn: NodeRef<leptos::html::Button> = NodeRef::new();
    // focus goes back where it was when the tour ends
    let before = StoredValue::new_local(document().active_element());
    on_cleanup(move || {
        if let Some(e) = before.try_get_value().flatten().and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok()) {
            let _ = e.focus();
        }
    });

    let finish = move || tour.step.set(None);
    let go = move |i: usize| if i >= n { finish() } else { tour.step.set(Some(i)) };

    // light up the target and put the card next to it, where there is room
    let place = move || {
        let Some(i) = tour.step.get_untracked() else { return };
        let (vw, vh) = viewport();
        let r = steps
            .with_value(|s| s[i.min(n - 1)].target)
            .and_then(|sel| document().query_selector(sel).ok().flatten())
            .map(|e| e.get_bounding_client_rect())
            .filter(|r| r.width() > 0.0 && r.height() > 0.0);
        // a little room around the target, inside the window so the ring stays visible
        let h = r.map(|r| {
            let p = if r.width() < 60.0 { 4.0 } else { 8.0 };
            let (x0, y0) = ((r.left() - p).max(2.0), (r.top() - p).max(2.0));
            let (x1, y1) = ((r.right() + p).min(vw - 2.0), (r.bottom() + p).min(vh - 2.0));
            (x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
        });
        if hole.get_untracked() != h {
            hole.set(h);
        }
        let (cw, ch) = card
            .get_untracked()
            .map_or((340.0, 220.0), |c| (f64::from(c.offset_width()), f64::from(c.offset_height())));
        let m = 16.0;
        let cx = |x: f64| x.clamp(m, (vw - cw - m).max(m));
        let cy = |y: f64| y.clamp(m, (vh - ch - m).max(m));
        let p = match h {
            None => (cx((vw - cw) / 2.0), cy((vh - ch) / 2.0)),
            // right, left, below, above the target: the first that covers the least of it
            Some((x, y, w, hh)) => {
                let (mx, my) = (cx(x + w / 2.0 - cw / 2.0), cy(y + hh / 2.0 - ch / 2.0));
                let spots = [(cx(x + w + m), my), (cx(x - m - cw), my), (mx, cy(y + hh + m)), (mx, cy(y - m - ch))];
                let cover = |&(px, py): &(f64, f64)| {
                    let ox = ((px + cw).min(x + w) - px.max(x)).max(0.0);
                    let oy = ((py + ch).min(y + hh) - py.max(y)).max(0.0);
                    ox * oy
                };
                spots.into_iter().fold(spots[0], |best, s| if cover(&s) < cover(&best) { s } else { best })
            }
        };
        if pos.get_untracked() != p {
            pos.set(p);
        }
        // the card glides between steps, but appears in place the first time
        if !placed.get_untracked() {
            request_animation_frame(move || placed.set(true));
        }
    };

    // each step starts from the deck view with nothing open
    Effect::new(move |_| {
        let Some(i) = tour.step.get() else { return };
        done.set(false);
        st.close_all();
        st.generator.set(false);
        if steps.with_value(|s| s[i.min(n - 1)].target == Some("#panel")) {
            st.pane.set(Pane::Key);
        }
        request_animation_frame(move || {
            place();
            if !modal_open()
                && let Some(b) = next_btn.get_untracked()
            {
                let _ = b.focus();
            }
        });
    });
    // the layout moves (window size, the panel's content, messages): follow it
    if let Ok(h) = set_interval_with_handle(place, Duration::from_millis(200)) {
        on_cleanup(move || h.clear());
    }

    let on_task = move |e: &web_sys::Event, kind: &str| {
        let Some(i) = tour.step.get_untracked() else { return };
        let hit =
            steps.with_value(|s| s[i.min(n - 1)].task.as_ref().is_some_and(|t| t.ev == kind && target_of(e, t.sel)));
        if hit && !done.get_untracked() {
            done.set(true);
            set_timeout(
                move || {
                    if tour.step.get_untracked() == Some(i) {
                        go(i + 1);
                    }
                },
                Duration::from_millis(900),
            );
        }
    };
    let handles: StoredValue<Vec<WindowListenerHandle>, LocalStorage> = StoredValue::new_local(vec![
        window_event_listener(ev::click, move |e| on_task(&e, "click")),
        window_event_listener(ev::change, move |e| on_task(&e, "change")),
        window_event_listener(ev::keydown, move |e| {
            if modal_open() {
                return;
            }
            let typing = target_of(&e, "input, textarea, select, [contenteditable]");
            let i = tour.step.get_untracked().unwrap_or(0);
            match e.key().as_str() {
                // not when it closed something else first (main.rs, an open list or search field)
                "Escape" if !e.default_prevented() && !typing => finish(),
                "ArrowRight" if !typing => go(i + 1),
                "ArrowLeft" if !typing && i > 0 => go(i - 1),
                "Tab" => {
                    let mut scopes: Vec<web_sys::Element> = card.get_untracked().into_iter().map(Into::into).collect();
                    if let Some(t) = steps
                        .with_value(|s| s[i.min(n - 1)].open.then_some(s[i.min(n - 1)].target).flatten())
                        .and_then(|sel| document().query_selector(sel).ok().flatten())
                    {
                        scopes.push(t);
                    }
                    let f = focusables(&scopes);
                    if f.is_empty() {
                        return;
                    }
                    let at = document()
                        .active_element()
                        .and_then(|a| f.iter().position(|x| x.unchecked_ref::<web_sys::Element>() == &a));
                    let k = match (at, e.shift_key()) {
                        (None, false) => 0,
                        (None, true) => f.len() - 1,
                        (Some(k), false) => (k + 1) % f.len(),
                        (Some(k), true) => (k + f.len() - 1) % f.len(),
                    };
                    e.prevent_default();
                    let _ = f[k].focus();
                }
                _ => {}
            }
        }),
    ]);
    on_cleanup(move || {
        for h in handles.try_update_value(std::mem::take).unwrap_or_default() {
            h.remove();
        }
    });

    // the dimmed area: four blocks around the hole (no target: everything, the hole shrinks to the middle)
    let rect = move || {
        hole.get().unwrap_or_else(|| {
            let (vw, vh) = viewport();
            (vw / 2.0, vh / 2.0, 0.0, 0.0)
        })
    };
    let top = move || {
        let (_, y, _, _) = rect();
        format!("left:0;right:0;top:0;height:{}px", y.max(0.0))
    };
    let bottom = move || {
        let (_, y, _, h) = rect();
        format!("left:0;right:0;bottom:0;top:{}px", (y + h).max(0.0))
    };
    let left = move || {
        let (x, y, _, h) = rect();
        format!("left:0;top:{}px;width:{}px;height:{}px", y.max(0.0), x.max(0.0), h)
    };
    let right = move || {
        let (x, y, w, h) = rect();
        format!("right:0;top:{}px;left:{}px;height:{}px", y.max(0.0), (x + w).max(0.0), h)
    };
    let ring = move || {
        let (x, y, w, h) = rect();
        format!("left:{x}px;top:{y}px;width:{w}px;height:{h}px")
    };
    let open = move || steps.with_value(|s| s[cur()].open);
    let has_target = move || hole.get().is_some();

    let body = move || {
        let i = cur();
        steps.with_value(|s| {
            let s = &s[i];
            let task = s.task.as_ref().map(|t| {
                let text = t.text;
                view! {
                    <div class="task" class:done=move || done.get()>
                        <i></i>
                        <span>{move || if done.get() { tr("Erledigt ✓") } else { text }}</span>
                    </div>
                }
            });
            view! {
                <div class="tbody">
                    <h3>{s.title}</h3>
                    <p>{s.text}</p>
                    {task}
                </div>
            }
        })
    };
    let last = move || cur() == n - 1;
    let first = move || cur() == 0;

    view! {
        <div class="tour" role="dialog" aria-modal="true" aria-label=tr("Einführung")>
            <div class="tdim" style=top></div>
            <div class="tdim" style=bottom></div>
            <div class="tdim" style=left></div>
            <div class="tdim" style=right></div>
            <div class="tring" class:open=open class:hidden=move || !has_target() style=ring></div>
            <div
                class="tcard frame"
                class:ready=move || placed.get()
                node_ref=card
                style=move || {
                    let (x, y) = pos.get();
                    format!("left:{x}px;top:{y}px")
                }
            >
                <div class="thd">
                    <span class="num">{move || format!("{:02} / {:02}", cur() + 1, n)}</span>
                    <span class="barcode"></span>
                    <span class="grow"></span>
                    <span class="dots">
                        {(0..n).map(|k| view! { <i class:on=move || k <= cur()></i> }).collect_view()}
                    </span>
                </div>
                {body}
                <div class="tf">
                    <Show when=move || !last()>
                        <button class="skip" on:click=move |_| finish()>{tr("Überspringen")}</button>
                    </Show>
                    <span class="grow"></span>
                    <Show when=move || !first() && !last()>
                        <button on:click=move |_| go(cur().saturating_sub(1))>{tr("Zurück")}</button>
                    </Show>
                    <button class="primary" node_ref=next_btn on:click=move |_| go(cur() + 1)>
                        {move || {
                            if first() {
                                tr("Tour starten")
                            } else if last() {
                                tr("Los geht's")
                            } else {
                                tr("Weiter")
                            }
                        }}
                    </button>
                </div>
            </div>
        </div>
    }
}
