//! One chat: its messages, thread, who is typing, and how changes from the server are applied.

use std::collections::HashMap;

use hubbub_protocol::{
    ChatId, MessageId, Millis, UserId, Uuid,
    bot::BotCommand,
    chat::{
        Chat, Later, MarkRead, Member, Message, MessageKind, MessagePage, MessagePreview, Reaction, ReplyPreview,
        SendLater, SendMessage, ThreadPage, Via,
    },
    event::ChatEvent,
    limits,
    text::{ellipsize, mentions},
    user::UserBrief,
};
use leptos::{prelude::*, task::spawn_local};

use super::{
    App, Outgoing, Parcel, Run, Sketch, ToastAction, outbox,
    timeline::{Phase, Timeline},
    widgets,
};
use crate::{api, dom, outside, prefs, time, upload::Upload};

const TYPING_FOR: i64 = 6_000;
const PAGE: usize = 60;

#[derive(Clone, PartialEq)]
pub struct Typist {
    pub user: UserBrief,
    pub thread_root: Option<MessageId>,
    until: Millis,
}

/// Something a plugin tells only me.
#[derive(Clone, PartialEq)]
pub struct Whisper {
    pub id: Uuid,
    pub from: String,
    pub icon: String,
    pub text: String,
    pub thread_root: Option<MessageId>,
}

/// A private question to the AI in the side panel.
#[derive(Clone)]
pub struct Ask {
    pub id: Uuid,
    pub question: String,
    /// Questions I typed myself are sent again as context for the next one.
    pub typed: bool,
    pub answer: ArcRwSignal<Option<Result<ArcRwSignal<Run>, String>>>,
}

/// A composer: every chat has its main one and one for the open thread.
#[derive(Clone, Copy)]
pub struct Desk {
    pub text: RwSignal<String>,
    pub replying: RwSignal<Option<ReplyPreview>>,
    pub editing: RwSignal<Option<MessageId>>,
    pub uploads: RwSignal<Vec<Upload>, LocalStorage>,
    /// Replies suggested by the AI.
    pub ideas: RwSignal<Option<ArcRwSignal<Run>>>,
}

impl Desk {
    fn new(text: String) -> Self {
        Self {
            text: RwSignal::new(text),
            replying: RwSignal::new(None),
            editing: RwSignal::new(None),
            uploads: RwSignal::new_local(Vec::new()),
            ideas: RwSignal::new(None),
        }
    }

    /// Nothing is in it that only this page knows. The text itself is kept on the device.
    pub fn is_bare(self) -> bool {
        self.replying.with(Option::is_none)
            && self.editing.with(Option::is_none)
            && self.uploads.with(Vec::is_empty)
    }

    pub fn clear(self) {
        self.text.set(String::new());
        self.replying.set(None);
        self.editing.set(None);
        self.uploads.set(Vec::new());
        self.ideas.set(None);
    }
}

#[derive(Clone)]
pub struct Thread {
    pub root: ArcRwSignal<Message>,
    pub id: MessageId,
    pub line: Timeline,
}

#[derive(Clone, Copy)]
pub struct Room {
    pub id: ChatId,
    pub chat: RwSignal<Chat>,
    pub line: RwSignal<Timeline>,
    pub thread: RwSignal<Option<Thread>>,
    pub typing: RwSignal<Vec<Typist>>,
    pub outbox: RwSignal<Vec<Outgoing>>,
    pub parcels: RwSignal<Vec<Parcel>>,
    pub whispers: RwSignal<Vec<Whisper>>,
    pub sketches: RwSignal<Vec<Sketch>>,
    /// Widgets that want to hear about every new message.
    followers: StoredValue<HashMap<Uuid, Callback<Message>>>,
    pub members: RwSignal<Option<Vec<Member>>>,
    /// Members that the server has found, and what it was asked for.
    pub found: RwSignal<(String, Vec<Member>)>,
    /// What the bots here can be asked with `/`.
    pub commands: RwSignal<Vec<BotCommand>>,
    pub pins: RwSignal<Option<Vec<Message>>>,
    /// What I want to send here later, the next one first.
    pub later: RwSignal<Vec<Later>>,
    pub asks: RwSignal<Vec<Ask>>,
    pub desk: Desk,
    pub thread_desk: Desk,
    /// The number of the message to scroll to.
    pub jump: RwSignal<Option<i64>>,
    /// Changing the number asks to scroll to the end.
    pub latest: RwSignal<u32>,
    pub(super) sending: StoredValue<bool>,
    seen: StoredValue<i64>,
    syncing: StoredValue<bool>,
    /// Events that came too early and wait for the missing ones.
    ahead: StoredValue<Vec<(i64, ChatEvent)>>,
}

impl PartialEq for Room {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Room {
    pub(super) fn new(chat: Chat) -> Self {
        let id = chat.id;
        Self {
            id,
            seen: StoredValue::new(chat.last_event),
            chat: RwSignal::new(chat),
            line: RwSignal::new(Timeline::default()),
            thread: RwSignal::new(None),
            typing: RwSignal::new(Vec::new()),
            outbox: RwSignal::new(outbox::recall(id)),
            parcels: RwSignal::new(Vec::new()),
            whispers: RwSignal::new(Vec::new()),
            sketches: RwSignal::new(widgets::recall(id)),
            followers: StoredValue::new(HashMap::new()),
            members: RwSignal::new(None),
            found: RwSignal::default(),
            commands: RwSignal::new(Vec::new()),
            pins: RwSignal::new(None),
            later: RwSignal::new(Vec::new()),
            asks: RwSignal::new(Vec::new()),
            desk: Desk::new(dom::recall(&draft_key(id)).unwrap_or_default()),
            thread_desk: Desk::new(String::new()),
            jump: RwSignal::new(None),
            latest: RwSignal::new(0),
            sending: StoredValue::new(false),
            syncing: StoredValue::new(false),
            ahead: StoredValue::new(Vec::new()),
        }
    }

    /// The room that keeps the list of members. Everyone in a space is in its open channels, so there it is the space.
    pub fn crew(self, app: App) -> Self {
        let space = self.chat.with(|c| c.space.filter(|s| !s.private).map(|s| s.id));
        space.and_then(|id| app.room(id)).unwrap_or(self)
    }

    /// After sending something, go to the end to see it, even while reading further up.
    pub fn show_latest(self) {
        self.latest.update(|n| *n = n.wrapping_add(1));
    }

    pub fn follow(self, id: Uuid, tell: Callback<Message>) {
        self.followers.update_value(|all| {
            all.insert(id, tell);
        });
    }

    pub fn unfollow(self, id: Uuid) {
        self.followers.update_value(|all| {
            all.remove(&id);
        });
    }

    pub fn save_draft(self) {
        let text = self.desk.text.get_untracked();
        // While editing an old message, the text is not a draft.
        if text.trim().is_empty() || self.desk.editing.get_untracked().is_some() {
            dom::forget(&draft_key(self.id));
        } else {
            dom::remember(&draft_key(self.id), &text);
        }
    }

    // ---- Loading messages ----

    pub(super) async fn load(self, app: App, around: Option<i64>) {
        self.line.update(|l| l.phase = Phase::Loading);
        let query = match around {
            Some(seq) => format!("around={seq}&limit={}", PAGE + 20),
            None => format!("limit={PAGE}"),
        };
        let page = api::get::<MessagePage>(&format!("/chats/{}/messages?{query}", self.id)).await;
        let mut waiting = Vec::new();
        self.line.update(|line| match page {
            Ok(page) => {
                waiting = std::mem::take(&mut line.waiting);
                line.fill(page);
            }
            Err(error) => {
                line.waiting.clear();
                line.phase = Phase::Failed(error.message);
            }
        });
        for event in waiting {
            self.apply(app, event, false);
        }
    }

    pub async fn load_older(self) -> bool {
        let first = self
            .line
            .with_untracked(|l| (l.is_ready() && l.has_older).then(|| l.rows.first().map(|r| r.seq)).flatten());
        let Some(first) = first else { return false };
        let path = format!("/chats/{}/messages?before={first}&limit={PAGE}", self.id);
        match api::get::<MessagePage>(&path).await {
            Ok(page) => {
                self.line.update(|l| l.older(page));
                true
            }
            Err(_) => false,
        }
    }

    pub async fn load_newer(self) -> bool {
        let last = self.line.with_untracked(|l| (l.is_ready() && l.has_newer).then(|| l.last_seq()));
        let Some(last) = last else { return false };
        let path = format!("/chats/{}/messages?after={last}&limit={PAGE}", self.id);
        match api::get::<MessagePage>(&path).await {
            Ok(page) => {
                self.line.update(|l| l.newer(page));
                true
            }
            Err(_) => false,
        }
    }

    /// The next page of a long list.
    pub async fn more_members(self) {
        let known = self.members.with_untracked(|m| m.as_ref().map_or(0, Vec::len));
        if let Ok(more) = api::get::<Vec<Member>>(&format!("/chats/{}/members?offset={known}", self.id)).await {
            self.members.update(|list| {
                let list = list.get_or_insert_default();
                let new =
                    more.into_iter().filter(|m| list.iter().all(|k| k.user.id != m.user.id)).collect::<Vec<_>>();
                list.extend(new);
            });
        }
    }

    /// Whether some members are only on the server.
    pub fn has_more_members(self) -> bool {
        let known = self.members.with(|m| m.as_ref().map(Vec::len));
        known.is_some_and(|known| {
            known >= limits::MEMBERS_PAGE && (known as i32) < self.chat.with(|c| c.member_count)
        })
    }

    /// Asks the server for people in a large group whose names look like this.
    pub fn find_members(self, name: String) {
        spawn_local(async move {
            let path = format!("/chats/{}/members?q={}", self.id, api::encode(&name));
            if let Ok(found) = api::get(&path).await {
                self.found.set((name, found));
            }
        });
    }

    pub fn load_members(self) {
        if self.members.with_untracked(Option::is_some) {
            return;
        }
        spawn_local(async move {
            if let Ok(members) = api::get(&format!("/chats/{}/members", self.id)).await {
                self.members.set(Some(members));
            }
        });
    }

    pub fn load_commands(self) {
        let maybe = self.chat.with_untracked(|c| c.bots || c.kind.is_community());
        if !maybe {
            return;
        }
        spawn_local(async move {
            if let Ok(list) = api::get::<Vec<BotCommand>>(&format!("/chats/{}/commands", self.id)).await
                && self.commands.with_untracked(|known| *known != list)
            {
                self.chat.update(|c| c.bots |= !list.is_empty());
                self.commands.set(list);
            }
        });
    }

    pub fn load_pins(self) {
        spawn_local(async move {
            if let Ok(pins) = api::get(&format!("/chats/{}/pins", self.id)).await {
                self.pins.set(Some(pins));
            }
        });
    }

    pub fn load_later(self) {
        spawn_local(async move {
            if let Ok(list) = api::get(&format!("/chats/{}/later", self.id)).await {
                self.later.set(list);
            }
        });
    }

    /// Hands a message to the server that is to be sent at another time. `desk` is where it was written.
    pub fn send_later(self, app: App, desk: Desk, parcel: Parcel) {
        if parcel.uploads.iter().any(Upload::is_pending) {
            app.say(t!("It is scheduled as soon as the files are uploaded"));
        }
        spawn_local(async move {
            let (at, thread_root) = (parcel.at, parcel.thread_root);
            let done = async {
                let mut files = Vec::new();
                for upload in &parcel.uploads {
                    files.push(upload.settle().await?.id);
                }
                let message = SendMessage {
                    client_id: parcel.id,
                    body: parcel.body.clone(),
                    reply_to: parcel.reply_to.as_ref().map(|r| r.id),
                    thread_root,
                    files,
                };
                api::post::<Later>(&format!("/chats/{}/later", self.id), &SendLater { message, at }).await
            };
            match done.await {
                Ok(_) => {
                    parcel.uploads.iter().for_each(Upload::close);
                    // In the main line of the chat, what waits is written above the composer.
                    if thread_root.is_some() {
                        app.say(t!("Will be sent: {when}", when = time::ahead(at)));
                    }
                    self.load_later();
                }
                Err(error) => {
                    app.complain(&error);
                    // Nothing is lost, unless they have begun to write something else.
                    if desk.text.with_untracked(String::is_empty) && desk.uploads.with_untracked(Vec::is_empty) {
                        desk.text.set(parcel.body);
                        desk.replying.set(parcel.reply_to);
                        desk.uploads.set(parcel.uploads);
                    }
                }
            }
        });
    }

    pub fn load_thread(self, app: App, root: MessageId) {
        if self.thread.with_untracked(|t| t.as_ref().is_some_and(|t| t.id == root && t.line.is_ready())) {
            return;
        }
        self.thread.set(None);
        self.thread_desk.clear();
        spawn_local(async move {
            match api::get::<ThreadPage>(&format!("/messages/{root}/thread")).await {
                Ok(page) => {
                    let mut line = Timeline::default();
                    line.fill(MessagePage { messages: page.replies, has_older: false, has_newer: false });
                    let shared = self.line.with_untracked(|l| l.find(root).map(|r| r.message.clone()));
                    let root_signal = shared.unwrap_or_else(|| ArcRwSignal::new(page.root));
                    self.thread.set(Some(Thread { root: root_signal, id: root, line }));
                }
                Err(error) => app.complain(&error),
            }
            // Opening it counts as having seen what Activity says about this thread.
            let _ = api::post::<()>("/activity", &serde_json::json!({ "thread_root": root })).await;
        });
    }

    /// Forgets everything that was loaded, so the next look starts from scratch.
    pub(super) fn reset(self) {
        self.line.set(Timeline::default());
        self.thread.set(None);
        self.members.set(None);
        self.pins.set(None);
        self.ahead.set_value(Vec::new());
        self.seen.set_value(0);
    }

    // ---- Reading ----

    /// Reports everything up to message `seq` as read.
    pub fn read_up_to(self, app: App, seq: i64) {
        let moved = self.chat.with_untracked(|c| seq > c.read_seq);
        if !moved {
            return;
        }
        let me = app.my_id();
        let (left, exact) = self.line.with_untracked(|l| {
            let left = l
                .rows
                .iter()
                .filter(|r| r.seq > seq)
                .filter(|r| r.message.with_untracked(|m| counts_as_unread(m, me)))
                .count();
            (left as i64, !l.has_newer)
        });
        self.chat.update(|c| {
            c.read_seq = seq;
            if exact {
                c.unread = left;
                if left == 0 {
                    c.mentions = 0;
                }
            }
        });
        let id = self.id;
        outside::clear(id.to_string());
        spawn_local(async move {
            let done = api::post::<()>(&format!("/chats/{id}/read"), &MarkRead { seq }).await;
            if done.is_ok() && !exact {
                app.refetch(id);
            }
        });
    }

    pub(super) fn on_read(self, app: App, user: UserId, seq: i64) {
        if app.my_id() != user {
            self.chat.update(|c| c.peers_read_seq = c.peers_read_seq.max(seq));
            return;
        }
        // I just read it on another device.
        let behind = self.chat.with_untracked(|c| seq > c.read_seq);
        if behind {
            outside::clear(self.id.to_string());
            app.refetch(self.id);
        }
    }

    pub(super) fn on_typing(self, user: UserBrief, thread_root: Option<MessageId>) {
        let until = dom::now() + TYPING_FOR;
        self.typing.update(|list| {
            list.retain(|t| t.user.id != user.id);
            list.push(Typist { user, thread_root, until });
        });
        dom::later(TYPING_FOR as u64 + 50, move || {
            let now = dom::now();
            if self.typing.with_untracked(|list| list.iter().any(|t| t.until <= now)) {
                self.typing.update(|list| list.retain(|t| t.until > now));
            }
        });
    }

    // ---- Staying in step with the server ----

    /// Takes in the newest state from the server. Returns the last event this device has when it misses some.
    pub(super) fn absorb(self, chat: Chat) -> Option<i64> {
        let seen = self.seen.get_value();
        let loaded = self.line.with_untracked(|l| l.phase != Phase::Empty);
        if chat.last_event < seen {
            // This snapshot is older than what already came in live.
            return None;
        }
        let behind = loaded && chat.last_event > seen;
        if !behind {
            self.seen.set_value(chat.last_event);
        }
        if self.chat.with_untracked(|c| *c != chat) {
            self.chat.set(chat);
        }
        behind.then_some(seen)
    }

    pub(super) fn on_event(self, app: App, number: i64, event: ChatEvent) {
        let seen = self.seen.get_value();
        if number <= seen {
            return;
        }
        if number == seen + 1 {
            self.seen.set_value(number);
            self.apply(app, event, true);
            self.drain_ahead(app);
            return;
        }
        // There is a gap: keep this one and fetch what is missing.
        self.ahead.update_value(|list| list.push((number, event)));
        if !self.syncing.get_value() {
            self.syncing.set_value(true);
            app.refetch(self.id);
            dom::later(4_000, move || self.syncing.set_value(false));
        }
    }

    pub(super) fn apply_missed(self, app: App, number: i64, event: ChatEvent) {
        if number == self.seen.get_value() + 1 {
            self.seen.set_value(number);
            self.apply(app, event, false);
        }
    }

    pub(super) fn after_sync(self, app: App) {
        self.syncing.set_value(false);
        self.drain_ahead(app);
    }

    fn drain_ahead(self, app: App) {
        loop {
            let seen = self.seen.get_value();
            let next = self.ahead.try_update_value(|list| {
                list.retain(|(number, _)| *number > seen);
                list.iter().position(|(number, _)| *number == seen + 1).map(|at| list.swap_remove(at))
            });
            let Some(Some((number, event))) = next else { return };
            self.seen.set_value(number);
            self.apply(app, event, true);
        }
    }

    /// Applies a change. Applying it twice gives the same result.
    fn apply(self, app: App, event: ChatEvent, live: bool) {
        if self.line.with_untracked(|l| l.phase == Phase::Loading) {
            self.line.update_untracked(|l| l.waiting.push(event.clone()));
        }
        match event {
            ChatEvent::MessageNew { message, thread } => {
                if let Some(root) = message.thread_root {
                    self.edit(root, |m| m.thread = thread.clone());
                }
                for tell in self.followers.with_value(|all| all.values().copied().collect::<Vec<_>>()) {
                    tell.run((*message).clone());
                }
                self.arrive(app, *message, live);
            }
            ChatEvent::MessageEdited { message_id, body, edited_at } => {
                self.edit(message_id, |m| {
                    m.body.clone_from(&body);
                    m.edited_at = Some(edited_at);
                });
                self.touch_last(message_id, app);
            }
            ChatEvent::MessageDeleted { message_id, thread_root, thread } => {
                if let Some(root) = thread_root {
                    self.edit(root, |m| m.thread = thread.clone());
                }
                self.delete(message_id);
                self.touch_last(message_id, app);
            }
            ChatEvent::CardUpdated { message_id, card } => {
                self.edit(message_id, |m| m.card = Some(card.clone()));
            }
            ChatEvent::ReactionChanged { message_id, user_id, emoji, added, count } => {
                let mine = app.my_id() == user_id;
                self.edit(message_id, |m| set_reaction(&mut m.reactions, &emoji, count, mine.then_some(added)));
            }
            ChatEvent::PinChanged { message_id, pinned } => {
                self.edit(message_id, |m| m.pinned = pinned);
                if self.pins.with_untracked(Option::is_some) {
                    self.load_pins();
                }
            }
            ChatEvent::MemberJoined { member, member_count } => {
                self.chat.update(|c| {
                    c.member_count = member_count;
                    c.bots |= member.user.bot;
                });
                if member.user.bot {
                    self.load_commands();
                }
                self.members.update(|list| {
                    if let Some(list) = list {
                        list.retain(|m| m.user.id != member.user.id);
                        list.push(*member);
                    }
                });
            }
            ChatEvent::MemberLeft { user_id, member_count } => {
                self.chat.update(|c| c.member_count = member_count);
                if self.commands.with_untracked(|known| known.iter().any(|c| c.bot.id == user_id)) {
                    self.commands.update(|known| known.retain(|c| c.bot.id != user_id));
                }
                self.members.update(|list| {
                    if let Some(list) = list {
                        list.retain(|m| m.user.id != user_id);
                    }
                });
            }
            ChatEvent::RoleChanged { user_id, role } => {
                self.members.update(|list| {
                    if let Some(member) = list.iter_mut().flatten().find(|m| m.user.id == user_id) {
                        member.role = role;
                    }
                });
                if app.my_id() == user_id {
                    app.refetch(self.id);
                }
            }
            ChatEvent::ChatUpdated => app.refetch(self.id),
        }
    }

    /// Changes a message everywhere it is shown.
    fn edit(self, id: MessageId, change: impl Fn(&mut Message)) {
        let mut rows: Vec<ArcRwSignal<Message>> = Vec::new();
        self.line.with_untracked(|l| rows.extend(l.find(id).map(|r| r.message.clone())));
        self.thread.with_untracked(|t| {
            if let Some(thread) = t {
                rows.extend(thread.line.find(id).map(|r| r.message.clone()));
                if thread.id == id && rows.is_empty() {
                    rows.push(thread.root.clone());
                }
            }
        });
        for row in rows {
            row.update(&change);
        }
    }

    fn delete(self, id: MessageId) {
        let keeps_thread = self.line.with_untracked(|l| {
            l.find(id)
                .is_some_and(|r| r.message.with_untracked(|m| m.thread.as_ref().is_some_and(|t| t.replies > 0)))
        });
        if keeps_thread {
            self.edit(id, |m| {
                m.deleted = true;
                m.body.clear();
                m.files.clear();
                m.card = None;
                m.reactions.clear();
                m.pinned = false;
            });
            // Tell the list to lay itself out again.
            self.line.update(|_| {});
        } else if self.line.with_untracked(|l| l.find(id).is_some()) {
            self.line.update(|l| l.remove(id));
        }
        self.thread.update(|t| {
            if let Some(thread) = t {
                thread.line.remove(id);
            }
        });
        self.pins.update(|pins| {
            if let Some(pins) = pins {
                pins.retain(|m| m.id != id);
            }
        });
    }

    /// When the newest message is edited or deleted, the preview in the chat list has to change too.
    fn touch_last(self, id: MessageId, app: App) {
        if self.chat.with_untracked(|c| c.last_message.as_ref().is_some_and(|m| m.id == id)) {
            app.refetch(self.id);
        }
    }

    /// A message from this device has just been sent.
    pub(super) fn sent(self, app: App, message: Message) {
        self.arrive(app, message, false);
    }

    fn arrive(self, app: App, message: Message, live: bool) {
        if let Some(client_id) = message.client_id {
            if self.outbox.with_untracked(|o| o.iter().any(|m| m.client_id == client_id)) {
                self.outbox.update(|o| o.retain(|m| m.client_id != client_id));
            }
            // The AI's answer is a real message now, so drop the live bubble.
            if matches!(message.via, Some(Via::Ai { .. })) {
                app.finish_public_run(client_id);
            }
        }
        if let Some(sender) = &message.sender
            && self.typing.with_untracked(|t| t.iter().any(|t| t.user.id == sender.id))
        {
            self.typing.update(|t| t.retain(|t| t.user.id != sender.id));
        }
        if live {
            self.announce(app, &message);
        }

        let me = app.my_id();
        let mine = message.sender.as_ref().is_some_and(|s| s.id == me);
        if let Some(root) = message.thread_root {
            self.chat.update_untracked(|c| c.last_seq = c.last_seq.max(message.seq));
            self.thread.update(|t| {
                if let Some(thread) = t.as_mut().filter(|t| t.id == root) {
                    thread.line.put(message);
                }
            });
            return;
        }

        let fresh = self.chat.with_untracked(|c| message.seq > c.last_seq);
        if fresh {
            let mentioned = app.me.with_untracked(|m| {
                m.as_ref().is_some_and(|m| mentions(&message.body).contains(&m.user.username))
            });
            self.chat.update(|c| {
                c.last_seq = message.seq;
                c.last_message = Some(MessagePreview {
                    id: message.id,
                    seq: message.seq,
                    sender: message.sender.clone(),
                    text: message.gist(),
                    system: message.system.clone(),
                    created_at: message.created_at,
                });
                if mine {
                    c.read_seq = message.seq;
                    c.unread = 0;
                    c.mentions = 0;
                } else if counts_as_unread(&message, me) {
                    c.unread += 1;
                    c.mentions += i64::from(mentioned);
                }
            });
        }
        self.line.update(|line| {
            if line.is_ready() && (!line.has_newer || line.has(message.seq)) {
                // Once you reply yourself, the "new messages" line means nothing any more.
                if mine {
                    line.divider = None;
                }
                line.put(message);
                if app.is_watching(self.id) {
                    line.trim();
                }
            }
        });
    }

    /// A note to myself whose time has come.
    pub fn remind(self, app: App, message: &Message) {
        if app.is_watching(self.id) {
            return;
        }
        let text = message.preview();
        if prefs::alerts() {
            crate::ui::notify(app, t!("Reminder"), &text, self.id, message.seq);
        }
        let action = ToastAction::Show { chat: self.id, seq: message.seq };
        app.toast(t!("Reminder: {text}", text = ellipsize(&text, 120)), false, Some(action));
    }

    /// Shows a notification when nobody is looking at this chat.
    fn announce(self, app: App, message: &Message) {
        let me = app.my_id();
        let Some(sender) = message.sender.as_ref().filter(|s| s.id != me) else { return };
        if message.kind == MessageKind::System || app.is_watching(self.id) || !prefs::alerts() {
            return;
        }
        let mentioned = app
            .me
            .with_untracked(|m| m.as_ref().is_some_and(|m| mentions(&message.body).contains(&m.user.username)));
        let (crowd, community) =
            self.chat.with_untracked(|c| (c.member_count > limits::LOUD_MAX, c.kind.is_community()));
        if (crowd || untrack(|| app.is_quiet(self)) || message.thread_root.is_some()) && !mentioned {
            return;
        }
        let title = if community {
            t!("{name} in {chat}", name = sender.name, chat = untrack(|| app.full_title(self)))
        } else {
            sender.name.clone()
        };
        crate::ui::notify(app, &title, &message.preview(), self.id, message.seq);
    }
}

fn draft_key(id: ChatId) -> String {
    format!("draft.{id}")
}

fn counts_as_unread(message: &Message, me: UserId) -> bool {
    message.kind != MessageKind::System && message.sender.as_ref().is_none_or(|s| s.id != me)
}

/// `mine` is only set when I was the one who reacted or took it back.
pub fn set_reaction(list: &mut Vec<Reaction>, emoji: &str, count: i64, mine: Option<bool>) {
    match list.iter_mut().find(|r| r.emoji == emoji) {
        Some(reaction) => {
            reaction.count = count;
            if let Some(mine) = mine {
                reaction.mine = mine;
            }
        }
        None => list.push(Reaction { emoji: emoji.to_owned(), count, mine: mine.unwrap_or(false) }),
    }
    list.retain(|r| r.count > 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reactions_follow_the_server_count() {
        let mut list = Vec::new();
        set_reaction(&mut list, "👍", 1, Some(true));
        set_reaction(&mut list, "👍", 2, None);
        assert_eq!(list, [Reaction { emoji: "👍".into(), count: 2, mine: true }]);
        set_reaction(&mut list, "👍", 1, Some(false));
        assert!(!list[0].mine);
        set_reaction(&mut list, "👍", 0, None);
        assert!(list.is_empty(), "gone when nobody is left");
    }
}
