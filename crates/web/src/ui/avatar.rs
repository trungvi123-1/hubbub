//! Pictures of people and places. People have one sharp corner like a speech bubble, groups and channels are square.

use hubbub_protocol::{
    FileId, Uuid,
    chat::{Chat, ChatKind},
    text::initials,
    user::{User, UserBrief},
};
use leptos::prelude::*;

use super::{Glyph, Icon};
use crate::state::{Room, use_app};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Size {
    Small,
    #[default]
    Normal,
    Large,
}

#[derive(Clone, PartialEq)]
pub enum Face {
    Person {
        id: Uuid,
        name: String,
        photo: Option<FileId>,
    },
    Place {
        id: Uuid,
        name: String,
        photo: Option<FileId>,
    },
    /// Saved messages and the assistant.
    Mark(Icon),
    /// A channel in a space. The space has the picture, its channels only a sign.
    Sign(Icon),
}

impl From<&UserBrief> for Face {
    fn from(user: &UserBrief) -> Self {
        Self::Person { id: user.id, name: user.name.clone(), photo: user.avatar }
    }
}

impl From<&User> for Face {
    fn from(user: &User) -> Self {
        Self::Person { id: user.id, name: user.display_name.clone(), photo: user.avatar }
    }
}

impl From<&Chat> for Face {
    fn from(chat: &Chat) -> Self {
        match (chat.kind, &chat.peer) {
            _ if chat.space.is_some() => Self::Sign(sign_of(chat)),
            (ChatKind::Saved, _) => Self::Mark(Icon::Bookmark),
            (ChatKind::Assistant, _) => Self::Mark(Icon::Ask),
            (ChatKind::Direct, Some(peer)) => peer.into(),
            _ => Self::Place { id: chat.id, name: chat.title.clone(), photo: chat.avatar },
        }
    }
}

/// Tells what kind of channel it is: a lock for private ones, a megaphone where only admins write.
pub fn sign_of(chat: &Chat) -> Icon {
    match (chat.space, chat.kind) {
        (Some(place), _) if place.private => Icon::Lock,
        (_, ChatKind::Channel) => Icon::Channel,
        _ => Icon::Hash,
    }
}

/// Everyone has a fixed color. It comes from the id, so every device shows the same one.
pub fn tint(id: Uuid) -> String {
    format!("tint-{}", id.as_bytes().iter().fold(7u32, |h, b| h.wrapping_mul(31) + u32::from(*b)) % 8)
}

#[component]
pub fn Avatar(#[prop(into)] face: Face, #[prop(optional)] size: Size) -> impl IntoView {
    let size = match size {
        Size::Small => "small",
        Size::Normal => "",
        Size::Large => "large",
    };
    let (shape, id, name, photo) = match face {
        Face::Person { id, name, photo } => ("human", id, name, photo),
        Face::Place { id, name, photo } => ("place", id, name, photo),
        Face::Mark(icon) => {
            return view! { <span class=format!("avatar mark {size}")><Glyph icon/></span> }.into_any();
        }
        Face::Sign(icon) => {
            return view! { <span class=format!("avatar sign {size}")><Glyph icon/></span> }.into_any();
        }
    };
    let class = format!("avatar {shape} {size} {}", tint(id));
    let letters = initials(&name);
    view! {
        <span class=class aria-hidden="true">
            {match photo {
                Some(photo) => {
                    view! { <img src=format!("/api/files/{photo}/thumb") alt="" loading="lazy" draggable="false"/> }
                        .into_any()
                }
                None => view! { <span>{letters}</span> }.into_any(),
            }}
        </span>
    }
    .into_any()
}

/// The picture of a chat, with a green dot while the other person is online.
#[component]
pub fn RoomAvatar(room: Room, #[prop(optional)] size: Size) -> impl IntoView {
    let app = use_app();
    let face = Memo::new(move |_| room.chat.with(|c| Face::from(c)));
    let online = move || {
        room.chat.with(|c| match (&c.peer, c.kind) {
            (Some(peer), ChatKind::Direct) => app.is_online(peer.id, peer.online),
            _ => false,
        })
    };
    view! {
        <span class="face">
            {move || view! { <Avatar face=face.get() size/> }}
            <Show when=online><span class="online" role="img" aria-label=t!("Online")></span></Show>
        </span>
    }
}
