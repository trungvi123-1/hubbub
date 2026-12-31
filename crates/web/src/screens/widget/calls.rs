//! What a widget can ask of the app, and what the app asks the person before it does that.
//!
//! A widget is code of someone else, or of their AI. It never touches the app itself: it sends a request, and what comes
//! of it is up to this file. Everything happens with the rights of the person who is looking, never with more.

use std::{cell::RefCell, collections::HashSet, rc::Rc};

use futures_channel::oneshot;
use hubbub_protocol::{
    ChatId, FileId, MessageId, UserId, Uuid,
    ai::AiTask,
    chat::{
        Chat, ChatKind, CreateChat, EditMessage, Member, Message, MessageKind, MessagePage, SearchHit,
        SendMessage, ThreadPage, UpdateChat, UpdateMembership, typed,
    },
    file::FileKind,
    text::ellipsize,
    user::User,
    widget::{ChangeWidget, Heading, Step},
};
use leptos::{html, prelude::*};
use serde::Deserialize;
use serde_json::{Value, json};
use web_sys::Element;

use crate::{
    api::{self, Reply, fail},
    dom, prefs,
    route::Route,
    screens::composer::Place,
    state::{App, Overlay, Room, Sketch, timeline::Timeline},
    upload,
};

/// The most messages a widget gets at once.
const MESSAGES_MAX: usize = 1_000;
/// How many questions can wait for an answer.
const QUESTIONS_MAX: usize = 5;
/// About as long as browsers let a press count.
const PRESS_COUNTS_FOR: i64 = 5_000;
/// How many people of a new group are named in the question.
const NAMES_MAX: usize = 20;

/// The functions of `hubbub`, see `docs/widgets.md`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "call", content = "args", rename_all = "snake_case")]
pub enum Call {
    Change { data: Vec<Step>, mine: Vec<Step> },
    Messages { limit: Option<u32>, before: Option<i64>, search: Option<String> },
    Follow {},
    Members {},
    Picture { file: FileId },
    Send { text: String, reply_to: Option<MessageId> },
    SendPicture { picture: String, text: String, reply_to: Option<MessageId>, name: String },
    Edit { message: MessageId, text: String },
    Remove { message: MessageId },
    React { message: MessageId, emoji: String, on: bool },
    Pin { message: MessageId, on: bool },
    Forward { message: MessageId },
    Draft { text: String },
    Show { message: MessageId },
    Ai { prompt: String },
    Chats {},
    Search { text: String },
    OpenChat { chat: ChatId },
    OpenPerson { person: UserId },
    UpdateChat(Changes),
    CreateGroup { title: String, people: Vec<UserId> },
    Look { color: Option<String>, mode: Option<String> },
    Notify { text: String },
    Open { url: String },
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Changes {
    title: Option<String>,
    about: Option<String>,
    muted: Option<bool>,
    pinned: Option<bool>,
    archived: Option<bool>,
}

/// What people can let a widget do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Right {
    Read,
    ReadAll,
    Send,
    React,
    Pin,
    Ai,
    Look,
    Edit,
    Remove,
    Chat,
    Group,
    Open,
}

impl Right {
    /// The ones people can give for good. What cannot be taken back is asked about every time.
    const KEPT: [(Self, &str); 7] = [
        (Self::Read, "read"),
        (Self::ReadAll, "read-all"),
        (Self::Send, "send"),
        (Self::React, "react"),
        (Self::Pin, "pin"),
        (Self::Ai, "ai"),
        (Self::Look, "look"),
    ];

    /// Reading changes nothing, so saying yes once is enough.
    fn is_reading(self) -> bool {
        matches!(self, Self::Read | Self::ReadAll)
    }

    fn can_be_kept(self) -> bool {
        Self::KEPT.iter().any(|(right, _)| *right == self)
    }
}

impl Call {
    fn right(&self) -> Option<Right> {
        Some(match self {
            Self::Messages { .. } | Self::Follow {} | Self::Members {} | Self::Picture { .. } => Right::Read,
            Self::Chats {} | Self::Search { .. } => Right::ReadAll,
            Self::Send { .. } | Self::SendPicture { .. } => Right::Send,
            Self::Edit { .. } => Right::Edit,
            Self::Remove { .. } => Right::Remove,
            Self::React { .. } => Right::React,
            Self::Pin { .. } => Right::Pin,
            Self::Ai { .. } => Right::Ai,
            Self::UpdateChat(_) => Right::Chat,
            Self::CreateGroup { .. } => Right::Group,
            Self::Look { .. } => Right::Look,
            Self::Open { .. } => Right::Open,
            // These concern only the widget, or the person sees them and decides what comes next.
            Self::Change { .. }
            | Self::Notify { .. }
            | Self::Draft { .. }
            | Self::Forward { .. }
            | Self::Show { .. }
            | Self::OpenChat { .. }
            | Self::OpenPerson { .. } => return None,
        })
    }

    /// Whether it would pull the person away from what they are doing if it came by itself.
    fn needs_a_press(&self) -> bool {
        matches!(
            self,
            Self::Draft { .. }
                | Self::Forward { .. }
                | Self::Show { .. }
                | Self::OpenChat { .. }
                | Self::OpenPerson { .. }
        )
    }

    /// The message it is about, or answers.
    fn message(&self) -> Option<MessageId> {
        match self {
            Self::Edit { message, .. }
            | Self::Remove { message }
            | Self::React { message, .. }
            | Self::Pin { message, .. }
            | Self::Forward { message }
            | Self::Show { message } => Some(*message),
            Self::Send { reply_to, .. } | Self::SendPicture { reply_to, .. } => *reply_to,
            _ => None,
        }
    }
}

/// What the app shows along with a question.
#[derive(Debug, Clone, PartialEq)]
pub enum Detail {
    Nothing,
    /// Words that will be a message.
    Message(String),
    Text(String),
    /// A picture and the words that go with it.
    Picture(String, String),
}

/// A widget waits for the person to say yes or no.
#[derive(Clone)]
pub struct Question {
    pub id: Uuid,
    pub right: Right,
    pub title: String,
    /// Who wrote the message it is about, and what.
    pub quote: Option<(String, String)>,
    pub detail: Detail,
    pub note: Option<&'static str>,
    pub yes: &'static str,
    /// Offer not to ask again.
    pub can_keep: bool,
    answers: Rc<RefCell<Vec<oneshot::Sender<bool>>>>,
}

/// The app's side of one widget.
#[derive(Clone, Copy)]
pub struct Host {
    pub app: App,
    pub place: Place,
    /// `None` before it is sent.
    pub id: Option<MessageId>,
    pub heading: Signal<Heading>,
    sketch: StoredValue<Option<Sketch>>,
    rights: RwSignal<HashSet<Right>>,
    /// What the person said no to. Asked again only after a press.
    declined: StoredValue<HashSet<Right>>,
    pub questions: RwSignal<Vec<Question>, LocalStorage>,
    /// It wants to hear about every new message.
    pub following: RwSignal<bool>,
    noticed: StoredValue<i64>,
    /// When the person last said yes.
    agreed: StoredValue<i64>,
    pub frame: NodeRef<html::Iframe>,
}

fn rights_key(id: MessageId) -> String {
    format!("widget.{id}")
}

fn refused() -> hubbub_protocol::ApiErrorBody {
    fail("refused", t!("You did not allow this"))
}

fn missing() -> hubbub_protocol::ApiErrorBody {
    fail("mistake", t!("The widget asked for something that does not exist"))
}

impl Host {
    pub fn new(
        app: App,
        place: Place,
        id: Option<MessageId>,
        sketch: Option<Sketch>,
        heading: Signal<Heading>,
    ) -> Self {
        let saved = id.and_then(|id| dom::recall(&rights_key(id))).unwrap_or_default();
        let rights = Right::KEPT.iter().filter(|(_, name)| saved.split(' ').any(|s| s == *name));
        Self {
            app,
            place,
            id,
            heading,
            sketch: StoredValue::new(sketch),
            rights: RwSignal::new(rights.map(|(right, _)| *right).collect()),
            declined: StoredValue::new(HashSet::new()),
            questions: RwSignal::new_local(Vec::new()),
            following: RwSignal::new(false),
            noticed: StoredValue::new(0),
            agreed: StoredValue::new(0),
            frame: NodeRef::new(),
        }
    }

    /// Tells it apart from every other widget.
    pub fn key(self) -> Uuid {
        self.id.unwrap_or_else(|| self.sketch.with_value(|s| s.as_ref().map(|s| s.id).unwrap_or_default()))
    }

    /// What was allowed for a sketch stays allowed once it is sent.
    pub fn keep_rights(self, id: MessageId) {
        let kept = self.rights.try_with_untracked(|rights| {
            Right::KEPT
                .iter()
                .filter(|(right, _)| rights.contains(right))
                .map(|(_, name)| *name)
                .collect::<Vec<_>>()
        });
        if let Some(kept) = kept.filter(|kept| !kept.is_empty()) {
            dom::remember(&rights_key(id), &kept.join(" "));
        }
    }

    pub fn answer(self, id: Uuid, yes: bool, keep: bool) {
        let asked = self.questions.try_update(|list| {
            let at = list.iter().position(|q| q.id == id)?;
            Some(list.remove(at))
        });
        let Some(question) = asked.flatten() else { return };
        if yes {
            self.agreed.set_value(dom::now());
            self.declined.update_value(|d| {
                d.remove(&question.right);
            });
            if question.right.is_reading() || (keep && question.right.can_be_kept()) {
                self.rights.update(|r| {
                    r.insert(question.right);
                });
                if let Some(id) = self.id {
                    self.keep_rights(id);
                }
            }
        } else {
            self.declined.update_value(|d| {
                d.insert(question.right);
            });
        }
        for answer in question.answers.take() {
            let _ = answer.send(yes);
        }
    }

    /// Whether the person has just pressed something in this widget, or has just said yes to it. A press anywhere else in
    /// the app is not meant for it.
    pub fn pressed(self) -> bool {
        let frame = self.frame.try_get_untracked().flatten().map(Element::from);
        let agreed = self.agreed.try_get_value().is_some_and(|at| dom::now() - at < PRESS_COUNTS_FOR);
        dom::pressed() && (agreed || frame.is_some() && document().active_element() == frame)
    }

    /// The people in a group that does not exist yet.
    async fn names(self, people: &[UserId]) -> Reply<String> {
        let members: Vec<Member> = api::get(&format!("/chats/{}/members", self.place.room.id)).await?;
        let mut names = Vec::new();
        for person in people.iter().take(NAMES_MAX) {
            names.push(match members.iter().find(|m| m.user.id == *person) {
                Some(member) => member.user.display_name.clone(),
                None => api::get::<User>(&format!("/users/{person}")).await?.display_name,
            });
        }
        if people.len() > NAMES_MAX {
            names.push(tn!(people.len() - NAMES_MAX, "1 more", "{n} more"));
        }
        Ok(names.join(", "))
    }

    /// Whether AI, plugins and widgets may read the messages of a chat. That is up to its admins.
    pub fn may_read(self, chat: ChatId) -> bool {
        self.app.room_now(chat).is_some_and(|room| room.chat.with_untracked(|c| c.ai_allowed))
    }

    /// Does what the widget asked for, after the person has agreed. It may leave the screen at any moment meanwhile, and
    /// then its own signals are gone.
    pub async fn serve(self, call: Call) -> Reply<Value> {
        if call.needs_a_press() && !self.pressed() {
            return Err(fail("press", t!("A widget can only do this right after a press")));
        }
        let reads = matches!(call, Call::Messages { .. } | Call::Follow {} | Call::Picture { .. });
        if reads && !self.may_read(self.place.room.id) {
            let message = t!("This chat does not let AI, plugins and widgets read its messages");
            return Err(fail("ai_blocked", message));
        }
        let about = match call.message() {
            Some(id) => Some(self.message(id).await?),
            None => None,
        };
        let names = match &call {
            Call::CreateGroup { people, .. } => self.names(people).await?,
            _ => String::new(),
        };
        if let Some(right) = call.right() {
            self.ask(right, &call, about.as_ref(), &names).await?;
        }
        self.perform(call, about).await
    }

    async fn ask(self, right: Right, call: &Call, about: Option<&Message>, names: &str) -> Reply<()> {
        let pressed = self.pressed();
        let here = about.is_none_or(|m| m.chat_id == self.place.room.id);
        let Some(kept) = self.rights.try_with_untracked(|r| here && r.contains(&right)) else {
            return Err(refused());
        };
        // Even with a lasting yes, nothing is said or changed unless someone has just pressed something.
        if kept && (right.is_reading() || pressed) {
            return Ok(());
        }
        if !pressed && self.declined.with_value(|d| d.contains(&right)) {
            return Err(refused());
        }
        let (answer, answered) = oneshot::channel();
        // Several requests to read need only one yes.
        let same = self.questions.with_untracked(|list| list.iter().find(|q| q.right == right).cloned());
        match same.filter(|_| right.is_reading()) {
            Some(question) => question.answers.borrow_mut().push(answer),
            None if self.questions.with_untracked(Vec::len) >= QUESTIONS_MAX => return Err(refused()),
            None => {
                let question = self.question(right, call, about, names, answer);
                self.questions.update(|list| list.push(question));
            }
        }
        match answered.await {
            Ok(true) => Ok(()),
            _ => Err(refused()),
        }
    }

    fn question(
        self,
        right: Right,
        call: &Call,
        about: Option<&Message>,
        names: &str,
        answer: oneshot::Sender<bool>,
    ) -> Question {
        let name = self.heading.with_untracked(|h| h.title.clone());
        let text = |text: &str| Detail::Text(ellipsize(text, 1_000));
        let (title, detail, yes) = match call {
            Call::Chats {} | Call::Search { .. } => {
                (t!("“{name}” wants to look through all your chats", name), Detail::Nothing, t!("Allow"))
            }
            Call::Send { text: words, .. } => {
                (t!("“{name}” wants to send this in your name", name), Detail::Message(words.clone()), t!("Send"))
            }
            Call::SendPicture { picture, text: words, .. } => (
                t!("“{name}” wants to send this picture in your name", name),
                Detail::Picture(picture.clone(), words.clone()),
                t!("Send"),
            ),
            Call::Edit { text: words, .. } => (
                t!("“{name}” wants to change your message to this", name),
                Detail::Message(words.clone()),
                t!("Change"),
            ),
            Call::Remove { .. } => {
                (t!("“{name}” wants to delete this message", name), Detail::Nothing, t!("Delete"))
            }
            Call::React { emoji, on: true, .. } => (
                t!("“{name}” wants to react with {emoji} in your name", name, emoji),
                Detail::Nothing,
                t!("React"),
            ),
            Call::React { emoji, .. } => {
                (t!("“{name}” wants to take back your {emoji}", name, emoji), Detail::Nothing, t!("Take it back"))
            }
            Call::Pin { on: true, .. } => {
                (t!("“{name}” wants to pin this message", name), Detail::Nothing, t!("Pin"))
            }
            Call::Pin { .. } => (t!("“{name}” wants to unpin this message", name), Detail::Nothing, t!("Unpin")),
            Call::Ai { prompt } => (t!("“{name}” wants to ask your AI", name), text(prompt), t!("Ask")),
            Call::UpdateChat(changes) => {
                (t!("“{name}” wants to change this chat", name), Detail::Text(changes.describe()), t!("Change"))
            }
            Call::CreateGroup { title, .. } => (
                t!("“{name}” wants to start a group in your name", name),
                Detail::Text(format!("{title}\n{names}")),
                t!("Start it"),
            ),
            Call::Look { .. } => (
                t!("“{name}” wants to change how Hubbub looks on this device", name),
                Detail::Nothing,
                t!("Change"),
            ),
            Call::Open { url } => {
                (t!("“{name}” wants to open this page", name), Detail::Text(url.clone()), t!("Open"))
            }
            _ => (t!("“{name}” wants to read this chat and see who is in it", name), Detail::Nothing, t!("Allow")),
        };
        let alone = self.place.room.chat.with_untracked(|c| c.kind == ChatKind::Saved);
        Question {
            id: Uuid::new_v4(),
            right,
            title,
            quote: about.map(|m| (m.who().to_owned(), m.preview())),
            detail,
            note: (right == Right::ReadAll && !alone)
                .then(|| t!("Everyone in this chat could then see some of it")),
            yes,
            can_keep: right.can_be_kept() && !right.is_reading(),
            answers: Rc::new(RefCell::new(vec![answer])),
        }
    }

    // ---- Doing it ----

    async fn perform(self, call: Call, about: Option<Message>) -> Reply<Value> {
        let app = self.app;
        let room = self.place.room;
        let me = app.my_id();
        match call {
            Call::Change { data, mine } => self.change(ChangeWidget { id: Uuid::new_v4(), data, mine }).await?,
            Call::Messages { limit, before, search } => {
                let limit = (limit.unwrap_or(50) as usize).clamp(1, MESSAGES_MAX);
                let messages = self.read(limit, before, search).await?;
                return Ok(messages.iter().map(|m| describe(m, me)).collect());
            }
            Call::Follow {} => self.following.set(true),
            Call::Members {} => {
                let members: Vec<Member> = api::get(&format!("/chats/{}/members", room.id)).await?;
                let member = |m: &Member| {
                    json!({
                        "id": m.user.id, "name": m.user.display_name, "username": m.user.username, "role": m.role,
                        "online": app.presence_of(&m.user).0, "me": m.user.id == me,
                    })
                };
                return Ok(members.iter().map(member).collect());
            }
            Call::Picture { file } => {
                let picture = dom::load_picture(&format!("/api/files/{file}/thumb?chat={}", room.id)).await;
                return picture.map(Value::from).ok_or_else(missing);
            }
            Call::Send { text, reply_to } => return self.send(text, Vec::new(), reply_to).await,
            Call::SendPicture { picture, text, reply_to, name } => {
                let file = dom::file_from(&picture, &ellipsize(&name, 80))
                    .ok_or_else(|| fail("mistake", t!("This is not a picture")))?;
                let file = upload::send(file, FileKind::Photo, |_| {}).await?;
                return self.send(text, vec![file.id], reply_to).await;
            }
            Call::Edit { message, text } => {
                let done: Message =
                    api::patch(&format!("/messages/{message}"), &EditMessage { body: text }).await?;
                return Ok(describe(&done, me));
            }
            Call::Remove { message } => api::act("DELETE", &format!("/messages/{message}")).await?,
            Call::React { message, emoji, on } => {
                let path = format!("/messages/{message}/reactions/{}", api::encode(&emoji));
                api::act(if on { "PUT" } else { "DELETE" }, &path).await?;
            }
            Call::Pin { message, on } => {
                api::act(if on { "PUT" } else { "DELETE" }, &format!("/messages/{message}/pin")).await?;
            }
            Call::Forward { .. } => {
                app.overlay.set(Some(Overlay::Forward(Box::new(about.ok_or_else(missing)?))));
            }
            Call::Draft { text } => {
                let desk = self.place.desk();
                desk.text.update(|now| {
                    if !now.trim().is_empty() {
                        now.push('\n');
                    }
                    now.push_str(&text);
                });
                dom::focus(self.place.field());
            }
            Call::Show { .. } => {
                let message = about.ok_or_else(missing)?;
                app.go(Route::message(message.chat_id, message.seq));
            }
            Call::Ai { prompt } => {
                let run = app.start_ai(None, AiTask::Answer { prompt }).await?;
                return app.finished(&run).await.map(Value::from).map_err(|message| fail("ai", message));
            }
            Call::Chats {} => {
                let chats = app.everywhere.get_untracked();
                let describe = |room: &Room| {
                    let mut chat = room.chat.with_untracked(describe_chat);
                    chat["title"] = untrack(|| app.full_title(*room)).into();
                    chat
                };
                return Ok(chats.iter().map(describe).collect());
            }
            Call::Search { text } => {
                let hits: Vec<SearchHit> = api::get(&format!("/search?q={}", api::encode(&text))).await?;
                let hit = |hit: &SearchHit| {
                    let mut message = describe(&hit.message, me);
                    message["chat"] = json!({ "id": hit.message.chat_id, "title": hit.chat_title });
                    message
                };
                return Ok(hits.iter().filter(|h| self.may_read(h.message.chat_id)).map(hit).collect());
            }
            Call::OpenChat { chat } => app.go(Route::chat(chat)),
            Call::OpenPerson { person } => app.overlay.set(Some(Overlay::Person(person))),
            Call::UpdateChat(changes) => self.update_chat(changes).await?,
            Call::CreateGroup { title, people } => {
                let request = CreateChat { title, members: people, ..CreateChat::new(ChatKind::Group) };
                let chat: Chat = api::post("/chats", &request).await?;
                let created = describe_chat(&chat);
                app.open(chat);
                return Ok(created);
            }
            Call::Look { color, mode } => {
                let known = |list: &[(&str, &str)], value: &Option<String>| {
                    value.as_ref().is_none_or(|value| list.iter().any(|(name, _)| name == value))
                };
                if !known(&prefs::colors(), &color) || !known(&prefs::modes(), &mode) {
                    return Err(missing());
                }
                app.look.update(|look| {
                    look.color = color.unwrap_or_else(|| look.color.clone());
                    look.mode = mode.unwrap_or_else(|| look.mode.clone());
                });
            }
            Call::Notify { text } => {
                let now = dom::now();
                let pause = if self.pressed() { 1_500 } else { 20_000 };
                if now - self.noticed.get_value() > pause {
                    self.noticed.set_value(now);
                    let icon = self.heading.with_untracked(|h| h.icon.clone());
                    app.say(format!("{icon} {}", ellipsize(&text, 200)));
                }
            }
            Call::Open { url } => {
                let web = url.starts_with("https://") || url.starts_with("http://");
                if !(web || url.starts_with("mailto:") || url.starts_with("tel:")) {
                    return Err(missing());
                }
                let _ = window().open_with_url_and_target_and_features(&url, "_blank", "noopener,noreferrer");
            }
        }
        Ok(Value::Null)
    }

    pub async fn change(self, change: ChangeWidget) -> Reply<()> {
        match (self.sketch.get_value(), self.id) {
            (Some(sketch), _) => sketch.change(self.app, &change),
            (None, Some(id)) => self.app.change_widget(id, change).await,
            (None, None) => Err(missing()),
        }
    }

    /// Looks among the messages on the screen first.
    pub async fn message(self, id: MessageId) -> Reply<Message> {
        let find = |line: &Timeline| line.find(id).map(|row| row.message.get_untracked());
        let room = self.place.room;
        let here = room
            .line
            .with_untracked(find)
            .or_else(|| room.thread.with_untracked(|t| t.as_ref().and_then(|t| find(&t.line))));
        match here.filter(|m| !m.deleted) {
            Some(message) => Ok(message),
            None => api::get(&format!("/messages/{id}")).await,
        }
    }

    async fn read(self, limit: usize, before: Option<i64>, search: Option<String>) -> Reply<Vec<Message>> {
        let chat = self.place.room.id;
        let mut all: Vec<Message> = Vec::new();
        if let Some(words) = search {
            let path = format!("/search?chat={chat}&q={}", api::encode(&words));
            let hits: Vec<SearchHit> = api::get(&path).await?;
            all.extend(hits.into_iter().map(|hit| hit.message));
            all.sort_by_key(|m| m.seq);
        } else if let Some(root) = self.place.thread_root {
            let page: ThreadPage = api::get(&format!("/messages/{root}/thread")).await?;
            all.push(page.root);
            all.extend(page.replies);
        } else {
            let mut from = before;
            while all.len() < limit {
                let size = (limit - all.len()).min(100);
                let up_to = from.map(|seq| format!("&before={seq}")).unwrap_or_default();
                let mut page: MessagePage =
                    api::get(&format!("/chats/{chat}/messages?limit={size}{up_to}")).await?;
                from = page.messages.first().map(|m| m.seq);
                page.messages.append(&mut all);
                all = page.messages;
                if !page.has_older || from.is_none() {
                    break;
                }
            }
        }
        all.retain(|m| !m.deleted && m.kind != MessageKind::System && before.is_none_or(|seq| m.seq < seq));
        Ok(all.split_off(all.len().saturating_sub(limit)))
    }

    async fn send(self, text: String, files: Vec<FileId>, reply_to: Option<MessageId>) -> Reply<Value> {
        let room = self.place.room;
        let request = SendMessage {
            client_id: Uuid::new_v4(),
            body: text,
            reply_to,
            thread_root: self.place.thread_root,
            files,
        };
        let sent: Message = api::post(&format!("/chats/{}/messages", room.id), &request).await?;
        Ok(describe(&sent, self.app.my_id()))
    }

    async fn update_chat(self, changes: Changes) -> Reply<()> {
        let id = self.place.room.id;
        let Changes { title, about, muted, pinned, archived } = changes;
        if title.is_some() || about.is_some() {
            let request = UpdateChat { title, about, ..UpdateChat::default() };
            api::patch::<Chat>(&format!("/chats/{id}"), &request).await?;
        }
        if muted.is_some() || pinned.is_some() || archived.is_some() {
            let request = UpdateMembership { muted, pinned, archived };
            api::patch::<Chat>(&format!("/chats/{id}/me"), &request).await?;
        }
        self.app.refetch(id);
        Ok(())
    }
}

impl Changes {
    fn describe(&self) -> String {
        let setting = |on: Option<bool>, yes: &'static str, no: &'static str| {
            on.map(|on| if on { yes.to_owned() } else { no.to_owned() })
        };
        [
            self.title.as_ref().map(|title| t!("Name: {title}", title)),
            self.about.as_ref().map(|about| t!("Description: {about}", about)),
            setting(self.muted, t!("Mute it"), t!("Turn its notifications back on")),
            setting(self.pinned, t!("Pin it to the top of your chats"), t!("Unpin it from the top of your chats")),
            setting(self.archived, t!("Archive it"), t!("Take it out of the archive")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n")
    }
}

/// A message the way widgets see it.
pub fn describe(message: &Message, me: UserId) -> Value {
    let text = if message.body.is_empty() { typed(&message.gist()).to_owned() } else { message.body.clone() };
    json!({
        "id": message.id,
        "seq": message.seq,
        "text": text,
        "at": message.created_at,
        "author": message.who(),
        "authorId": message.sender.as_ref().map(|s| s.id),
        "mine": message.sender.as_ref().is_some_and(|s| s.id == me),
        "pinned": message.pinned,
        "edited": message.edited_at.is_some(),
        "replyTo": message.reply_to.as_ref().filter(|r| !r.deleted).map(|r| {
            json!({ "id": r.id, "author": r.who(), "text": typed(&r.text) })
        }),
        "reactions": message.reactions,
        "files": message.files.iter().map(|f| {
            json!({ "id": f.id, "name": f.name, "kind": f.kind, "size": f.size })
        }).collect::<Vec<_>>(),
    })
}

fn describe_chat(chat: &Chat) -> Value {
    json!({ "id": chat.id, "title": chat.title, "kind": chat.kind, "unread": chat.unread })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(name: &str, args: Value) -> Result<Call, String> {
        serde_json::from_value(json!({ "id": 7, "call": name, "args": args })).map_err(|e| e.to_string())
    }

    #[test]
    fn understands_what_the_frame_sends() {
        let id = Uuid::from_u128(1);
        let calls = [
            ("change", json!({ "data": [{ "op": "add", "key": "n", "by": 1 }], "mine": [] })),
            ("messages", json!({ "limit": 500 })),
            ("messages", json!({})),
            ("follow", json!({})),
            ("members", json!({})),
            ("picture", json!({ "file": id })),
            ("send", json!({ "text": "Hi" })),
            ("send_picture", json!({ "picture": "data:image/png;base64,AA==", "text": "", "name": "a.png" })),
            ("edit", json!({ "message": id, "text": "Hi" })),
            ("remove", json!({ "message": id })),
            ("react", json!({ "message": id, "emoji": "👍", "on": true })),
            ("pin", json!({ "message": id, "on": false })),
            ("forward", json!({ "message": id })),
            ("draft", json!({ "text": "Hi" })),
            ("show", json!({ "message": id })),
            ("ai", json!({ "prompt": "Hi" })),
            ("chats", json!({})),
            ("search", json!({ "text": "pizza" })),
            ("open_chat", json!({ "chat": id })),
            ("open_person", json!({ "person": id })),
            ("update_chat", json!({ "title": "Lake", "muted": true })),
            ("create_group", json!({ "title": "Lake", "people": [id] })),
            ("look", json!({ "mode": "dark" })),
            ("notify", json!({ "text": "Hi" })),
            ("open", json!({ "url": "https://example.com" })),
        ];
        // The frame and this list have to know the same functions.
        let frame = include_str!("../../../../server/src/frame.html");
        for (name, args) in calls {
            assert!(call(name, args).is_ok_and(|_| frame.contains(&format!("call(\"{name}\""))), "{name}");
        }
        for name in frame.split("call(\"").skip(1).filter_map(|rest| rest.split('"').next()) {
            let unknown = call(name, json!({})).is_err_and(|error| error.contains("unknown variant"));
            assert!(!unknown, "{name}");
        }
        assert!(call("steal", json!({})).is_err());
        assert!(call("send", json!({ "text": 3 })).is_err());
    }

    #[test]
    fn asks_before_reading_or_changing_anything() {
        let id = Uuid::from_u128(1);
        let right = |name: &str, args: Value| call(name, args).unwrap().right();
        assert_eq!(right("messages", json!({})), Some(Right::Read));
        assert_eq!(right("search", json!({ "text": "x" })), Some(Right::ReadAll));
        assert_eq!(right("send", json!({ "text": "x" })), Some(Right::Send));
        assert_eq!(right("change", json!({ "data": [], "mine": [] })), None, "that only concerns the widget");
        assert!(Right::Send.can_be_kept() && !Right::Send.is_reading());
        for (name, args) in [
            ("edit", json!({ "message": id, "text": "x" })),
            ("remove", json!({ "message": id })),
            ("update_chat", json!({})),
            ("create_group", json!({ "title": "x", "people": [] })),
            ("open", json!({ "url": "x" })),
        ] {
            assert!(right(name, args).is_some_and(|right| !right.can_be_kept()), "{name} is asked every time");
        }
        assert!(call("draft", json!({ "text": "x" })).unwrap().needs_a_press());
        // A yes in answer to a message means something else than a yes on its own, so the question shows both.
        assert_eq!(call("send", json!({ "text": "Yes", "reply_to": id })).unwrap().message(), Some(id));
        assert_eq!(call("send", json!({ "text": "Yes" })).unwrap().message(), None);
    }
}
