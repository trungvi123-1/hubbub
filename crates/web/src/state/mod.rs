//! Everything the app knows, kept in step with the server over the realtime connection.

mod ai;
mod outbox;
mod parcels;
mod room;
mod spaces;
pub mod timeline;
mod widgets;

use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashMap, HashSet},
};

use futures_channel::mpsc::UnboundedSender;
use hubbub_protocol::{
    ApiErrorBody, ChatId, MessageId, Millis, UserId, Uuid,
    call::{Call, CallId},
    chat::{Chat, ChatKind, Message, ReplyPreview, Section},
    event::{ClientFrame, RunId, ServerFrame, SyncRequest, SyncResponse},
    file::FileInfo,
    plugin::PluginInfo,
    secret::SecretId,
    user::{Me, User},
};
use leptos::{prelude::*, task::spawn_local};

use self::timeline::Phase;
pub use self::{
    ai::{Answer, Run},
    outbox::Outgoing,
    parcels::Parcel,
    room::{Ask, Desk, Room, Whisper, set_reaction},
    spaces::Shelf,
    widgets::{Kept, Shared, Sketch, Trouble},
};
use crate::{
    api,
    calls::Talk,
    dom, motion, outside,
    prefs::{self, Look},
    route::Route,
    secret::Secret,
    socket,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Session {
    /// Asking the server whether we are signed in.
    Checking,
    SignedOut,
    SignedIn,
    /// The server could not be reached when the app opened.
    Unreachable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Online,
    Offline,
}

/// What lies on top right now. Only one thing at a time.
#[derive(Clone, PartialEq)]
pub enum Overlay {
    /// Ctrl+K. With `chat` it only searches in there.
    Search {
        chat: Option<ChatId>,
    },
    /// With `space`, it opens where a new space is made.
    NewChat {
        space: bool,
    },
    NewChannel {
        space: ChatId,
        section: Option<Uuid>,
    },
    /// Naming a heading in a space. Without one, it is new.
    Heading {
        space: ChatId,
        section: Option<Section>,
    },
    Forward(Box<Message>),
    Photos {
        files: Vec<FileInfo>,
        at: usize,
    },
    Person(Uuid),
    Install(Box<PluginInfo>),
    Readers(MessageId),
    Widget(Box<WidgetStart>),
    WidgetCode(MessageId),
}

/// Where a widget goes and what it starts with.
#[derive(Clone, PartialEq)]
pub struct WidgetStart {
    pub chat: ChatId,
    pub thread_root: Option<MessageId>,
    /// The message it is about.
    pub reply_to: Option<ReplyPreview>,
    /// The words of that message, to fill in what they list.
    pub text: String,
    /// The script of an earlier widget, to use it again.
    pub again: Option<String>,
}

/// What somebody has just been to Google for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromGoogle {
    /// They have no account yet.
    Joining,
    /// They want to connect it to their account.
    Connecting,
    /// They want to set their first password.
    Password,
}

#[derive(Clone, PartialEq)]
pub struct Toast {
    pub id: Uuid,
    pub text: String,
    pub bad: bool,
    pub action: Option<ToastAction>,
}

#[derive(Clone, PartialEq)]
pub enum ToastAction {
    /// Go to where an AI is connected.
    ConnectAi,
    /// Give the composer its old text back.
    Restore { chat: ChatId, text: String },
    /// Go to a message.
    Show { chat: ChatId, seq: i64 },
}

#[derive(Clone, Copy)]
pub struct App {
    owner: StoredValue<Owner>,
    /// Goes up with every sign-in and sign-out, so background work of an old session stops by itself.
    ticket: StoredValue<u32>,
    sender: StoredValue<Option<UnboundedSender<ClientFrame>>>,

    pub session: RwSignal<Session>,
    pub from_google: RwSignal<Option<FromGoogle>>,
    pub link: RwSignal<Link>,
    pub route: RwSignal<Route>,
    /// Where the address leads. The page follows a moment later, when the browser is ready to blend it in.
    heading: StoredValue<Option<Route>>,
    /// Someone is looking at the window.
    pub awake: RwSignal<bool>,
    /// The version of the app that the server has now, when this page is another one.
    pub newer: RwSignal<Option<String>>,
    pub look: RwSignal<Look>,
    /// The browser offers to install Hubbub.
    pub installable: RwSignal<bool>,
    pub me: RwSignal<Option<Me>>,
    pub rooms: RwSignal<HashMap<ChatId, Room>>,
    pub rooms_loaded: RwSignal<bool>,
    pub presence: RwSignal<HashMap<UserId, (bool, Option<Millis>)>>,
    /// The calls that are going on in my chats.
    pub calls: RwSignal<HashMap<ChatId, Call>>,
    /// The one this device is in.
    pub talk: RwSignal<Option<Talk>>,
    /// Calls that do not ring here any more.
    pub hushed: RwSignal<HashSet<CallId>>,
    /// They exist only on this device.
    pub secrets: RwSignal<BTreeMap<SecretId, Secret>>,
    pub runs: RwSignal<HashMap<RunId, ArcRwSignal<Run>>>,
    /// Public runs that are over, so late frames do not bring them back.
    ended: StoredValue<HashSet<RunId>>,
    /// Translations only I see, by message.
    pub translations: RwSignal<HashMap<MessageId, ArcRwSignal<Run>>>,
    pub plugins: RwSignal<Vec<PluginInfo>>,
    /// The widgets on the screen, each with how many places show it.
    widgets: StoredValue<HashMap<MessageId, (usize, Shared)>>,
    pub overlay: RwSignal<Option<Overlay>>,
    pub toasts: RwSignal<Vec<Toast>>,
    /// Every chat where somebody can write: pinned first, then the newest.
    pub everywhere: Memo<Vec<Room>>,
    /// The same without the channels of spaces. This is the chat list.
    pub order: Memo<Vec<Room>>,
    /// The oldest first, so that they keep their places.
    pub spaces: Memo<Vec<Room>>,
    /// The space whose channels the left column shows, or none for the chat list.
    pub place: RwSignal<Option<ChatId>>,
}

impl App {
    pub fn new() -> Self {
        let rooms = RwSignal::new(HashMap::<ChatId, Room>::new());
        let everywhere = Memo::new(move |_| {
            let mut list: Vec<(Room, bool, Millis)> = rooms.with(|rooms| {
                let seen = |room: &Room| room.chat.with(|c| (c.kind != ChatKind::Space, c.pinned, c.last_at()));
                rooms.values().map(|r| (*r, seen(r))).filter(|(_, s)| s.0).map(|(r, s)| (r, s.1, s.2)).collect()
            });
            list.sort_by_key(|(room, pinned, at)| (Reverse(*pinned), Reverse(*at), room.id));
            list.into_iter().map(|(room, ..)| room).collect::<Vec<_>>()
        });
        let order = Memo::new(move |_| {
            everywhere.get().into_iter().filter(|r| r.chat.with(|c| c.space.is_none())).collect()
        });
        let spaces = Memo::new(move |_| {
            let mut list: Vec<Room> = rooms.with(|rooms| {
                rooms.values().filter(|r| r.chat.with(|c| c.kind == ChatKind::Space)).copied().collect()
            });
            list.sort_by_key(|room| (room.chat.with(|c| c.created_at), room.id));
            list
        });
        let app = Self {
            owner: StoredValue::new(Owner::current().expect("the app is created inside the view tree")),
            ticket: StoredValue::new(0),
            sender: StoredValue::new(None),
            session: RwSignal::new(Session::Checking),
            from_google: RwSignal::new(None),
            link: RwSignal::new(Link::Connecting),
            route: RwSignal::new(Route::Home),
            heading: StoredValue::new(None),
            awake: RwSignal::new(true),
            newer: RwSignal::new(None),
            look: RwSignal::new(Look::load()),
            installable: RwSignal::new(false),
            me: RwSignal::new(None),
            rooms,
            rooms_loaded: RwSignal::new(false),
            presence: RwSignal::new(HashMap::new()),
            calls: RwSignal::new(HashMap::new()),
            talk: RwSignal::new(None),
            hushed: RwSignal::new(HashSet::new()),
            secrets: RwSignal::new(BTreeMap::new()),
            runs: RwSignal::new(HashMap::new()),
            ended: StoredValue::new(HashSet::new()),
            translations: RwSignal::new(HashMap::new()),
            plugins: RwSignal::new(Vec::new()),
            widgets: StoredValue::new(HashMap::new()),
            overlay: RwSignal::new(None),
            toasts: RwSignal::new(Vec::new()),
            everywhere,
            order,
            spaces,
            place: RwSignal::new(None),
        };
        app.start();
        app
    }

    fn start(self) {
        self.show(address(), false);
        self.back_from_google();
        dom::listen::<web_sys::Event>(&window(), "popstate", move |event| {
            // On an iPhone, the page has already moved along with the finger.
            let moved = js_sys::Reflect::get(&event, &"hasUAVisualTransition".into());
            self.show(address(), !moved.is_ok_and(|moved| moved.is_truthy()));
        });
        dom::listen::<web_sys::MouseEvent>(&document(), "click", move |event| self.follow_link(&event));

        let look = move || {
            let awake = document().visibility_state() == web_sys::VisibilityState::Visible
                && document().has_focus().unwrap_or(true);
            if self.awake.get_untracked() != awake {
                self.awake.set(awake);
            }
        };
        for name in ["focus", "blur"] {
            dom::listen::<web_sys::Event>(&window(), name, move |_| look());
        }
        dom::listen::<web_sys::Event>(&document(), "visibilitychange", move |_| look());
        // Widgets have to follow when the device switches between light and dark.
        if let Ok(Some(dark)) = window().match_media("(prefers-color-scheme: dark)") {
            dom::listen::<web_sys::Event>(&dark, "change", move |_| self.look.update(|_| {}));
        }

        api::on_signed_out(move || {
            if self.session.get_untracked() == Session::SignedIn {
                self.leave();
            }
        });
        self.check_session();
        outside::start(self);
        self.watch_secrets();
        self.follow_place();

        // The number of unread messages shows in the browser tab's title, and on the icon of the installed app.
        Effect::new(move |_| {
            let unread = self.unread_total();
            outside::count(unread);
            let title = if unread == 0 { "Hubbub".to_owned() } else { format!("({unread}) Hubbub") };
            document().set_title(&title);
        });
    }

    // ---- Signing in and out ----

    pub fn check_session(self) {
        self.session.set(Session::Checking);
        spawn_local(async move {
            match api::get::<Me>("/me").await {
                Ok(me) => self.enter(me),
                Err(error) if error.code == api::OFFLINE => self.session.set(Session::Unreachable),
                Err(_) => self.session.set(Session::SignedOut),
            }
        });
    }

    /// The server says in the address how it went there.
    fn back_from_google(self) {
        let from = match dom::query("google").as_deref() {
            None => return,
            // Stays in the address for now, so that reloading the page leads back to the same place.
            Some("new") => return self.from_google.set(Some(FromGoogle::Joining)),
            Some("connect") => Ok(FromGoogle::Connecting),
            Some("password") => Ok(FromGoogle::Password),
            Some("closed") => Err(t!("This server does not accept new accounts")),
            Some("expired") => Err(t!("That took too long. Go to Google once more")),
            Some(_) => Err(t!("That did not work with Google. Try again in a moment")),
        };
        dom::forget_query("google");
        match from {
            Ok(from) => self.from_google.set(Some(from)),
            Err(text) => self.toast(text.into(), true, None),
        }
    }

    pub fn enter(self, me: Me) {
        dom::forget_query("google");
        self.ticket.update_value(|t| *t += 1);
        let ticket = self.ticket.get_value();
        self.me.set(Some(me));
        self.session.set(Session::SignedIn);
        self.load_secrets();
        spawn_local(socket::run(self, ticket));
        if prefs::alerts() {
            spawn_local(async {
                let _ = outside::listen().await;
            });
        }
    }

    pub fn log_out(self) {
        spawn_local(async move {
            match api::act("POST", "/auth/logout").await {
                Ok(()) => self.leave(),
                Err(error) => self.complain(&error),
            }
        });
    }

    /// Lets me sign in with the Google account I have just shown.
    pub async fn connect_google(self) {
        match api::act("POST", "/me/google").await {
            Ok(()) => self.say(t!("Connected. From now on you can sign in with Google")),
            Err(error) => self.complain(&error),
        }
    }

    /// Clears everything of the old account from memory and from the device.
    fn leave(self) {
        if let Some(talk) = self.talk.get_untracked() {
            talk.hang_up();
        }
        self.calls.set(HashMap::new());
        self.secrets.set(BTreeMap::new());
        self.ticket.update_value(|t| *t += 1);
        self.sender.set_value(None);
        self.session.set(Session::SignedOut);
        self.overlay.set(None);
        self.me.set(None);
        self.rooms.set(HashMap::new());
        self.rooms_loaded.set(false);
        self.presence.set(HashMap::new());
        self.runs.set(HashMap::new());
        self.translations.set(HashMap::new());
        self.plugins.set(Vec::new());
        if prefs::alerts() {
            spawn_local(outside::forget());
        }
        dom::forget_account();
        if !matches!(self.route.get_untracked(), Route::Invite(_)) {
            self.go(Route::Home);
        }
    }

    pub fn is_current(self, ticket: u32) -> bool {
        self.ticket.get_value() == ticket
    }

    // ---- Addresses ----

    /// Puts a page on the screen, with the movement that goes with it.
    fn show(self, route: Route, moves: bool) {
        self.heading.set_value(Some(route.clone()));
        let change = self.route.with_untracked(|now| now.change_to(&route, dom::is_narrow()));
        let show = move || {
            // Somebody in a hurry may be on the way to yet another page.
            if self.heading.with_value(|heading| heading.as_ref() == Some(&route)) {
                self.route.set(route);
            }
        };
        match change.filter(|_| moves && self.session.get_untracked() == Session::SignedIn) {
            Some(change) => motion::blend(change, show),
            None => show(),
        }
    }

    pub fn go(self, route: Route) {
        self.overlay.set(None);
        if self.heading.with_value(|heading| heading.as_ref() == Some(&route)) {
            // Pressing the same message again still has to jump to it.
            self.route.update(|_| {});
            return;
        }
        let href = route.href();
        let _ = window().history().and_then(|h| h.push_state_with_url(&"".into(), "", Some(&href)));
        self.show(route, true);
    }

    /// Changes the address without adding a step to the back button.
    pub fn replace(self, route: Route) {
        let href = route.href();
        let _ = window().history().and_then(|h| h.replace_state_with_url(&"".into(), "", Some(&href)));
        self.show(route, false);
    }

    /// Links in the app are ordinary `<a>` elements, so opening them in a new tab works too.
    fn follow_link(self, event: &web_sys::MouseEvent) {
        use wasm_bindgen::JsCast;
        if event.default_prevented()
            || event.button() != 0
            || event.meta_key()
            || event.ctrl_key()
            || event.shift_key()
        {
            return;
        }
        let Some(target) = event.target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else { return };
        let Some(link) = target.closest("a[href]").ok().flatten() else { return };
        if link.has_attribute("target") || link.has_attribute("download") {
            return;
        }
        let href = link.get_attribute("href").unwrap_or_default();
        if !href.starts_with('/') || href.starts_with("/api/") {
            return;
        }
        event.prevent_default();
        self.go_to(&href);
    }

    /// Opens an address inside the app, such as `/c/…?message=5`.
    pub fn go_to(self, address: &str) {
        let (path, query) = address.split_once('?').unwrap_or((address, ""));
        self.go(Route::parse(path, query));
    }

    // ---- Looking things up ----

    /// Creates signals that live as long as the app, even when called from a small corner of the view.
    pub fn rooted<T>(self, f: impl FnOnce() -> T) -> T {
        self.owner.with_value(|owner| owner.with(f))
    }

    /// Not tracked, like [`Self::is_me`]: nobody turns into someone else while a screen is open.
    pub fn my_id(self) -> UserId {
        self.me.with_untracked(|m| m.as_ref().map_or(Uuid::nil(), |m| m.user.id))
    }

    pub fn is_me(self, id: UserId) -> bool {
        self.me.with_untracked(|m| m.as_ref().is_some_and(|m| m.user.id == id))
    }

    pub fn has_ai(self) -> bool {
        self.me.with(|m| m.as_ref().is_some_and(|m| m.has_ai))
    }

    pub fn room(self, id: ChatId) -> Option<Room> {
        self.rooms.with(|r| r.get(&id).copied())
    }

    pub fn room_now(self, id: ChatId) -> Option<Room> {
        self.rooms.with_untracked(|r| r.get(&id).copied())
    }

    pub fn unread_total(self) -> i64 {
        self.everywhere
            .get()
            .iter()
            .map(|room| self.news_in(*room))
            .chain(self.secrets.with(|all| all.values().map(|s| s.news() as i64).collect::<Vec<_>>()))
            .sum()
    }

    pub fn presence_of(self, user: &User) -> (bool, Option<Millis>) {
        self.presence.with(|p| p.get(&user.id).copied()).unwrap_or((user.online, user.last_seen))
    }

    pub fn is_online(self, id: UserId, known: bool) -> bool {
        self.presence.with(|p| p.get(&id).map_or(known, |(online, _)| *online))
    }

    // ---- Small notices ----

    pub fn say(self, text: impl Into<String>) {
        self.toast(text.into(), false, None);
    }

    pub fn complain(self, error: &ApiErrorBody) {
        match error.code.as_str() {
            // Already back at the sign-in screen, no need to say more.
            "unauthorized" if self.session.get_untracked() != Session::SignedIn => {}
            "no_ai" => self.toast(error.message.clone(), true, Some(ToastAction::ConnectAi)),
            _ => self.toast(error.message.clone(), true, None),
        }
    }

    pub fn toast(self, text: String, bad: bool, action: Option<ToastAction>) {
        let toast = Toast { id: Uuid::new_v4(), text, bad, action };
        let id = toast.id;
        self.toasts.update(|list| {
            list.retain(|t| t.text != toast.text);
            list.push(toast);
            if list.len() > 3 {
                list.remove(0);
            }
        });
        dom::later(if bad { 8_000 } else { 5_000 }, move || self.dismiss(id));
    }

    pub fn dismiss(self, id: Uuid) {
        if let Some(toast) = dom::element(&format!("toast-{id}")) {
            motion::fade_away(&toast, "translateY(8px)");
        }
        self.toasts.update(|list| list.retain(|t| t.id != id));
    }

    // ---- Realtime ----

    pub fn set_sender(self, sender: Option<UnboundedSender<ClientFrame>>) {
        self.sender.set_value(sender);
    }

    pub fn send_frame(self, frame: ClientFrame) {
        self.sender.with_value(|sender| {
            if let Some(sender) = sender {
                let _ = sender.unbounded_send(frame);
            }
        });
    }

    pub fn receive(self, frame: ServerFrame) {
        match frame {
            ServerFrame::Ready { app, .. } => {
                let mine = dom::version();
                self.newer.set(Some(app).filter(|app| !app.is_empty() && !mine.is_empty() && *app != mine));
                self.link.set(Link::Online);
                self.drop_stale_runs();
                spawn_local(self.refresh());
                spawn_local(self.load_calls());
                spawn_local(self.sync_secrets());
                self.load_plugins();
                self.reload_widgets();
            }
            ServerFrame::Event { chat_id, event, data } => match self.room_now(chat_id) {
                Some(room) => room.on_event(self, event, *data),
                None => self.refetch(chat_id),
            },
            ServerFrame::Read { chat_id, user_id, seq } => {
                if let Some(room) = self.room_now(chat_id) {
                    room.on_read(self, user_id, seq);
                }
            }
            ServerFrame::Typing { chat_id, thread_root, user } => {
                if let Some(room) = self.room_now(chat_id) {
                    room.on_typing(user, thread_root);
                }
            }
            ServerFrame::Presence { user_id, online, last_seen } => {
                self.presence.update(|p| {
                    p.insert(user_id, (online, last_seen));
                });
            }
            ServerFrame::ChatChanged { chat_id } => self.refetch(chat_id),
            ServerFrame::ChatGone { chat_id } => self.forget_room(chat_id),
            ServerFrame::Ai(frame) => self.on_ai(frame),
            ServerFrame::WidgetChanged { message_id, change, .. } => self.on_widget_change(message_id, change),
            ServerFrame::ActivityChanged { unread } => self.me.update(|me| {
                if let Some(me) = me {
                    me.unread_activity = unread.max(0) as u32;
                }
            }),
            ServerFrame::Call { chat_id, call } => self.on_call(chat_id, call.map(|call| *call)),
            ServerFrame::Signal { call, from, to, signal } => self.on_signal(call, from, to, signal),
            ServerFrame::SecretChanged => spawn_local(self.sync_secrets()),
            ServerFrame::LaterChanged { chat_id, reminder } => {
                if let Some(room) = self.room_now(chat_id) {
                    room.load_later();
                    if let Some(message) = reminder {
                        room.remind(self, &message);
                    }
                }
            }
            ServerFrame::PluginsChanged => self.load_plugins(),
            ServerFrame::SignedOut => self.leave(),
            ServerFrame::Pong => {}
        }
    }

    /// Fetches the chat list again, and whatever was missed while the connection was down.
    async fn refresh(self) {
        let chats: Vec<Chat> = match api::get("/chats?spaces=true").await {
            Ok(chats) => chats,
            Err(error) => return self.complain(&error),
        };
        if let Ok(me) = api::get::<Me>("/me").await {
            self.me.set(Some(me));
        }
        let alive: HashSet<ChatId> = chats.iter().map(|c| c.id).collect();
        let mut request = SyncRequest::default();
        for chat in chats {
            let id = chat.id;
            if let Some(have) = self.absorb(chat) {
                request.have.insert(id, have);
            }
        }
        self.rooms.update(|rooms| rooms.retain(|id, _| alive.contains(id)));
        self.rooms_loaded.set(true);
        if !request.have.is_empty() {
            self.sync(request).await;
        }
        for room in self.everywhere.get_untracked() {
            room.pump(self);
        }
    }

    /// Takes in the newest state of a chat. Returns the last event this device has when some are missing.
    pub(super) fn absorb(self, chat: Chat) -> Option<i64> {
        let id = chat.id;
        let Some(room) = self.room_now(id) else {
            let room = self.rooted(|| {
                let room = Room::new(chat);
                room.keep_outbox();
                room
            });
            self.rooms.update(|rooms| {
                rooms.insert(id, room);
            });
            return None;
        };
        room.absorb(chat)
    }

    pub(super) async fn sync(self, request: SyncRequest) {
        let ids: Vec<ChatId> = request.have.keys().copied().collect();
        match api::post::<SyncResponse>("/sync", &request).await {
            Ok(response) => {
                for missed in response.missed {
                    if let Some(room) = self.room_now(missed.chat_id) {
                        room.apply_missed(self, missed.event, missed.data);
                    }
                }
                for id in response.reload {
                    if let Some(room) = self.room_now(id) {
                        room.reset();
                        self.refetch(id);
                    }
                }
            }
            Err(error) => leptos::logging::warn!("cannot catch up: {}", error.message),
        }
        for id in ids {
            if let Some(room) = self.room_now(id) {
                room.after_sync(self);
            }
        }
    }

    pub fn refetch(self, id: ChatId) {
        spawn_local(async move {
            if self.room_now(id).is_some_and(|room| room.chat.with_untracked(|c| c.kind == ChatKind::Space)) {
                return self.fetch_space(id).await;
            }
            match api::get::<Chat>(&format!("/chats/{id}")).await {
                // One that is new here brings its channels.
                Ok(chat) if chat.kind == ChatKind::Space => self.fetch_space(id).await,
                Ok(chat) => {
                    if let Some(have) = self.absorb(chat) {
                        self.sync(SyncRequest { have: HashMap::from([(id, have)]) }).await;
                    }
                }
                Err(error) if matches!(error.code.as_str(), "not_found" | "forbidden") => self.forget_room(id),
                Err(_) => {}
            }
        });
    }

    fn forget_room(self, id: ChatId) {
        let around = self.room_now(id).and_then(|r| r.chat.with_untracked(|c| c.space.map(|s| s.id)));
        // A space takes its channels along.
        let gone: Vec<ChatId> = self.rooms.with_untracked(|rooms| {
            let inside =
                |room: &&Room| room.id == id || room.chat.with_untracked(|c| c.space.is_some_and(|s| s.id == id));
            rooms.values().filter(inside).map(|room| room.id).collect()
        });
        for id in &gone {
            self.on_call(*id, None);
        }
        self.rooms.update(|rooms| rooms.retain(|id, _| !gone.contains(id)));
        let here = self.route.with_untracked(|r| match r {
            Route::Space(space) | Route::SpaceInfo(space) => *space == id,
            other => other.chat_id().is_some_and(|chat| gone.contains(&chat)),
        });
        if here {
            self.replace(around.map_or(Route::Home, Route::Space));
        }
    }

    /// Adds a chat that was just created or joined, and opens it.
    pub fn open(self, chat: Chat) {
        let id = chat.id;
        if chat.kind == ChatKind::Space {
            spawn_local(async move {
                self.fetch_space(id).await;
                self.enter_space(id);
            });
            return;
        }
        self.absorb(chat);
        self.go(Route::chat(id));
    }

    pub fn open_direct(self, user: UserId) {
        spawn_local(async move {
            match api::post::<Chat>(&format!("/chats/direct/{user}"), &()).await {
                Ok(chat) => self.open(chat),
                Err(error) => self.complain(&error),
            }
        });
    }

    pub fn load_plugins(self) {
        spawn_local(async move {
            if let Ok(plugins) = api::get("/plugins").await {
                self.plugins.set(plugins);
            }
        });
    }

    pub fn reload_me(self) {
        spawn_local(async move {
            if let Ok(me) = api::get::<Me>("/me").await {
                self.me.set(Some(me));
            }
        });
    }

    /// This chat is open and someone really is looking at it.
    fn is_watching(self, id: ChatId) -> bool {
        self.awake.get_untracked() && self.route.with_untracked(|r| r.chat_id()) == Some(id)
    }

    /// Loads a page of messages around the place to look at.
    pub fn load_messages(self, room: Room, around: Option<i64>) {
        if room.line.with_untracked(|l| l.phase == Phase::Loading) {
            return;
        }
        spawn_local(room.load(self, around));
    }
}

/// What the address bar says.
fn address() -> Route {
    let location = window().location();
    Route::parse(&location.pathname().unwrap_or_default(), &location.search().unwrap_or_default())
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

pub fn use_app() -> App {
    expect_context::<App>()
}
