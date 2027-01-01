//! Things that float on top: menus, dialogs, small notices.

use leptos::{html, portal::Portal, prelude::*};
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, KeyboardEvent, MouseEvent, PointerEvent};

use super::{Glyph, Icon};
use crate::{
    dom, motion,
    route::{Route, Tab},
    state::{Toast, ToastAction, use_app},
};

/// Where a menu holds on, in screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Spot {
    /// Right below (or above) the button that was pressed.
    pub fn of(event: &MouseEvent) -> Option<Self> {
        let element: Element = event.current_target()?.dyn_into().ok()?;
        Some(Self::beside(&element.get_bounding_client_rect()))
    }

    pub fn beside(r: &web_sys::DomRect) -> Self {
        Self { x: r.left(), y: r.top(), width: r.width(), height: r.height() }
    }

    /// Right at the pointer, for right clicks.
    pub fn at(event: &MouseEvent) -> Self {
        Self { x: event.client_x().into(), y: event.client_y().into(), width: 0.0, height: 0.0 }
    }
}

/// Press and hold to open a menu on touch screens. Android reports `contextmenu` itself, Safari on the iPhone does
/// not. So this waits a little longer, and does nothing where the menu has opened already.
#[derive(Clone, Copy)]
pub struct Hold {
    menu: RwSignal<Option<Spot>>,
    /// Changing the number cancels the press that is waiting.
    turn: StoredValue<u32>,
    from: StoredValue<(i32, i32)>,
}

impl Hold {
    pub fn new(menu: RwSignal<Option<Spot>>) -> Self {
        Self { menu, turn: StoredValue::new(0), from: StoredValue::new((0, 0)) }
    }

    pub fn begin(self, event: &PointerEvent) {
        self.cancel();
        if event.pointer_type() != "touch" {
            return;
        }
        let (turn, spot) = (self.turn.get_value(), Spot::at(event));
        self.from.set_value((event.client_x(), event.client_y()));
        dom::later(600, move || {
            let still = self.turn.try_get_value() == Some(turn);
            if still && self.menu.try_with_untracked(Option::is_none) == Some(true) {
                self.menu.set(Some(spot));
            }
        });
    }

    /// A finger that slides away is scrolling.
    pub fn moved(self, event: &PointerEvent) {
        let (x, y) = self.from.get_value();
        if (event.client_x() - x).abs() + (event.client_y() - y).abs() > 12 {
            self.cancel();
        }
    }

    pub fn cancel(self) {
        self.turn.update_value(|t| *t = t.wrapping_add(1));
    }
}

/// Lets the items inside close the menu they are in.
#[derive(Clone, Copy)]
pub struct Closer(RwSignal<Option<Spot>>);

impl Closer {
    pub fn here() -> Self {
        expect_context()
    }

    pub fn close(self) {
        self.0.set(None);
    }
}

/// A floating menu. On phones it slides up from the bottom edge.
#[component]
pub fn Popover(
    open: RwSignal<Option<Spot>>,
    #[prop(into)] label: String,
    /// A panel to choose from instead of a list of items.
    #[prop(optional)]
    panel: bool,
    children: ChildrenFn,
) -> impl IntoView {
    let children = StoredValue::new(children);
    let label = StoredValue::new(label);
    move || {
        open.get().map(|spot| {
            let (node, veil) = (NodeRef::<html::Div>::new(), NodeRef::<html::Div>::new());
            let before = StoredValue::new_local(document().active_element());
            provide_context(Closer(open));
            Effect::new(move |_| {
                if let Some(element) = node.get() {
                    place(&element, spot);
                    if !dom::is_touch() || !panel {
                        focus_item(&element, 0);
                    }
                }
            });
            on_cleanup(move || {
                // Give the focus back, unless the chosen item has moved it elsewhere (to the composer, say).
                let inside = document().active_element().is_none_or(|active| {
                    active.tag_name() == "BODY" || node.get_untracked().is_some_and(|n| n.contains(Some(&active)))
                });
                if inside && let Some(before) = before.get_value().and_then(|e| e.dyn_into::<HtmlElement>().ok()) {
                    let _ = before.focus();
                }
            });
            // On phones the menu comes up under the finger that opened it. Letting go must not choose what is there.
            let pressed = StoredValue::new(false);
            let on_click = move |event: MouseEvent| {
                if event.detail() > 0 && !pressed.get_value() {
                    event.prevent_default();
                    event.stop_propagation();
                }
            };
            let on_key = move |event: KeyboardEvent| {
                let Some(element) = node.get_untracked() else { return };
                match event.key().as_str() {
                    "Escape" => {
                        event.stop_propagation();
                        open.set(None);
                    }
                    "ArrowDown" if !panel => {
                        event.prevent_default();
                        focus_item(&element, 1);
                    }
                    "ArrowUp" if !panel => {
                        event.prevent_default();
                        focus_item(&element, -1);
                    }
                    "Tab" if !panel => open.set(None),
                    _ => {}
                }
            };
            view! {
                <Portal>
                    {motion::leaves(node, if is_sheet() { "translateY(100%)" } else { "scale(0.97)" })}
                    {motion::leaves(veil, "none")}
                    <div class="veil" node_ref=veil on:pointerdown=move |_| open.set(None)
                        on:contextmenu=move |e| { e.prevent_default(); open.set(None) }></div>
                    <div class="pop" class:panel=panel node_ref=node tabindex="-1" on:keydown=on_key
                        on:pointerdown:capture=move |_| pressed.set_value(true) on:click:capture=on_click
                        role=if panel { "dialog" } else { "menu" } aria-label=label.get_value()>
                        {children.with_value(|c| c())}
                    </div>
                </Portal>
            }
        })
    }
}

/// On phones, what floats comes up from the bottom edge.
fn is_sheet() -> bool {
    dom::matches("(max-width: 40rem)")
}

/// Puts the menu next to its spot, flipped or pushed inside when it would leave the screen.
fn place(element: &HtmlElement, spot: Spot) {
    if is_sheet() {
        return;
    }
    const GAP: f64 = 6.0;
    let size = |v: Result<wasm_bindgen::JsValue, _>| v.ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
    let (screen_w, screen_h) = (size(window().inner_width()), size(window().inner_height()));
    let (w, h) = (f64::from(element.offset_width()), f64::from(element.offset_height()));

    let leans = spot.x + w > screen_w - GAP;
    let x = if leans { spot.x + spot.width - w } else { spot.x };
    let below = spot.y + spot.height + GAP;
    let above = below + h > screen_h - GAP && spot.y - GAP - h > GAP;
    let y = if above { spot.y - GAP - h } else { below };
    let style = web_sys::HtmlElement::style(element);
    // It grows out of the button that opened it.
    let corner = format!("{} {}", if leans { "right" } else { "left" }, if above { "bottom" } else { "top" });
    let _ = style.set_property("transform-origin", &corner);
    let _ = style.set_property("left", &format!("{}px", x.clamp(GAP, (screen_w - w - GAP).max(GAP))));
    let _ = style.set_property("top", &format!("{}px", y.clamp(GAP, (screen_h - h - GAP).max(GAP))));
}

/// Moves the focus to the next item (`step` = 1), the previous one (-1) or the first (0).
fn focus_item(element: &HtmlElement, step: i32) {
    let Ok(items) = element.query_selector_all("[role^=menuitem]:not([disabled]), input, textarea, button") else {
        return;
    };
    let count = items.length() as i32;
    if count == 0 {
        let _ = element.focus();
        return;
    }
    let active = document().active_element();
    let now = (0..count).find(|&i| items.get(i as u32).is_some_and(|n| Some(n.unchecked_into()) == active));
    let next = match (step, now) {
        (0, _) | (_, None) => 0,
        (step, Some(now)) => (now + step).rem_euclid(count),
    };
    if let Some(item) = items.get(next as u32).and_then(|n| n.dyn_into::<HtmlElement>().ok()) {
        let _ = item.focus();
    }
}

#[component]
pub fn MenuItem(
    icon: Icon,
    #[prop(into)] label: String,
    #[prop(optional, into)] hint: Option<String>,
    #[prop(optional)] danger: bool,
    #[prop(optional, into)] checked: Option<Signal<bool>>,
    on_pick: impl Fn() + 'static,
) -> impl IntoView {
    let menu = Closer::here();
    let pick = move |_| {
        menu.close();
        on_pick();
    };
    view! {
        <button type="button" class="menu-item" class:danger=danger on:click=pick
            role=if checked.is_some() { "menuitemradio" } else { "menuitem" }
            aria-checked=move || checked.map(|c| c.get().to_string())>
            <Glyph icon/>
            <span class="menu-label">{label} {hint.map(|h| view! { <small>{h}</small> })}</span>
            {checked.map(|c| view! { <Show when=move || c.get()><Glyph icon=Icon::Check/></Show> })}
        </button>
    }
}

/// Dialogs use the `<dialog>` element: the browser keeps the focus inside and listens for Esc.
#[component]
pub fn Dialog(
    #[prop(into)] title: String,
    #[prop(into)] on_close: Callback<()>,
    /// `wide`, `photo`… for another size.
    #[prop(optional)]
    kind: &'static str,
    children: Children,
) -> impl IntoView {
    let node = NodeRef::<html::Dialog>::new();
    Effect::new(move |_| {
        if let Some(dialog) = node.get()
            && !dialog.open()
        {
            let _ = dialog.show_modal();
        }
    });
    motion::leaves(node, if is_sheet() { "translateY(100%)" } else { "scale(0.98)" });
    on_cleanup(motion::fade_backdrop);
    let backdrop = move |event: MouseEvent| {
        let inside = event.target().zip(node.get_untracked()).is_none_or(|(target, dialog)| {
            target.dyn_ref::<Element>().is_none_or(|t| *t != *dialog.unchecked_ref::<Element>())
        });
        if !inside {
            on_close.run(());
        }
    };
    let heading = title.clone();
    view! {
        <dialog class=format!("dialog {kind}") node_ref=node aria-label=title on:mousedown=backdrop
            on:cancel=move |e: web_sys::Event| { e.prevent_default(); on_close.run(()) }
            on:close=move |_| on_close.run(())>
            <div class="dialog-body">
                <header>
                    <h2>{heading}</h2>
                    <button type="button" class="icon-btn" aria-label=t!("Close") on:click=move |_| on_close.run(())>
                        <Glyph icon=Icon::Close/>
                    </button>
                </header>
                {children()}
            </div>
        </dialog>
    }
}

/// Asks again before something that cannot be undone.
#[component]
pub fn Confirm(
    #[prop(into)] title: String,
    #[prop(into)] text: String,
    #[prop(into)] action: String,
    #[prop(into)] on_yes: Callback<()>,
    #[prop(into)] on_close: Callback<()>,
) -> impl IntoView {
    let yes = move |_| {
        on_close.run(());
        on_yes.run(());
    };
    view! {
        <Dialog title on_close kind="small">
            <p>{text}</p>
            <footer class="actions">
                <button type="button" class="btn" on:click=move |_| on_close.run(())>{t!("Cancel")}</button>
                <button type="button" class="btn danger" on:click=yes>{action}</button>
            </footer>
        </Dialog>
    }
}

#[component]
pub fn Toasts() -> impl IntoView {
    let app = use_app();
    let act = move |toast: &Toast| {
        app.dismiss(toast.id);
        match toast.action.clone() {
            Some(ToastAction::ConnectAi) => app.go(Route::Settings(Some(Tab::Ai))),
            Some(ToastAction::Show { chat, seq }) => app.go(Route::message(chat, seq)),
            Some(ToastAction::Restore { chat, text }) => {
                if let Some(room) = app.room(chat) {
                    room.desk.text.set(text);
                }
            }
            None => {}
        }
    };
    view! {
        <div class="toasts" role="status" aria-live="polite">
            <For each=move || app.toasts.get() key=|t| t.id let:toast>
                {
                    let id = toast.id;
                    let action = toast.action.as_ref().map(|a| match a {
                        ToastAction::ConnectAi => t!("Connect an AI"),
                        ToastAction::Restore { .. } => t!("Undo"),
                        ToastAction::Show { .. } => t!("Show"),
                    });
                    let chosen = toast.clone();
                    view! {
                        <div class="toast" class:bad=toast.bad id=format!("toast-{id}")>
                            <Show when=move || toast.bad><Glyph icon=Icon::Warn/></Show>
                            <span>{toast.text.clone()}</span>
                            {action.map(|label| {
                                let chosen = chosen.clone();
                                view! {
                                    <button type="button" class="btn" on:click=move |_| act(&chosen)>{label}</button>
                                }
                            })}
                            <button type="button" class="icon-btn" aria-label=t!("Close this notice")
                                on:click=move |_| app.dismiss(id)>
                                <Glyph icon=Icon::Close/>
                            </button>
                        </div>
                    }
                }
            </For>
        </div>
    }
}
