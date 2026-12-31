//! The strip at the left edge: my chats, my spaces, and a place to begin a new one.

use hubbub_protocol::{
    ChatId,
    chat::{Invite, UpdateMembership},
};
use leptos::{prelude::*, task::spawn_local};

use crate::{
    api, dom,
    route::Route,
    screens::chat_list::{settle, short_count},
    state::{App, Overlay, Room, use_app},
    ui::{Glyph, Hold, Icon, MenuItem, Popover, RoomAvatar, Spot},
};

#[component]
pub fn Strip() -> impl IntoView {
    let app = use_app();
    // What waits outside of all spaces.
    let news = Memo::new(move |_| {
        let chats: i64 = app.order.get().into_iter().map(|room| app.news_in(room)).sum();
        chats + app.secrets.with(|all| all.values().map(|s| s.news()).sum::<usize>()) as i64
    });
    view! {
        <nav class="strip" aria-label=t!("Spaces") class:alone=move || app.spaces.with(Vec::is_empty)>
            <a class="strip-item" href="/" title=t!("Your chats")
                aria-label=move || match news.get() {
                    0 => t!("Your chats").to_owned(),
                    n => tn!(n, "Your chats, 1 new message", "Your chats, {n} new messages"),
                }
                aria-current=move || app.place.with(Option::is_none).then_some("true")>
                <Glyph icon=Icon::Chat/>
                <Show when=move || (news.get() > 0)><span class="badge">{move || short_count(news.get())}</span></Show>
            </a>
            <For each=move || app.spaces.get() key=|space| space.id let:space><SpaceMark space/></For>
            <button type="button" class="strip-item" title=t!("New space") aria-label=t!("New space")
                on:click=move |_| app.overlay.set(Some(Overlay::NewChat { space: true }))>
                <Glyph icon=Icon::Plus/>
            </button>
        </nav>
    }
}

#[component]
fn SpaceMark(space: Room) -> impl IntoView {
    let app = use_app();
    let id = space.id;
    let menu = RwSignal::new(None::<Spot>);
    let hold = Hold::new(menu);
    // Something new, and how often somebody means me.
    let news = Memo::new(move |_| {
        inside(app, id).into_iter().fold((false, 0), |(new, mentions), room| {
            (new || app.news_in(room) > 0, mentions + room.chat.with(|c| c.mentions))
        })
    });
    let title = move || space.chat.with(|c| c.title.clone());
    view! {
        <a class="strip-item" href=Route::Space(id).href() title=title class:fresh=move || news.get().0
            aria-label=move || match news.get() {
                (_, n @ 1..) => tn!(n, "{space}, 1 mention", "{space}, {n} mentions", space = title()),
                (true, _) => t!("{space}, new messages", space = title()),
                _ => title(),
            }
            aria-current=move || (app.place.get() == Some(id)).then_some("true")
            on:click=move |event| {
                if !(event.ctrl_key() || event.meta_key() || event.shift_key()) {
                    event.prevent_default();
                    app.enter_space(id);
                }
            }
            on:pointerdown=move |e| hold.begin(&e)
            on:pointermove=move |e| hold.moved(&e)
            on:pointerup=move |_| hold.cancel()
            on:pointercancel=move |_| hold.cancel()
            on:contextmenu=move |e| {
                e.prevent_default();
                menu.set(Some(Spot::at(&e)));
            }>
            <RoomAvatar room=space/>
            <Show when=move || (news.get().1 > 0)>
                <span class="badge">{move || short_count(news.get().1)}</span>
            </Show>
        </a>
        <SpaceMenu space open=menu/>
    }
}

/// The channels of a space that I can see, in no particular order.
fn inside(app: App, space: ChatId) -> Vec<Room> {
    app.rooms.with(|rooms| {
        rooms.values().filter(|r| r.chat.with(|c| c.space.is_some_and(|s| s.id == space))).copied().collect()
    })
}

#[component]
pub fn SpaceMenu(space: Room, open: RwSignal<Option<Spot>>) -> impl IntoView {
    let app = use_app();
    let id = space.id;
    view! {
        <Popover open label=t!("Space options")>
            {move || {
                let (muted, manager) = space.chat.with(|c| (c.muted, c.role.can_manage()));
                let unread = inside(app, id).into_iter().any(|r| r.chat.with(|c| c.unread > 0));
                view! {
                    {unread.then(|| view! {
                        <MenuItem icon=Icon::Check label=t!("Mark everything as read") on_pick=move || {
                            for room in untrack(|| inside(app, id)) {
                                room.read_up_to(app, room.chat.with_untracked(|c| c.last_seq));
                            }
                        }/>
                    })}
                    {manager.then(|| view! {
                        <MenuItem icon=Icon::Link label=t!("Copy an invite link") on_pick=move || invite(app, id)/>
                        <MenuItem icon=Icon::Hash label=t!("New channel")
                            on_pick=move || app.overlay.set(Some(Overlay::NewChannel { space: id, section: None }))/>
                        <MenuItem icon=Icon::Plus label=t!("New heading")
                            on_pick=move || app.overlay.set(Some(Overlay::Heading { space: id, section: None }))/>
                    })}
                    <MenuItem icon=if muted { Icon::Bell } else { Icon::Muted } label=if muted { t!("Unmute") } else { t!("Mute") }
                        on_pick=move || settle(app, space, UpdateMembership { muted: Some(!muted), ..Default::default() })/>
                    <MenuItem icon=Icon::Info label=t!("People and details") on_pick=move || app.go(Route::SpaceInfo(id))/>
                }
            }}
        </Popover>
    }
}

/// Makes a link into the space and puts it on the clipboard.
fn invite(app: App, space: ChatId) {
    spawn_local(async move {
        match api::post::<Invite>(&format!("/chats/{space}/invite"), &()).await {
            Ok(made) => {
                let link = format!("{}{}", dom::origin(), Route::Invite(made.code).href());
                if dom::copy(&link).await {
                    app.say(t!("Invite link copied"));
                } else {
                    // There it can be selected by hand.
                    app.go(Route::SpaceInfo(space));
                }
            }
            Err(error) => app.complain(&error),
        }
    });
}
