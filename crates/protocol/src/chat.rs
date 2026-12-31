use serde::{Deserialize, Serialize};

use crate::{
    ChatId, FileId, MessageId, Millis, UserId, Uuid,
    card::Card,
    file::{FileInfo, FileKind, clock},
    richtext, t,
    text::ellipsize,
    user::{User, UserBrief},
};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ChatKind {
    /// Saved messages: only me.
    Saved,
    /// Talking to my own AI.
    Assistant,
    Direct,
    Group,
    /// Broadcast channel: only admins post, everyone replies in threads.
    Channel,
    /// Groups inside a group: it holds groups and channels, and nobody writes in the space itself.
    Space,
}

impl ChatKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Saved => "saved",
            Self::Assistant => "assistant",
            Self::Direct => "direct",
            Self::Group => "group",
            Self::Channel => "channel",
            Self::Space => "space",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "saved" => Self::Saved,
            "assistant" => Self::Assistant,
            "direct" => Self::Direct,
            "group" => Self::Group,
            "channel" => Self::Channel,
            "space" => Self::Space,
            _ => return None,
        })
    }

    /// Has members and admins.
    pub fn is_community(self) -> bool {
        matches!(self, Self::Group | Self::Channel | Self::Space)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Member,
    Admin,
    Owner,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Member => "member",
            Self::Admin => "admin",
            Self::Owner => "owner",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "member" => Self::Member,
            "admin" => Self::Admin,
            "owner" => Self::Owner,
            _ => return None,
        })
    }

    pub fn can_manage(self) -> bool {
        self >= Self::Admin
    }
}

/// A chat as seen by the person looking at it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Chat {
    pub id: ChatId,
    pub kind: ChatKind,
    pub title: String,
    #[serde(default)]
    pub about: String,
    /// Public name (`@name`). With a name, anyone can find it and join.
    pub handle: Option<String>,
    pub avatar: Option<FileId>,
    /// The other person, in direct chats only.
    pub peer: Option<User>,
    pub role: Role,
    pub member_count: i32,
    /// Number of the newest message.
    pub last_seq: i64,
    /// Number of the newest event, to notice when some were missed.
    pub last_event: i64,
    pub last_message: Option<MessagePreview>,
    pub read_seq: i64,
    /// How far the others have read, for the second tick.
    pub peers_read_seq: i64,
    pub unread: i64,
    pub mentions: i64,
    pub muted: bool,
    pub pinned: bool,
    pub archived: bool,
    /// Whether admins let members' AI, plugins and widgets read messages here.
    pub ai_allowed: bool,
    pub can_post: bool,
    /// There are bots here, so there may be more commands than those of Hubbub and of my plugins.
    #[serde(default)]
    pub bots: bool,
    /// Set for the channels inside a space.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<InSpace>,
    /// The headings of a space, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<Section>,
    pub created_at: Millis,
}

/// Where a channel stands in its space.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct InSpace {
    pub id: ChatId,
    /// The heading above it. Channels without one come first.
    pub section: Option<Uuid>,
    pub position: i32,
    /// Only for the people who were added to it, and for the owner of the space. Everyone in the space is in all the
    /// others.
    pub private: bool,
}

/// A heading in the list of a space.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Section {
    pub id: Uuid,
    pub title: String,
}

impl Chat {
    /// When something happened here last. Lists are sorted by it.
    pub fn last_at(&self) -> Millis {
        self.last_message.as_ref().map_or(self.created_at, |message| message.created_at)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MessagePreview {
    pub id: MessageId,
    pub seq: i64,
    pub sender: Option<UserBrief>,
    /// Empty when the message has no words, see [`in_words`].
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemNote>,
    pub created_at: Millis,
}

impl MessagePreview {
    pub fn words(&self) -> String {
        self.system.as_ref().map_or_else(|| in_words(&self.text).to_owned(), SystemNote::describe)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Member {
    pub user: User,
    pub role: Role,
    pub joined_at: Millis,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Text,
    System,
    /// The AI's answer in the assistant chat.
    Assistant,
}

impl MessageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::System => "system",
            Self::Assistant => "assistant",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "text" => Self::Text,
            "system" => Self::System,
            "assistant" => Self::Assistant,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub id: MessageId,
    pub chat_id: ChatId,
    pub seq: i64,
    pub kind: MessageKind,
    pub sender: Option<UserBrief>,
    pub body: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<ReplyPreview>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_root: Option<MessageId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<ThreadInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwarded_from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<Via>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<Card>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<SystemNote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub deleted: bool,
    pub edited_at: Option<Millis>,
    pub created_at: Millis,
    /// Chosen by the sending device, to match the message it sent with the one that comes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<Uuid>,
}

impl Message {
    pub fn who(&self) -> &str {
        author(self.kind, self.sender.as_ref().map(|s| s.name.as_str()))
    }

    /// One line that stands for the whole message, in the reader's language.
    pub fn preview(&self) -> String {
        if let Some(note) = &self.system {
            return note.describe();
        }
        in_words(&self.gist()).to_owned()
    }

    /// Like [`gist`].
    pub fn gist(&self) -> String {
        if let Some(SystemNote::Call { .. }) = self.system {
            return CALLED.to_owned();
        }
        let file = self.files.first().map(|f| (f.kind, f.name.as_str()));
        let card = self.card.as_ref().and_then(|card| match (&card.title, &self.via) {
            (Some(title), _) => Some(title),
            (None, Some(Via::Plugin { name, .. } | Via::Widget { name, .. })) => Some(name),
            _ => None,
        });
        gist(&self.body, card.map(String::as_str), file)
    }
}

/// One line that stands for a whole message in chat lists, notifications and Activity.
///
/// `card` is the title of a card or, without one, the name of its plugin. Photos alone give an empty text, and voice
/// messages [`SPOKEN`]. It travels like that, so every device names it in its own language with [`in_words`].
pub fn gist(body: &str, card: Option<&str>, file: Option<(FileKind, &str)>) -> String {
    let text = ellipsize(&richtext::plain(body), 140);
    if !text.is_empty() {
        return text;
    }
    if let Some(name) = card {
        return ellipsize(name, 140);
    }
    match file {
        Some((FileKind::File, name)) => ellipsize(name, 80),
        Some((FileKind::Voice, _)) => SPOKEN.to_owned(),
        _ => String::new(),
    }
}

/// Stands for a voice message. Nobody can type it.
const SPOKEN: &str = "\u{1}";
/// Stands for a call.
pub const CALLED: &str = "\u{2}";

/// The words in it, for programs. Photos, voice messages and calls have none.
pub fn typed(gist: &str) -> &str {
    if matches!(gist, SPOKEN | CALLED) { "" } else { gist }
}

pub fn in_words(gist: &str) -> &str {
    match gist {
        "" => t!("Photo"),
        SPOKEN => t!("Voice message"),
        CALLED => t!("Call"),
        _ => gist,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReplyPreview {
    pub id: MessageId,
    pub seq: i64,
    pub kind: MessageKind,
    pub sender_name: Option<String>,
    /// Empty when the message has no words, see [`in_words`].
    pub text: String,
    #[serde(default)]
    pub deleted: bool,
}

impl ReplyPreview {
    pub fn who(&self) -> &str {
        author(self.kind, self.sender_name.as_deref())
    }

    pub fn words(&self) -> &str {
        if self.deleted { t!("This message was deleted") } else { in_words(&self.text) }
    }
}

/// The name shown for whoever wrote a message.
fn author(kind: MessageKind, name: Option<&str>) -> &str {
    match (kind, name) {
        (MessageKind::Assistant, _) => t!("Assistant"),
        (_, Some(name)) => name,
        (_, None) => t!("Deleted account"),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ThreadInfo {
    pub replies: i32,
    pub last_reply_at: Option<Millis>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: String,
    pub count: i64,
    #[serde(default)]
    pub mine: bool,
}

/// The tool that made the message. Always shown, so nobody takes it for the person.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Via {
    Ai {
        model: String,
    },
    Plugin {
        name: String,
        icon: String,
    },
    /// Made right in the chat, without a plugin behind it.
    Widget {
        name: String,
        icon: String,
    },
}

/// A system note. Stored as data; the app turns it into a sentence in the reader's language.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum SystemNote {
    Created {
        by: String,
    },
    Added {
        by: String,
        names: Vec<String>,
    },
    Joined {
        name: String,
    },
    Left {
        name: String,
    },
    Removed {
        by: String,
        name: String,
    },
    Renamed {
        by: String,
        title: String,
    },
    /// This group became the first channel of a space.
    Moved {
        by: String,
        space: String,
    },
    Pinned {
        by: String,
    },
    AiAllowed {
        by: String,
        allowed: bool,
    },
    /// Part of a message from whoever called. Without a length, nobody answered.
    Call {
        video: bool,
        millis: Option<i64>,
    },
}

impl SystemNote {
    pub fn describe(&self) -> String {
        match self {
            Self::Created { by } => t!("{by} started this chat", by),
            Self::Added { by, names } => t!("{by} added {names}", by, names = names.join(", ")),
            Self::Joined { name } => t!("{name} joined", name),
            Self::Left { name } => t!("{name} left", name),
            Self::Removed { by, name } => t!("{by} removed {name}", by, name),
            Self::Renamed { by, title } => t!("{by} changed the name to “{title}”", by, title),
            Self::Moved { by, space } => t!("{by} made this a channel in {space}", by, space),
            Self::Pinned { by } => t!("{by} pinned a message", by),
            Self::AiAllowed { by, allowed: true } => {
                t!("{by} let members’ AI, plugins and widgets read this chat", by)
            }
            Self::AiAllowed { by, allowed: false } => {
                t!("{by} stopped AI, plugins and widgets from reading this chat", by)
            }
            Self::Call { video: false, millis: Some(ms) } => t!("Call, {length}", length = clock(*ms)),
            Self::Call { video: true, millis: Some(ms) } => t!("Video call, {length}", length = clock(*ms)),
            Self::Call { video: false, millis: None } => t!("Missed call").to_owned(),
            Self::Call { video: true, millis: None } => t!("Missed video call").to_owned(),
        }
    }
}

// ---- Requests from the app ----

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateChat {
    pub kind: ChatKind,
    pub title: String,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub handle: Option<String>,
    #[serde(default)]
    pub members: Vec<UserId>,
    /// Makes it a channel of this space.
    #[serde(default)]
    pub space: Option<ChatId>,
    /// The heading to put it under.
    #[serde(default)]
    pub section: Option<Uuid>,
    /// Only for `members`, not for everyone in the space.
    #[serde(default)]
    pub private: bool,
    /// What a new space starts with.
    #[serde(default)]
    pub channels: Vec<FirstChannel>,
}

impl CreateChat {
    /// Everything else is empty.
    pub fn new(kind: ChatKind) -> Self {
        Self {
            kind,
            title: String::new(),
            about: String::new(),
            handle: None,
            members: Vec::new(),
            space: None,
            section: None,
            private: false,
            channels: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FirstChannel {
    pub kind: ChatKind,
    pub title: String,
    /// The heading above it, empty for none.
    #[serde(default)]
    pub section: String,
}

/// The list of a space the way an admin wants it, from top to bottom.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArrangeSpace {
    pub sections: Vec<Section>,
    pub channels: Vec<Arranged>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Arranged {
    pub id: ChatId,
    pub section: Option<Uuid>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateChat {
    pub title: Option<String>,
    pub about: Option<String>,
    /// An empty string removes the public name.
    pub handle: Option<String>,
    pub avatar: Option<FileId>,
    pub ai_allowed: Option<bool>,
}

/// My own settings for a chat.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct UpdateMembership {
    pub muted: Option<bool>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddMembers {
    pub user_ids: Vec<UserId>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SetRole {
    pub role: Role,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invite {
    pub code: String,
}

/// What outsiders see before they join.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatCard {
    pub id: ChatId,
    pub kind: ChatKind,
    pub title: String,
    pub about: String,
    pub handle: Option<String>,
    pub avatar: Option<FileId>,
    pub member_count: i32,
    pub joined: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SendMessage {
    pub client_id: Uuid,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub reply_to: Option<MessageId>,
    #[serde(default)]
    pub thread_root: Option<MessageId>,
    #[serde(default)]
    pub files: Vec<FileId>,
}

/// Asks the server to send a message at some later time.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendLater {
    pub message: SendMessage,
    pub at: Millis,
}

/// A message of mine that waits for its time.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Later {
    pub id: Uuid,
    pub body: String,
    pub files: Vec<FileInfo>,
    pub in_thread: bool,
    pub at: Millis,
    /// Could not be sent, for example because I may not write there any more.
    pub failed: bool,
}

impl Later {
    /// What it says, on one line.
    pub fn preview(&self) -> String {
        if self.body.is_empty() {
            let names: Vec<&str> = self.files.iter().map(|f| f.name.as_str()).collect();
            return names.join(", ");
        }
        richtext::plain(&self.body)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChangeLater {
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub at: Option<Millis>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditMessage {
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Forward {
    pub to: Vec<ChatId>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct MarkRead {
    pub seq: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessagePage {
    /// Oldest first.
    pub messages: Vec<Message>,
    pub has_older: bool,
    pub has_newer: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThreadPage {
    pub root: Message,
    pub replies: Vec<Message>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub message: Message,
    pub chat_title: String,
    pub chat_kind: ChatKind,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    Mention,
    ThreadReply,
    Reaction,
}

impl ActivityKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mention => "mention",
            Self::ThreadReply => "thread_reply",
            Self::Reaction => "reaction",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "mention" => Self::Mention,
            "thread_reply" => Self::ThreadReply,
            "reaction" => Self::Reaction,
            _ => return None,
        })
    }
}

/// A line in Activity: someone mentioned me, replied to me or reacted to me.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Activity {
    pub id: Uuid,
    pub kind: ActivityKind,
    pub actor: UserBrief,
    pub chat_id: ChatId,
    pub chat_title: String,
    pub message_id: MessageId,
    pub message_seq: i64,
    pub thread_root: Option<MessageId>,
    pub text: String,
    pub emoji: Option<String>,
    pub created_at: Millis,
    pub unread: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_say_what_is_inside() {
        assert_eq!(gist("**Hi** everyone", None, None), "Hi everyone");
        assert_eq!(gist("", Some("Lunch?"), None), "Lunch?");
        assert_eq!(
            gist("", None, Some((FileKind::Photo, "IMG_1.jpg"))),
            "",
            "named later, by the device that shows it"
        );
        assert_eq!(gist("", None, Some((FileKind::File, "Report: Q4.pdf"))), "Report: Q4.pdf");
        assert_eq!(in_words(""), "Photo");
        assert_eq!(in_words(&gist("", None, Some((FileKind::Voice, "voice.webm")))), "Voice message");
        assert_eq!(gist("Listen!", None, Some((FileKind::Voice, "voice.webm"))), "Listen!");
    }
}
