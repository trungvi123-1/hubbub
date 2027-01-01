//! The frame: the list on the left, the content in the middle, the side panel on the right.

use hubbub_protocol::chat::ChatKind;
use leptos::prelude::*;
use web_sys::KeyboardEvent;

use super::{
    activity::Activity,
    auth::Auth,
    bots::{BotPage, Bots},
    call::Calls,
    chat_list::Rail,
    conversation::Conversation,
    invite::Invite,
    new_chat::NewChat,
    photos::Photos,
    plugins::{InstallDialog, PluginStore},
    search::Search,
    secret::SecretPage,
    settings::Settings,
    side::SidePanel,
    space::{ChannelDialog, HeadingDialog, SpacePage, Strip},
    welcome::Welcome,
    workshop::Workshop,
};
use crate::{
    dom, motion,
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
    motion::never_in_the_way();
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
    let wheel = window_event_listener(leptos::ev::wheel, |event| dom::roll_sideways(&event));
    on_cleanup(move || {
        keys.remove();
        wheel.remove();
    });
    // When the server has a newer app, the page starts again as soon as nobody looks at it.
    Effect::new(move |_| {
        let Some(newer) = app.newer.get() else { return };
        // Only once: a browser that cannot get the new one must not go round in circles.
        if !app.awake.get() && is_idle(app) && dom::recall("newest").as_ref() != Some(&newer) {
            dom::remember("newest", &newer);
            dom::reload();
        }
    });

    let view = move || {
        app.route.with(|route| match route {
            Route::Home | Route::Space(_) => "list",
            Route::Chat { side: Some(_), .. } => "side",
            _ => "main",
        })
    };
    // Build the middle anew only when going somewhere else, not on every change of address.
    let page = Memo::new(move |_| {
        app.route.with(|route| match route {
            Route::Chat { id, .. } => Route::chat(*id),
            // Where there is room for both, the list of channels stands next to this page.
            Route::Space(id) => Route::SpaceInfo(*id),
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
            <Strip/>
            <Rail/>
            <main class="stage">
                {move || match page.get() {
                    Route::Home => view! { <Welcome/> }.into_any(),
                    Route::Chat { id, .. } => view! { <ChatPage id/> }.into_any(),
                    Route::Secret(id) => view! { <SecretPage id/> }.into_any(),
                    Route::Space(id) | Route::SpaceInfo(id) => view! { <SpacePage id/> }.into_any(),
                    Route::Activity => view! { <Activity/> }.into_any(),
                    Route::Settings(tab) => view! { <Settings tab/> }.into_any(),
                    Route::Plugins => view! { <PluginStore/> }.into_any(),
                    Route::Workshop(id) => view! { <Workshop id/> }.into_any(),
                    Route::Bots => view! { <Bots/> }.into_any(),
                    Route::Bot(id) => view! { <BotPage id/> }.into_any(),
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

/// Nothing is open or going on that would be cut off by starting again.
fn is_idle(app: App) -> bool {
    let at_rest = app.route.with(|route| match route {
        Route::Home | Route::Space(_) | Route::Activity => true,
        Route::Chat { id, side: None, .. } => app.room(*id).is_none_or(|room| room.desk.is_bare()),
        _ => false,
    });
    let has_sound = || document().query_selector(".record-bar, .voice.playing").is_ok_and(|found| found.is_some());
    at_rest
        && app.overlay.with(Option::is_none)
        && app.talk.with(Option::is_none)
        && !upload::is_busy()
        && !has_sound()
}

#[component]
fn ChatPage(id: hubbub_protocol::ChatId) -> impl IntoView {
    let app = use_app();
    let room = Memo::new(move |_| app.room(id));
    // Nobody writes in a space itself. Its address leads on to the page about it.
    let is_space = |room: Room| room.chat.with_untracked(|c| c.kind == ChatKind::Space);
    Effect::new(move |_| {
        if room.get().is_some_and(is_space) {
            app.replace(Route::SpaceInfo(id));
        }
    });
    move || match (room.get(), app.rooms_loaded.get()) {
        (Some(room), _) if is_space(room) => ().into_any(),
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
            Overlay::NewChat { space } => view! { <NewChat space/> }.into_any(),
            Overlay::NewChannel { space, section } => view! { <ChannelDialog space section/> }.into_any(),
            Overlay::Heading { space, section } => view! { <HeadingDialog space section/> }.into_any(),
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
    let list: Vec<Room> = match app.place.get_untracked().and_then(|id| app.room_now(id)) {
        Some(space) => untrack(|| app.shelves(space)).into_iter().flat_map(|shelf| shelf.rooms).collect(),
        None => app.order.get_untracked().into_iter().filter(|r| r.chat.with_untracked(|c| !c.archived)).collect(),
    };
    if list.is_empty() {
        return;
    }
    let now = app.route.with_untracked(Route::chat_id);
    let at = list.iter().position(|r| Some(r.id) == now);
    let next = at.map_or(0, |at| (at as i32 + by).rem_euclid(list.len() as i32)) as usize;
    app.go(Route::chat(list[next].id));
}
