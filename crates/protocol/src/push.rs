//! Notifications while Hubbub is closed.

use serde::{Deserialize, Serialize};

use crate::Millis;

/// What a browser needs to know before it can subscribe.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushKey {
    pub key: String,
}

/// What a browser says about itself after subscribing, in the form that browsers use.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Subscribe {
    pub endpoint: String,
    pub keys: SubscribeKeys,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscribeKeys {
    pub p256dh: String,
    pub auth: String,
}

/// One notification. `static/sw.js` shows it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushNote {
    pub title: String,
    pub body: String,
    /// A new note replaces the last one with the same tag.
    pub tag: String,
    /// What to open when somebody taps it.
    pub url: String,
    pub at: Millis,
    /// A call that rings for so many seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rings: Option<i64>,
}
