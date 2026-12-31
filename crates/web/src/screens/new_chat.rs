//! Starting something new: a direct chat, a group, a channel, a space, or finding a public place.

use hubbub_protocol::{
    ChatId, UserId,
    chat::{Chat, ChatCard, ChatKind, CreateChat, Member},
    limits,
    user::User,
};
use leptos::{prelude::*, task::spawn_local};

use super::space::CreateSpace;
use crate::{
    api::{self, encode},
    dom,
    state::{App, use_app},
    ui::{Avatar, BotMark, Dialog, Face, Glyph, Icon, Segments, Size},
};

#[component]
pub fn NewChat(space: bool) -> impl IntoView {
    let app = use_app();
    let kind = RwSignal::new(if space { "space" } else { "direct" }.to_owned());
    let options = vec![
        ("direct", t!("Direct")),
        ("group", t!("Group")),
        ("channel", t!("Channel")),
        ("space", t!("Space")),
        ("public", t!("Discover")),
    ];
    view! {
        <Dialog title=t!("New chat") on_close=move |()| app.overlay.set(None)>
            <Segments label=t!("Kind of chat") options chosen=kind on_pick=move |k| kind.set(k)/>
            {move || match kind.get().as_str() {
                "direct" => view! { <FindPerson/> }.into_any(),
                "public" => view! { <FindPlace/> }.into_any(),
                "space" => view! { <CreateSpace/> }.into_any(),
                kind => {
                    let kind = if kind == "channel" { ChatKind::Channel } else { ChatKind::Group };
                    view! { <CreatePlace kind/> }.into_any()
                }
            }}
        </Dialog>
    }
}

/// Searches after a short pause in typing and ignores results of older searches.
fn search_as_typed<T: serde::de::DeserializeOwned + Send + Sync + 'static>(
    app: App,
    query: RwSignal<String>,
    path: impl Fn(&str) -> String + Copy + 'static,
) -> RwSignal<Option<Vec<T>>> {
    let found = RwSignal::new(None);
    Effect::new(move |_| {
        let text = query.get().trim().to_owned();
        spawn_local(async move {
            dom::sleep(if text.is_empty() { 0 } else { 220 }).await;
            let current = move |text: &str| query.try_with_untracked(|q| q.trim() == text) == Some(true);
            if !current(&text) {
                return;
            }
            match api::get(&path(&encode(&text))).await {
                Ok(list) if current(&text) => found.set(Some(list)),
                Err(error) => app.complain(&error),
                Ok(_) => {}
            }
        });
    });
    found
}

fn find_people(app: App, query: RwSignal<String>) -> RwSignal<Option<Vec<User>>> {
    search_as_typed(app, query, |q| format!("/users?q={q}"))
}

#[component]
fn FindPerson() -> impl IntoView {
    let app = use_app();
    let query = RwSignal::new(String::new());
    let found = find_people(app, query);
    view! {
        <input class="input" type="search" autofocus placeholder=t!("Name or @username") aria-label=t!("Find people")
            prop:value=query on:input=move |e| query.set(event_target_value(&e))/>
        <div class="pick-list">
            {move || match found.get() {
                None => ().into_any(),
                Some(list) if list.is_empty() && query.with(|q| q.trim().is_empty()) => {
                    view! { <p class="quiet">{t!("Type a name to find people on this server.")}</p> }.into_any()
                }
                Some(list) if list.is_empty() => {
                    view! { <p class="quiet">{t!("Nobody here has that name. Try their username.")}</p> }.into_any()
                }
                Some(list) => list.into_iter().map(|user| {
                    let id = user.id;
                    view! {
                        <button type="button" class="person" on:click=move |_| app.open_direct(id)>
                            <Avatar face=Face::from(&user) size=Size::Small/>
                            <span>
                                <b>{user.display_name.clone()} {user.bot.then(|| view! { " " <BotMark/> })}</b>
                                <small>"@" {user.username.clone()}</small>
                            </span>
                        </button>
                    }
                }).collect_view().into_any(),
            }}
        </div>
    }
}

/// The others in one chat.
fn find_members(app: App, query: RwSignal<String>, chat: ChatId) -> Signal<Option<Vec<User>>> {
    let found: RwSignal<Option<Vec<Member>>> =
        search_as_typed(app, query, move |q| format!("/chats/{chat}/members?q={q}"));
    Signal::derive(move || {
        let list = found.get()?;
        Some(list.into_iter().map(|m| m.user).filter(|u| !app.is_me(u.id)).collect())
    })
}

/// Picks several people at once.
#[component]
pub fn PeoplePicker(
    #[prop(into)] action: String,
    #[prop(optional)] allow_none: bool,
    /// Only people who are in this chat.
    #[prop(default = None)]
    within: Option<ChatId>,
    on_done: impl Fn(Vec<UserId>) + 'static,
) -> impl IntoView {
    let app = use_app();
    let query = RwSignal::new(String::new());
    let found = match within {
        Some(chat) => find_members(app, query, chat),
        None => find_people(app, query).into(),
    };
    let chosen = RwSignal::new(Vec::<User>::new());
    let toggle = move |user: User| {
        chosen.update(|c| match c.iter().position(|u| u.id == user.id) {
            Some(at) => {
                c.remove(at);
            }
            None => c.push(user),
        });
    };
    let list = move || {
        // Chosen people stay on top, so you can see who you have picked.
        let mut list = chosen.get();
        for user in found.get().unwrap_or_default() {
            if !list.iter().any(|u| u.id == user.id) {
                list.push(user);
            }
        }
        list
    };
    view! {
        <input class="input" type="search" placeholder=t!("Find people to add") aria-label=t!("Find people to add")
            prop:value=query on:input=move |e| query.set(event_target_value(&e))/>
        <div class="pick-list">
            <For each=list key=|u| u.id let:user>
                {
                    let id = user.id;
                    let picked = user.clone();
                    view! {
                        <label>
                            <input type="checkbox" prop:checked=move || chosen.with(|c| c.iter().any(|u| u.id == id))
                                on:change=move |_| toggle(picked.clone())/>
                            <Avatar face=Face::from(&user) size=Size::Small/>
                            <span>{user.display_name.clone()} " " <small>"@" {user.username.clone()}</small></span>
                        </label>
                    }
                }
            </For>
        </div>
        <footer class="actions">
            <button type="button" class="btn primary" disabled=move || !allow_none && chosen.with(Vec::is_empty)
                on:click=move |_| on_done(chosen.with_untracked(|c| c.iter().map(|u| u.id).collect()))>
                {action}
            </button>
        </footer>
    }
}

#[component]
fn CreatePlace(kind: ChatKind) -> impl IntoView {
    let app = use_app();
    let title = RwSignal::new(String::new());
    let about = RwSignal::new(String::new());
    let handle = RwSignal::new(String::new());
    let problem = RwSignal::new(None::<String>);
    let channel = kind == ChatKind::Channel;
    let create = move |members: Vec<UserId>| {
        if title.with_untracked(|t| t.trim().is_empty()) {
            problem.set(Some(t!("Give it a name first").into()));
            return dom::focus("place-title");
        }
        let handle = handle.get_untracked().trim().trim_start_matches('@').to_lowercase();
        let request = CreateChat {
            title: title.get_untracked(),
            about: about.get_untracked(),
            handle: (!handle.is_empty()).then_some(handle),
            members,
            ..CreateChat::new(kind)
        };
        spawn_local(async move {
            match api::post::<Chat>("/chats", &request).await {
                Ok(chat) => app.open(chat),
                Err(error) => problem.set(Some(error.message)),
            }
        });
    };
    view! {
        <div class="form">
            <p class="quiet">
                {if channel {
                    t!("Only admins post in a channel. Everyone can read along and reply in threads.")
                } else {
                    t!("Everyone in a group can talk.")
                }}
            </p>
            <label class="field">{t!("Name")}
                <input id="place-title" class="input" maxlength=limits::TITLE_MAX prop:value=title
                    on:input=move |e| title.set(event_target_value(&e))/>
            </label>
            <label class="field">{t!("About")}
                <input class="input" maxlength=limits::ABOUT_MAX prop:value=about
                    on:input=move |e| about.set(event_target_value(&e))/>
            </label>
            <label class="field">{t!("Public name")}
                <input class="input" autocapitalize="none" spellcheck="false" prop:value=handle
                    on:input=move |e| handle.set(event_target_value(&e))/>
                <small>{t!("Optional. With a public name, anyone can find it and join.")}</small>
            </label>
            <p class="field-error" role="alert">{problem}</p>
            <PeoplePicker action=if channel { t!("Create channel") } else { t!("Create group") } allow_none=true on_done=create/>
        </div>
    }
}

#[component]
fn FindPlace() -> impl IntoView {
    let app = use_app();
    let query = RwSignal::new(String::new());
    let found: RwSignal<Option<Vec<ChatCard>>> = search_as_typed(app, query, |q| format!("/discover?q={q}"));
    view! {
        <input class="input" type="search" placeholder=t!("Name of a group or channel") aria-label=t!("Find public groups and channels")
            prop:value=query on:input=move |e| query.set(event_target_value(&e))/>
        <div class="pick-list">
            {move || match found.get() {
                None => ().into_any(),
                Some(list) if list.is_empty() => {
                    view! { <p class="quiet">{t!("No public group or channel matches.")}</p> }.into_any()
                }
                Some(list) => list.into_iter().map(|place| view! { <PlaceRow place/> }).collect_view().into_any(),
            }}
        </div>
    }
}

/// `12 members`
pub fn members(count: i32) -> String {
    tn!(i64::from(count), "1 member", "{n} members")
}

#[component]
pub fn PlaceRow(place: ChatCard) -> impl IntoView {
    let app = use_app();
    let (id, joined) = (place.id, place.joined);
    let enter = move |_| {
        if joined {
            return app.visit(id);
        }
        spawn_local(async move {
            match api::post::<Chat>(&format!("/chats/{id}/join"), &()).await {
                Ok(chat) => app.open(chat),
                Err(error) => app.complain(&error),
            }
        });
    };
    let face = Face::Place { id, name: place.title.clone(), photo: place.avatar };
    view! {
        <button type="button" class="person" on:click=enter>
            <Avatar face size=Size::Small/>
            <span>
                <b>{place.title}</b>
                <small>{members(place.member_count)} {place.handle.map(|h| format!(", @{h}"))}</small>
            </span>
            <span class="go">{if joined { t!("Open") } else { t!("Join") }}</span>
            <Glyph icon=match place.kind {
                ChatKind::Channel => Icon::Channel,
                ChatKind::Space => Icon::Space,
                _ => Icon::Users,
            }/>
        </button>
    }
}
