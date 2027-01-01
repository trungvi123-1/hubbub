//! Calls. Sound and pictures go straight from device to device and are encrypted between them. The server introduces the
//! devices to each other, and passes on what they cannot send directly.

use serde::{Deserialize, Serialize};

use crate::{ChatId, Millis, UserId, Uuid, user::UserBrief};

pub type CallId = Uuid;
/// One device in a call. It picks the number itself.
pub type SeatId = Uuid;

/// Every device sends its sound and pictures to every other one, so more of them would be too much for a phone.
pub const SEATS_MAX: usize = 8;
/// How often a device says that it is still in the call.
pub const BEAT_SECONDS: u32 = 15;
/// How long it rings, in seconds.
pub const RING_SECONDS: i64 = 45;

/// A call that is going on in a chat.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Call {
    pub id: CallId,
    pub chat_id: ChatId,
    /// Whether it began as a video call.
    pub video: bool,
    pub started_by: UserId,
    pub started_at: Millis,
    /// Since when at least two people talk. Until then it rings.
    pub answered_at: Option<Millis>,
    pub seats: Vec<Seat>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Seat {
    pub id: SeatId,
    pub user: UserBrief,
    #[serde(flatten)]
    pub on: Sending,
}

/// What a device sends right now.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Sending {
    #[serde(default)]
    pub sound: bool,
    #[serde(default)]
    pub camera: bool,
    #[serde(default)]
    pub screen: bool,
}

/// Starts a call, or joins the one that is going on.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinCall {
    pub seat: SeatId,
    pub video: bool,
    #[serde(flatten)]
    pub on: Sending,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JoinedCall {
    pub call: Call,
    pub ice: Vec<IceServer>,
    /// Only talk through the relay, so that nobody learns the address of anybody else.
    #[serde(default)]
    pub relay_only: bool,
    /// Devices that find no way to each other may send everything through this server, see [`RelayAsk`].
    #[serde(default)]
    pub through_server: bool,
}

/// What a device tells the server while its sound and pictures go through it. The packets themselves are binary: the first
/// byte says what is inside (see [`is_sound`]), and the rest only the other devices can read. The server puts the 16
/// bytes of the sender's seat in front.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "r", rename_all = "snake_case")]
pub enum RelayAsk {
    /// From now on, packets go to these seats.
    To { seats: Vec<SeatId> },
    /// Something for one other device. The server does not look at it.
    Say { to: SeatId, text: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "r", rename_all = "snake_case")]
pub enum RelayNews {
    /// Who else can be reached through the server right now.
    Here {
        seats: Vec<SeatId>,
    },
    Said {
        from: SeatId,
        text: String,
    },
}

/// Whether the packet with this first byte is sound. The lowest two bits are the place in the call: voice, camera, screen,
/// and what the shared screen plays.
pub fn is_sound(kind: u8) -> bool {
    matches!(kind & 3, 0 | 3)
}

/// Helps two devices find a way to each other, in the form that browsers use.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IceServer {
    pub urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

/// What two devices tell each other before they can talk directly.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "s", rename_all = "snake_case")]
pub enum Signal {
    Offer { sdp: String },
    Answer { sdp: String },
    Candidates { list: Vec<Candidate> },
}

/// A way to reach a device.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candidate {
    pub candidate: String,
    pub mid: Option<String>,
    pub line: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendSignal {
    pub from: SeatId,
    pub to: SeatId,
    pub signal: Signal,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaveCall {
    pub seat: SeatId,
}
