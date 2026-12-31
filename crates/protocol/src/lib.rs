//! The common language of the Hubbub server and its app.
//!
//! Both sides use these types, so changing a field on one side and forgetting the other is a compile error
//! instead of a bug someone meets in the middle of a conversation.

pub mod ai;
pub mod bot;
pub mod call;
pub mod card;
pub mod chat;
pub mod event;
pub mod file;
pub mod lang;
pub mod plugin;
pub mod push;
pub mod richtext;
pub mod secret;
pub mod text;
pub mod user;
pub mod widget;

use serde::{Deserialize, Serialize};
pub use uuid::Uuid;

pub type UserId = Uuid;
pub type ChatId = Uuid;
pub type MessageId = Uuid;
pub type FileId = Uuid;
pub type SessionId = Uuid;

/// A point in time: milliseconds since 1970-01-01 UTC.
pub type Millis = i64;

/// Shared limits, so the app can stop early exactly what the server would refuse.
pub mod limits {
    pub const USERNAME_MIN: usize = 3;
    pub const USERNAME_MAX: usize = 24;
    pub const PASSWORD_MIN: usize = 8;
    pub const PASSWORD_MAX: usize = 128;
    pub const DISPLAY_NAME_MAX: usize = 48;
    pub const BIO_MAX: usize = 200;
    pub const TITLE_MAX: usize = 64;
    pub const ABOUT_MAX: usize = 300;
    pub const MESSAGE_MAX: usize = 8_000;
    /// Assistants write long answers with code in them, so they get more room.
    pub const ASSISTANT_MESSAGE_MAX: usize = 60_000;
    pub const FILES_PER_MESSAGE: usize = 10;
    /// So many messages of one person can wait for their time in one chat.
    pub const LATER_PER_CHAT: i64 = 100;
    pub const LATER_DAYS: i64 = 366;
    pub const FILE_MAX_BYTES: i64 = 2 * 1024 * 1024 * 1024;
    /// Larger files travel in parts of this size. Buckets want at least 5 MB, and some proxies let no more than 100 MB
    /// through at once.
    pub const PART_BYTES: i64 = 8 * 1024 * 1024;
    pub const PHOTO_MAX_BYTES: i64 = 20 * 1024 * 1024;
    pub const GROUP_MAX_INVITE: usize = 100;
    /// Everyone in a space is in all of its open channels, so their number counts for every newcomer.
    pub const CHANNELS_MAX: usize = 100;
    pub const SECTIONS_MAX: usize = 30;
    /// How many bots one person can have.
    pub const BOTS_MAX: usize = 20;
    pub const BOT_REPLIES_MAX: usize = 60;
    /// What can call for one answer, and how many answers there are to pick from.
    pub const BOT_CHOICES_MAX: usize = 20;
    /// The length of the words that call for an answer.
    pub const BOT_WORDS_MAX: usize = 60;
    pub const BOT_TEXT_MAX: usize = 2_000;
    pub const BOT_INSTRUCTIONS_MAX: usize = 6_000;
    pub const BOT_ALARMS_MAX: usize = 30;
    pub const BOT_PLUGINS_MAX: usize = 12;
    /// Answers of the AI on one day.
    pub const BOT_DAILY_MAX: u32 = 1_000;
    /// A group with more members is a crowd: nobody is told who is typing, who has read what, and who comes and goes.
    pub const CROWD: i32 = 200;
    /// In groups that are even larger, only mentions ring.
    pub const LOUD_MAX: i32 = 1_000;
    /// So many members come at once.
    pub const MEMBERS_PAGE: usize = 500;
    pub const PLUGIN_SOURCE_MAX: usize = 32 * 1024;
    pub const PLUGIN_WASM_MAX: usize = 2 * 1024 * 1024;
    pub const AI_INSTRUCTIONS_MAX: usize = 2_000;
}

/// The body of every error the API returns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ApiErrorBody {
    /// A stable code for programs, such as `username_taken`.
    pub code: String,
    /// A sentence for people.
    pub message: String,
}
