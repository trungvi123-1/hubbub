//! Ctrl+K: jump to people and groups, and search all messages.

use hubbub_protocol::{
    ChatId,
    chat::{Chat, ChatCard, SearchHit},
    text::fold,
    user::User,
};
use leptos::{prelude::*, task::spawn_local};
use web_sys::KeyboardEvent;

use super::new_chat::members;
use crate::{
    api::{self, encode},
    dom,
    route::{Route, Side, Tab},
    state::{App, Room, use_app},
    time,
    ui::{Avatar, Dialog, Face, Glyph, Icon, RoomAvatar, Size},
};

#[derive(Clone, PartialEq)]
enum Hit {
    Room(Box<Room>),
    Person(Box<User>),
    Place(Box<ChatCard>),
    Said(Box<SearchHit>),
    Page(Icon, &'static str, Route),
}

impl Hit {
    fn section(&self) -> &'static str {
        match self {
            Self::Room(_) => t!("Chats"),
            Self::Person(_) => t!("People"),
            Self::Place(_) => t!("Public groups, channels and spaces"),
            Self::Said(_) => t!("Messages"),
            Self::Page(..) => t!("Go to"),
        }
    }

    fn open(&self, app: App) {
        match self {
            Self::Room(room) => app.visit(room.id),
            Self::Person(user) => app.open_direct(user.id),
            Self::Place(place) if place.joined => app.visit(place.id),
            Self::Place(place) => {
                let id = place.id;
                spawn_local(async move {
                    match api::post::<Chat>(&format!("/chats/{id}/join"), &()).await {
                        Ok(chat) => app.open(chat),
                        Err(error) => app.complain(&error),
                    }
                });
            }
            Self::Said(hit) => app.go(match hit.message.thread_root {
                Some(root) => Route::side(hit.message.chat_id, Side::Thread(root)),
                None => Route::message(hit.message.chat_id, hit.message.seq),
            }),
            Self::Page(_, _, route) => app.go(route.clone()),
        }
    }
}

fn pages() -> [(Icon, &'static str, Route); 8] {
    [
        (Icon::Bell, t!("Activity"), Route::Activity),
        (Icon::Plugin, t!("Plugins"), Route::Plugins),
        (Icon::Bot, t!("Bots"), Route::Bots),
        (Icon::Code, t!("Plugin studio"), Route::Workshop(None)),
        (Icon::Ask, t!("Your AI"), Route::Settings(Some(Tab::Ai))),
        (Icon::Sun, t!("Appearance"), Route::Settings(Some(Tab::Look))),
        (Icon::Globe, t!("Language"), Route::Settings(Some(Tab::Language))),
        (Icon::Sliders, t!("Settings"), Route::Settings(None)),
    ]
}

/// Filters are written right in the search field. The server knows every language's words for them.
fn filters() -> [(&'static str, &'static str); 6] {
    [
        (t!("from:@"), t!("Messages from one person")),
        (t!("has:photo"), t!("With photos")),
        (t!("has:file"), t!("With files")),
        (t!("has:link"), t!("With links")),
        (t!("before:"), t!("Before a date, such as 2026-12-31")),
        (t!("after:"), t!("After a date")),
    ]
}

#[component]
pub fn Search(chat: Option<ChatId>) -> impl IntoView {
    let app = use_app();
    let query = RwSignal::new(String::new());
    let chosen = RwSignal::new(0usize);
    let people = RwSignal::new(Vec::<User>::new());
    let places = RwSignal::new(Vec::<ChatCard>::new());
    let said = RwSignal::new(Vec::<SearchHit>::new());
    let problem = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    Effect::new(move |_| {
        let text = query.get().trim().to_owned();
        if text.chars().count() < 2 {
            people.set(Vec::new());
            places.set(Vec::new());
            said.set(Vec::new());
            problem.set(None);
            busy.set(false);
            return;
        }
        busy.set(true);
        spawn_local(async move {
            dom::sleep(220).await;
            let current = || query.try_with_untracked(|q| q.trim() == text) == Some(true);
            if !current() {
                return;
            }
            let q = encode(&text);
            let scope = chat.map(|id| format!("&chat={id}")).unwrap_or_default();
            let messages = api::get::<Vec<SearchHit>>(&format!("/search?q={q}{scope}")).await;
            if !current() {
                return;
            }
            match messages {
                Ok(list) => {
                    said.set(list);
                    problem.set(None);
                }
                Err(error) => {
                    said.set(Vec::new());
                    problem.set(Some(error.message));
                }
            }
            busy.set(false);
            // With a filter, or inside one chat, only messages matter.
            if chat.is_some() || text.contains(':') {
                people.set(Vec::new());
                places.set(Vec::new());
                return;
            }
            if let Ok(list) = api::get::<Vec<User>>(&format!("/users?q={q}")).await
                && current()
            {
                people.set(list);
            }
            if let Ok(list) = api::get::<Vec<ChatCard>>(&format!("/discover?q={q}")).await
                && current()
            {
                places.set(list);
            }
        });
    });

    let hits = Memo::new(move |_| {
        let needle = fold(query.get().trim().trim_start_matches('@'));
        let mut hits: Vec<Hit> = Vec::new();
        if chat.is_none() {
            // Spaces only when somebody looks for them: they are always in sight.
            let spaces = if needle.is_empty() { Vec::new() } else { app.spaces.get() };
            let rooms = spaces.into_iter().chain(app.everywhere.get()).filter(|r| {
                needle.is_empty()
                    || fold(&app.full_title(*r)).contains(&needle)
                    || r.chat.with(|c| c.peer.as_ref().is_some_and(|p| p.username.contains(&needle)))
            });
            hits.extend(rooms.take(if needle.is_empty() { 8 } else { 6 }).map(|r| Hit::Room(Box::new(r))));
            hits.extend(
                pages()
                    .into_iter()
                    .filter(|(_, name, _)| needle.is_empty() || fold(name).contains(&needle))
                    .map(|(icon, name, route)| Hit::Page(icon, name, route)),
            );
            let known: Vec<_> =
                app.order.get().iter().filter_map(|r| r.chat.with(|c| c.peer.as_ref().map(|p| p.id))).collect();
            hits.extend(
                people
                    .get()
                    .into_iter()
                    .filter(|u| !known.contains(&u.id))
                    .take(5)
                    .map(|u| Hit::Person(Box::new(u))),
            );
            hits.extend(places.get().into_iter().filter(|p| !p.joined).take(4).map(|p| Hit::Place(Box::new(p))));
        }
        hits.extend(said.get().into_iter().take(30).map(|h| Hit::Said(Box::new(h))));
        hits
    });
    Effect::new(move |_| {
        hits.track();
        chosen.set(0);
    });

    let on_key = move |event: KeyboardEvent| {
        let count = hits.with_untracked(Vec::len);
        let step = |by: usize| {
            if count > 0 {
                chosen.update(|c| *c = (*c + by) % count);
                dom::after_paint(move || {
                    if let Some(row) = chosen.try_get_untracked().and_then(|i| dom::element(&format!("hit-{i}"))) {
                        dom::scroll_to(&row, web_sys::ScrollLogicalPosition::Nearest, false);
                    }
                });
            }
        };
        match event.key().as_str() {
            "ArrowDown" => {
                event.prevent_default();
                step(1);
            }
            "ArrowUp" => {
                event.prevent_default();
                step(count.saturating_sub(1));
            }
            "Enter" if !event.is_composing() => {
                event.prevent_default();
                if let Some(hit) = hits.with_untracked(|h| h.get(chosen.get_untracked()).cloned()) {
                    hit.open(app);
                }
            }
            _ => {}
        }
    };
    let scope = chat.and_then(|id| app.room_now(id)).map(|room| untrack(|| app.full_title(room)));
    let title = scope.map_or_else(|| t!("Search").to_owned(), |chat| t!("Search in {chat}", chat));

    view! {
        <Dialog title kind="search" on_close=move |()| app.overlay.set(None)>
            <input class="input" autofocus autocomplete="off" enterkeyhint="go" role="combobox" aria-expanded="true"
                aria-controls="hits" aria-label=t!("Search people and messages")
                aria-activedescendant=move || format!("hit-{}", chosen.get())
                placeholder=t!("A name, or a few words from a message")
                prop:value=query on:input=move |e| query.set(event_target_value(&e)) on:keydown=on_key/>
            <Show when=move || query.with(|q| q.trim().is_empty())>
                <div class="filters">
                    {filters().into_iter().map(|(filter, about)| view! {
                        <button type="button" class="btn small" title=about on:click=move |_| {
                            query.set(if filter.ends_with([':', '@']) { filter.to_owned() } else { format!("{filter} ") });
                        }>{filter}</button>
                    }).collect_view()}
                </div>
            </Show>
            <div class="hits" id="hits" role="listbox" aria-label=t!("Results")>
                {move || {
                    let mut section = "";
                    hits.get().into_iter().enumerate().map(|(i, hit)| {
                        let heading = (hit.section() != section).then(|| {
                            section = hit.section();
                            view! { <h3 role="presentation">{section}</h3> }
                        });
                        let target = hit.clone();
                        view! {
                            {heading}
                            <button type="button" role="option" id=format!("hit-{i}") tabindex="-1" class="hit"
                                aria-selected=move || (chosen.get() == i).to_string()
                                on:pointermove=move |_| if chosen.get_untracked() != i { chosen.set(i) }
                                on:click=move |_| target.open(app)>
                                <HitRow hit/>
                            </button>
                        }
                    }).collect_view()
                }}
                {move || {
                    let quiet = hits.with(Vec::is_empty) && query.with(|q| q.trim().chars().count() >= 2);
                    let text = match problem.get() {
                        Some(problem) => problem,
                        None if busy.get() => t!("Searching…").to_owned(),
                        None if quiet => t!("Nothing matches. Try fewer words, or drop a filter.").to_owned(),
                        None => return None,
                    };
                    Some(view! { <p class="quiet" role="status">{text}</p> })
                }}
            </div>
        </Dialog>
    }
}

#[component]
fn HitRow(hit: Hit) -> impl IntoView {
    let app = use_app();
    match hit {
        Hit::Room(room) => {
            let room = *room;
            view! {
                <RoomAvatar room size=Size::Small/>
                <span><b>{move || app.full_title(room)}</b></span>
                <Show when=move || room.chat.with(|c| c.unread > 0)>
                    <span class="badge">{move || super::chat_list::short_count(room.chat.with(|c| c.unread))}</span>
                </Show>
            }
            .into_any()
        }
        Hit::Person(user) => view! {
            <Avatar face=Face::from(&*user) size=Size::Small/>
            <span><b>{user.display_name.clone()}</b><small>"@" {user.username.clone()}</small></span>
        }
        .into_any(),
        Hit::Place(place) => view! {
            <Avatar face=Face::Place { id: place.id, name: place.title.clone(), photo: place.avatar } size=Size::Small/>
            <span><b>{place.title.clone()}</b><small>{t!("{members}, press to join", members = members(place.member_count))}</small></span>
        }
        .into_any(),
        Hit::Page(icon, name, _) => {
            view! { <span class="hit-icon"><Glyph icon/></span><span><b>{name}</b></span> }.into_any()
        }
        Hit::Said(hit) => {
            let mine = hit.message.sender.as_ref().is_some_and(|s| app.is_me(s.id));
            let who = if mine { t!("You") } else { hit.message.who() };
            // A direct chat is named after the other person already.
            let place = if who == hit.chat_title {
                who.to_owned()
            } else {
                t!("{name} in {chat}", name = who, chat = hit.chat_title)
            };
            let face = hit.message.sender.as_ref().map_or(Face::Mark(Icon::Ask), Face::from);
            view! {
                <Avatar face size=Size::Small/>
                <span>
                    <small>{place}</small>
                    <span class="hit-text">{hit.message.preview()}</span>
                </span>
                <time>{time::short(hit.message.created_at)}</time>
            }
            .into_any()
        }
    }
}
