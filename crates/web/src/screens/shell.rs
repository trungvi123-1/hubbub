//! The frame: the list on the left, the content in the middle, the side panel on the right.

use leptos::prelude::*;
use web_sys::KeyboardEvent;

use super::{
    activity::Activity,
    auth::Auth,
    call::Calls,
    chat_list::ChatList,
    conversation::Conversation,
    invite::Invite,
    new_chat::NewChat,
    photos::Photos,
    plugins::{InstallDialog, PluginStore},
    search::Search,
    secret::SecretPage,
    settings::Settings,
    side::SidePanel,
    welcome::Welcome,
    workshop::Workshop,
};
use crate::{
    dom,
    prefs::Look,
    route::{Route, Side},
    state::{App, Overlay, Room, Session, use_app},
    ui::{Buzz, Empty, Icon, Toasts, person::PersonCard},
    upload,
};

#[component]
pub fn Shell() -> impl IntoView {
    let app = App::new();
    provide_context(app);
    if let Some(boot) = dom::element("boot") {
        boot.remove();
    }
    Effect::new(move |before: Option<Look>| {
        let look = app.look.get();
        look.show();
        // This also runs when the system turns dark. Another tab may have saved a newer look since.
        if before.is_some_and(|before| before != look) {
            look.save();
        }
        look
    });
    let _ = window_event_listener(leptos::ev::beforeunload, |event| {
        // The browser asks whether they really want to leave.
        if upload::is_busy() {
            event.prevent_default();
        }
    });

    view! {
        {move || match app.session.get() {
            Session::Checking => view! { <div class="boot"><Buzz/></div> }.into_any(),
            Session::SignedOut => view! { <Auth/> }.into_any(),
            Session::SignedIn => view! { <Desk/> }.into_any(),
            Session::Unreachable => view! {
                <main class="boot">
                    <Empty icon=Icon::Warn title=t!("The server cannot be reached")
                        text=t!("Check your network. The Hubbub server may also be down.")>
                        <button type="button" class="btn primary" on:click=move |_| app.check_session()>
                            {t!("Try again")}
                        </button>
                    </Empty>
                </main>
            }
            .into_any(),
        }}
        <Toasts/>
    }
}

#[component]
fn Desk() -> impl IntoView {
    let app = use_app();
    let keys = window_event_listener(leptos::ev::keydown, move |event| shortcuts(app, &event));
    on_cleanup(move || keys.remove());

    let view = move || {
        app.route.with(|route| match route {
            Route::Home => "list",
            Route::Chat { side: Some(_), .. } => "side",
            _ => "main",
        })
    };
    // Build the middle anew only when going somewhere else, not on every change of address.
    let page = Memo::new(move |_| {
        app.route.with(|route| match route {
            Route::Chat { id, .. } => Route::chat(*id),
            other => other.clone(),
        })
    });
    let side = Memo::new(move |_| {
        app.route.with(|route| match route {
            Route::Chat { id, side: Some(side), .. } => Some((*id, *side)),
            _ => None,
        })
    });

    view! {
        <div class="app" data-view=view>
            <ChatList/>
            <main class="stage">
                {move || match page.get() {
                    Route::Home => view! { <Welcome/> }.into_any(),
                    Route::Chat { id, .. } => view! { <ChatPage id/> }.into_any(),
                    Route::Secret(id) => view! { <SecretPage id/> }.into_any(),
                    Route::Activity => view! { <Activity/> }.into_any(),
                    Route::Settings(tab) => view! { <Settings tab/> }.into_any(),
                    Route::Plugins => view! { <PluginStore/> }.into_any(),
                    Route::Workshop(id) => view! { <Workshop id/> }.into_any(),
                    Route::Invite(code) => view! { <Invite code/> }.into_any(),
                }}
            </main>
            {move || {
                let (id, side) = side.get()?;
                app.room(id).map(|room| view! { <SidePanel room side/> })
            }}
        </div>
        <Overlays/>
        <Calls/>
    }
}

#[component]
fn ChatPage(id: hubbub_protocol::ChatId) -> impl IntoView {
    let app = use_app();
    let room = Memo::new(move |_| app.room(id));
    move || match (room.get(), app.rooms_loaded.get()) {
        (Some(room), _) => view! { <Conversation room/> }.into_any(),
        (None, false) => view! { <div class="boot"><Buzz/></div> }.into_any(),
        (None, true) => view! {
            <Empty icon=Icon::Lock title=t!("This chat cannot be opened")
                text=t!("It may have been deleted, or you are no longer in it.")>
                <a class="btn" href="/">{t!("Back to your chats")}</a>
            </Empty>
        }
        .into_any(),
    }
}

#[component]
fn Overlays() -> impl IntoView {
    let app = use_app();
    move || {
        app.overlay.get().map(|overlay| match overlay {
            Overlay::Search { chat } => view! { <Search chat/> }.into_any(),
            Overlay::NewChat => view! { <NewChat/> }.into_any(),
            Overlay::Forward(message) => view! { <super::message::ForwardDialog message=*message/> }.into_any(),
            Overlay::Photos { files, at } => view! { <Photos files at/> }.into_any(),
            Overlay::Person(id) => view! { <PersonCard id/> }.into_any(),
            Overlay::Install(plugin) => view! { <InstallDialog plugin=*plugin/> }.into_any(),
            Overlay::Readers(id) => view! { <super::message::ReadersDialog id/> }.into_any(),
            Overlay::Widget(start) => view! { <super::widget::WidgetDialog start=*start/> }.into_any(),
            Overlay::WidgetCode(id) => view! { <super::widget::CodeDialog id/> }.into_any(),
        })
    }
}

fn shortcuts(app: App, event: &KeyboardEvent) {
    let command = event.ctrl_key() || event.meta_key();
    match event.key().as_str() {
        "k" | "K" if command && !event.shift_key() => {
            event.prevent_default();
            let open = app.overlay.with_untracked(|o| matches!(o, Some(Overlay::Search { .. })));
            app.overlay.set((!open).then_some(Overlay::Search { chat: None }));
        }
        "ArrowUp" | "ArrowDown" if event.alt_key() => {
            event.prevent_default();
            step(app, if event.key() == "ArrowUp" { -1 } else { 1 });
        }
        "Escape" if app.overlay.with_untracked(Option::is_none) => {
            if let Route::Chat { id, side: Some(side), .. } = app.route.get_untracked() {
                event.prevent_default();
                close_side(app, id, side);
            }
        }
        _ => {}
    }
}

pub fn close_side(app: App, id: hubbub_protocol::ChatId, _: Side) {
    app.go(Route::chat(id));
    dom::after_paint(|| dom::focus("composer"));
}

/// Goes to the chat right above or right below.
fn step(app: App, by: i32) {
    let list: Vec<Room> =
        app.order.get_untracked().into_iter().filter(|r| r.chat.with_untracked(|c| !c.archived)).collect();
    if list.is_empty() {
        return;
    }
    let now = app.route.with_untracked(Route::chat_id);
    let at = list.iter().position(|r| Some(r.id) == now);
    let next = at.map_or(0, |at| (at as i32 + by).rem_euclid(list.len() as i32)) as usize;
    app.go(Route::chat(list[next].id));
}
