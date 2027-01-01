//! The left column: the chat list, or the channels of the open space.

use std::cmp::Reverse;

use hubbub_protocol::{
    Uuid,
    chat::{Chat, ChatKind, MessagePreview, SystemNote, UpdateMembership},
    text::given_name,
    user::UserBrief,
};
use leptos::{html, prelude::*, task::spawn_local};
use web_sys::{Notification, NotificationPermission};

use super::{call::CallItems, secret::SecretRow, settings::turn_on_alerts, space::ChannelList};
use crate::{
    api, dom,
    motion::{self, Glide},
    outside, prefs,
    route::{Route, Tab},
    secret::{Secret, can_be_secret},
    state::{App, Link, Overlay, Room, use_app},
    time,
    ui::{
        Avatar, Empty, Face, Glyph, Hold, Icon, IconButton, MenuItem, Popover, Receipt, RoomAvatar, Size,
        Skeleton, Spot, WayOut, Wordmark, can_notify,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Unread,
    Groups,
    Channels,
    Archived,
}

impl Filter {
    fn tabs() -> [(Self, &'static str); 4] {
        [
            (Self::All, t!("All")),
            (Self::Unread, t!("Unread")),
            (Self::Groups, t!("Groups")),
            (Self::Channels, t!("Channels")),
        ]
    }

    fn keeps(self, chat: &Chat) -> bool {
        match self {
            Self::Archived => chat.archived,
            _ if chat.archived => false,
            Self::All => true,
            Self::Unread => chat.unread > 0,
            Self::Groups => chat.kind == ChatKind::Group,
            Self::Channels => chat.kind == ChatKind::Channel,
        }
    }
}

/// One line of the list: a chat, or a secret chat.
#[derive(Clone, Copy, PartialEq)]
struct Row {
    id: Uuid,
    secret: bool,
}

#[component]
pub fn Rail() -> impl IntoView {
    let app = use_app();
    view! {
        <nav class="rail" aria-label=t!("Chats")>
            // The chat list stays as it is while a space is open, so that it is where I left it.
            <div class="rail-list" hidden=move || app.place.with(Option::is_some)><ChatList/></div>
            {move || app.place.get().map(|id| view! { <ChannelList id/> })}
            <WayOut/>
            <Nudge/>
            <Footer/>
        </nav>
    }
}

#[component]
fn ChatList() -> impl IntoView {
    let app = use_app();
    let filter = RwSignal::new(Filter::All);
    // Newest first.
    let secrets = Memo::new(move |_| {
        let (filter, open) = (filter.get(), app.route.with(Route::secret_id));
        let mut list: Vec<(Uuid, i64)> = app.secrets.with(|all| {
            let shown = |s: &&Secret| match filter {
                Filter::All => true,
                Filter::Unread => s.news() > 0 || open == Some(s.id),
                _ => false,
            };
            all.values().filter(shown).map(|s| (s.id, s.last_at())).collect()
        });
        list.sort_by_key(|(id, at)| (Reverse(*at), *id));
        list
    });
    let rooms = Memo::new(move |_| {
        let filter = filter.get();
        let open = app.route.with(Route::chat_id);
        let mut secrets = secrets.get().into_iter().peekable();
        let mut rows = Vec::new();
        for room in app.order.get() {
            // The open chat stays in the list, even when it has just been read.
            if !room.chat.with(|c| filter.keeps(c)) && (filter != Filter::Unread || Some(room.id) != open) {
                continue;
            }
            // Secret chats stand between the others, in the order of time, but below what is pinned.
            let (pinned, at) = room.chat.with(|c| (c.pinned, c.last_at()));
            while let Some((id, _)) = secrets.next_if(|(_, when)| !pinned && *when > at) {
                rows.push(Row { id, secret: true });
            }
            rows.push(Row { id: room.id, secret: false });
        }
        rows.extend(secrets.map(|(id, _)| Row { id, secret: true }));
        rows
    });
    let (list, tabs) = (NodeRef::<html::Div>::new(), NodeRef::<html::Div>::new());
    let glide = Glide::new();
    Effect::new(move |_| {
        rooms.track();
        app.rooms_loaded.track();
        glide.over(list, ".room");
    });
    motion::follow(list, ".room[aria-current]", move || app.route.track());
    motion::follow(tabs, "[aria-selected=true]", move || filter.track());
    let archived = move || app.order.get().iter().filter(|r| r.chat.with(|c| c.archived)).count();
    let activity = move || app.me.with(|m| m.as_ref().map_or(0, |m| m.unread_activity));

    view! {
        <header class="rail-head">
            <a href="/" class="home" aria-label=t!("Home")><Wordmark/></a>
            <a class="icon-btn" href=Route::Activity.href() title=t!("Activity")
                aria-label=move || match activity() {
                    0 => t!("Activity").to_owned(),
                    n => tn!(n, "Activity, 1 new", "Activity, {n} new"),
                }>
                <Glyph icon=Icon::Bell/>
                <Show when=move || (activity() > 0)><span class="badge">{move || short_count(activity().into())}</span></Show>
            </a>
            <IconButton icon=Icon::Compose label=t!("New chat")
                on_click=move |_| app.overlay.set(Some(Overlay::NewChat { space: false }))/>
        </header>
        <button type="button" class="rail-search" on:click=move |_| app.overlay.set(Some(Overlay::Search { chat: None }))>
            <Glyph icon=Icon::Search/>
            <span>{t!("Search people and messages")}</span>
            <kbd>"Ctrl K"</kbd>
        </button>
        <div class="tabs" role="tablist" aria-label=t!("Filter the list") node_ref=tabs>
            {Filter::tabs()
                .into_iter()
                .map(|(tab, label)| view! {
                    <button type="button" role="tab" aria-selected=move || (filter.get() == tab).to_string()
                        on:click=move |_| filter.set(tab)>{label}</button>
                })
                .collect_view()}
        </div>
        <div class="rooms" role="tabpanel" node_ref=list>
            <Show when=move || app.rooms_loaded.get() fallback=|| view! { <Skeleton rows=7/> }>
                <For each=move || rooms.get() key=|row| row.id let:row>
                    {if row.secret {
                        view! { <SecretRow id=row.id/> }.into_any()
                    } else {
                        app.room_now(row.id).map(|room| view! { <RoomRow room/> }).into_any()
                    }}
                </For>
                <Show when=move || rooms.with(Vec::is_empty)>
                    <Empty icon=Icon::Chat title=t!("Nothing here yet") text=match filter.get() {
                        Filter::Unread => t!("You have read everything."),
                        Filter::Groups => t!("Create a group to talk to several people at once."),
                        Filter::Channels => t!("In a channel, a few people post and many read along."),
                        _ => t!("Find someone by name and send the first message."),
                    }/>
                </Show>
                <Show when=move || (archived() > 0)>
                    <button type="button" class="archive" on:click=move |_| filter.update(|f| {
                        *f = if *f == Filter::Archived { Filter::All } else { Filter::Archived };
                    })>
                        {move || if filter.get() == Filter::Archived {
                            t!("Back to the list").to_owned()
                        } else {
                            t!("Archived ({n})", n = archived())
                        }}
                    </button>
                </Show>
            </Show>
        </div>
    }
}

/// One thing that is worth doing on this device, until somebody does it or waves it away.
#[component]
fn Nudge() -> impl IntoView {
    let app = use_app();
    let done = RwSignal::new(dom::recall("nudge").is_some());
    let settle = move || {
        dom::remember("nudge", "seen");
        done.set(true);
    };
    let silent = !prefs::alerts() && can_notify() && Notification::permission() != NotificationPermission::Denied;
    let on_home_screen = outside::is_installed();
    let what = move || {
        // Not before there is somebody to hear from: the two chats with oneself are always there.
        // In the browser inside another app, none of this works.
        if done.get() || outside::host_app().is_some() || app.rooms.with(|rooms| rooms.len() < 3) {
            None
        } else if app.installable.get() && dom::is_touch() {
            Some((t!("Hubbub works like any other app once it is installed."), Some(t!("Install"))))
        } else if outside::is_apple_mobile() && !on_home_screen {
            Some((t!("Tap Share, then “Add to Home Screen”, and Hubbub can notify you about new messages."), None))
        } else if silent {
            Some((t!("Hear about new messages, even while Hubbub is closed."), Some(t!("Turn on"))))
        } else {
            None
        }
    };
    let act = move |_| {
        if app.installable.get_untracked() && dom::is_touch() {
            outside::install();
        } else {
            turn_on_alerts(app, move |allowed| {
                if allowed {
                    spawn_local(async {
                        let _ = outside::listen().await;
                    });
                }
            });
        }
        settle();
    };
    move || {
        if app.newer.with(Option::is_some) {
            let update = view! {
                <aside class="nudge">
                    <p>{t!("There is a new version of Hubbub.")}</p>
                    <button type="button" class="btn small" on:click=move |_| dom::reload()>{t!("Reload")}</button>
                </aside>
            };
            return Some(update.into_any());
        }
        what().map(|(text, button)| {
            view! {
                <aside class="nudge hint">
                    <p>{text}</p>
                    {button.map(|label| view! { <button type="button" class="btn small" on:click=act>{label}</button> })}
                    <IconButton icon=Icon::Close label=t!("Close") on_click=move |_| settle()/>
                </aside>
            }
            .into_any()
        })
    }
}

#[component]
fn Footer() -> impl IntoView {
    let app = use_app();
    let me = Memo::new(move |_| app.me.with(|m| m.as_ref().map(|m| m.user.clone())));
    let updates = move || {
        app.plugins
            .with(|p| p.iter().filter(|p| p.install.as_ref().is_some_and(|i| i.version < p.version)).count())
    };
    view! {
        <footer class="rail-foot">
            <a class="me" href=Route::Settings(Some(Tab::Profile)).href() aria-label=t!("Your profile")>
                {move || me.get().map(|user| view! {
                    <Avatar face=Face::from(&user) size=Size::Small/>
                    <span>
                        <strong>{user.display_name.clone()}</strong>
                        <small class="link-state" role="status">{move || match app.link.get() {
                            Link::Online => format!("@{}", user.username),
                            Link::Connecting => t!("Connecting…").to_owned(),
                            Link::Offline => t!("Offline, trying again").to_owned(),
                        }}</small>
                    </span>
                })}
            </a>
            <a class="icon-btn" href=Route::Plugins.href() title=t!("Plugins")
                aria-label=move || match updates() {
                    0 => t!("Plugins").to_owned(),
                    n => tn!(n as i64, "Plugins, 1 update", "Plugins, {n} updates"),
                }>
                <Glyph icon=Icon::Plugin/>
                <Show when=move || (updates() > 0)><span class="badge">{updates}</span></Show>
            </a>
            <a class="icon-btn" href=Route::Bots.href() title=t!("Bots") aria-label=t!("Bots")><Glyph icon=Icon::Bot/></a>
            <a class="icon-btn" href=Route::Settings(None).href() title=t!("Settings") aria-label=t!("Settings")>
                <Glyph icon=Icon::Sliders/>
            </a>
        </footer>
    }
}

pub fn short_count(count: i64) -> String {
    if count > 99 { "99+".to_owned() } else { count.to_string() }
}

#[component]
fn RoomRow(room: Room) -> impl IntoView {
    let app = use_app();
    let menu = RwSignal::new(None::<Spot>);
    let open = Memo::new(move |_| app.route.with(Route::chat_id) == Some(room.id));
    let typing = Memo::new(move |_| {
        room.typing.with(|t| t.iter().find(|t| t.thread_root.is_none()).map(|t| t.user.name.clone()))
    });
    let draft = move || room.desk.text.with(|t| (!open.get() && !t.trim().is_empty()).then(|| t.clone()));
    let preview = move || {
        if let Some(name) = typing.get() {
            let direct = room.chat.with(|c| c.kind == ChatKind::Direct);
            let text = if direct { t!("typing…").to_owned() } else { t!("{name} is typing…", name) };
            return view! { <span class="typing">{text}</span> }.into_any();
        }
        if let Some(text) = draft() {
            return view! { <span><b>{t!("Draft:")}</b>" "{text}</span> }.into_any();
        }
        room.chat.with(|c| match &c.last_message {
            // Of a call that nobody took, the one who made it should not read that it was missed.
            Some(MessagePreview {
                system: Some(SystemNote::Call { millis: None, .. }), sender: Some(s), ..
            }) if app.is_me(s.id) && c.kind == ChatKind::Direct => {
                view! { <span>{t!("Nobody answered")}</span> }.into_any()
            }
            Some(last) => {
                let who = match &last.sender {
                    Some(_) if c.kind == ChatKind::Direct && last.system.is_some() => String::new(),
                    Some(s) if app.is_me(s.id) && c.kind != ChatKind::Saved => format!("{}: ", t!("You")),
                    Some(s) if c.kind.is_community() => format!("{}: ", given_name(&s.name)),
                    _ => String::new(),
                };
                view! { <span>{who}{last.words()}</span> }.into_any()
            }
            None => {
                let text = match c.kind {
                    ChatKind::Saved => t!("Notes, files and messages just for you"),
                    ChatKind::Assistant => t!("Talk to your AI"),
                    _ => t!("No messages yet"),
                };
                view! { <span>{text}</span> }.into_any()
            }
        })
    };
    let hold = Hold::new(menu);
    // When the last message in a direct chat is mine, show whether it has been seen.
    let receipt = move || {
        room.chat.with(|c| {
            let last = c.last_message.as_ref()?;
            let mine = c.kind == ChatKind::Direct && last.sender.as_ref().is_some_and(|s| app.is_me(s.id));
            mine.then_some(c.peers_read_seq >= last.seq)
        })
    };

    view! {
        <a class="room" href=Route::chat(room.id).href() aria-current=move || open.get().then_some("page")
            on:pointerdown=move |e| hold.begin(&e)
            on:pointermove=move |e| hold.moved(&e)
            on:pointerup=move |_| hold.cancel()
            on:pointercancel=move |_| hold.cancel()
            on:contextmenu=move |e| {
                e.prevent_default();
                menu.set(Some(Spot::at(&e)));
            }>
            <RoomAvatar room/>
            <span class="room-text">
                <span class="room-top">
                    <strong>{move || room.chat.with(|c| c.title.clone())}</strong>
                    <Show when=move || room.chat.with(|c| c.muted)>
                        <span class="muted" title=t!("Muted")><Glyph icon=Icon::Muted/></span>
                    </Show>
                    <Show when=move || receipt().is_some()><Receipt read=Signal::derive(move || receipt() == Some(true))/></Show>
                    <time>{move || room.chat.with(|c| c.last_message.as_ref().map(|m| time::short(m.created_at)))}</time>
                </span>
                <span class="room-bottom">
                    <span class="preview">{preview}</span>
                    <Show when=move || room.chat.with(|c| c.mentions > 0)>
                        <span class="badge mention" title=t!("Someone mentioned you")>"@"</span>
                    </Show>
                    <Show when=move || room.chat.with(|c| c.unread > 0)
                        fallback=move || view! {
                            <Show when=move || room.chat.with(|c| c.pinned)>
                                <span class="pinned" title=t!("Pinned")><Glyph icon=Icon::Pin/></span>
                            </Show>
                        }>
                        <span class="badge" class:quiet=move || room.chat.with(|c| c.muted)>
                            {move || short_count(room.chat.with(|c| c.unread))}
                        </span>
                    </Show>
                </span>
            </span>
        </a>
        <RoomMenu room open=menu/>
    }
}

#[component]
pub fn RoomMenu(room: Room, open: RwSignal<Option<Spot>>) -> impl IntoView {
    let app = use_app();
    view! {
        <Popover open label=t!("Chat options")>
            {move || {
                let (pinned, muted, archived, unread) =
                    room.chat.with(|c| (c.pinned, c.muted, c.archived, c.unread > 0));
                let peer = room.chat.with(|c| c.peer.as_ref().filter(|p| can_be_secret() && !p.bot).map(UserBrief::from));
                view! {
                    <div class="narrow-only">
                        <CallItems room/>
                        <MenuItem icon=Icon::Search label=t!("Search in this chat")
                            on_pick=move || app.overlay.set(Some(Overlay::Search { chat: Some(room.id) }))/>
                    </div>
                    {unread.then(|| view! {
                        <MenuItem icon=Icon::Check label=t!("Mark as read") on_pick=move || {
                            let last = room.chat.with_untracked(|c| c.last_seq);
                            room.read_up_to(app, last);
                        }/>
                    })}
                    <MenuItem icon=Icon::Pin label=if pinned { t!("Unpin") } else { t!("Pin to the top") }
                        on_pick=move || settle(app, room, UpdateMembership { pinned: Some(!pinned), ..Default::default() })/>
                    <MenuItem icon=if muted { Icon::Bell } else { Icon::Muted } label=if muted { t!("Unmute") } else { t!("Mute") }
                        on_pick=move || settle(app, room, UpdateMembership { muted: Some(!muted), ..Default::default() })/>
                    <MenuItem icon=Icon::Archive label=if archived { t!("Move back to the list") } else { t!("Archive") }
                        on_pick=move || settle(app, room, UpdateMembership { archived: Some(!archived), ..Default::default() })/>
                    {peer.map(|peer| view! {
                        <MenuItem icon=Icon::Lock label=t!("Start a secret chat") on_pick=move || app.start_secret(peer.clone())/>
                    })}
                    <MenuItem icon=Icon::Info label=t!("View details") on_pick=move || {
                        app.go(Route::side(room.id, crate::route::Side::Info));
                    }/>
                }
            }}
        </Popover>
    }
}

/// Changes the screen at once, then tells the server. If the server refuses, everything goes back.
pub fn settle(app: App, room: Room, change: UpdateMembership) {
    let before = room.chat.get_untracked();
    room.chat.update(|c| {
        c.pinned = change.pinned.unwrap_or(c.pinned);
        c.muted = change.muted.unwrap_or(c.muted);
        c.archived = change.archived.unwrap_or(c.archived);
    });
    spawn_local(async move {
        if let Err(error) = api::patch::<serde_json::Value>(&format!("/chats/{}/me", room.id), &change).await {
            room.chat.set(before);
            app.complain(&error);
        }
    });
    if change.archived == Some(true) && app.route.with_untracked(Route::chat_id) == Some(room.id) {
        app.go(Route::Home);
    }
}
