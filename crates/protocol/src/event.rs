//! Realtime events that travel over the WebSocket.
//!
//! There are two kinds:
//! - **Durable**: [`ServerFrame::Event`]. Written to the database and numbered without gaps within each chat.
//!   A device that sees a gap knows it missed something and calls `POST /api/sync` for the rest, so losing the
//!   connection never loses a message.
//! - **Fleeting**: everything else (typing, presence, AI text as it streams). If it is lost, it is lost.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::{
    ChatId, MessageId, Millis, UserId, Uuid,
    ai::AiFrame,
    call::{Call, CallId, SeatId, Signal},
    card::Card,
    chat::{Member, Message, Role, ThreadInfo},
    user::UserBrief,
    widget::WidgetChange,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerFrame {
    Ready {
        user_id: UserId,
        server_time: Millis,
        /// The version of the app that this server hands out. A page that has been open for longer may be an older one.
        #[serde(default)]
        app: String,
    },
    Event {
        chat_id: ChatId,
        event: i64,
        data: Box<ChatEvent>,
    },
    Read {
        chat_id: ChatId,
        user_id: UserId,
        seq: i64,
    },
    Typing {
        chat_id: ChatId,
        thread_root: Option<MessageId>,
        user: UserBrief,
    },
    Presence {
        user_id: UserId,
        online: bool,
        last_seen: Option<Millis>,
    },
    /// Something about my own chat list changed (I was added to a group, muted a chat on another device…).
    ChatChanged {
        chat_id: ChatId,
    },
    ChatGone {
        chat_id: ChatId,
    },
    Ai(AiFrame),
    /// Someone pressed something in a widget.
    WidgetChanged {
        chat_id: ChatId,
        message_id: MessageId,
        change: WidgetChange,
    },
    ActivityChanged {
        unread: i64,
    },
    /// The call in a chat is different now. Without one, it is over.
    Call {
        chat_id: ChatId,
        call: Option<Box<Call>>,
    },
    /// Another device in a call has something to say to one of mine.
    Signal {
        call: CallId,
        from: SeatId,
        to: SeatId,
        signal: Signal,
    },
    /// Something is new in my secret chats.
    SecretChanged,
    /// The messages that I want to send later in this chat are different now.
    LaterChanged {
        chat_id: ChatId,
        /// One was sent to myself, so it was meant to remind me.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reminder: Option<Box<Message>>,
    },
    /// My plugins changed on another device.
    PluginsChanged,
    /// This session was signed out from elsewhere.
    SignedOut,
    Pong,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientFrame {
    Typing {
        chat_id: ChatId,
        #[serde(default)]
        thread_root: Option<MessageId>,
    },
    /// Still in a call.
    InCall {
        seat: SeatId,
    },
    Ping,
}

/// A durable change in a chat. Holds nothing that differs from one viewer to the next.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ChatEvent {
    MessageNew {
        message: Box<Message>,
        /// The new state of the root message when this one is a reply in its thread.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<ThreadInfo>,
    },
    MessageEdited {
        message_id: MessageId,
        body: String,
        edited_at: Millis,
    },
    MessageDeleted {
        message_id: MessageId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread_root: Option<MessageId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        thread: Option<ThreadInfo>,
    },
    CardUpdated {
        message_id: MessageId,
        card: Card,
    },
    ReactionChanged {
        message_id: MessageId,
        user_id: UserId,
        emoji: String,
        added: bool,
        count: i64,
    },
    PinChanged {
        message_id: MessageId,
        pinned: bool,
    },
    MemberJoined {
        member: Box<Member>,
        member_count: i32,
    },
    MemberLeft {
        user_id: UserId,
        member_count: i32,
    },
    RoleChanged {
        user_id: UserId,
        role: Role,
    },
    /// The name, description, picture or AI permission of the chat changed.
    ChatUpdated,
}

/// A device tells which event it already has in each chat.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncRequest {
    pub have: HashMap<ChatId, i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SyncResponse {
    pub missed: Vec<MissedEvent>,
    /// Too far behind: loading these chats from scratch is quicker.
    pub reload: Vec<ChatId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissedEvent {
    pub chat_id: ChatId,
    pub event: i64,
    pub data: ChatEvent,
}

/// Identifies one AI run.
pub type RunId = Uuid;
