//! One message and everything you can do with it.

use hubbub_protocol::{
    ChatId, MessageId,
    card::Card,
    chat::{Forward, Message, MessageKind, Reaction, Role, Via},
    file::{FileInfo, FileKind},
    plugin::{RunMessageAction, RunReply},
    user::UserBrief,
};
use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, KeyboardEvent};

use super::{
    call::CallNote,
    card::CardView,
    composer::{
        EmojiPicker, Place, quick_emoji, start_editing, start_reply, take_reply, used_emoji, widget_about,
        widget_again,
    },
    conversation::is_mine,
    voice::VoiceNote,
    widget::{SentWidget, use_again},
};
use crate::{
    api::{self, Reply},
    dom,
    route::{Route, Side},
    state::{
        Answer, App, Outgoing, Overlay, Parcel, Room, Run, Whisper, set_reaction,
        timeline::{self, Row, Timeline},
        use_app,
    },
    time,
    ui::{
        Avatar, BotMark, Closer, Confirm, Dialog, Face, Glyph, Hold, Icon, IconButton, MenuItem, Popover, Receipt,
        Rich, RoomAvatar, Size, Spot, rich::is_only_emoji, tint,
    },
    upload::{Upload, human_size},
};

/// Longer than this, a message is folded until someone opens it.
const LONG_TEXT: usize = 3_000;
const LONG_LINES: usize = 45;

/// A sheet: what one person says in one go.
#[component]
pub fn Sheet(place: Place, #[prop(into)] rows: Signal<Vec<Row>>) -> impl IntoView {
    let app = use_app();
    let Some(first) = rows.with_untracked(|r| r.first().cloned()) else { return ().into_any() };
    let (sender, kind, at) = first.message.with_untracked(|m| (m.sender.clone(), m.kind, m.created_at));
    let mine = sender.as_ref().is_some_and(|s| app.is_me(s.id));
    let has_card = first.message.with_untracked(|m| m.card.is_some());
    view! {
        <section class="burst" class:mine=mine class:has-card=has_card class:assistant=kind.eq(&MessageKind::Assistant)>
            <Speaker room=place.room sender kind at/>
            <div class="sheet">
                <For each=move || rows.get() key=|r| r.id let:row><MessageRow place message=row.message/></For>
            </div>
        </section>
    }
    .into_any()
}

#[component]
fn MessageRow(place: Place, message: ArcRwSignal<Message>) -> impl IntoView {
    let app = use_app();
    let room = place.room;
    let message: RwSignal<Message> = message.into();
    let (id, seq) = message.with_untracked(|m| (m.id, m.seq));
    let (mine, age) = message.with_untracked(|m| (is_mine(m, app.my_id()), dom::now() - m.created_at));

    let hovered = RwSignal::new(false);
    let menu = RwSignal::new(None::<Spot>);
    let picker = RwSignal::new(None::<Spot>);
    let deleting = RwSignal::new(false);
    let hold = Hold::new(menu);
    let tools = move || hovered.get() || menu.with(Option::is_some) || picker.with(Option::is_some);

    let on_key = move |event: KeyboardEvent| {
        let Some(row) = event.current_target().and_then(|t| t.dyn_into::<HtmlElement>().ok()) else { return };
        let on_row = event.target().is_some_and(|t| t == *row.unchecked_ref::<web_sys::EventTarget>());
        if !on_row {
            return;
        }
        let next = match event.key().as_str() {
            "ArrowUp" => step(&row, false),
            "ArrowDown" => step(&row, true),
            "Enter" | "ContextMenu" => {
                event.prevent_default();
                let r = row.get_bounding_client_rect();
                menu.set(Some(Spot::beside(&r)));
                return;
            }
            _ => return,
        };
        if let Some(next) = next {
            event.prevent_default();
            let _ = next.focus();
        }
    };
    let label = move || {
        message.with(|m| {
            let who = if mine { t!("You") } else { m.who() };
            format!("{who}, {}: {}", time::clock(m.created_at), m.preview())
        })
    };

    view! {
        <article class="msg" class:arriving=!mine && age < 4_000 class:deleted=move || message.with(|m| m.deleted) id=format!("m{seq}") data-seq=seq tabindex="-1"
            aria-label=label on:keydown=on_key
            on:pointerenter=move |e| if e.pointer_type() == "mouse" { hovered.set(true) }
            on:pointerleave=move |_| hovered.set(false)
            on:pointerdown=move |e| if !message.with_untracked(|m| m.deleted) { hold.begin(&e) }
            on:pointermove=move |e| hold.moved(&e)
            on:pointerup=move |_| hold.cancel()
            on:pointercancel=move |_| hold.cancel()
            on:focusin=move |_| if !dom::is_touch() { hovered.set(true) }
            on:contextmenu=move |e| {
                // A right click on selected text is for copying, not for the app's menu.
                let selecting = window().get_selection().ok().flatten().is_some_and(|s| !s.is_collapsed());
                let on_link = e.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok())
                    .is_some_and(|t| t.closest("a, img, input, textarea").ok().flatten().is_some());
                if !selecting && !on_link && !message.with_untracked(|m| m.deleted) {
                    e.prevent_default();
                    menu.set(Some(Spot::at(&e)));
                }
            }>
            <div class="said-line">
                <div class="said">
                    {move || message.with(|m| m.forwarded_from.clone()).map(|from| {
                        let from = if from.is_empty() { t!("Deleted account").to_owned() } else { from };
                        view! { <p class="forwarded"><Glyph icon=Icon::Forward/>{t!("Forwarded from {name}", name = from)}</p> }
                    })}
                    <Quote room message/>
                    <Content place message/>
                </div>
                <Stamp room message mine/>
            </div>
            <Translation id/>
            <Under place message/>
            <Show when=move || tools() && !message.with(|m| m.deleted)>
                <Tools place message menu picker/>
            </Show>
            <Popover open=menu label=t!("Message options")>
                <Menu place message=message mine deleting picker/>
            </Popover>
            <Popover open=picker label=t!("Add a reaction") panel=true>
                <EmojiPicker on_pick=move |emoji| {
                    picker.set(None);
                    react(app, message, emoji);
                }/>
            </Popover>
            <Show when=move || deleting.get()>
                <Confirm title=t!("Delete this message?") action=t!("Delete")
                    text=t!("It disappears for everyone and cannot be brought back.")
                    on_close=move |()| deleting.set(false) on_yes=move |()| remove(app, id)/>
            </Show>
        </article>
    }
}

/// The message right above or below, for the arrow keys.
fn step(row: &HtmlElement, down: bool) -> Option<HtmlElement> {
    let rows = row.closest(".lines").ok()??.query_selector_all(".msg[tabindex]").ok()?;
    let at = (0..rows.length()).find(|&i| rows.get(i).is_some_and(|n| n == ***row))?;
    let next = if down { at + 1 } else { at.checked_sub(1)? };
    rows.get(next)?.dyn_into().ok()
}

/// Who is talking: picture, name, and the role of owners and admins.
#[component]
fn Speaker(room: Room, sender: Option<UserBrief>, kind: MessageKind, at: i64) -> impl IntoView {
    let app = use_app();
    let Some(sender) = sender else {
        let name = if kind == MessageKind::Assistant { t!("My assistant") } else { t!("Deleted account") };
        return view! {
            <span class="speaker-face"><Avatar face=Face::Mark(Icon::Ask) size=Size::Small/></span>
            <header class="speaker"><b>{name}</b><time>{time::clock(at)}</time></header>
        }
        .into_any();
    };
    let id = sender.id;
    let role = move || {
        room.crew(app)
            .members
            .with(|m| m.iter().flatten().find(|m| m.user.id == id).and_then(|m| role_name(m.role)))
    };
    let show = move |_| app.overlay.set(Some(Overlay::Person(id)));
    view! {
        <button type="button" class="speaker-face" tabindex="-1" aria-label=t!("Profile of {name}", name = sender.name)
            on:click=show><Avatar face=Face::from(&sender) size=Size::Small/></button>
        <header class=format!("speaker {}", tint(id))>
            <b>{sender.name.clone()}</b>
            {sender.bot.then(|| view! { <BotMark/> })}
            {move || role().map(|role| view! { <small class="role">{role}</small> })}
            <time>{time::clock(at)}</time>
        </header>
    }
    .into_any()
}

/// What to write next to the name of people who run the place.
pub fn role_name(role: Role) -> Option<&'static str> {
    match role {
        Role::Owner => Some(t!("owner")),
        Role::Admin => Some(t!("admin")),
        Role::Member => None,
    }
}

/// The message this one replies to, in one line.
#[component]
fn Quote(room: Room, message: RwSignal<Message>) -> impl IntoView {
    let quoted = Memo::new(move |_| message.with(|m| m.reply_to.clone()));
    move || {
        quoted.get().map(|q| {
            view! {
                <a class="quote" href=Route::message(room.id, q.seq).href()>
                    <b>{q.who().to_owned()}</b><span>{q.words().to_owned()}</span>
                </a>
            }
        })
    }
}

#[component]
fn Content(place: Place, message: RwSignal<Message>) -> impl IntoView {
    let room = place.room;
    let deleted = Memo::new(move |_| message.with(|m| m.deleted));
    let body = Memo::new(move |_| message.with(|m| m.body.clone()));
    let files = Memo::new(move |_| message.with(|m| m.files.clone()));
    let has_card = Memo::new(move |_| message.with(|m| m.card.is_some()));
    let called = Memo::new(move |_| message.with(|m| m.system.is_some()));
    let via = Memo::new(move |_| message.with(|m| m.via.clone()));
    move || {
        if deleted.get() {
            return view! { <p class="gone">{t!("This message was deleted")}</p> }.into_any();
        }
        view! {
            {move || via.get().map(|via| view! { <Origin via/> })}
            {move || body.with(|b| !b.is_empty()).then(|| view! { <Text text=body.get() chat=room.id/> })}
            {move || files.with(|f| !f.is_empty()).then(|| view! { <Files files=files.get()/> })}
            {move || has_card.get().then(|| view! { <MessageCard place message/> })}
            {move || called.get().then(|| view! { <CallNote chat=room.id message/> })}
        }
        .into_any()
    }
}

/// The tool that made the message. Always shown, so nobody takes the words of an AI for those of a person.
#[component]
fn Origin(via: Via) -> impl IntoView {
    match via {
        Via::Ai { model } => {
            view! { <p class="origin"><Glyph icon=Icon::Ask/>{t!("Answer by AI")}" "<small>{model}</small></p> }
                .into_any()
        }
        Via::Plugin { name, icon } | Via::Widget { name, icon } => {
            view! { <p class="origin"><i class="plugin-icon">{icon}</i>{name}</p> }.into_any()
        }
    }
}

#[component]
fn Text(text: String, chat: ChatId) -> impl IntoView {
    if is_only_emoji(&text) {
        return view! { <p class="big-emoji">{text}</p> }.into_any();
    }
    let long = text.chars().count() > LONG_TEXT || text.lines().count() > LONG_LINES;
    let folded = RwSignal::new(long);
    view! {
        <div class="text" class:folded=folded><Rich text chat=Some(chat)/></div>
        <Show when=move || folded.get()>
            <button type="button" class="link unfold" on:click=move |_| folded.set(false)>{t!("Show all")}</button>
        </Show>
    }
    .into_any()
}

/// The size is known in advance, so nothing jumps when the photo has loaded.
fn size(photo: &FileInfo) -> (i32, i32) {
    (photo.width.unwrap_or(4).max(1), photo.height.unwrap_or(3).max(1))
}

#[component]
fn Files(files: Vec<FileInfo>) -> impl IntoView {
    let app = use_app();
    let (photos, others): (Vec<_>, Vec<_>) = files.into_iter().partition(|f| f.kind == FileKind::Photo);
    let count = photos.len();
    let all = photos.clone();
    // A single photo keeps its shape, several are laid out as squares.
    let shape = photos.first().map(|p| {
        let (w, h) = size(p);
        format!("--ratio:{w}/{h};--w:{w}px")
    });
    view! {
        {(count > 0).then(|| view! {
            <div class="photos" data-count=count.min(4) style=shape>
                {photos.into_iter().enumerate().map(|(at, photo)| {
                    let all = all.clone();
                    let (w, h) = size(&photo);
                    view! {
                        <button type="button" aria-label=t!("View photo {name}", name = photo.name)
                            on:click=move |_| app.overlay.set(Some(Overlay::Photos { files: all.clone(), at }))>
                            <img src=format!("/api/files/{}/thumb", photo.id) alt=photo.name.clone() width=w height=h
                                loading="lazy" decoding="async"/>
                        </button>
                    }
                }).collect_view()}
            </div>
        })}
        {others.into_iter().map(|file| view! { <Attachment file/> }).collect_view()}
    }
}

#[component]
pub fn Attachment(file: FileInfo) -> impl IntoView {
    if let Some(voice) = file.voice.clone() {
        return view! { <VoiceNote src=format!("/api/files/{}", file.id) voice/> }.into_any();
    }
    let url = format!("/api/files/{}", file.id);
    if file.mime.starts_with("video/") {
        return view! { <video controls preload="metadata" src=url aria-label=file.name></video> }.into_any();
    }
    if file.mime.starts_with("audio/") {
        return view! { <audio controls preload="metadata" src=url aria-label=file.name></audio> }.into_any();
    }
    let name = file.name.clone();
    view! {
        <a class="file" href=url download=name>
            <Glyph icon=Icon::File/>
            <span><b>{file.name}</b><small>{human_size(file.size)}</small></span>
            <Glyph icon=Icon::Download/>
        </a>
    }
    .into_any()
}

#[component]
fn MessageCard(place: Place, message: RwSignal<Message>) -> impl IntoView {
    let app = use_app();
    let busy = RwSignal::new(None::<String>);
    if let Some(height) = message.with_untracked(|m| m.card.as_ref().and_then(Card::page)) {
        return view! { <SentWidget place message height/> }.into_any();
    }
    let card = Memo::new(move |_| {
        message.with(|m| {
            let mut card = m.card.clone().unwrap_or_default();
            // The plugin's name is right above, so do not repeat it.
            if let Some(Via::Plugin { name, .. } | Via::Widget { name, .. }) = &m.via
                && card.title.as_ref() == Some(name)
            {
                card.title = None;
            }
            card
        })
    });
    let press = move |(action, value): (String, Option<String>)| {
        busy.set(Some(action.clone()));
        let (id, via) = message.with_untracked(|m| (m.id, m.via.clone()));
        spawn_local(async move {
            let request = hubbub_protocol::plugin::CardAction { action, value };
            let reply: Reply<RunReply> = api::post(&format!("/messages/{id}/card"), &request).await;
            busy.set(None);
            match reply {
                Ok(reply) => {
                    let (name, icon) = match via {
                        Some(Via::Plugin { name, icon } | Via::Widget { name, icon }) => (name, icon),
                        _ => ("Plugin".to_owned(), String::new()),
                    };
                    take_reply(app, place, &name, &icon, reply);
                }
                Err(error) => app.complain(&error),
            }
        });
    };
    view! { <CardView card on_press=press busy/> }.into_any()
}

/// When it was sent, whether it was edited, and whether it has been seen.
#[component]
fn Stamp(room: Room, message: RwSignal<Message>, mine: bool) -> impl IntoView {
    let (seq, at) = message.with_untracked(|m| (m.seq, m.created_at));
    let in_thread = message.with_untracked(|m| m.thread_root.is_some());
    let personal = room.chat.with_untracked(|c| c.peer.is_none() && !c.kind.is_community());
    let read = Signal::derive(move || room.chat.with(|c| c.peers_read_seq >= seq));
    view! {
        <span class="stamp">
            {move || message.with(|m| m.edited_at.is_some() && !m.deleted).then(|| view! { <small>{t!("edited")}</small> })}
            <Show when=move || message.with(|m| m.pinned)>
                <span title=t!("Pinned")><Glyph icon=Icon::Pin/></span>
            </Show>
            <time title=time::full(at)>{time::clock(at)}</time>
            {(mine && !in_thread && !personal).then(|| view! { <Receipt read/> })}
        </span>
    }
}

/// My own translation, right below the original.
#[component]
fn Translation(id: MessageId) -> impl IntoView {
    let app = use_app();
    let run = Memo::new_with_compare(
        move |_| app.translations.with(|t| t.get(&id).cloned()),
        |a, b| a.and_then(Option::as_ref).is_some() != b.and_then(Option::as_ref).is_some(),
    );
    move || {
        run.get().map(|run| {
            let close = move |_| {
                app.translations.update(|t| {
                    t.remove(&id);
                });
            };
            view! {
                <div class="translation">
                    <header>
                        <Glyph icon=Icon::Translate/>{t!("Translation, only you can see it")}
                        <button type="button" class="icon-btn" aria-label=t!("Close the translation") on:click=close>
                            <Glyph icon=Icon::Close/>
                        </button>
                    </header>
                    <RunText run chat=None/>
                </div>
            }
        })
    }
}

/// The text of an AI run: thinking, writing, done or failed.
#[component]
pub fn RunText(run: ArcRwSignal<Run>, chat: Option<ChatId>) -> impl IntoView {
    let state = {
        let run = run.clone();
        Memo::new(move |_| run.with(|r| r.state.clone()))
    };
    let text = Memo::new(move |_| run.with(|r| r.text.clone()));
    view! {
        {move || text.with(|t| !t.is_empty()).then(|| view! { <Rich text=text.get() chat/> })}
        {move || match state.get() {
            Answer::Thinking => view! { <p class="waiting">{t!("Thinking…")}</p> }.into_any(),
            Answer::Failed(message) => view! { <p class="tone-bad" role="alert">{message}</p> }.into_any(),
            _ => ().into_any(),
        }}
    }
}

/// Reactions and the thread.
#[component]
fn Under(place: Place, message: RwSignal<Message>) -> impl IntoView {
    let app = use_app();
    let reactions = Memo::new(move |_| message.with(|m| m.reactions.clone()));
    let thread = Memo::new(move |_| message.with(|m| m.thread.clone().filter(|t| t.replies > 0)));
    let id = message.with_untracked(|m| m.id);
    let show =
        move || reactions.with(|r| !r.is_empty()) || (place.thread_root.is_none() && thread.with(Option::is_some));
    view! {
        <Show when=show>
            <div class="under">
                {move || reactions.get().into_iter().map(|r: Reaction| {
                    let emoji = r.emoji.clone();
                    view! {
                        <button type="button" class="reaction" aria-pressed=r.mine.to_string()
                            aria-label=format!("{} {}", r.emoji, r.count)
                            on:click=move |_| react(app, message, emoji.clone())>
                            <span>{r.emoji.clone()}</span>{r.count}
                        </button>
                    }
                }).collect_view()}
                {move || thread.get().filter(|_| place.thread_root.is_none()).map(|t| view! {
                    <a class="thread-link" href=Route::side(place.room.id, Side::Thread(id)).href()>
                        <Glyph icon=Icon::Thread/>
                        <b>{tn!(t.replies, "1 reply", "{n} replies")}</b>
                        {t.last_reply_at.map(|at| view! { <time>{time::since(at)}</time> })}
                    </a>
                })}
            </div>
        </Show>
    }
}

// ---- What you can do ----

#[component]
fn Tools(
    place: Place,
    message: RwSignal<Message>,
    menu: RwSignal<Option<Spot>>,
    picker: RwSignal<Option<Spot>>,
) -> impl IntoView {
    let app = use_app();
    let id = message.with_untracked(|m| m.id);
    let can_post = place.thread_root.is_some() || place.room.chat.with_untracked(|c| c.can_post);
    view! {
        <div class="tools" role="toolbar" aria-label=t!("Quick actions")>
            {quick_emoji().into_iter().take(2).map(|emoji| {
                let (picked, name) = (emoji.clone(), t!("React with {emoji}", emoji));
                view! {
                    <button type="button" class="icon-btn" aria-label=name
                        on:click=move |_| react(app, message, picked.clone())>{emoji}</button>
                }
            }).collect_view()}
            <IconButton icon=Icon::Smile label=t!("More reactions") on_click=move |e| picker.set(Spot::of(&e))/>
            {can_post.then(|| view! {
                <IconButton icon=Icon::Reply label=t!("Reply")
                    on_click=move |_| message.with_untracked(|m| start_reply(place, m))/>
            })}
            {place.thread_root.is_none().then(|| view! {
                <IconButton icon=Icon::Thread label=t!("Reply in a thread")
                    on_click=move |_| app.go(Route::side(place.room.id, Side::Thread(id)))/>
            })}
            <IconButton icon=Icon::More label=t!("More") on_click=move |e| menu.set(Spot::of(&e))/>
        </div>
    }
}

#[component]
fn Menu(
    place: Place,
    message: RwSignal<Message>,
    mine: bool,
    deleting: RwSignal<bool>,
    picker: RwSignal<Option<Spot>>,
) -> impl IntoView {
    let app = use_app();
    let room = place.room;
    let m = message.get_untracked();
    let id = m.id;
    let (role, kind, ai_allowed, can_post) =
        room.chat.with_untracked(|c| (c.role, c.kind, c.ai_allowed, c.can_post || place.thread_root.is_some()));
    let in_thread = place.thread_root.is_some();
    let personal = !kind.is_community() && kind != hubbub_protocol::chat::ChatKind::Direct;
    let has_text = !m.body.is_empty();
    // A widget with a page of its own, not a ready-made card.
    let is_page = m.card.as_ref().is_some_and(|card| card.page().is_some());
    let can_edit = mine && has_text && m.card.is_none() && m.via.is_none() && m.forwarded_from.is_none();
    let can_delete = mine || personal || (kind.is_community() && role.can_manage());
    let can_pin = !in_thread && (!kind.is_community() || role.can_manage());
    let community = kind == hubbub_protocol::chat::ChatKind::Group;
    let pinned = m.pinned;
    let text = m.body.clone();
    let link = format!("{}{}", dom::origin(), Route::message(room.id, m.seq).href());
    let actions = app.plugins.with_untracked(|plugins| {
        plugins
            .iter()
            .filter_map(|p| p.install.as_ref().filter(|i| i.enabled).map(|i| (p.id, i)))
            .flat_map(|(id, i)| {
                i.manifest.actions.iter().map(move |a| {
                    (id, i.manifest.name.clone(), i.manifest.icon.clone(), a.id.clone(), a.label.clone())
                })
            })
            .collect::<Vec<_>>()
    });
    let copy = move |text: String, done: &'static str| {
        spawn_local(async move {
            app.say(if dom::copy(&text).await { done } else { t!("This browser does not allow copying here") });
        });
    };
    let forwarding = m.clone();
    let menu = Closer::here();

    view! {
        <div class="quick-emoji">
            {quick_emoji().into_iter().map(|emoji| {
                let (picked, name) = (emoji.clone(), t!("React with {emoji}", emoji));
                view! {
                    <button type="button" aria-label=name on:click=move |_| {
                        menu.close();
                        react(app, message, picked.clone());
                    }>{emoji}</button>
                }
            }).collect_view()}
            <button type="button" aria-label=t!("More reactions") on:click=move |e| {
                let spot = Spot::of(&e);
                menu.close();
                picker.set(spot);
            }>
                <Glyph icon=Icon::Plus/>
            </button>
        </div>
        {can_post.then(|| view! {
            <MenuItem icon=Icon::Reply label=t!("Reply") on_pick=move || message.with_untracked(|m| start_reply(place, m))/>
        })}
        {(!in_thread).then(|| view! {
            <MenuItem icon=Icon::Thread label=t!("Reply in a thread") on_pick=move || app.go(Route::side(room.id, Side::Thread(id)))/>
        })}
        {(can_post && has_text && kind != hubbub_protocol::chat::ChatKind::Assistant).then(|| view! {
            <MenuItem icon=Icon::Widget label=t!("Turn into a widget") on_pick=move || message.with_untracked(|m| widget_about(app, place, m))/>
        })}
        {(can_post && (is_page || mine && matches!(m.via, Some(Via::Widget { .. })))).then(|| view! {
            <MenuItem icon=Icon::Widget label=t!("Use again")
                on_pick=move || if is_page { use_again(app, place, id) } else { widget_again(app, place, id) }/>
        })}
        {is_page.then(|| view! {
            <MenuItem icon=Icon::Code label=t!("Show the code") on_pick=move || app.overlay.set(Some(Overlay::WidgetCode(id)))/>
        })}
        {can_edit.then(|| view! {
            <MenuItem icon=Icon::Edit label=t!("Edit") on_pick=move || message.with_untracked(|m| start_editing(place, m))/>
        })}
        {has_text.then(|| view! {
            <MenuItem icon=Icon::Copy label=t!("Copy text") on_pick=move || copy(text.clone(), t!("Message copied"))/>
        })}
        {(!in_thread).then(|| view! {
            <MenuItem icon=Icon::Link label=t!("Copy link") on_pick=move || copy(link.clone(), t!("Link copied"))/>
        })}
        {(m.system.is_none() && (m.card.is_none() || is_page)).then(|| view! {
            <MenuItem icon=Icon::Forward label=t!("Forward")
                on_pick=move || app.overlay.set(Some(Overlay::Forward(Box::new(forwarding.clone()))))/>
        })}
        {can_pin.then(|| view! {
            <MenuItem icon=Icon::Pin label=if pinned { t!("Unpin") } else { t!("Pin") } on_pick=move || pin(app, id, !pinned)/>
        })}
        {(mine && community && !in_thread).then(|| view! {
            <MenuItem icon=Icon::Eye label=t!("Seen by") on_pick=move || app.overlay.set(Some(Overlay::Readers(id)))/>
        })}
        {(has_text && ai_allowed).then(|| view! {
            <MenuItem icon=Icon::Translate label=t!("Translate") hint=t!("with your AI") on_pick=move || app.translate(room, id)/>
        })}
        {(ai_allowed && can_post).then(|| {
            actions.into_iter().map(|(plugin, name, icon, action, label)| view! {
                <MenuItem icon=Icon::Plugin label hint=name.clone()
                    on_pick=move || run_action(app, place, id, plugin, name.clone(), icon.clone(), action.clone())/>
            }).collect_view()
        })}
        {can_delete.then(|| view! {
            <MenuItem icon=Icon::Trash label=t!("Delete") danger=true on_pick=move || deleting.set(true)/>
        })}
    }
}

fn run_action(
    app: App,
    place: Place,
    message: MessageId,
    plugin_id: hubbub_protocol::Uuid,
    name: String,
    icon: String,
    action: String,
) {
    spawn_local(async move {
        let request = RunMessageAction { plugin_id, action };
        match api::post(&format!("/messages/{message}/plugin"), &request).await {
            Ok(reply) => take_reply(app, place, &name, &icon, reply),
            Err(error) => app.complain(&error),
        }
    });
}

/// Adds or takes back a reaction. The screen changes at once; if the server refuses, it goes back.
fn react(app: App, message: RwSignal<Message>, emoji: String) {
    let (id, before) = message.with_untracked(|m| (m.id, m.reactions.clone()));
    let (count, mine) = before.iter().find(|r| r.emoji == emoji).map_or((0, false), |r| (r.count, r.mine));
    used_emoji(&emoji);
    message.update(|m| {
        set_reaction(&mut m.reactions, &emoji, if mine { count - 1 } else { count + 1 }, Some(!mine));
    });
    spawn_local(async move {
        let path = format!("/messages/{id}/reactions/{}", api::encode(&emoji));
        if let Err(error) = api::act(if mine { "DELETE" } else { "PUT" }, &path).await {
            message.update(|m| m.reactions = before);
            app.complain(&error);
        }
    });
}

fn pin(app: App, id: MessageId, on: bool) {
    spawn_local(async move {
        if let Err(error) = api::act(if on { "PUT" } else { "DELETE" }, &format!("/messages/{id}/pin")).await {
            app.complain(&error);
        }
    });
}

fn remove(app: App, id: MessageId) {
    spawn_local(async move {
        if let Err(error) = api::act("DELETE", &format!("/messages/{id}")).await {
            app.complain(&error);
        }
    });
}

// ---- Rows that are not real messages yet ----

/// Whether what is right above is mine as well, so that this one belongs to it.
fn goes_on(app: App, room: Room, root: Option<MessageId>, id: hubbub_protocol::Uuid, at: i64) -> Memo<bool> {
    Memo::new(move |_| {
        let first = room.outbox.with(|o| o.iter().find(|m| m.thread_root == root).map(|m| m.client_id));
        let first =
            first.or_else(|| room.parcels.with(|p| p.iter().find(|p| p.thread_root == root).map(|p| p.id)));
        if first.is_some_and(|first| first != id) {
            return true;
        }
        let last = |line: &Timeline| line.rows.last().map(|row| row.message.clone());
        let last = match root {
            None => room.line.with(last),
            Some(_) => room.thread.with(|t| t.as_ref().and_then(|t| last(&t.line))),
        };
        last.is_some_and(|last| last.with(|m| is_mine(m, app.my_id()) && timeline::goes_on(m, at)))
    })
}

/// Only seen where everyone is in one column.
#[component]
fn MyName(room: Room, at: i64) -> impl IntoView {
    let app = use_app();
    let me = app.me.with_untracked(|m| m.as_ref().map(|m| UserBrief::from(&m.user)));
    me.map(|me| view! { <Speaker room sender=Some(me) kind=MessageKind::Text at/> })
}

/// A message of mine whose files are still on their way up.
#[component]
pub fn ParcelRow(room: Room, parcel: Parcel) -> impl IntoView {
    let app = use_app();
    let id = parcel.id;
    let (body, uploads) = (parcel.body.clone(), parcel.uploads.clone());
    let failed = {
        let parcel = parcel.clone();
        Memo::new(move |_| parcel.error())
    };
    let parcel_again = StoredValue::new(parcel.clone());
    let joined = goes_on(app, room, parcel.thread_root, id, parcel.at);
    view! {
        <section class="burst mine pending" class:joined=joined class:failed=move || failed.with(Option::is_some)>
            <MyName room at=parcel.at/>
            <div class="sheet"><article class="msg arriving">
                <div class="said-line">
                    <div class="said">
                        {parcel.reply_to.map(|q| view! {
                            <span class="quote"><b>{q.who().to_owned()}</b><span>{q.words().to_owned()}</span></span>
                        })}
                        {(!body.is_empty()).then(|| view! { <Text text=body chat=room.id/> })}
                        {uploads.into_iter().map(|upload| view! { <Rising upload/> }).collect_view()}
                    </div>
                    <span class="stamp"><time>{time::clock(parcel.at)}</time><Glyph icon=Icon::Clock/></span>
                </div>
            </article></div>
            <div class="under">
                {move || failed.get().map(|error| view! {
                    <span class="tone-bad" role="alert">{error}</span>
                    <button type="button" class="btn small" on:click=move |_| room.retry_parcel(app, parcel_again.get_value())>
                        {t!("Send again")}
                    </button>
                })}
                <button type="button" class="btn small" on:click=move |_| room.drop_parcel(id)>
                    {move || if failed.with(Option::is_some) { t!("Discard") } else { t!("Cancel") }}
                </button>
            </div>
        </section>
    }
}

/// A file on its way up, and how far it is.
#[component]
fn Rising(upload: Upload) -> impl IntoView {
    let progress = upload.progress.clone();
    let part = Memo::new(move |_| progress.get());
    let size = upload.size;
    let so_far = move || {
        let sent = (part.get() * size as f64) as i64;
        t!("{sent} of {size}", sent = human_size(sent), size = human_size(size))
    };
    let bar = move || view! { <span class="upload-bar" aria-hidden="true" style=format!("--part:{:.4}", part.get())></span> };
    if let (Some(url), FileKind::Photo) = (upload.preview.clone(), upload.kind) {
        return view! { <figure class="rising"><img src=url alt=upload.name.clone()/>{bar}</figure> }.into_any();
    }
    let (icon, name) = match &upload.voice {
        Some(voice) => (Icon::Mic, format!("{}, {}", t!("Voice message"), voice.length())),
        None => (Icon::File, upload.name.clone()),
    };
    view! {
        <div class="file rising">
            <Glyph icon/>
            <span><b>{name}</b><small>{so_far}</small></span>
            {bar}
        </div>
    }
    .into_any()
}

/// A message of mine that is on its way.
#[component]
pub fn PendingRow(room: Room, message: Outgoing) -> impl IntoView {
    let app = use_app();
    let id = message.client_id;
    let failed = message.failed.clone();
    let body = message.body.clone();
    let is_failed = failed.is_some();
    let joined = goes_on(app, room, message.thread_root, id, message.at);
    view! {
        <section class="burst mine pending" class:joined=joined class:failed=is_failed>
            <MyName room at=message.at/>
            <div class="sheet"><article class="msg" class:arriving=!is_failed>
                <div class="said-line">
                    <div class="said">
                        {message.reply_to.map(|q| view! {
                            <span class="quote"><b>{q.who().to_owned()}</b><span>{q.words().to_owned()}</span></span>
                        })}
                        {(!body.is_empty()).then(|| view! { <Text text=body chat=room.id/> })}
                        {(!message.files.is_empty()).then(|| view! { <Files files=message.files/> })}
                    </div>
                    <span class="stamp"><time>{time::clock(message.at)}</time><Glyph icon=Icon::Clock/></span>
                </div>
            </article></div>
            {failed.map(|error| view! {
                <div class="under" role="alert">
                    <span class="tone-bad">{error}</span>
                    <button type="button" class="btn small" on:click=move |_| room.retry(app, id)>{t!("Send again")}</button>
                    <button type="button" class="btn small" on:click=move |_| room.give_up(id)>{t!("Discard")}</button>
                </div>
            })}
        </section>
    }
}

/// An AI answers while the whole chat watches the text appear.
#[component]
pub fn LiveAnswer(run: ArcRwSignal<Run>) -> impl IntoView {
    let app = use_app();
    let (id, by, model, chat) = run.with_untracked(|r| (r.id, r.by.clone(), r.model.clone(), r.chat_id));
    let mine = by.as_ref().is_some_and(|b| app.is_me(b.id));
    let failed = {
        let run = run.clone();
        Memo::new(move |_| run.with(|r| matches!(r.state, Answer::Failed(_))))
    };
    view! {
        <section class="burst live" class:mine=mine>
            {by.map(|by| view! {
                <span class="speaker-face"><Avatar face=Face::from(&by) size=Size::Small/></span>
                <header class=format!("speaker {}", tint(by.id))>
                    <b>{by.name.clone()}</b>{by.bot.then(|| view! { <BotMark/> })}
                </header>
            })}
            <div class="sheet"><article class="msg">
                <p class="origin"><Glyph icon=Icon::Ask/>{t!("AI is answering")}" "<small>{model}</small></p>
                <RunText run chat/>
            </article></div>
            {mine.then(|| view! {
                <div class="under">
                    {move || if failed.get() {
                        view! {
                            <button type="button" class="btn small" on:click=move |_| app.finish_public_run(id)>{t!("Close")}</button>
                        }.into_any()
                    } else {
                        view! {
                            <button type="button" class="btn small" on:click=move |_| app.stop_ai(id)>
                                <Glyph icon=Icon::Stop/>{t!("Stop")}
                            </button>
                        }.into_any()
                    }}
                </div>
            })}
        </section>
    }
}

/// What a plugin says to me alone. Nobody else sees it and it is not saved.
#[component]
pub fn WhisperRow(room: Room, whisper: Whisper) -> impl IntoView {
    let id = whisper.id;
    let close = move |_| room.whispers.update(|w| w.retain(|w| w.id != id));
    view! {
        <aside class="whisper">
            <header>
                <i class="plugin-icon">{whisper.icon}</i><b>{whisper.from}</b><small>{t!("Only you can see this")}</small>
                <button type="button" class="icon-btn" aria-label=t!("Close") on:click=close><Glyph icon=Icon::Close/></button>
            </header>
            <Rich text=whisper.text chat=Some(room.id)/>
        </aside>
    }
}

// ---- Dialogs ----

#[component]
pub fn ForwardDialog(message: Message) -> impl IntoView {
    let app = use_app();
    let query = RwSignal::new(String::new());
    let chosen = RwSignal::new(Vec::<ChatId>::new());
    let busy = RwSignal::new(false);
    let id = message.id;
    let rooms = move || {
        let needle = hubbub_protocol::text::fold(&query.get());
        app.everywhere
            .get()
            .into_iter()
            .filter(|r| r.chat.with(|c| c.can_post))
            .filter(|r| needle.is_empty() || hubbub_protocol::text::fold(&app.full_title(*r)).contains(&needle))
            .take(40)
            .collect::<Vec<_>>()
    };
    let send = move |_| {
        let to = chosen.get_untracked();
        busy.set(true);
        spawn_local(async move {
            let done = api::post::<()>(&format!("/messages/{id}/forward"), &Forward { to: to.clone() }).await;
            busy.set(false);
            match done {
                Ok(()) => {
                    app.overlay.set(None);
                    match to.as_slice() {
                        [only] => app.go(Route::chat(*only)),
                        many => app.say(tn!(many.len(), "Forwarded to 1 chat", "Forwarded to {n} chats")),
                    }
                }
                Err(error) => app.complain(&error),
            }
        });
    };
    view! {
        <Dialog title=t!("Forward to") on_close=move |()| app.overlay.set(None)>
            <input class="input" type="search" placeholder=t!("Name of a person or group") aria-label=t!("Find a chat")
                prop:value=query on:input=move |e| query.set(event_target_value(&e))/>
            <div class="pick-list">
                <For each=rooms key=|r| r.id let:room>
                    <label>
                        <input type="checkbox" prop:checked=move || chosen.with(|c| c.contains(&room.id))
                            on:change=move |_| chosen.update(|c| match c.iter().position(|id| *id == room.id) {
                                Some(at) => { c.remove(at); }
                                None => c.push(room.id),
                            })/>
                        <RoomAvatar room size=Size::Small/>
                        <span>{move || app.full_title(room)}</span>
                    </label>
                </For>
            </div>
            <footer class="actions">
                <button type="button" class="btn primary" disabled=move || busy.get() || chosen.with(Vec::is_empty)
                    on:click=send>
                    {move || match chosen.with(Vec::len) {
                        0 | 1 => t!("Forward").to_owned(),
                        n => tn!(n, "Forward to 1 chat", "Forward to {n} chats"),
                    }}
                </button>
            </footer>
        </Dialog>
    }
}

#[component]
pub fn ReadersDialog(id: MessageId) -> impl IntoView {
    let app = use_app();
    let readers = RwSignal::new(None::<Vec<UserBrief>>);
    spawn_local(async move {
        match api::get(&format!("/messages/{id}/readers")).await {
            Ok(list) => readers.set(Some(list)),
            Err(error) => {
                app.overlay.set(None);
                app.complain(&error);
            }
        }
    });
    view! {
        <Dialog title=t!("Seen by") kind="small" on_close=move |()| app.overlay.set(None)>
            {move || readers.get().map(|list| {
                if list.is_empty() {
                    return view! { <p>{t!("Nobody has seen this yet.")}</p> }.into_any();
                }
                view! {
                    <ul class="people">
                        {list.into_iter().map(|user| view! {
                            <li><Avatar face=Face::from(&user) size=Size::Small/><span>{user.name.clone()}</span></li>
                        }).collect_view()}
                    </ul>
                }.into_any()
            })}
        </Dialog>
    }
}
