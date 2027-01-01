//! The conversation itself.

use hubbub_protocol::{
    UserId,
    ai::AiTask,
    chat::{ChatKind, Message},
    limits,
};
use leptos::{html, prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use web_sys::{DragEvent, HtmlElement, ScrollLogicalPosition};

use super::{
    call::{CallButtons, CallStrip},
    chat_list::RoomMenu,
    composer::{Composer, Place},
    message::{LiveAnswer, ParcelRow, PendingRow, Sheet, WhisperRow},
    new_chat::members,
    space::ChannelMenu,
    widget::SketchRow,
};
use crate::{
    dom, motion,
    route::{Route, Side, Tab},
    state::{
        App, Overlay, Room, Run,
        timeline::{self, Item, Phase, Row},
        use_app,
    },
    time,
    ui::{Empty, Glyph, Icon, IconButton, RoomAvatar, Size, Skeleton, Spot},
    upload::Upload,
};

#[component]
pub fn Conversation(room: Room) -> impl IntoView {
    let app = use_app();
    let dropping = RwSignal::new(false);
    if room.chat.with_untracked(|c| c.kind.is_community()) {
        untrack(|| room.crew(app)).load_members();
    }
    let drop_files = move |event: DragEvent| {
        event.prevent_default();
        dropping.set(false);
        let Some(files) = event.data_transfer().and_then(|t| t.files()) else { return };
        attach(app, room.desk.uploads, &files, false);
    };
    view! {
        <section class="conversation" class:dropping=dropping data-kind=room.chat.with_untracked(|c| c.kind.as_str())
            on:dragover=move |e| {
                e.prevent_default();
                if room.chat.with_untracked(|c| c.can_post) {
                    dropping.set(true);
                }
            }
            on:dragleave=move |e| {
                // Moving over a child fires this too. Only leaving the frame counts.
                let inside = e.related_target().and_then(|t| t.dyn_into::<web_sys::Node>().ok()).zip(e.current_target())
                    .is_some_and(|(to, frame)| frame.unchecked_ref::<web_sys::Node>().contains(Some(&to)));
                if !inside {
                    dropping.set(false);
                }
            }
            on:drop=drop_files>
            <Header room/>
            <CallStrip room/>
            <Pinned room/>
            <Stream room/>
            <Composer place=Place { room, thread_root: None }/>
            <Show when=move || dropping.get()><div class="drop-hint">{t!("Drop files here to send them")}</div></Show>
        </section>
    }
}

/// Starts uploading files that were picked, pasted or dropped.
pub fn attach(app: App, list: RwSignal<Vec<Upload>, LocalStorage>, files: &web_sys::FileList, as_file: bool) {
    let room_left = limits::FILES_PER_MESSAGE.saturating_sub(list.with_untracked(Vec::len));
    if files.length() as usize > room_left {
        app.say(t!("Up to {max} files at a time", max = limits::FILES_PER_MESSAGE));
    }
    for i in 0..files.length().min(room_left as u32) {
        if let Some(file) = files.get(i) {
            list.update(|l| l.push(Upload::start(file, as_file)));
        }
    }
}

// ---- The top ----

#[component]
fn Header(room: Room) -> impl IntoView {
    let app = use_app();
    let menu = RwSignal::new(None::<Spot>);
    // On a phone, a channel leads back to the list of its space.
    let space = Memo::new(move |_| room.chat.with(|c| c.space.map(|s| s.id)).and_then(|id| app.room(id)));
    let back = move || space.get().map_or(Route::Home, |space| Route::Space(space.id)).href();
    let side = move || app.route.with(|r| if let Route::Chat { side, .. } = r { *side } else { None });
    let toggle = move |wanted: Side| {
        let next = if side() == Some(wanted) { Route::chat(room.id) } else { Route::side(room.id, wanted) };
        app.go(next);
    };
    view! {
        <header class="bar">
            <a class="icon-btn back" href=back aria-label=move || if space.with(Option::is_some) {
                t!("Back to the channels")
            } else {
                t!("Back to your chats")
            }><Glyph icon=Icon::Back/></a>
            <a class="bar-title" href=Route::side(room.id, Side::Info).href() title=t!("View details")>
                <RoomAvatar room size=Size::Small/>
                <span>
                    <h1>{move || room.chat.with(|c| c.title.clone())}</h1>
                    <small>{move || subtitle(app, room)}</small>
                </span>
            </a>
            <Show when=move || room.chat.with(|c| c.kind != ChatKind::Assistant)>
                <button type="button" class="btn ask" aria-pressed=move || (side() == Some(Side::Ask)).to_string()
                    title=t!("Ask your AI about this chat in private") on:click=move |_| toggle(Side::Ask)>
                    <Glyph icon=Icon::Ask/><span>{t!("Ask AI")}</span>
                </button>
            </Show>
            <CallButtons room/>
            <span class="wide-only">
                <IconButton icon=Icon::Search label=t!("Search in this chat")
                    on_click=move |_| app.overlay.set(Some(Overlay::Search { chat: Some(room.id) }))/>
                <IconButton icon=Icon::Info label=t!("Details") pressed=Signal::derive(move || side() == Some(Side::Info))
                    on_click=move |_| toggle(Side::Info)/>
            </span>
            <IconButton icon=Icon::More label=t!("Chat options") on_click=move |e| menu.set(Spot::of(&e))/>
            {move || match space.get() {
                Some(space) => view! { <ChannelMenu space room open=menu/> }.into_any(),
                None => view! { <RoomMenu room open=menu/> }.into_any(),
            }}
        </header>
    }
}

fn subtitle(app: App, room: Room) -> String {
    let typing = room
        .typing
        .with(|t| t.iter().filter(|t| t.thread_root.is_none()).map(|t| t.user.name.clone()).collect::<Vec<_>>());
    let community = room.chat.with(|c| c.kind.is_community());
    match typing.as_slice() {
        [] => {}
        [_] if !community => return t!("typing…").to_owned(),
        [name] => return t!("{name} is typing…", name),
        [a, b] => return t!("{a} and {b} are typing…", a, b),
        [name, rest @ ..] => {
            return tn!(rest.len(), "{name} and 1 other are typing…", "{name} and {n} others are typing…", name);
        }
    }
    let around = room.chat.with(|c| c.space.map(|s| s.id)).and_then(|id| app.room(id));
    if let Some(space) = around {
        let count = members(room.crew(app).chat.with(|c| c.member_count));
        return t!("{members} in {space}", members = count, space = space.chat.with(|c| c.title.clone()));
    }
    room.chat.with(|c| match (c.kind, &c.peer) {
        (ChatKind::Saved, _) => t!("Only you can see this").to_owned(),
        (ChatKind::Assistant, _) => t!("Your own AI").to_owned(),
        (ChatKind::Direct, Some(peer)) if peer.bot => t!("Bot").to_owned(),
        (ChatKind::Direct, Some(peer)) => {
            let (online, seen) = app.presence_of(peer);
            time::last_seen(online, seen)
        }
        (ChatKind::Direct, None) => t!("Deleted account").to_owned(),
        (ChatKind::Group | ChatKind::Channel | ChatKind::Space, _) => members(c.member_count),
    })
}

/// The message pinned last, right below the top.
#[component]
fn Pinned(room: Room) -> impl IntoView {
    room.load_pins();
    room.load_commands();
    let latest = Memo::new(move |_| {
        room.pins.with(|p| p.as_ref().and_then(|p| p.first().map(|m| (m.seq, m.preview(), p.len()))))
    });
    move || {
        latest.get().map(|(seq, text, count)| {
            view! {
                <a class="pinned-bar" href=Route::message(room.id, seq).href()>
                    <Glyph icon=Icon::Pin/>
                    <span>{text}</span>
                    {(count > 1).then(|| view! { <small>{tn!(count - 1, "and 1 more", "and {n} more")}</small> })}
                </a>
            }
        })
    }
}

// ---- The messages ----

/// How many messages are drawn right away. They fill most windows.
const AT_FIRST: usize = 24;
/// As long as one page blends into the next, drawing more would only take the time that the movement needs.
const BLENDED: u64 = 320;

#[component]
fn Stream(room: Room) -> impl IntoView {
    let app = use_app();
    let scroller = NodeRef::<html::Div>::new();
    let at_bottom = RwSignal::new(true);
    let fetching = StoredValue::new(false);
    let items = Memo::new(move |_| room.line.with(|line| timeline::arrange(line, time::day)));
    // Watched on its own: if the list below were drawn again with every message, every widget would start over.
    let phase = Memo::new(move |_| room.line.with(|line| line.phase.clone()));
    // What people had to wait for fades in. Everything else is there together with the page.
    let late = phase.with_untracked(|phase| *phase != Phase::Ready);
    open(app, room);
    room.load_later();

    // The latest messages are what people see first. Those further up are drawn a moment later, so that the chat is there
    // at once. Unless it opens somewhere else.
    let elsewhere = || {
        room.line.with_untracked(|line| line.divider.is_some())
            || app.route.with_untracked(|r| matches!(r, Route::Chat { at: Some(_), .. }))
    };
    let whole = RwSignal::new(untrack(elsewhere));
    let drawn = Memo::new(move |_| {
        let whole = whole.get();
        items.with(|items| if whole { items.clone() } else { timeline::latest(items, AT_FIRST).to_vec() })
    });
    // What follows also runs a moment later, when another chat may be open already. Then there is no frame any more.
    let frame = move || scroller.try_get_untracked().flatten();
    let draw_rest = move || match frame() {
        Some(frame) if !whole.get_untracked() => hold_still(&frame, move || whole.set(true)),
        _ => {}
    };
    Effect::new(move |_| {
        if phase.with(|phase| *phase == Phase::Ready) {
            dom::later(BLENDED, draw_rest);
        }
    });
    // Read means seen: up to the last message inside the frame.
    let mark_read = move || {
        if !app.awake.get_untracked() {
            return;
        }
        if let Some(seq) = frame().and_then(|frame| last_visible(&frame)) {
            room.read_up_to(app, seq);
        }
    };
    let on_scroll = move || {
        let Some(frame) = frame() else { return };
        // The scroller is anchored at the bottom (column-reverse), so 0 is the very end and further up is negative.
        let above = f64::from(frame.scroll_height() - frame.client_height()) + frame.scroll_top_f64();
        at_bottom.set(frame.scroll_top_f64() > -48.0);
        mark_read();
        if !whole.get_untracked() {
            // Somebody is faster than that.
            return draw_rest();
        }
        if fetching.get_value() {
            return;
        }
        let (older, newer) = room.line.with_untracked(|l| (l.has_older, l.has_newer));
        let older = older && above < 700.0;
        if older || newer && frame.scroll_top_f64() > -500.0 {
            fetching.set_value(true);
            spawn_local(async move {
                let page = if older { room.older_page().await } else { room.newer_page().await };
                if let Some(page) = page {
                    hold_still(&frame, move || {
                        room.line.update(|line| if older { line.older(page) } else { line.newer(page) });
                    });
                }
                dom::after_paint(move || fetching.set_value(false));
            });
        }
    };

    // A new message, or back at the window: check again how far it has been read.
    Effect::new(move |_| {
        items.track();
        if app.awake.get() {
            dom::after_paint(mark_read);
        }
    });

    // Jump to a message: from a search result, a reference in the AI's answer, a pin…
    Effect::new(move |_| {
        let wanted = app.route.with(|r| match r {
            Route::Chat { id, at: Some(seq), .. } if *id == room.id => Some(*seq),
            _ => None,
        });
        if let Some(seq) = wanted {
            room.jump.set(Some(seq));
        }
    });
    Effect::new(move |_| {
        let Some(seq) = room.jump.get() else { return };
        let ready = room.line.with(|l| l.is_ready().then(|| l.has(seq)));
        match ready {
            Some(true) => {
                room.jump.set(None);
                draw_rest();
                dom::after_paint(move || highlight(seq));
            }
            Some(false) => {
                let nearest = room.line.with_untracked(|l| {
                    // Deleted, or inside a thread: go to the closest one that is left.
                    let covers = l.rows.first().is_some_and(|r| r.seq <= seq) && l.last_seq() >= seq;
                    covers.then(|| l.rows.iter().rev().find(|r| r.seq <= seq).map(|r| r.seq)).flatten()
                });
                match nearest {
                    Some(near) => room.jump.set(Some(near)),
                    None => app.load_messages(room, Some(seq)),
                }
            }
            None => {}
        }
    });

    // What comes in at the end pushes the rest up gently. Not while the chat is still opening.
    let lines = NodeRef::<html::Div>::new();
    let settled = StoredValue::new(false);
    Effect::new(move |_| {
        settled.set_value(false);
        if phase.with(|phase| *phase == Phase::Ready) && whole.get() {
            dom::later(400, move || {
                let _ = settled.try_set_value(true);
            });
        }
    });
    Effect::new(move |_| {
        if let Some(lines) = lines.get() {
            motion::climb(&lines, move || {
                settled.try_get_value() == Some(true)
                    && at_bottom.try_get_untracked() == Some(true)
                    && fetching.try_get_value() == Some(false)
            });
        }
    });

    let to_latest = move || {
        if room.line.with_untracked(|l| l.has_newer) {
            app.load_messages(room, None);
        } else if let Some(frame) = frame() {
            dom::glide_to(&frame, 0);
        }
    };
    Effect::new(move |before: Option<u32>| {
        let now = room.latest.get();
        if before.is_some_and(|b| b != now) {
            to_latest();
        }
        now
    });
    let runs = move || {
        app.runs.with(|runs| {
            let mut live: Vec<ArcRwSignal<Run>> = runs
                .values()
                .filter(|r| {
                    r.with_untracked(|r| r.chat_id == Some(room.id) && r.by.is_some() && r.thread_root.is_none())
                })
                .cloned()
                .collect();
            live.sort_by_key(|r| r.with_untracked(|r| r.id));
            live
        })
    };
    let pending =
        move || room.outbox.with(|o| o.iter().filter(|m| m.thread_root.is_none()).cloned().collect::<Vec<_>>());
    let parcels =
        move || room.parcels.with(|p| p.iter().filter(|p| p.thread_root.is_none()).cloned().collect::<Vec<_>>());
    let whispers =
        move || room.whispers.with(|w| w.iter().filter(|w| w.thread_root.is_none()).cloned().collect::<Vec<_>>());

    let sketches =
        move || room.sketches.with(|s| s.iter().filter(|s| s.thread_root.is_none()).cloned().collect::<Vec<_>>());

    view! {
        <div class="stream">
            <div class="scroller" node_ref=scroller on:scroll=move |_| on_scroll()>
                <div class="lines" class:late=late role="log" aria-label=t!("Messages") node_ref=lines>
                    {move || match phase.get() {
                        Phase::Empty | Phase::Loading => view! { <Skeleton rows=8/> }.into_any(),
                        Phase::Failed(error) => view! {
                            <Empty icon=Icon::Warn title=t!("The messages could not be loaded") text=error>
                                <button type="button" class="btn" on:click=move |_| app.load_messages(room, None)>
                                    {t!("Try again")}
                                </button>
                            </Empty>
                        }.into_any(),
                        Phase::Ready => view! {
                            <Show when=move || room.line.with(|l| !l.has_older)><Beginning room/></Show>
                            <For each=move || drawn.get() key=Item::key let:item><Line room item items/></For>
                        }.into_any(),
                    }}
                    <For each=runs key=|r| r.with_untracked(|r| r.id) let:run><LiveAnswer run/></For>
                    <For each=pending key=|m| (m.client_id, m.failed.clone()) let:message><PendingRow room message/></For>
                    <For each=parcels key=|p| p.id let:parcel><ParcelRow room parcel/></For>
                    <For each=whispers key=|w| w.id let:whisper><WhisperRow room whisper/></For>
                    <For each=sketches key=|s| s.id let:sketch>
                        <SketchRow place=Place { room, thread_root: None } sketch/>
                    </For>
                </div>
            </div>
            <Show when=move || !at_bottom.get() || room.line.with(|l| l.has_newer)>
                <button type="button" class="icon-btn to-latest" aria-label=t!("Go to the latest message") on:click=move |_| to_latest()>
                    <Glyph icon=Icon::Down/>
                    <Show when=move || room.chat.with(|c| c.unread > 0)>
                        <span class="badge">{move || super::chat_list::short_count(room.chat.with(|c| c.unread))}</span>
                    </Show>
                </button>
            </Show>
        </div>
    }
}

trait ScrollF64 {
    fn scroll_top_f64(&self) -> f64;
    fn set_scroll_top_f64(&self, value: f64);
}

impl ScrollF64 for HtmlElement {
    fn scroll_top_f64(&self) -> f64 {
        f64::from(self.scroll_top())
    }

    fn set_scroll_top_f64(&self, value: f64) {
        self.set_scroll_top(value as i32);
    }
}

/// Gets things ready on opening: loads messages if there are none, places the "new messages" line.
fn open(app: App, room: Room) {
    let (unread, read, last) = room.chat.with_untracked(|c| (c.unread, c.read_seq, c.last_seq));
    let divider = (unread > 0 && read < last).then_some(read);
    let wanted = app.route.with_untracked(|r| if let Route::Chat { at, .. } = r { *at } else { None });
    let (ready, detached) = room.line.with_untracked(|l| (l.is_ready(), l.has_newer));
    room.line.update(|l| l.divider = divider);
    if ready && !(detached && divider.is_some()) {
        if let Some(seq) = divider.filter(|_| wanted.is_none()) {
            dom::after_paint(move || show_divider(seq));
        }
        return;
    }
    // After missing a lot, open where reading stopped. After missing a little, open at the end.
    let around = wanted.or(divider.filter(|_| unread > 25));
    app.load_messages(room, around);
    if let (Some(seq), None) = (divider, wanted) {
        let shown = StoredValue::new(false);
        Effect::new(move |_| {
            if room.line.with(|l| l.is_ready()) && !shown.get_value() {
                shown.set_value(true);
                dom::after_paint(move || show_divider(seq));
            }
        });
    }
}

fn show_divider(_: i64) {
    if let Some(mark) = dom::element("unread-mark") {
        dom::scroll_to(&mark, ScrollLogicalPosition::Center, false);
    }
}

pub fn highlight(seq: i64) {
    let Some(row) = dom::element(&format!("m{seq}")) else { return };
    // Close by, one can follow the way there. Further away it would only take long.
    let screen = f64::from(document().document_element().map_or(0, |e| e.client_height()));
    let near = row.get_bounding_client_rect().top().abs() < 2.5 * screen;
    dom::scroll_to(&row, ScrollLogicalPosition::Center, near);
    let _ = row.class_list().add_1("flash");
    dom::later(1_800, move || {
        let _ = row.class_list().remove_1("flash");
    });
}

/// The last message inside the frame.
fn last_in_sight(frame: &HtmlElement) -> Option<HtmlElement> {
    let bottom = frame.get_bounding_client_rect().bottom();
    let rows = frame.query_selector_all("[data-seq]").ok()?;
    (0..rows.length()).rev().find_map(|i| {
        let row: HtmlElement = rows.get(i)?.dyn_into().ok()?;
        // Seeing the beginning of a message counts as reading it.
        (row.get_bounding_client_rect().top() + 24.0 < bottom).then_some(row)
    })
}

/// Its number.
fn last_visible(frame: &HtmlElement) -> Option<i64> {
    last_in_sight(frame)?.get_attribute("data-seq")?.parse().ok()
}

/// Puts more messages above or below while those in sight stay where they are. Browsers try to do that by themselves, but not
/// all of them, and with a list that hangs from its lower end they get it wrong.
fn hold_still(frame: &HtmlElement, change: impl FnOnce()) {
    let row = last_in_sight(frame);
    let place = |row: &HtmlElement| row.get_bounding_client_rect().top();
    let before = row.as_ref().map(place);
    let _ = frame.style().set_property("overflow-anchor", "none");
    change();
    let frame = frame.clone();
    request_animation_frame(move || {
        if let Some((row, before)) = row.filter(|row| row.is_connected()).zip(before) {
            let moved = (place(&row) - before).round();
            if moved != 0.0 {
                frame.set_scroll_top_f64(frame.scroll_top_f64() + moved);
            }
        }
        dom::after_paint(move || {
            let _ = frame.style().remove_property("overflow-anchor");
        });
    });
}

#[component]
fn Line(room: Room, item: Item, items: Memo<Vec<Item>>) -> impl IntoView {
    match item {
        Item::Day(at) => view! { <div class="day"><time>{time::day_label(at)}</time></div> }.into_any(),
        Item::Unread => view! { <UnreadMark room/> }.into_any(),
        Item::Note(row) => {
            let text = row.message.with_untracked(Message::preview);
            view! { <p class="note" data-seq=row.seq id=format!("m{}", row.seq)>{text}</p> }.into_any()
        }
        Item::Sheet(rows) => {
            view! { <Sheet place=Place { room, thread_root: None } rows=growing(items, rows)/> }.into_any()
        }
    }
}

/// The messages of one sheet. It watches them by itself, so a new one adds a line instead of drawing the whole sheet again.
pub fn growing(items: Memo<Vec<Item>>, rows: Vec<Row>) -> Memo<Vec<Row>> {
    let first = rows[0].id;
    Memo::new(move |before: Option<&Vec<Row>>| {
        let now = items.with(|items| {
            items.iter().find_map(|i| match i {
                Item::Sheet(rows) if rows[0].id == first => Some(rows.clone()),
                _ => None,
            })
        });
        now.or_else(|| before.cloned()).unwrap_or_default()
    })
}

/// The "new messages" line, with an offer to let the AI sum up what was missed.
#[component]
fn UnreadMark(room: Room) -> impl IntoView {
    let app = use_app();
    let since = room.line.with_untracked(|l| l.divider);
    let missed = room.line.with_untracked(|l| {
        let after = since.unwrap_or(i64::MAX);
        l.rows.iter().filter(|r| r.seq > after).count()
    });
    let allowed = room.chat.with_untracked(|c| c.ai_allowed);
    let sum_up = move |_| {
        room.ask(app, t!("Sum up what I have not read").into(), Some(AiTask::CatchUp { since }));
        app.go(Route::side(room.id, Side::Ask));
    };
    view! {
        <div class="unread-mark" id="unread-mark">
            <span>{t!("New messages")}</span>
            {(allowed && missed >= 6).then(|| view! {
                <button type="button" class="btn small" on:click=sum_up>
                    <Glyph icon=Icon::Ask/>{t!("Sum it up")}
                </button>
            })}
        </div>
    }
}

/// How a chat begins.
#[component]
fn Beginning(room: Room) -> impl IntoView {
    let app = use_app();
    let empty = move || {
        room.line.with(|l| l.rows.is_empty())
            && room.outbox.with(Vec::is_empty)
            && room.parcels.with(Vec::is_empty)
    };
    let kind = room.chat.with_untracked(|c| c.kind);
    let greet = move |_| {
        room.send(app, t!("Hi! 👋").into(), None, None, Vec::new());
    };
    view! {
        <Show when=empty>
            <div class="beginning">
                {match kind {
                    ChatKind::Direct => view! {
                        <h2>{t!("Break the ice")}</h2>
                        <p>{t!("You two have not written to each other yet.")}</p>
                        <button type="button" class="btn" on:click=greet>{t!("Say hi")}</button>
                    }.into_any(),
                    ChatKind::Saved => view! {
                        <h2>{t!("Your own drawer")}</h2>
                        <p>{t!("Forward good messages here, send yourself files, write things down. All your devices can open it.")}</p>
                    }.into_any(),
                    ChatKind::Assistant => view! { <AssistantIntro room/> }.into_any(),
                    ChatKind::Group | ChatKind::Channel | ChatKind::Space => view! {
                        <h2>{t!("No messages yet")}</h2>
                        <p>{t!("Write a few words so everyone knows what this place is for.")}</p>
                    }.into_any(),
                }}
            </div>
        </Show>
    }
}

#[component]
fn AssistantIntro(room: Room) -> impl IntoView {
    let app = use_app();
    let starters = [
        t!("Help me write a message asking for tomorrow off"),
        t!("Explain it simply: what is compound interest?"),
        t!("Plan three cheap meals for two people"),
    ];
    view! {
        <Show when=move || app.has_ai()
            fallback=|| view! {
                <h2>{t!("Connect your AI to get started")}</h2>
                <p>{t!("Paste an API key for Claude, OpenAI, Gemini or your own server. It is encrypted and only you can use it.")}</p>
                <a class="btn primary" href=Route::Settings(Some(Tab::Ai)).href()>{t!("Connect an AI")}</a>
            }>
            <h2>{t!("Ask anything")}</h2>
            <p>{t!("This is where you talk to your AI in private.")}</p>
            <div class="starters">
                {starters.into_iter().map(|text| view! {
                    <button type="button" class="btn" on:click=move |_| room.send(app, text.into(), None, None, Vec::new())>
                        {text}
                    </button>
                }).collect_view()}
            </div>
        </Show>
    }
}

/// Whether I sent this message.
pub fn is_mine(message: &Message, me: UserId) -> bool {
    message.sender.as_ref().is_some_and(|s| s.id == me)
}
