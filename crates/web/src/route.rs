//! The address of every screen. Opening it again leads back to the same place.

use std::cmp::Ordering;

use hubbub_protocol::{ChatId, MessageId, Uuid};

use crate::motion::Change;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Profile,
    Ai,
    Look,
    Language,
    Alerts,
    Devices,
    About,
}

impl Tab {
    pub const ALL: [Self; 7] =
        [Self::Profile, Self::Ai, Self::Look, Self::Language, Self::Alerts, Self::Devices, Self::About];

    pub fn label(self) -> &'static str {
        match self {
            Self::Profile => t!("Profile"),
            Self::Ai => t!("Your AI"),
            Self::Look => t!("Appearance"),
            Self::Language => t!("Language"),
            Self::Alerts => t!("Notifications"),
            Self::Devices => t!("Devices and sign-in"),
            Self::About => t!("About Hubbub"),
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Ai => "ai",
            Self::Look => "appearance",
            Self::Language => "language",
            Self::Alerts => "notifications",
            Self::Devices => "devices",
            Self::About => "about",
        }
    }
}

/// The panel to the right of a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Thread(MessageId),
    /// Asking my AI about this chat in private.
    Ask,
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Home,
    Chat {
        id: ChatId,
        side: Option<Side>,
        at: Option<i64>,
    },
    Secret(Uuid),
    /// The list of channels in a space.
    Space(ChatId),
    /// What a space is about, and who is in it.
    SpaceInfo(ChatId),
    Activity,
    Settings(Option<Tab>),
    Plugins,
    /// Writing a new plugin, or changing an existing one.
    Workshop(Option<Uuid>),
    /// My bots.
    Bots,
    /// Making a bot, or changing one.
    Bot(Option<Uuid>),
    Invite(String),
}

impl Route {
    pub fn chat(id: ChatId) -> Self {
        Self::Chat { id, side: None, at: None }
    }

    pub fn side(id: ChatId, side: Side) -> Self {
        Self::Chat { id, side: Some(side), at: None }
    }

    pub fn message(id: ChatId, seq: i64) -> Self {
        Self::Chat { id, side: None, at: Some(seq) }
    }

    pub fn chat_id(&self) -> Option<ChatId> {
        match self {
            Self::Chat { id, .. } => Some(*id),
            _ => None,
        }
    }

    pub fn secret_id(&self) -> Option<Uuid> {
        match self {
            Self::Secret(id) => Some(*id),
            _ => None,
        }
    }

    /// How far in it is, on a phone that shows one thing at a time.
    fn depth(&self) -> u8 {
        match self {
            Self::Home | Self::Space(_) => 0,
            Self::Chat { side: Some(_), .. } | Self::Settings(Some(_)) | Self::Workshop(_) | Self::Bot(_) => 2,
            _ => 1,
        }
    }

    /// How the page moves on the way to another one. `narrow`: one thing at a time.
    pub fn change_to(&self, next: &Self, narrow: bool) -> Option<Change> {
        let chat = |route: &Self| if let Self::Chat { id, side, .. } = route { Some((*id, *side)) } else { None };
        let (from, to) = (chat(self), chat(next));
        // Another message in the same chat: that is a matter of scrolling.
        if self == next || (from.is_some() && from == to) {
            return None;
        }
        Some(match (narrow, from, to) {
            (true, ..) => match next.depth().cmp(&self.depth()) {
                Ordering::Greater => Change::Deeper,
                Ordering::Less => Change::Back,
                Ordering::Equal => Change::Page,
            },
            (false, Some((a, from)), Some((b, to))) if a == b && from.is_some() != to.is_some() => Change::Panel,
            _ => Change::Page,
        })
    }

    pub fn parse(path: &str, query: &str) -> Self {
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        let at = query.trim_start_matches('?').split('&').find_map(|p| p.strip_prefix("message=")?.parse().ok());
        match parts[..] {
            ["c", id, ref rest @ ..] => {
                let Ok(id) = id.parse() else { return Self::Home };
                let side = match rest {
                    ["thread", root] => root.parse().ok().map(Side::Thread),
                    ["ask"] => Some(Side::Ask),
                    ["info"] => Some(Side::Info),
                    _ => None,
                };
                Self::Chat { id, side, at }
            }
            ["s", id] => id.parse().map_or(Self::Home, Self::Secret),
            ["space", id] => id.parse().map_or(Self::Home, Self::Space),
            ["space", id, "about"] => id.parse().map_or(Self::Home, Self::SpaceInfo),
            ["activity"] => Self::Activity,
            ["settings"] => Self::Settings(None),
            ["settings", slug] => Self::Settings(Tab::ALL.into_iter().find(|t| t.slug() == slug)),
            ["plugins"] => Self::Plugins,
            ["studio"] => Self::Workshop(None),
            ["studio", id] => Self::Workshop(id.parse().ok()),
            ["bots"] => Self::Bots,
            ["bots", id] => Self::Bot(id.parse().ok()),
            ["invite", code] => Self::Invite(code.to_owned()),
            _ => Self::Home,
        }
    }

    pub fn href(&self) -> String {
        match self {
            Self::Home => "/".into(),
            Self::Chat { id, side, at } => {
                let side = match side {
                    None => String::new(),
                    Some(Side::Thread(root)) => format!("/thread/{root}"),
                    Some(Side::Ask) => "/ask".into(),
                    Some(Side::Info) => "/info".into(),
                };
                let at = at.map(|seq| format!("?message={seq}")).unwrap_or_default();
                format!("/c/{id}{side}{at}")
            }
            Self::Secret(id) => format!("/s/{id}"),
            Self::Space(id) => format!("/space/{id}"),
            Self::SpaceInfo(id) => format!("/space/{id}/about"),
            Self::Activity => "/activity".into(),
            Self::Settings(None) => "/settings".into(),
            Self::Settings(Some(tab)) => format!("/settings/{}", tab.slug()),
            Self::Plugins => "/plugins".into(),
            Self::Workshop(None) => "/studio".into(),
            Self::Workshop(Some(id)) => format!("/studio/{id}"),
            Self::Bots => "/bots".into(),
            Self::Bot(None) => "/bots/new".into(),
            Self::Bot(Some(id)) => format!("/bots/{id}"),
            Self::Invite(code) => format!("/invite/{code}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_route_survives_a_reload() {
        let id = Uuid::from_u128(7);
        let routes = [
            Route::Home,
            Route::chat(id),
            Route::side(id, Side::Ask),
            Route::side(id, Side::Info),
            Route::Secret(id),
            Route::Space(id),
            Route::SpaceInfo(id),
            Route::side(id, Side::Thread(Uuid::from_u128(9))),
            Route::message(id, 128),
            Route::Activity,
            Route::Settings(None),
            Route::Plugins,
            Route::Workshop(None),
            Route::Workshop(Some(id)),
            Route::Bots,
            Route::Bot(None),
            Route::Bot(Some(id)),
            Route::Invite("aB3-_x".into()),
        ];
        for route in routes.into_iter().chain(Tab::ALL.map(|t| Route::Settings(Some(t)))) {
            let href = route.href();
            let (path, query) = href.split_once('?').unwrap_or((&href, ""));
            assert_eq!(Route::parse(path, query), route, "{href}");
        }
    }

    #[test]
    fn pages_move_the_way_they_lead() {
        let (a, b) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let info = Route::side(a, Side::Info);
        for (from, to, narrow, wide) in [
            (Route::Home, Route::chat(a), Change::Deeper, Change::Page),
            (Route::chat(a), Route::Space(b), Change::Back, Change::Page),
            (Route::chat(a), Route::chat(b), Change::Page, Change::Page),
            (Route::chat(a), info.clone(), Change::Deeper, Change::Panel),
            (info.clone(), Route::chat(a), Change::Back, Change::Panel),
            (info.clone(), Route::side(a, Side::Ask), Change::Page, Change::Page),
            (info.clone(), Route::chat(b), Change::Back, Change::Page),
            (Route::Settings(None), Route::Settings(Some(Tab::Look)), Change::Deeper, Change::Page),
        ] {
            assert_eq!(from.change_to(&to, true), Some(narrow), "{from:?} to {to:?} on a phone");
            assert_eq!(from.change_to(&to, false), Some(wide), "{from:?} to {to:?}");
        }
        assert_eq!(Route::chat(a).change_to(&Route::message(a, 9), false), None);
        assert_eq!(Route::Home.change_to(&Route::Home, true), None);
    }

    #[test]
    fn nonsense_goes_home() {
        for path in ["/c/not-an-id", "/whatever", "//", "/c", "/space/x", "/space"] {
            assert_eq!(Route::parse(path, ""), Route::Home, "{path}");
        }
    }
}
