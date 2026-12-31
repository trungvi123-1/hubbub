use serde::{Deserialize, Serialize};

use crate::{FileId, Millis, SessionId, UserId};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub username: String,
    pub display_name: String,
    #[serde(default)]
    pub bio: String,
    pub avatar: Option<FileId>,
    #[serde(default)]
    pub online: bool,
    pub last_seen: Option<Millis>,
    /// Not a person: something answers by itself, see [`crate::bot`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
}

/// The short version that travels with every message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UserBrief {
    pub id: UserId,
    pub username: String,
    pub name: String,
    pub avatar: Option<FileId>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
}

impl From<&User> for UserBrief {
    fn from(user: &User) -> Self {
        Self {
            id: user.id,
            username: user.username.clone(),
            name: user.display_name.clone(),
            avatar: user.avatar,
            bot: user.bot,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Me {
    pub user: User,
    /// Whether they have connected an AI of their own.
    pub has_ai: bool,
    pub unread_activity: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Register {
    pub username: String,
    pub display_name: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Login {
    pub username: String,
    pub password: String,
    /// Also connects the Google account they have just shown, so that it is enough from then on.
    #[serde(default)]
    pub connect_google: bool,
}

/// What the sign-in screen can offer.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignInOptions {
    /// Strangers can create accounts.
    pub signup: bool,
    pub google: bool,
}

/// Someone who came with Google and has no account here yet.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Newcomer {
    pub name: String,
    pub email: String,
    /// A suggestion that nobody has taken so far.
    pub username: String,
}

/// Creates the account of a [`Newcomer`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Join {
    pub username: String,
    pub display_name: String,
}

/// The ways in which I can sign in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MyLogins {
    pub password: bool,
    /// The address of my Google account, when one is connected.
    pub google: Option<String>,
    /// This server lets people sign in with Google.
    pub google_offered: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateProfile {
    pub display_name: Option<String>,
    pub bio: Option<String>,
    pub avatar: Option<FileId>,
    #[serde(default)]
    pub remove_avatar: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangePassword {
    /// Empty for the first one. Then I have to show my Google account instead.
    #[serde(default)]
    pub current: String,
    pub new: String,
}

/// A device that is signed in.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: SessionId,
    pub device: String,
    pub ip: String,
    pub created_at: Millis,
    pub last_used_at: Millis,
    pub current: bool,
}
