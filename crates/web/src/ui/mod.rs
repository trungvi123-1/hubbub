//! Pieces of the interface that are used everywhere.

mod avatar;
mod float;
mod icon;
pub mod person;
pub mod rich;

use hubbub_protocol::ChatId;
use leptos::{html, prelude::*, task::spawn_local};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Notification, NotificationPermission};

pub use self::{
    avatar::{Avatar, Face, RoomAvatar, Size, sign_of, tint},
    float::{Closer, Confirm, Dialog, Hold, MenuItem, Popover, Spot, Toasts},
    icon::{Buzz, Glyph, GoogleMark, Icon, Receipt, Wordmark},
    rich::Rich,
};
use crate::{
    dom, motion, outside, prefs,
    route::Route,
    state::{App, use_app},
};

/// A button with only an icon. It always has a name, for screen readers and on hover.
#[component]
pub fn IconButton(
    icon: Icon,
    #[prop(into)] label: String,
    #[prop(optional, into)] pressed: Option<Signal<bool>>,
    on_click: impl Fn(web_sys::MouseEvent) + 'static,
) -> impl IntoView {
    view! {
        <button type="button" class="icon-btn" title=label.clone() aria-label=label on:click=on_click
            aria-pressed=move || pressed.map(|p| p.get().to_string())>
            <Glyph icon/>
        </button>
    }
}

/// An on and off switch.
#[component]
pub fn Switch(
    #[prop(into)] label: String,
    #[prop(optional, into)] hint: Option<String>,
    #[prop(into)] on: Signal<bool>,
    #[prop(optional, into)] disabled: Signal<bool>,
    on_change: impl Fn(bool) + 'static,
) -> impl IntoView {
    view! {
        <label class="switch">
            <span>{label} {hint.map(|h| view! { <small>{h}</small> })}</span>
            <input type="checkbox" role="switch" prop:checked=on disabled=disabled
                on:change=move |e| on_change(event_target_checked(&e))/>
        </label>
    }
}

/// Picks one of a few short choices.
#[component]
pub fn Segments(
    #[prop(into)] label: String,
    options: Vec<(&'static str, &'static str)>,
    #[prop(into)] chosen: Signal<String>,
    on_pick: impl Fn(String) + Clone + 'static,
) -> impl IntoView {
    let list = NodeRef::<html::Div>::new();
    motion::follow(list, "[aria-checked=true]", move || chosen.track());
    view! {
        <div class="segments" role="radiogroup" aria-label=label node_ref=list>
            {options
                .into_iter()
                .map(|(value, text)| {
                    let on_pick = on_pick.clone();
                    let checked = Memo::new(move |_| chosen.with(|c| *c == value));
                    view! {
                        <button type="button" role="radio" aria-checked=move || checked.get().to_string()
                            on:click=move |_| on_pick(value.to_owned())>
                            {text}
                        </button>
                    }
                })
                .collect_view()}
        </div>
    }
}

/// Stands next to the name of a bot, so that nobody takes it for a person.
#[component]
pub fn BotMark() -> impl IntoView {
    view! { <small class="bot-mark">{t!("bot")}</small> }
}

/// One of a few choices that need a word of explanation.
#[component]
pub fn Choice(
    icon: Icon,
    #[prop(into)] name: String,
    #[prop(into)] about: String,
    #[prop(into)] on: Signal<bool>,
    on_pick: impl Fn() + 'static,
) -> impl IntoView {
    view! {
        <button type="button" class="choice" role="radio" aria-checked=move || on.get().to_string() on:click=move |_| on_pick()>
            <Glyph icon/>
            <span><b>{name}</b><small>{about}</small></span>
        </button>
    }
}

/// Links in the chats of other apps open in a browser inside those apps, which can do less. This leads to a real one.
#[component]
pub fn WayOut() -> impl IntoView {
    let (app, host) = (use_app(), RwSignal::new(outside::host_app()));
    let leave = move |_| {
        spawn_local(async move {
            let address = window().location().href().unwrap_or_default();
            let copied = dom::copy(&address).await;
            dom::sleep(1_500).await;
            // Not every app lets go. Then people have to get there by themselves.
            if !document().hidden() {
                app.say(if copied {
                    t!("The address is copied. Paste it into Chrome or Safari.").to_owned()
                } else {
                    t!("Open {address} in Chrome or Safari.", address)
                });
            }
        });
        outside::leave_host();
    };
    move || {
        host.get().map(|app| {
            view! {
                <aside class="nudge way-out">
                    <p>{t!("You opened Hubbub inside {app}. Calls, notifications and signing in with Google only work in a real browser.", app)}</p>
                    <IconButton icon=Icon::Close label=t!("Close") on_click=move |_| host.set(None)/>
                    <button type="button" class="btn small" on:click=leave>{t!("Open in the browser")}</button>
                </aside>
            }
        })
    }
}

/// Nothing here yet: says what is missing and what to do next.
#[component]
pub fn Empty(
    icon: Icon,
    #[prop(into)] title: String,
    #[prop(into)] text: String,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    view! {
        <div class="empty">
            <Glyph icon/>
            <h2>{title}</h2>
            <p>{text}</p>
            {children.map(|c| view! { <div class="actions">{c()}</div> })}
        </div>
    }
}

/// Grey shapes while data loads, in the outline of what is about to appear.
#[component]
pub fn Skeleton(#[prop(default = 6)] rows: usize) -> impl IntoView {
    view! {
        <div class="skeleton" role="status" aria-label=t!("Loading")>
            {(0..rows).map(|_| view! { <div><i></i><span></span></div> }).collect_view()}
        </div>
    }
}

pub fn can_notify() -> bool {
    js_sys::Reflect::has(&window(), &"Notification".into()).unwrap_or(false)
}

/// Asks for permission to show notifications. Has to be called right from a click.
pub fn ask_to_notify(done: impl Fn(bool) + 'static) {
    if !can_notify() {
        return done(false);
    }
    spawn_local(async move {
        if let Ok(promise) = Notification::request_permission() {
            let _ = JsFuture::from(promise).await;
        }
        done(Notification::permission() == NotificationPermission::Granted);
    });
}

pub fn notify(app: App, title: &str, body: &str, chat: ChatId, seq: i64) {
    if !can_notify() || Notification::permission() != NotificationPermission::Granted || !prefs::alerts() {
        return;
    }
    // Nobody sees this page, so the server tells the worker, and once is enough.
    if document().hidden() && outside::hears() {
        return;
    }
    outside::show(app, title, body, &chat.to_string(), Route::message(chat, seq).href());
}
