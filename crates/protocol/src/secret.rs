//! Secret chats. Two devices agree on keys that nobody else has. The server passes sealed messages from one to the other
//! and forgets them once they have arrived.

use serde::{Deserialize, Serialize};

use crate::{Millis, UserId, Uuid, user::UserBrief};

pub type SecretId = Uuid;

/// A sealed message can be this long. It is a little longer than what is inside.
pub const SEALED_MAX: usize = 64 * 1024;
/// So many messages wait for a device that is switched off.
pub const WAITING_MAX: i64 = 2_000;
/// Files are sealed as a whole, in the memory of the device.
pub const SECRET_FILE_MAX: i64 = 50 * 1024 * 1024;
/// How long sealed files stay on the server.
pub const SECRET_FILE_DAYS: i32 = 30;

/// Public keys of the device that begins.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Offer {
    /// Belongs to the device for good.
    pub identity: String,
    /// Belongs to this chat only.
    pub once: String,
}

/// What the other device answers: its key, and a first message that only the first device can open.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reply {
    pub identity: String,
    pub hello: String,
}

/// A secret chat as the server sees it, told to one of its two devices.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SecretChat {
    pub id: SecretId,
    /// The person at the other end.
    pub peer: UserBrief,
    /// This device began it.
    pub mine: bool,
    pub offer: Offer,
    /// Missing until somebody opens it at the other end.
    pub reply: Option<Reply>,
    pub created_at: Millis,
    /// What waits for this device, oldest first.
    pub waiting: Vec<Sealed>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Sealed {
    pub id: Uuid,
    pub text: String,
    pub at: Millis,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StartSecret {
    pub with: UserId,
    pub offer: Offer,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SendSealed {
    /// Picked by the device, so that sending twice does no harm.
    pub id: Uuid,
    pub text: String,
    /// Nothing that somebody has to be told about, for example that a message was read.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

/// These have arrived, so the server can forget them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Arrived {
    pub ids: Vec<Uuid>,
}
