//! Spaces and their channels, seen from this device.

use std::collections::HashSet;

use hubbub_protocol::{
    ChatId, Uuid,
    chat::{ArrangeSpace, Arranged, Chat, ChatKind, Section},
    event::SyncRequest,
};
use leptos::{prelude::*, task::spawn_local};

use super::{App, Room};
use crate::{api, dom, route::Route};

/// A heading in the list of a space, with the channels below it.
#[derive(Clone, PartialEq)]
pub struct Shelf {
    /// The first shelf has none.
    pub section: Option<Section>,
    pub rooms: Vec<Room>,
}

impl App {
    /// The left column shows what belongs to the open chat. On pages that belong to no chat it stays as it is.
    pub(super) fn follow_place(self) {
        Effect::new(move |_| {
            let place = self.route.with(|route| match route {
                Route::Home => Some(None),
                Route::Space(id) | Route::SpaceInfo(id) => Some(Some(*id)),
                Route::Chat { id, .. } => self.room(*id).map(|room| room.chat.with(|c| c.space.map(|s| s.id))),
                _ => None,
            });
            let Some(place) = place else { return };
            if let (Some(space), Some(chat)) = (place, self.route.with(Route::chat_id)) {
                dom::remember(&last_key(space), &chat.to_string());
            }
            if self.place.get_untracked() != place {
                self.place.set(place);
            }
        });
    }

    /// Opens a chat, or the space it is.
    pub fn visit(self, id: ChatId) {
        match self.room_now(id) {
            Some(room) if room.chat.with_untracked(|c| c.kind == ChatKind::Space) => self.enter_space(id),
            _ => self.go(Route::chat(id)),
        }
    }

    /// Opens a space where I left it. On phones, its list of channels comes first.
    pub fn enter_space(self, id: ChatId) {
        let Some(space) = self.room_now(id) else { return };
        if dom::is_narrow() {
            return self.go(Route::Space(id));
        }
        let rooms: Vec<Room> = untrack(|| self.shelves(space)).into_iter().flat_map(|s| s.rooms).collect();
        let last = dom::recall(&last_key(id)).and_then(|text| text.parse::<ChatId>().ok());
        let open = |room: &&Room| room.chat.with_untracked(|c| c.can_post);
        let next = rooms.iter().find(|r| Some(r.id) == last).or_else(|| rooms.iter().find(open)).or(rooms.first());
        self.go(next.map_or(Route::Space(id), |room| Route::chat(room.id)));
    }

    /// Fetches a space again, together with the channels that I can see in it.
    pub(super) async fn fetch_space(self, id: ChatId) {
        let chats: Vec<Chat> = match api::get(&format!("/chats?space={id}")).await {
            Ok(chats) => chats,
            Err(_) => return,
        };
        let there: HashSet<ChatId> = chats.iter().map(|c| c.id).collect();
        if !there.contains(&id) {
            return self.forget_room(id);
        }
        let mut request = SyncRequest::default();
        for chat in chats {
            let id = chat.id;
            if let Some(have) = self.absorb(chat) {
                request.have.insert(id, have);
            }
        }
        let gone: Vec<ChatId> = self.rooms.with_untracked(|rooms| {
            let missing = |room: &&Room| {
                !there.contains(&room.id) && room.chat.with_untracked(|c| c.space.is_some_and(|s| s.id == id))
            };
            rooms.values().filter(missing).map(|room| room.id).collect()
        });
        for id in gone {
            self.forget_room(id);
        }
        if !request.have.is_empty() {
            self.sync(request).await;
        }
    }

    /// The channels of a space that I can see, the way its admins have arranged them.
    pub fn shelves(self, space: Room) -> Vec<Shelf> {
        let mut channels: Vec<(i32, ChatId, Option<Uuid>, Room)> = self.rooms.with(|rooms| {
            let inside = |room: &Room| {
                let spot = room.chat.with(|c| c.space).filter(|s| s.id == space.id)?;
                Some((spot.position, room.id, spot.section, *room))
            };
            rooms.values().filter_map(inside).collect()
        });
        channels.sort_by_key(|(position, id, ..)| (*position, *id));
        let sections = space.chat.with(|c| c.sections.clone());
        let mut shelves: Vec<Shelf> = [None]
            .into_iter()
            .chain(sections.into_iter().map(Some))
            .map(|s| Shelf { section: s, rooms: Vec::new() })
            .collect();
        for (_, _, section, room) in channels {
            let at = shelves.iter().position(|s| s.section.as_ref().map(|s| s.id) == section);
            shelves[at.unwrap_or(0)].rooms.push(room);
        }
        shelves
    }

    /// Puts the list of a space in another order: here at once, then for everyone.
    pub fn arrange(self, space: Room, shelves: Vec<Shelf>) {
        let layout = ArrangeSpace {
            sections: shelves.iter().filter_map(|s| s.section.clone()).collect(),
            channels: shelves
                .iter()
                .flat_map(|shelf| {
                    let section = shelf.section.as_ref().map(|s| s.id);
                    shelf.rooms.iter().map(move |room| Arranged { id: room.id, section })
                })
                .collect(),
        };
        space.chat.update(|c| c.sections = layout.sections.clone());
        for (room, position) in shelves.iter().flat_map(|s| s.rooms.iter()).zip(1..) {
            let section = layout.channels.iter().find(|c| c.id == room.id).and_then(|c| c.section);
            room.chat.update(|c| {
                if let Some(spot) = &mut c.space {
                    (spot.section, spot.position) = (section, position);
                }
            });
        }
        spawn_local(async move {
            if let Err(error) = api::put::<()>(&format!("/chats/{}/layout", space.id), &layout).await {
                self.complain(&error);
                self.fetch_space(space.id).await;
            }
        });
    }

    /// Only mentions ring here: the chat is muted, or the whole space around it.
    pub fn is_quiet(self, room: Room) -> bool {
        let (muted, space) = room.chat.with(|c| (c.muted, c.space.map(|s| s.id)));
        muted || space.and_then(|id| self.room(id)).is_some_and(|space| space.chat.with(|c| c.muted))
    }

    /// How many messages wait for me in a chat. Of the quiet ones, only those that mention me count.
    pub fn news_in(self, room: Room) -> i64 {
        let quiet = self.is_quiet(room);
        room.chat.with(|c| if quiet || c.archived { c.mentions } else { c.unread })
    }

    /// The name of a chat where it stands alone: `general (Class of 2026)`.
    pub fn full_title(self, room: Room) -> String {
        let (title, space) = room.chat.with(|c| (c.title.clone(), c.space.map(|s| s.id)));
        match space.and_then(|id| self.room(id)) {
            Some(space) => format!("{title} ({})", space.chat.with(|c| c.title.clone())),
            None => title,
        }
    }
}

fn last_key(space: ChatId) -> String {
    format!("space.{space}")
}
