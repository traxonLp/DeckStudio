//! The app's own dropdown in place of the native <select>: a field with a chevron that opens a list in the
//! HUD style (white edge, like the action picker). The list is drawn in a portal on #pop, so the
//! clip-path and overflow of panels and modals do not cut it off.
//! Also the on/off switch (`Switch`) in the same style.

use i18n::tr;
use leptos::ev;
use leptos::html;
use leptos::portal::Portal;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// Height of one row in the list (style.css .selpop .opt), for the decision to open upwards.
const ROW: f64 = 29.0;
const MAX_H: f64 = 320.0;

fn layer() -> web_sys::Element {
    let d = document();
    d.get_element_by_id("pop").unwrap_or_else(|| {
        let e = d.create_element("div").expect("div");
        e.set_id("pop");
        if let Some(b) = d.body() {
            let _ = b.append_child(&e);
        }
        e
    })
}

fn inside(e: &web_sys::Event, el: Option<web_sys::Element>) -> bool {
    match (e.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()), el) {
        (Some(t), Some(el)) => el.contains(Some(&t)),
        _ => false,
    }
}

/// Dropdown with `(value, label)` options. `value` may change from outside; a pick shows at once and goes
/// to `on_change` (only when it differs from the current value).
#[component]
pub fn Select(
    #[prop(into)] value: Signal<String>,
    #[prop(into)] options: Signal<Vec<(String, String)>>,
    #[prop(into)] on_change: Callback<String>,
    #[prop(optional, into)] id: Option<String>,
    #[prop(optional, into)] aria_label: Option<String>,
    #[prop(optional, into)] title: Option<String>,
    #[prop(optional, into)] style: Option<String>,
) -> impl IntoView {
    let cur = RwSignal::new(value.get_untracked());
    Effect::new(move |_| cur.set(value.get()));
    let open = RwSignal::new(false);
    let up = RwSignal::new(false);
    // highlighted row (mouse or arrow keys)
    let hi = RwSignal::new(0usize);
    let pos = RwSignal::new(String::new());
    let btn: NodeRef<html::Button> = NodeRef::new();
    let list: NodeRef<html::Div> = NodeRef::new();

    let label = move || {
        let c = cur.get();
        options.with(|o| o.iter().find(|(v, _)| *v == c).or(o.first()).map(|x| x.1.clone()).unwrap_or_default())
    };
    let show = move || {
        let Some(b) = btn.get_untracked() else { return };
        let n = options.with_untracked(Vec::len);
        if n == 0 {
            return;
        }
        let r = b.get_bounding_client_rect();
        let w = window();
        let vh = w.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(800.0);
        let vw = w.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(1200.0);
        let below = vh - r.bottom() - 8.0;
        let above = r.top() - 8.0;
        let want = (n as f64 * ROW + 2.0).min(MAX_H);
        let flip = below < want && above > below;
        let (edge, room) = if flip {
            (format!("bottom:{}px", vh - r.top() - 1.0), above)
        } else {
            (format!("top:{}px", r.bottom() - 1.0), below)
        };
        // in the right half the list grows to the left, so long labels fit
        let side = if r.left() > vw / 2.0 {
            format!("right:{}px;max-width:{}px", vw - r.right(), (r.right() - 8.0).max(r.width()))
        } else {
            format!("left:{}px;max-width:{}px", r.left(), (vw - r.left() - 8.0).max(r.width()))
        };
        up.set(flip);
        pos.set(format!("{side};min-width:{}px;{edge};max-height:{}px", r.width(), room.clamp(ROW * 3.0, MAX_H)));
        let c = cur.get_untracked();
        hi.set(options.with_untracked(|o| o.iter().position(|(v, _)| *v == c).unwrap_or(0)));
        open.set(true);
    };
    let pick = move |i: usize| {
        open.set(false);
        if let Some(b) = btn.get_untracked() {
            let _ = b.focus();
        }
        let Some(v) = options.with_untracked(|o| o.get(i).map(|x| x.0.clone())) else { return };
        if v != cur.get_untracked() {
            cur.set(v.clone());
            // last: the change may rebuild the view this dropdown sits in
            on_change.run(v);
        }
    };
    let key = move |e: ev::KeyboardEvent| {
        let n = options.with_untracked(Vec::len);
        let k = e.key();
        if !open.get_untracked() {
            if matches!(k.as_str(), "ArrowDown" | "ArrowUp" | "Enter" | " ") {
                e.prevent_default();
                show();
            }
            return;
        }
        match k.as_str() {
            "ArrowDown" => hi.update(|h| *h = (*h + 1).min(n.saturating_sub(1))),
            "ArrowUp" => hi.update(|h| *h = h.saturating_sub(1)),
            "PageDown" => hi.update(|h| *h = (*h + 8).min(n.saturating_sub(1))),
            "PageUp" => hi.update(|h| *h = h.saturating_sub(8)),
            "Home" => hi.set(0),
            "End" => hi.set(n.saturating_sub(1)),
            "Enter" | " " => pick(hi.get_untracked()),
            // only the list closes, not the modal or flyout around it (main.rs)
            "Escape" => {
                open.set(false);
                e.stop_propagation();
            }
            "Tab" => {
                open.set(false);
                return;
            }
            // type to jump: next row whose label starts with the letter
            k if k.chars().count() == 1 => {
                let k = k.to_lowercase();
                let start = hi.get_untracked();
                let hit = options.with_untracked(|o| {
                    (1..=n).map(|d| (start + d) % n).find(|&i| o[i].1.trim_start().to_lowercase().starts_with(&k))
                });
                match hit {
                    Some(i) => hi.set(i),
                    None => return,
                }
            }
            _ => return,
        }
        e.prevent_default();
    };
    // keep the highlighted row in view
    Effect::new(move |_| {
        let i = hi.get();
        if !open.get() {
            return;
        }
        let Some(l) = list.get() else { return };
        if let Some(c) = l.children().item(i as u32).and_then(|c| c.dyn_into::<web_sys::HtmlElement>().ok()) {
            let (t, h, top, ch) = (c.offset_top(), c.offset_height(), l.scroll_top(), l.client_height());
            if t < top {
                l.set_scroll_top(t);
            } else if t + h > top + ch {
                l.set_scroll_top(t + h - ch);
            }
        }
    });
    // close on a click, wheel or resize outside the list
    let elems = move || {
        (
            btn.get_untracked().map(|b| b.unchecked_into::<web_sys::Element>()),
            list.get_untracked().map(|l| l.unchecked_into()),
        )
    };
    let h1 = window_event_listener(ev::mousedown, move |e| {
        let (b, l) = elems();
        if open.get_untracked() && !inside(&e, b) && !inside(&e, l) {
            open.set(false);
        }
    });
    let h2 = window_event_listener(ev::wheel, move |e| {
        if open.get_untracked() && !inside(&e, elems().1) {
            open.set(false);
        }
    });
    let h3 = window_event_listener(ev::resize, move |_| open.set(false));
    let h4 = window_event_listener(ev::blur, move |_| open.set(false));
    on_cleanup(move || {
        h1.remove();
        h2.remove();
        h3.remove();
        h4.remove();
    });

    view! {
        <button
            type="button"
            class="dropdown"
            class:open=move || open.get()
            id=id
            style=style
            title=title
            aria-label=aria_label
            aria-haspopup="listbox"
            aria-expanded=move || open.get().to_string()
            node_ref=btn
            on:click=move |_| if open.get_untracked() { open.set(false) } else { show() }
            on:keydown=key
        >
            <span>{label}</span>
            <i class="fa-solid fa-chevron-down"></i>
        </button>
        <Show when=move || open.get()>
            <Portal mount=layer()>
                <div
                    class="selpop"
                    class:up=move || up.get()
                    role="listbox"
                    style=move || pos.get()
                    node_ref=list
                    on:mousedown=|e: ev::MouseEvent| e.prevent_default()
                >
                    {move || {
                        options
                            .get()
                            .into_iter()
                            .enumerate()
                            .map(|(i, (v, l))| {
                                view! {
                                    <div
                                        class="opt"
                                        role="option"
                                        class:on=move || cur.with(|c| *c == v)
                                        class:hi=move || hi.get() == i
                                        aria-selected=move || (hi.get() == i).to_string()
                                        on:mousemove=move |_| if hi.get_untracked() != i { hi.set(i) }
                                        on:click=move |_| pick(i)
                                    >
                                        {l}
                                    </div>
                                }
                            })
                            .collect_view()
                    }}
                </div>
            </Portal>
        </Show>
    }
}

/// Options from a fixed list of `(value, label)`.
pub fn opts(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect()
}

/// On/off switch in the app's style (style.css `.switch`): a square track with a sliding block, white when on.
/// `toggle` gets the wanted state; `on` follows whatever the owner then reports.
#[component]
pub fn Switch(
    on: Signal<bool>,
    disabled: Signal<bool>,
    #[prop(into)] title: String,
    #[prop(into)] toggle: Callback<bool>,
) -> impl IntoView {
    view! {
        <button
            class="switch"
            class:on=move || on.get()
            role="switch"
            aria-checked=move || on.get().to_string()
            title=title
            prop:disabled=move || disabled.get()
            on:click=move |_| toggle.run(!on.get_untracked())
        >
            <span class="track"><span class="knob"></span></span>
            <span>{move || if on.get() { tr("An") } else { tr("Aus") }}</span>
        </button>
    }
}
