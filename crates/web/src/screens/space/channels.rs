//! The left column while a space is open: its channels.

use hubbub_protocol::{
    ChatId, Uuid,
    chat::{Role, Section, UpdateMembership},
};
use leptos::{html, prelude::*};
use wasm_bindgen::JsCast;
use web_sys::{DragEvent, HtmlElement};

use super::strip::SpaceMenu;
use crate::{
    dom,
    motion::{self, Glide},
    route::{Route, Side},
    screens::{
        call::CallItems,
        chat_list::{settle, short_count},
        info::DeleteChat,
    },
    state::{App, Overlay, Room, Shelf, use_app},
    ui::{Avatar, Face, Glyph, Hold, Icon, IconButton, MenuItem, Popover, Size, Skeleton, Spot, sign_of},
};

#[component]
pub fn ChannelList(id: ChatId) -> impl IntoView {
    let app = use_app();
    let space = Memo::new(move |_| app.room(id));
    view! {
        <div class="rail-list">
            {move || match space.get() {
                Some(space) => view! { <Channels space/> }.into_any(),
                None => view! { <div class="rooms"><Skeleton rows=6/></div> }.into_any(),
            }}
        </div>
    }
}

/// What an admin holds with the mouse, and where it would land.
#[derive(Clone, Copy)]
struct Drag {
    held: RwSignal<Option<ChatId>>,
    over: RwSignal<Option<Landing>>,
}

/// Lets everything below glide after a heading was opened or closed.
#[derive(Clone, Copy)]
struct Moved(StoredValue<Box<dyn Fn()>, LocalStorage>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Landing {
    Before(ChatId),
    After(ChatId),
    /// The first place below a heading.
    Under(Option<Uuid>),
}

#[component]
fn Channels(space: Room) -> impl IntoView {
    let app = use_app();
    let id = space.id;
    let menu = RwSignal::new(None::<Spot>);
    let manager = Memo::new(move |_| space.chat.with(|c| c.role.can_manage()));
    let shelves = Memo::new(move |_| app.shelves(space));
    provide_context(Drag { held: RwSignal::new(None), over: RwSignal::new(None) });
    let list = NodeRef::<html::Div>::new();
    let glide = Glide::new();
    provide_context(Moved(StoredValue::new_local(Box::new(move || glide.over(list, ".channel, .shelf-head")))));
    Effect::new(move |_| {
        shelves.track();
        glide.over(list, ".channel, .shelf-head");
    });
    motion::follow(list, ".channel[aria-current]", move || app.route.track());
    view! {
        <header class="rail-head">
            <button type="button" class="space-name" title=t!("Space options") on:click=move |e| menu.set(Spot::of(&e))>
                <strong>{move || space.chat.with(|c| c.title.clone())}</strong>
                <Glyph icon=Icon::Down/>
            </button>
            <Show when=move || manager.get()>
                <IconButton icon=Icon::Plus label=t!("New channel")
                    on_click=move |_| app.overlay.set(Some(Overlay::NewChannel { space: id, section: None }))/>
            </Show>
        </header>
        <SpaceMenu space open=menu/>
        <button type="button" class="rail-search" on:click=move |_| app.overlay.set(Some(Overlay::Search { chat: None }))>
            <Glyph icon=Icon::Search/>
            <span>{t!("Search people and messages")}</span>
            <kbd>"Ctrl K"</kbd>
        </button>
        <div class="rooms channels" node_ref=list>
            <For each=move || shelves.get() key=|shelf| shelf.section.as_ref().map(|s| (s.id, s.title.clone())) let:shelf>
                <ShelfView space shelves section=shelf.section manager/>
            </For>
        </div>
    }
}

/// A heading and the channels below it.
#[component]
fn ShelfView(
    space: Room,
    shelves: Memo<Vec<Shelf>>,
    section: Option<Section>,
    manager: Memo<bool>,
) -> impl IntoView {
    let app = use_app();
    let (drag, moved): (Drag, Moved) = (expect_context(), expect_context());
    let id = section.as_ref().map(|s| s.id);
    let key = id.map(|id| format!("closed.{id}"));
    let closed = RwSignal::new(key.as_deref().is_some_and(|key| dom::recall(key).is_some()));
    let toggle = move |_| {
        let Some(key) = &key else { return };
        closed.update(|c| *c = !*c);
        moved.0.with_value(|moved| moved());
        if closed.get_untracked() { dom::remember(key, "yes") } else { dom::forget(key) }
    };
    let rooms = Memo::new(move |_| {
        let mine = |shelf: &&Shelf| shelf.section.as_ref().map(|s| s.id) == id;
        let mut rooms = shelves.with(|all| all.iter().find(mine).map(|s| s.rooms.clone()).unwrap_or_default());
        // What is new stays in sight, and so does the open one.
        let open = app.route.with(Route::chat_id);
        rooms.retain(|r| !closed.get() || app.news_in(*r) > 0 || open == Some(r.id));
        rooms
    });
    let menu = RwSignal::new(None::<Spot>);
    let named = section.clone();
    let heading = section.map(|section| {
        let title = section.title.clone();
        view! {
            <header class="shelf-head" class:landing=move || drag.over.get() == Some(Landing::Under(id))
                on:dragover=move |e: DragEvent| if drag.held.with_untracked(Option::is_some) {
                    e.prevent_default();
                    drag.over.set(Some(Landing::Under(id)));
                }
                on:drop=move |e: DragEvent| { e.prevent_default(); land(app, space, drag) }>
                <button type="button" class="shelf-name" aria-expanded=move || (!closed.get()).to_string() on:click=toggle.clone()>
                    <Glyph icon=Icon::Down/><span>{title}</span>
                </button>
                <Show when=move || manager.get()>
                    <IconButton icon=Icon::More label=t!("Heading options") on_click=move |e| menu.set(Spot::of(&e))/>
                    <IconButton icon=Icon::Plus label=t!("New channel here")
                        on_click=move |_| app.overlay.set(Some(Overlay::NewChannel { space: space.id, section: id }))/>
                </Show>
            </header>
        }
    });
    view! {
        <section class="shelf">
            {heading}
            <For each=move || rooms.get() key=|room| room.id let:room><ChannelRow space room manager/></For>
        </section>
        <Popover open=menu label=t!("Heading options")>
            {
                let named = named.clone();
                move || {
                    let named = named.clone();
                    let at = shelves.with(|all| all.iter().position(|s| s.section.as_ref().map(|s| s.id) == id));
                    let (at, last) = (at.unwrap_or(0), shelves.with(Vec::len) - 1);
                    view! {
                        <MenuItem icon=Icon::Edit label=t!("Rename") on_pick=move || {
                            app.overlay.set(Some(Overlay::Heading { space: space.id, section: named.clone() }));
                        }/>
                        {(at > 1).then(|| view! {
                            <MenuItem icon=Icon::Up label=t!("Move up") on_pick=move || swap(app, space, at, at - 1)/>
                        })}
                        {(at < last).then(|| view! {
                            <MenuItem icon=Icon::Down label=t!("Move down") on_pick=move || swap(app, space, at, at + 1)/>
                        })}
                        <MenuItem icon=Icon::Trash label=t!("Remove heading") hint=t!("Its channels stay") danger=true
                            on_pick=move || remove_heading(app, space, at)/>
                    }
                }
            }
        </Popover>
    }
}

fn swap(app: App, space: Room, a: usize, b: usize) {
    let mut shelves = untrack(|| app.shelves(space));
    if a.max(b) < shelves.len() {
        shelves.swap(a, b);
        app.arrange(space, shelves);
    }
}

fn remove_heading(app: App, space: Room, at: usize) {
    let mut shelves = untrack(|| app.shelves(space));
    if at > 0 && at < shelves.len() {
        let gone = shelves.remove(at);
        shelves[at - 1].rooms.extend(gone.rooms);
        app.arrange(space, shelves);
    }
}

/// Lets go of what is held.
fn land(app: App, space: Room, drag: Drag) {
    let (Some(held), Some(landing)) = (drag.held.get_untracked(), drag.over.get_untracked()) else { return };
    drag.held.set(None);
    drag.over.set(None);
    if matches!(landing, Landing::Before(id) | Landing::After(id) if id == held) {
        return;
    }
    let mut shelves = untrack(|| app.shelves(space));
    let Some(room) = take(&mut shelves, held) else { return };
    let (shelf, at) = match landing {
        Landing::Under(section) => {
            (shelves.iter().position(|s| s.section.as_ref().map(|s| s.id) == section), Some(0))
        }
        Landing::Before(id) | Landing::After(id) => {
            let shelf = shelves.iter().position(|s| s.rooms.iter().any(|r| r.id == id));
            let at = shelf.and_then(|s| shelves[s].rooms.iter().position(|r| r.id == id));
            (shelf, at.map(|at| if matches!(landing, Landing::After(_)) { at + 1 } else { at }))
        }
    };
    if let (Some(shelf), Some(at)) = (shelf, at) {
        shelves[shelf].rooms.insert(at, room);
        app.arrange(space, shelves);
    }
}

fn take(shelves: &mut [Shelf], id: ChatId) -> Option<Room> {
    shelves.iter_mut().find_map(|s| s.rooms.iter().position(|r| r.id == id).map(|at| s.rooms.remove(at)))
}

/// Puts a channel at the end of what stands below a heading.
pub fn put_under(app: App, space: Room, id: ChatId, section: Option<Uuid>) {
    let mut shelves = untrack(|| app.shelves(space));
    let Some(room) = take(&mut shelves, id) else { return };
    let at = shelves.iter().position(|s| s.section.as_ref().map(|s| s.id) == section).unwrap_or(0);
    shelves[at].rooms.push(room);
    app.arrange(space, shelves);
}

/// One place up or down, across headings too.
fn nudge(app: App, space: Room, id: ChatId, down: bool) {
    let mut shelves = untrack(|| app.shelves(space));
    let spot = shelves
        .iter()
        .enumerate()
        .find_map(|(s, shelf)| shelf.rooms.iter().position(|r| r.id == id).map(|at| (s, at, shelf.rooms.len())));
    let Some((shelf, at, count)) = spot else { return };
    match (down, at) {
        (false, 1..) => shelves[shelf].rooms.swap(at, at - 1),
        (true, _) if at + 1 < count => shelves[shelf].rooms.swap(at, at + 1),
        _ => {
            let next = if down { shelf + 1 } else { shelf.wrapping_sub(1) };
            if next >= shelves.len() {
                return;
            }
            let room = shelves[shelf].rooms.remove(at);
            let to = if down { 0 } else { shelves[next].rooms.len() };
            shelves[next].rooms.insert(to, room);
        }
    }
    app.arrange(space, shelves);
}

#[component]
fn ChannelRow(space: Room, room: Room, manager: Memo<bool>) -> impl IntoView {
    let app = use_app();
    let drag: Drag = expect_context();
    let id = room.id;
    let menu = RwSignal::new(None::<Spot>);
    let hold = Hold::new(menu);
    let sign = Memo::new(move |_| room.chat.with(sign_of));
    let muted = Memo::new(move |_| room.chat.with(|c| c.muted));
    let drafted =
        move || app.route.with(Route::chat_id) != Some(id) && room.desk.text.with(|t| !t.trim().is_empty());
    let mentions = move || room.chat.with(|c| c.mentions);
    let unread = move || app.news_in(room);
    let talking = Memo::new(move |_| {
        app.calls.with(|calls| {
            calls.get(&id).map(|c| c.seats.iter().map(|s| s.user.clone()).collect::<Vec<_>>()).unwrap_or_default()
        })
    });
    let over = move |event: DragEvent| {
        if drag.held.with_untracked(Option::is_none) {
            return;
        }
        event.prevent_default();
        let Some(row) = event.current_target().and_then(|t| t.dyn_into::<HtmlElement>().ok()) else { return };
        let area = row.get_bounding_client_rect();
        let below = f64::from(event.client_y()) > area.top() + area.height() / 2.0;
        let landing = if below { Landing::After(id) } else { Landing::Before(id) };
        if drag.over.get_untracked() != Some(landing) {
            drag.over.set(Some(landing));
        }
    };
    view! {
        <a class="channel" href=Route::chat(id).href() class:fresh=move || (unread() > 0)
            class:before=move || drag.over.get() == Some(Landing::Before(id))
            class:after=move || drag.over.get() == Some(Landing::After(id))
            aria-current=move || (app.route.with(Route::chat_id) == Some(id)).then_some("page")
            draggable=move || manager.get().to_string()
            on:dragstart=move |e: DragEvent| {
                if let Some(data) = e.data_transfer() {
                    // Without anything inside, some browsers do not start at all.
                    let _ = data.set_data("text/plain", &room.chat.with_untracked(|c| c.title.clone()));
                    data.set_effect_allowed("move");
                }
                drag.held.set(manager.get_untracked().then_some(id));
            }
            on:dragover=over
            on:drop=move |e: DragEvent| { e.prevent_default(); land(app, space, drag) }
            on:dragend=move |_| { drag.held.set(None); drag.over.set(None) }
            on:pointerdown=move |e| hold.begin(&e)
            on:pointermove=move |e| hold.moved(&e)
            on:pointerup=move |_| hold.cancel()
            on:pointercancel=move |_| hold.cancel()
            on:contextmenu=move |e| {
                e.prevent_default();
                menu.set(Some(Spot::at(&e)));
            }>
            {move || view! { <Glyph icon=sign.get()/> }}
            <span class="channel-name">{move || room.chat.with(|c| c.title.clone())}</span>
            <Show when=drafted><span class="muted" title=t!("Draft")><Glyph icon=Icon::Edit/></span></Show>
            <Show when=move || muted.get()><span class="muted" title=t!("Muted")><Glyph icon=Icon::Muted/></span></Show>
            <Show when=move || (mentions() > 0)>
                <span class="badge" title=t!("Someone mentioned you")>{move || format!("@{}", short_count(mentions()))}</span>
            </Show>
            <Show when=move || (mentions() == 0 && unread() > 0)>
                <span class="badge quiet">{move || short_count(unread())}</span>
            </Show>
        </a>
        <Show when=move || talking.with(|t| !t.is_empty())>
            <a class="channel-call" href=Route::chat(id).href() title=t!("In a call")>
                <Glyph icon=Icon::Phone/>
                {move || talking.get().iter().map(|user| view! { <Avatar face=Face::from(user) size=Size::Small/> }).collect_view()}
            </a>
        </Show>
        <ChannelMenu space room open=menu/>
    }
}

/// What can be done with a channel, from the list and from its top bar.
#[component]
pub fn ChannelMenu(space: Room, room: Room, open: RwSignal<Option<Spot>>) -> impl IntoView {
    let app = use_app();
    let deleting = RwSignal::new(false);
    view! {
        <Popover open label=t!("Channel options")>
            {move || {
                let (muted, role, unread) = room.chat.with(|c| (c.muted, c.role, c.unread > 0));
                view! {
                    <div class="narrow-only">
                        <CallItems room/>
                        <MenuItem icon=Icon::Search label=t!("Search in this chat")
                            on_pick=move || app.overlay.set(Some(Overlay::Search { chat: Some(room.id) }))/>
                    </div>
                    {unread.then(|| view! {
                        <MenuItem icon=Icon::Check label=t!("Mark as read") on_pick=move || {
                            room.read_up_to(app, room.chat.with_untracked(|c| c.last_seq));
                        }/>
                    })}
                    <MenuItem icon=if muted { Icon::Bell } else { Icon::Muted } label=if muted { t!("Unmute") } else { t!("Mute") }
                        on_pick=move || settle(app, room, UpdateMembership { muted: Some(!muted), ..Default::default() })/>
                    <MenuItem icon=Icon::Info label=t!("View details") on_pick=move || app.go(Route::side(room.id, Side::Info))/>
                    {(role != Role::Member).then(|| view! {
                        <MenuItem icon=Icon::Up label=t!("Move up") on_pick=move || nudge(app, space, room.id, false)/>
                        <MenuItem icon=Icon::Down label=t!("Move down") on_pick=move || nudge(app, space, room.id, true)/>
                        <MenuItem icon=Icon::Trash label=t!("Delete channel") danger=true on_pick=move || deleting.set(true)/>
                    })}
                }
            }}
        </Popover>
        <Show when=move || deleting.get()><DeleteChat room action=t!("Delete channel") asking=deleting/></Show>
    }
}
