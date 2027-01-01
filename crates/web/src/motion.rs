//! Movement: what changes its place glides there, and what comes or goes fades, instead of everything changing at one
//! blow.
//!
//! Only places and transparency are animated. The browser can do that without working out the page again, so it stays
//! smooth on slow devices. For people who asked their device for less movement, nothing here moves.

use std::cell::RefCell;

use js_sys::{Function, JSON, Map, Promise, Reflect};
use leptos::{
    html::{Div, ElementType},
    prelude::*,
};
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use web_sys::{Element, HtmlElement, ResizeObserver};

use crate::dom;

/// Fast at first, then slower and slower: `--ease-out` in the style sheets.
const EASE: &str = "cubic-bezier(0.16, 1, 0.3, 1)";

fn animate(element: &Element, frames: Value, options: Value) -> Option<JsValue> {
    let value = |value: Value| JSON::parse(&value.to_string()).ok();
    let animate: Function = Reflect::get(element, &"animate".into()).ok()?.dyn_into().ok()?;
    animate.call2(element, &value(frames)?, &value(options)?).ok()
}

/// Nobody would see it, or somebody does not want to.
fn still() -> bool {
    document().hidden() || dom::prefers_still()
}

// ---- From one page to the next ----

/// What kind of change it is. The styles know these names, see `motion.css`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Something else in the middle.
    Page,
    /// On a phone, one step further in.
    Deeper,
    /// On a phone, one step back.
    Back,
    /// The panel at the side comes or goes.
    Panel,
    /// A call fills the window, or moves to the corner.
    Call,
    /// Other colors, or another way to draw messages.
    Look,
}

impl Change {
    fn name(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Deeper => "deeper",
            Self::Back => "back",
            Self::Panel => "panel",
            Self::Call => "call",
            Self::Look => "look",
        }
    }
}

/// Changes the page while the browser blends from the old picture into the new one. Browsers that cannot do that change it
/// at once.
pub fn blend(change: Change, act: impl FnOnce() + 'static) {
    let page = document();
    let start =
        Reflect::get(&page, &"startViewTransition".into()).ok().and_then(|f| f.dyn_into::<Function>().ok());
    let (Some(start), Some(root), false) = (start, page.document_element(), still()) else { return act() };
    let _ = root.set_attribute("data-change", change.name());
    let act = Closure::once_into_js(move || {
        act();
        // The new picture is taken once everything that depends on the change has been drawn.
        Promise::new(&mut |done, _| {
            let _ = window().set_timeout_with_callback(&done);
        })
    });
    let Ok(blending) = start.call1(&page, &act) else { return };
    BLENDING.replace(Some(blending.clone()));
    thread_local! {
        // Being cut short by the next change is no reason to complain.
        static FINE: Closure<dyn FnMut(JsValue)> = Closure::new(|_| {});
    }
    let promise = |name: &str| Reflect::get(&blending, &name.into()).ok()?.dyn_into::<Promise>().ok();
    FINE.with(|fine| {
        for name in ["ready", "updateCallbackDone"] {
            let _ = promise(name).map(|p| p.catch(fine));
        }
    });
    if let Some(finished) = promise("finished") {
        leptos::task::spawn_local(async move {
            let _ = wasm_bindgen_futures::JsFuture::from(finished).await;
            BLENDING.with_borrow_mut(|now| now.take_if(|now| *now == blending));
            if root.get_attribute("data-change").as_deref() == Some(change.name()) {
                let _ = root.remove_attribute("data-change");
            }
        });
    }
}

thread_local! {
    /// The blend that is going on.
    static BLENDING: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

/// Jumps to the end of the blend, if there is one.
fn cut_short() -> bool {
    let Some(blending) = BLENDING.take() else { return false };
    if let Ok(skip) = Reflect::get(&blending, &"skipTransition".into()).and_then(|f| f.dyn_into::<Function>()) {
        let _ = skip.call0(&blending);
    }
    true
}

/// As long as something blends, browsers let nobody touch it. So whoever is faster than that ends it, and what they press
/// still counts: by then, the new page is there.
pub fn never_in_the_way() {
    let missed = StoredValue::new(false);
    let _ = window_event_listener(leptos::ev::pointerdown, move |_| missed.set_value(cut_short()));
    let _ = window_event_listener(leptos::ev::wheel, |_| {
        cut_short();
    });
    let _ = window_event_listener(leptos::ev::click, move |event| {
        if !missed.get_value() || !event.is_trusted() {
            return;
        }
        missed.set_value(false);
        const USEFUL: &str = "a, button, input, textarea, select, label, summary";
        let (x, y) = (event.client_x() as f32, event.client_y() as f32);
        let there = document().element_from_point(x, y).and_then(|e| e.closest(USEFUL).ok().flatten());
        let Some(there) = there.and_then(|e| e.dyn_into::<HtmlElement>().ok()) else { return };
        // A finger finds its target only when it is lifted again, so there is nothing to make up for.
        let hit = event.target().and_then(|t| t.dyn_into::<web_sys::Node>().ok());
        if !there.contains(hit.as_ref()) {
            // Not from in here: this second click passes by here as well.
            leptos::task::spawn_local(async move {
                let _ = there.focus();
                there.click();
            });
        }
    });
}

// ---- Coming and going ----

/// Leaves a picture behind of something that is about to go, and lets it fade. `end` is where it goes meanwhile.
pub fn fade_away(node: &HtmlElement, end: &str) {
    let place = node.get_bounding_client_rect();
    if still() || place.width() == 0.0 {
        return;
    }
    let Ok(ghost) = node.clone_node_with_deep(true).map(JsCast::unchecked_into::<HtmlElement>) else { return };
    let _ = ghost.remove_attribute("id");
    for (name, value) in [("inert", ""), ("aria-hidden", "true")] {
        let _ = ghost.set_attribute(name, value);
    }
    let style = web_sys::HtmlElement::style(&ghost);
    let size = |v: f64| format!("{v}px");
    for (name, value) in [
        ("position", "fixed"),
        ("inset", "auto"),
        ("left", &size(place.left())),
        ("top", &size(place.top())),
        ("width", &size(place.width())),
        ("height", &size(place.height())),
        ("max-width", "none"),
        ("max-height", "none"),
        ("margin", "0"),
        ("animation", "none"),
        ("z-index", "var(--z-modal)"),
        ("pointer-events", "none"),
        ("view-transition-name", "none"),
    ] {
        let _ = style.set_property(name, value);
    }
    let Some(body) = document().body() else { return };
    if body.append_child(&ghost).is_err() {
        return;
    }
    ghost.set_scroll_top(node.scroll_top());
    animate(
        &ghost,
        json!([{ "opacity": 1, "transform": "none" }, { "opacity": 0, "transform": end }]),
        json!({ "duration": GONE, "easing": "ease-in", "fill": "forwards" }),
    );
    dom::later(GONE, move || ghost.remove());
}

/// How long something takes to go, in milliseconds. Shorter than coming, because nobody waits for it.
const GONE: u64 = 130;

/// [`fade_away`] as soon as the part of the view that calls this is taken down.
pub fn leaves<E>(node: NodeRef<E>, end: &'static str)
where
    E: ElementType<Output: JsCast + Clone + 'static> + 'static,
{
    on_cleanup(move || {
        if let Some(node) = element(node) {
            fade_away(&node, end);
        }
    });
}

/// The browser takes the shade behind a dialog away at once. This one fades in its place.
pub fn fade_backdrop() {
    let Some(shade) = document().create_element("div").ok().map(JsCast::unchecked_into::<HtmlElement>) else {
        return;
    };
    shade.set_class_name("shade");
    if still() || document().body().is_none_or(|body| body.append_child(&shade).is_err()) {
        return;
    }
    animate(
        &shade,
        json!([{ "opacity": 1 }, { "opacity": 0 }]),
        json!({ "duration": GONE, "easing": "ease-in", "fill": "forwards" }),
    );
    dom::later(GONE, move || shade.remove());
}

/// What a reference stands for, as long as it is there.
pub fn element<E>(node: NodeRef<E>) -> Option<HtmlElement>
where
    E: ElementType<Output: JsCast + Clone + 'static> + 'static,
{
    node.try_get_untracked().flatten().map(JsCast::unchecked_into)
}

// ---- Lists ----

/// Remembers where the rows of a list are, and lets them glide from there to their new places.
#[derive(Clone, Copy)]
pub struct Glide(StoredValue<Map, LocalStorage>);

impl Glide {
    pub fn new() -> Self {
        Self(StoredValue::new_local(Map::new()))
    }

    /// Has to be called whenever the order may have changed. `rows` is what to look for in the list.
    pub fn over(self, list: NodeRef<Div>, rows: &'static str) {
        // By then the rows are where they belong, but nobody has seen it yet.
        request_animation_frame(move || {
            let (Some(list), Some(before)) = (element(list), self.0.try_get_value()) else { return };
            // Hidden lists have no places.
            let Some(found) = list.offset_parent().and_then(|_| list.query_selector_all(rows).ok()) else {
                return;
            };
            let (first, now) = (before.size() == 0, Map::new());
            let (top, height) = (f64::from(list.scroll_top()), f64::from(list.client_height()));
            let seen = |y: f64| y > top - height && y < top + 2.0 * height;
            for row in (0..found.length()).filter_map(|i| found.get(i)?.dyn_into::<HtmlElement>().ok()) {
                let y = f64::from(row.offset_top());
                now.set(&row, &y.into());
                if first || still() {
                    continue;
                }
                let options = json!({ "duration": 320, "easing": EASE });
                match before.get(&row).as_f64() {
                    Some(old) if old != y && (seen(old) || seen(y)) => {
                        let from = format!("translateY({}px)", old - y);
                        animate(&row, json!([{ "transform": from }, { "transform": "none" }]), options);
                    }
                    None if seen(y) => {
                        animate(&row, json!([{ "opacity": 0 }, { "opacity": 1 }]), options);
                    }
                    _ => {}
                }
            }
            let _ = self.0.try_set_value(now);
        });
    }
}

/// Lets the mark on what is chosen glide over from the last choice. The mark is the `::before` of whatever `chosen` finds,
/// and `watch` reads what the choice depends on.
pub fn follow(list: NodeRef<Div>, chosen: &'static str, watch: impl Fn() + 'static) {
    let last = StoredValue::new_local(None::<(HtmlElement, [f64; 4])>);
    let place =
        |n: &HtmlElement| [n.offset_left(), n.offset_top(), n.offset_width(), n.offset_height()].map(f64::from);
    Effect::new(move |_| {
        watch();
        request_animation_frame(move || {
            let (Some(list), Some(before)) = (element(list), last.try_get_value()) else { return };
            let now = list.query_selector(chosen).ok().flatten().and_then(|n| n.dyn_into::<HtmlElement>().ok());
            if let (Some(now), Some((old, from))) = (&now, before)
                && *now != old
                && !still()
            {
                // The old one may have moved since.
                let from = if old.is_connected() { place(&old) } else { from };
                let [x, y, w, h] = place(now);
                if w > 0.0 && from[2] > 0.0 {
                    let start = format!(
                        "translate({}px, {}px) scale({}, {})",
                        from[0] - x,
                        from[1] - y,
                        from[2] / w,
                        from[3] / h.max(1.0)
                    );
                    animate(
                        now,
                        json!([{ "transform": start }, { "transform": "none" }]),
                        json!({ "duration": 300, "easing": EASE, "pseudoElement": "::before" }),
                    );
                }
            }
            let _ = last.try_set_value(now.map(|now| {
                let at = place(&now);
                (now, at)
            }));
        });
    });
}

/// Something new below pushes what is above it up gently. `calm` says whether it should: not while older messages come
/// in, or while somebody reads further up.
pub fn climb(lines: &HtmlElement, calm: impl Fn() -> bool + 'static) {
    let node = lines.clone();
    let size = move || (node.offset_width(), node.offset_height());
    let last = std::cell::Cell::new(size());
    let node = lines.clone();
    let on_size = Closure::<dyn FnMut()>::new(move || {
        let now = size();
        let ((old_width, old), (width, height)) = (last.replace(now), now);
        let grown = height - old;
        if grown == 0 || width != old_width || old == 0 || still() || grown.abs() > 1_200 || !calm() {
            return;
        }
        // Several of them add up, so a second message does not cut the first one short.
        animate(
            &node,
            json!([{ "transform": format!("translateY({grown}px)") }, { "transform": "none" }]),
            json!({ "duration": 280, "easing": EASE, "composite": "add" }),
        );
    });
    if let Ok(observer) = ResizeObserver::new(on_size.as_ref().unchecked_ref()) {
        observer.observe(lines);
        let kept = StoredValue::new_local((observer, on_size));
        on_cleanup(move || {
            let _ = kept.try_with_value(|(observer, _)| observer.disconnect());
        });
    }
}
