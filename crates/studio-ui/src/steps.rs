//! Steps of a multi action in the key editor: a list to add, change, move and test them. A pause is a step of its
//! own (`wait`). deckd reports each step while the action runs (`Store::multi`).

use i18n::{Lang, tr};
use leptos::ev;
use leptos::html;
use leptos::prelude::*;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

use crate::model::{self, s};
use crate::panel::{ActionFields, ActionPicker, action_parts, edit_key};
use crate::store::{MultiRun, Store, use_store};

/// Change the list of steps; the marks of the last run no longer fit then.
fn edit_steps(st: Store, f: impl FnOnce(&mut Vec<Value>)) {
    edit_key(st, |k| {
        let l = &mut k["action"]["actions"];
        if !l.is_array() {
            *l = json!([]);
        }
        if let Some(l) = l.as_array_mut() {
            f(l);
        }
    });
    st.multi.update(|m| {
        if let Some(r) = m.get_mut(&(st.page.get_untracked(), st.key.get_untracked())) {
            *r = MultiRun { running: r.running, stale: r.running, ..Default::default() };
        }
    });
}

/// Seconds as a text field; what can not be read goes back to the value before.
#[component]
fn Seconds(#[prop(into)] value: Signal<f64>, on_change: Callback<f64>, label: &'static str) -> impl IntoView {
    let text = move || {
        let t = value.get().to_string();
        if i18n::get() == Lang::De { t.replace('.', ",") } else { t }
    };
    view! {
        <input
            class="secs"
            inputmode="decimal"
            aria-label=label
            prop:value=text
            on:change=move |e| {
                match model::parse_seconds(&event_target_value(&e)) {
                    Some(n) => on_change.run(n),
                    None => event_target::<web_sys::HtmlInputElement>(&e).set_value(&text()),
                }
            }
        />
    }
}

/// Seconds in the config, a number or a text.
fn secs(v: &Value, default: f64) -> f64 {
    v.as_f64().or_else(|| v.as_str()?.parse().ok()).unwrap_or(default)
}

#[component]
pub fn Steps(v: Memo<Value>) -> impl IntoView {
    let st = use_store();
    let list: NodeRef<html::Ol> = NodeRef::new();
    let open = RwSignal::new(None::<usize>);
    let adding = RwSignal::new(false);
    // dragged step and the gap it would go to (0 = before the first)
    let drag = RwSignal::new(None::<usize>);
    let gap = RwSignal::new(None::<usize>);
    Effect::new(move |_| {
        st.key.track();
        st.page.track();
        open.set(None);
        drag.set(None);
        gap.set(None);
    });
    let len = Memo::new(move |_| v.with(|v| model::steps(&v["action"]).len()));
    let run = Memo::new(move |_| {
        let id = (st.page.get(), st.key.get());
        st.multi.with(|m| m.get(&id).filter(|r| !r.stale).cloned().unwrap_or_default())
    });

    let row_el = move |i: usize| {
        let l: web_sys::Element = list.get_untracked()?.into();
        l.children().item(i as u32)
    };
    // after the rows were built: into the first field of a step
    let focus = move |i: usize, what: &'static str| {
        set_timeout(
            move || {
                if let Some(e) = row_el(i)
                    .and_then(|r| r.query_selector(what).ok().flatten())
                    .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok())
                {
                    let _ = e.focus();
                }
            },
            std::time::Duration::from_millis(0),
        );
    };
    let shift = move |from: usize, to: usize| {
        if from != to && to < len.get_untracked() {
            open.set(None);
            edit_steps(st, |l| {
                if from < l.len() && to < l.len() {
                    let x = l.remove(from);
                    l.insert(to, x);
                }
            });
            focus(to, ".grip");
        }
    };
    let add = move |step: Value| {
        let i = len.get_untracked();
        let wait = s(&step, "type") == "wait";
        let fields = has_fields(&step);
        edit_steps(st, |l| l.push(step));
        adding.set(false);
        open.set(fields.then_some(i));
        if wait || fields {
            focus(i, if wait { "input" } else { ".sf input, .sf textarea, .sf button" });
        }
    };
    let pick = Callback::new(move |t: String| {
        add(match t.as_str() {
            "media" => json!({"type": "hotkey", "keys": "Play_Pause"}),
            "folder" => {
                let pid = st.profile.get_untracked();
                let here = st.page.get_untracked();
                let known = st.cfg.with_untracked(|c| model::folders(c, &pid).into_iter().find(|f| *f != here));
                let page = known.unwrap_or_else(|| {
                    let mut id = String::new();
                    st.cfg.update(|c| id = model::new_page(c, &pid, true));
                    id
                });
                json!({"type": "folder", "page": page})
            }
            _ => json!({"type": t}),
        });
    });

    let gap_at = move |y: f64| {
        let n = len.get_untracked();
        (0..n)
            .find(|i| {
                row_el(*i).is_some_and(|r| {
                    let b = r.get_bounding_client_rect();
                    y < b.top() + b.height() / 2.0
                })
            })
            .unwrap_or(n)
    };
    let drop = move |e: ev::PointerEvent| {
        if let Some(from) = drag.get_untracked() {
            let to = gap_at(e.client_y() as f64);
            drag.set(None);
            gap.set(None);
            // the step itself leaves a place free
            shift(from, if to > from { to - 1 } else { to });
        }
    };

    let row = move |i: usize| {
        let step = Memo::new(move |_| v.with(|v| json!({"action": v["action"]["actions"][i].clone()})));
        let is_wait = Memo::new(move |_| step.with(|x| s(&x["action"], "type") == "wait"));
        let is_open = Memo::new(move |_| open.get() == Some(i) && step.with(|x| has_fields(&x["action"])));
        let error = Memo::new(move |_| run.with(|r| r.errors.get(&i).cloned()));
        let head = move || {
            if is_wait.get() {
                return view! {
                    <span class="wt">
                        {tr("Pause")}
                        <Seconds
                            value=Signal::derive(move || step.with(|x| secs(&x["action"]["seconds"], 1.0)))
                            label=tr("Pause in Sekunden")
                            on_change=Callback::new(move |n: f64| {
                                edit_key(st, |k| {
                                    if let Some(a) = k.pointer_mut(&format!("/action/actions/{i}")) {
                                        a["seconds"] = json!(n);
                                    }
                                })
                            })
                        />
                        "s"
                    </span>
                }
                .into_any();
            }
            let parts = Memo::new(move |_| step.with(|x| action_parts(st, &x["action"])));
            let todo = move || {
                step.with(|x| model::needed_field(s(&x["action"], "type")).is_some())
                    && parts.with(|p| p.1.trim().is_empty())
            };
            view! {
                <button
                    class="stx"
                    disabled=move || !step.with(|x| has_fields(&x["action"]))
                    aria-expanded=move || is_open.get().to_string()
                    on:click=move |_| {
                        adding.set(false);
                        open.update(|o| *o = if *o == Some(i) { None } else { Some(i) });
                    }
                >
                    <b>{move || parts.get().0}</b>
                    <small class:todo=todo>
                        {move || if todo() { tr("Noch nicht ausgefüllt").to_string() } else { parts.get().1 }}
                    </small>
                </button>
            }
            .into_any()
        };
        view! {
            <li
                class="step"
                class:wait=move || is_wait.get()
                class:open=move || is_open.get()
                class:drag=move || drag.get() == Some(i)
                class:before=move || gap.get() == Some(i)
                class:after=move || gap.get() == Some(i + 1) && i + 1 == len.get()
                class:run=move || run.with(|r| r.running && r.step == Some(i))
                class:ok=move || run.with(|r| i < r.done && !r.errors.contains_key(&i))
                class:err=move || error.with(Option::is_some)
            >
                <div class="sh">
                    <button
                        class="grip"
                        aria-label=tr("Schritt verschieben, mit Pfeil hoch oder runter")
                        title=tr("Ziehen, oder mit den Pfeiltasten verschieben")
                        on:pointerdown=move |e| {
                            if e.button() == 0 {
                                // the list gets the moves, also outside of it
                                if let Some(l) = list.get_untracked() {
                                    let _ = l.set_pointer_capture(e.pointer_id());
                                }
                                drag.set(Some(i));
                            }
                        }
                        on:keydown=move |e| {
                            let to = match e.key().as_str() {
                                "ArrowUp" => i.checked_sub(1),
                                "ArrowDown" => Some(i + 1),
                                _ => return,
                            };
                            e.prevent_default();
                            if let Some(to) = to {
                                shift(i, to);
                            }
                        }
                    >
                        <i class="fa-solid fa-grip-vertical"></i>
                    </button>
                    <span class="aic">
                        <i class=move || {
                            let t = step.with(|x| model::ui_type(&x["action"]));
                            format!("fa-solid fa-{}", model::action_icon(&t).unwrap_or("square"))
                        }></i>
                    </span>
                    {head}
                    <span class="sb">
                        <button
                            title=tr("Duplizieren")
                            aria-label=tr("Schritt duplizieren")
                            on:click=move |_| {
                                open.set(None);
                                edit_steps(st, |l| {
                                    if let Some(x) = l.get(i).cloned() {
                                        l.insert(i + 1, x);
                                    }
                                });
                            }
                        >
                            <i class="fa-solid fa-copy"></i>
                        </button>
                        <button
                            title=tr("Löschen")
                            aria-label=tr("Schritt löschen")
                            on:click=move |_| {
                                open.set(None);
                                edit_steps(st, |l| {
                                    if i < l.len() {
                                        l.remove(i);
                                    }
                                });
                            }
                        >
                            <i class="fa-solid fa-trash"></i>
                        </button>
                    </span>
                </div>
                {move || is_open.get().then(|| view! { <div class="sf"><ActionFields v=step step=i /></div> })}
                {move || error.get().map(|t| view! { <div class="emsg">{t}</div> })}
            </li>
        }
    };

    view! {
        <div class="grp">{tr("Schritte")}</div>
        <Show
            when=move || { len.get() > 0 }
            fallback=|| view! {
                <div class="nosteps">
                    <b>{tr("Noch keine Schritte")}</b>
                    {tr("Ein Tastendruck führt sie von oben nach unten aus, ein zweiter stoppt sie.")}
                </div>
            }
        >
            <ol
                class="steps"
                class:dragging=move || drag.get().is_some()
                node_ref=list
                on:pointermove=move |e| {
                    if drag.get_untracked().is_some() {
                        gap.set(Some(gap_at(e.client_y() as f64)));
                    }
                }
                on:pointerup=drop
                on:pointercancel=move |_| {
                    drag.set(None);
                    gap.set(None);
                }
            >
                {move || (0..len.get()).map(row).collect_view()}
            </ol>
        </Show>
        <ActionPicker v=v on_pick=pick add=adding />
        <div class="row">
            <button
                class:primary=move || len.get() == 0 && !adding.get()
                aria-expanded=move || adding.get().to_string()
                on:click=move |_| {
                    open.set(None);
                    adding.update(|a| *a = !*a);
                }
            >
                {move || {
                    if adding.get() {
                        view! { <i class="fa-solid fa-xmark"></i> {tr("Abbrechen")} }.into_any()
                    } else {
                        view! { <i class="fa-solid fa-plus"></i> {tr("Schritt")} }.into_any()
                    }
                }}
            </button>
            <button on:click=move |_| add(json!({"type": "wait", "seconds": 1}))>
                <i class="fa-solid fa-hourglass-half"></i> {tr("Pause")}
            </button>
        </div>
        <label class="gap">
            <span>{tr("Abstand zwischen Schritten")}</span>
            <Seconds
                value=Signal::derive(move || v.with(|v| secs(&v["action"]["delay"], 0.1)))
                label=tr("Abstand zwischen Schritten")
                on_change=Callback::new(move |n: f64| edit_key(st, |k| k["action"]["delay"] = json!(n)))
            />
            "s"
        </label>
    }
}

/// Has this step something to set?
fn has_fields(a: &Value) -> bool {
    let t = s(a, "type");
    t == "brightness" || model::needed_field(t).is_some()
}
