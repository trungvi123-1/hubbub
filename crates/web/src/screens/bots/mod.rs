//! Bots: my own, those that others share, and how they get into chats.

mod alarms;
mod desk;
mod new;
mod parts;

use hubbub_protocol::{
    ChatId, UserId,
    bot::{Bot, BotCard},
    chat::{AddMembers, ChatKind},
    user::{User, UserBrief},
};
use leptos::{prelude::*, task::spawn_local};

pub use self::desk::BotPage;
use self::new::NewBot;
use crate::{
    api,
    route::Route,
    state::{App, Overlay, Room, use_app},
    ui::{Avatar, BotMark, Dialog, Face, Glyph, Icon, RoomAvatar, Size, Skeleton},
};

/// Fetches my bots.
fn my_bots(app: App) -> RwSignal<Option<Vec<Bot>>> {
    let mine = RwSignal::new(None);
    spawn_local(async move {
        match api::get("/bots").await {
            Ok(list) => drop(mine.try_set(Some(list))),
            Err(error) => app.complain(&error),
        }
    });
    mine
}

/// Fetches the bots that others share with everyone.
fn their_bots() -> RwSignal<Vec<BotCard>> {
    let others = RwSignal::new(Vec::new());
    spawn_local(async move {
        if let Ok(list) = api::get("/bots/public").await {
            let _ = others.try_set(list);
        }
    });
    others
}

#[component]
pub fn Bots() -> impl IntoView {
    let app = use_app();
    let mine = my_bots(app);
    let others = their_bots();
    let some = move || mine.with(|m| m.as_ref().is_some_and(|m| !m.is_empty()));
    view! {
        <section class="page">
            <header class="bar">
                <a class="icon-btn back" href="/" aria-label=t!("Back to your chats")><Glyph icon=Icon::Back/></a>
                <h1>{t!("Bots")}</h1>
                <Show when=some>
                    <a class="btn primary" href=Route::Bot(None).href()>{t!("Make a bot")}</a>
                </Show>
            </header>
            <div class="scroller plain">
                <div class="column">
                    <p class="lead">
                        {t!("A bot is in your chats like a person, but it answers by itself: with words you write down, with your AI, or at a time you pick. No code needed.")}
                    </p>
                    {move || match mine.get() {
                        None => view! { <Skeleton rows=3/> }.into_any(),
                        // Nothing to look at yet, so start right away.
                        Some(list) if list.is_empty() => view! { <NewBot/> }.into_any(),
                        Some(list) => view! {
                            <ul class="people bots">
                                {list.into_iter().map(|bot| view! { <Mine bot/> }).collect_view()}
                            </ul>
                        }.into_any(),
                    }}
                    {move || others.with(|list| (!list.is_empty()).then(|| view! {
                        <h2>{t!("Made by others")}</h2>
                        <ul class="people bots">
                            {list.iter().map(|card| {
                                let id = card.user.id;
                                let open = move |_| app.overlay.set(Some(Overlay::Person(id)));
                                view! {
                                    <li><button type="button" class="person" on:click=open>
                                        <Avatar face=Face::from(&card.user)/>
                                        <span>
                                            <b>{card.user.display_name.clone()}</b>
                                            <small>{about(&card.user, &t!("By {name}", name = card.owner.name))}</small>
                                        </span>
                                    </button></li>
                                }
                            }).collect_view()}
                        </ul>
                    }))}
                </div>
            </div>
        </section>
    }
}

/// Its own words, or something else worth knowing.
fn about(user: &User, otherwise: &str) -> String {
    if user.bio.is_empty() { otherwise.to_owned() } else { user.bio.clone() }
}

/// Where it is. In a space it is in many channels at once, and the space stands for all of them.
fn places_of(app: App, bot: &Bot) -> Vec<ChatId> {
    let mut places = Vec::new();
    for chat in &bot.chats {
        let around = app.room(chat.id).and_then(|room| room.chat.with(|c| c.space.map(|s| s.id)));
        let place = around.unwrap_or(chat.id);
        if !places.contains(&place) {
            places.push(place);
        }
    }
    places
}

#[component]
fn Mine(bot: Bot) -> impl IntoView {
    let app = use_app();
    let (id, username, name) = (bot.user.id, bot.user.username.clone(), bot.user.display_name.clone());
    let face = Face::from(&bot.user);
    let trouble = bot.trouble.clone();
    let line = move || {
        let places = match places_of(app, &bot).len() {
            0 => t!("Not in any chat yet").to_owned(),
            n => tn!(n, "In 1 chat", "In {n} chats"),
        };
        format!("@{username}, {}", lower_first(&places))
    };
    view! {
        <li>
            <a class="person" href=Route::Bot(Some(id)).href()>
                <Avatar face/>
                <span>
                    <b>{name}</b>
                    {match trouble {
                        Some(trouble) => view! { <small class="tone-bad">{trouble}</small> }.into_any(),
                        None => view! { <small>{line}</small> }.into_any(),
                    }}
                </span>
                <Glyph icon=Icon::Right/>
            </a>
        </li>
    }
}

fn lower_first(text: &str) -> String {
    let mut rest = text.chars();
    rest.next().map(|first| first.to_lowercase().chain(rest).collect()).unwrap_or_default()
}

// ---- Into a chat ----

/// Whether I can bring somebody along to this place.
fn can_add(room: Room) -> bool {
    room.chat.with(|c| match c.kind {
        ChatKind::Group => c.space.is_none(),
        ChatKind::Channel => c.space.is_none() && c.role.can_manage(),
        ChatKind::Space => c.role.can_manage(),
        _ => false,
    })
}

async fn bring(app: App, chat: ChatId, bot: UserId) -> bool {
    match api::post::<()>(&format!("/chats/{chat}/members"), &AddMembers { user_ids: vec![bot] }).await {
        Ok(()) => true,
        Err(error) => {
            app.complain(&error);
            false
        }
    }
}

/// Picks a chat for a bot.
#[component]
pub fn AddTo(
    bot: UserBrief,
    /// Where it is already.
    there: Vec<ChatId>,
    #[prop(into)] on_added: Callback<ChatId>,
    #[prop(into)] on_close: Callback<()>,
) -> impl IntoView {
    let app = use_app();
    let id = bot.id;
    let name = StoredValue::new(bot.name.clone());
    let there = RwSignal::new(there);
    let rooms = move || {
        let spaces = app.spaces.get();
        spaces.into_iter().chain(app.order.get()).filter(|room| can_add(*room)).collect::<Vec<_>>()
    };
    let row = move |room: Room| {
        let inside = move || there.with(|t| t.contains(&room.id));
        let add = move |_| {
            let name = name.get_value();
            spawn_local(async move {
                if bring(app, room.id, id).await {
                    let title = room.chat.with_untracked(|c| c.title.clone());
                    app.say(t!("{name} is in “{chat}” now", name, chat = title));
                    // The dialog may be closed by now.
                    there.try_update(|t| t.push(room.id));
                    on_added.try_run(room.id);
                }
            });
        };
        view! {
            <button type="button" class="person" disabled=inside on:click=add>
                <RoomAvatar room size=Size::Small/>
                <span>
                    <b>{move || room.chat.with(|c| c.title.clone())}</b>
                    <small>{move || if inside() { t!("Is in there already") } else { kind_name(room) }}</small>
                </span>
                {move || inside().then(|| view! { <Glyph icon=Icon::Check/> })}
            </button>
        }
    };
    view! {
        <Dialog title=t!("Add {name} to a chat", name = bot.name) on_close>
            <div class="pick-list">
                {move || {
                    let rooms = rooms();
                    if rooms.is_empty() {
                        return view! {
                            <p class="quiet">{t!("You are in no group yet. Create one first, then your bot can join.")}</p>
                            <div class="actions">
                                <button type="button" class="btn" on:click=move |_| {
                                    app.overlay.set(Some(Overlay::NewChat { space: false }));
                                }>{t!("Create group")}</button>
                            </div>
                        }.into_any();
                    }
                    rooms.into_iter().map(row).collect_view().into_any()
                }}
            </div>
        </Dialog>
    }
}

fn kind_name(room: Room) -> &'static str {
    match room.chat.with(|c| c.kind) {
        ChatKind::Space => t!("Space, in every open channel"),
        ChatKind::Channel => t!("Channel"),
        _ => t!("Group"),
    }
}

/// Picks a bot for a chat.
#[component]
pub fn AddBot(room: Room, #[prop(into)] on_close: Callback<()>) -> impl IntoView {
    let app = use_app();
    let mine = my_bots(app);
    let others = their_bots();
    let list = move || {
        let own = mine.get().unwrap_or_default().into_iter().map(|bot| bot.user);
        own.chain(others.get().into_iter().map(|card| card.user)).collect::<Vec<_>>()
    };
    let inside = move |id: UserId| room.members.with(|m| m.iter().flatten().any(|m| m.user.id == id));
    let row = move |user: User| {
        let id = user.id;
        let add = move |_| {
            spawn_local(async move {
                if bring(app, room.id, id).await {
                    on_close.try_run(());
                }
            });
        };
        let line = about(&user, &format!("@{}", user.username));
        view! {
            <button type="button" class="person" disabled=move || inside(id) on:click=add>
                <Avatar face=Face::from(&user) size=Size::Small/>
                <span>
                    <b>{user.display_name.clone()}</b>
                    <small>{move || if inside(id) { t!("Is in there already").to_owned() } else { line.clone() }}</small>
                </span>
            </button>
        }
    };
    view! {
        <Dialog title=t!("Add a bot") on_close>
            <p class="quiet">{t!("It answers when someone uses its words or commands, or mentions it. Whoever made a bot can see what it reads.")}</p>
            <div class="pick-list">
                {move || match (mine.with(Option::is_some), list()) {
                    (false, _) => view! { <Skeleton rows=2/> }.into_any(),
                    (true, list) if list.is_empty() => {
                        view! { <p class="quiet">{t!("There is no bot yet. Make the first one, it takes a minute.")}</p> }.into_any()
                    }
                    (true, list) => list.into_iter().map(row).collect_view().into_any(),
                }}
            </div>
            <footer class="actions">
                <a class="btn" href=Route::Bot(None).href()><Glyph icon=Icon::Plus/>{t!("Make a new bot")}</a>
            </footer>
        </Dialog>
    }
}

/// What everybody can see of a bot.
#[component]
pub fn BotCardView(id: UserId) -> impl IntoView {
    let app = use_app();
    let card = RwSignal::new(None::<BotCard>);
    let adding = RwSignal::new(false);
    spawn_local(async move {
        match api::get(&format!("/bots/{id}/card")).await {
            Ok(found) => drop(card.try_set(Some(found))),
            Err(error) => app.complain(&error),
        }
    });
    view! {
        {move || card.get().map(|card| {
            let mine = app.is_me(card.owner.id);
            let owner = card.owner.id;
            let by = if mine { t!("Made by you").to_owned() } else { t!("Made by {name}", name = card.owner.name) };
            view! {
                <div class="card-person">
                    <Avatar face=Face::from(&card.user) size=Size::Large/>
                    <h3>{card.user.display_name.clone()} " " <BotMark/></h3>
                    <p class="quiet">"@" {card.user.username.clone()}</p>
                    {(!card.user.bio.is_empty()).then(|| view! { <p>{card.user.bio.clone()}</p> })}
                    <button type="button" class="link" disabled=mine
                        on:click=move |_| app.overlay.set(Some(Overlay::Person(owner)))>{by}</button>
                    {(!card.commands.is_empty()).then(|| view! {
                        <ul class="bot-commands">
                            {card.commands.iter().map(|c| view! {
                                <li><code>"/" {c.name.clone()}</code><span>{c.about.clone()}</span></li>
                            }).collect_view()}
                        </ul>
                    })}
                    <div class="actions">
                        <button type="button" class="btn primary" on:click=move |_| app.open_direct(id)>
                            {t!("Send a message")}
                        </button>
                        {(mine || card.public).then(|| view! {
                            <button type="button" class="btn" on:click=move |_| adding.set(true)>{t!("Add to a chat")}</button>
                        })}
                        {mine.then(|| view! {
                            <a class="btn" href=Route::Bot(Some(id)).href()>{t!("Change this bot")}</a>
                        })}
                    </div>
                </div>
            }
        })}
        <Show when=move || adding.get()>
            {move || card.get().map(|card| view! {
                <AddTo bot=UserBrief::from(&card.user) there=Vec::new()
                    on_added=move |_| {} on_close=move |()| adding.set(false)/>
            })}
        </Show>
    }
}
