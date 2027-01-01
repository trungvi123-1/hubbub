//! The messages held on the device, and how they are laid out on the screen.

use hubbub_protocol::{
    MessageId, Millis,
    chat::{Message, MessageKind, MessagePage},
    event::ChatEvent,
};
use leptos::prelude::*;

/// What one person says within this time goes onto the same sheet.
pub const SAME_BREATH: Millis = 5 * 60_000;
const KEEP: usize = 900;

#[derive(Clone)]
pub struct Row {
    pub id: MessageId,
    pub seq: i64,
    pub message: ArcRwSignal<Message>,
}

impl Row {
    fn new(message: Message) -> Self {
        Self { id: message.id, seq: message.seq, message: ArcRwSignal::new(message) }
    }
}

impl Row {
    /// Watched from elsewhere too, for example as the root of a thread.
    pub fn of(message: ArcRwSignal<Message>) -> Self {
        let (id, seq) = message.with_untracked(|m| (m.id, m.seq));
        Self { id, seq, message }
    }
}

impl PartialEq for Row {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Empty,
    Loading,
    Ready,
    Failed(String),
}

/// A stretch of the chat without gaps, oldest first.
#[derive(Clone, Default)]
pub struct Timeline {
    pub phase: Phase,
    pub rows: Vec<Row>,
    pub has_older: bool,
    pub has_newer: bool,
    /// The "new messages" line sits right after this message. It stays put while reading.
    pub divider: Option<i64>,
    /// Events that came in while loading. They are applied again afterwards so nothing is missed.
    pub waiting: Vec<ChatEvent>,
}

impl Timeline {
    pub fn is_ready(&self) -> bool {
        self.phase == Phase::Ready
    }

    pub fn find(&self, id: MessageId) -> Option<&Row> {
        self.rows.iter().rev().find(|r| r.id == id)
    }

    pub fn has(&self, seq: i64) -> bool {
        self.rows.binary_search_by_key(&seq, |r| r.seq).is_ok()
    }

    pub fn last_seq(&self) -> i64 {
        self.rows.last().map_or(0, |r| r.seq)
    }

    pub fn fill(&mut self, page: MessagePage) {
        self.rows = page.messages.into_iter().map(Row::new).collect();
        self.has_older = page.has_older;
        self.has_newer = page.has_newer;
        self.phase = Phase::Ready;
    }

    pub fn older(&mut self, page: MessagePage) {
        self.has_older = page.has_older;
        let first = self.rows.first().map_or(i64::MAX, |r| r.seq);
        let older = page.messages.into_iter().filter(|m| m.seq < first).map(Row::new);
        self.rows.splice(0..0, older.collect::<Vec<_>>());
    }

    pub fn newer(&mut self, page: MessagePage) {
        self.has_newer = page.has_newer;
        let last = self.last_seq();
        self.rows.extend(page.messages.into_iter().filter(|m| m.seq > last).map(Row::new));
    }

    /// Adds a message, or updates it when it is already there. Returns `true` when it is new.
    pub fn put(&mut self, message: Message) -> bool {
        match self.rows.binary_search_by_key(&message.seq, |r| r.seq) {
            Ok(at) => {
                self.rows[at].message.set(message);
                false
            }
            Err(at) => {
                self.rows.insert(at, Row::new(message));
                true
            }
        }
    }

    pub fn remove(&mut self, id: MessageId) {
        self.rows.retain(|r| r.id != id);
    }

    /// Lets go of old messages when there are too many. Scrolling up loads them again.
    pub fn trim(&mut self) {
        if self.rows.len() > KEEP {
            self.rows.drain(..self.rows.len() - KEEP / 2);
            self.has_older = true;
        }
    }
}

/// What gets drawn, in order.
#[derive(Clone, PartialEq)]
pub enum Item {
    Day(Millis),
    Unread,
    Note(Row),
    /// A sheet: messages in a row from one person.
    Sheet(Vec<Row>),
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Day(i64),
    Unread,
    Row(MessageId),
}

impl Item {
    /// A sheet is known by its first message, so adding to its end does not draw all of it again.
    pub fn key(&self) -> Key {
        match self {
            Self::Day(at) => Key::Day(*at),
            Self::Unread => Key::Unread,
            Self::Note(row) => Key::Row(row.id),
            Self::Sheet(rows) => Key::Row(rows[0].id),
        }
    }
}

/// Splits the messages into days and sheets, and places the "new messages" line.
pub fn arrange(line: &Timeline, day: impl Fn(Millis) -> i64) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::with_capacity(line.rows.len() + 8);
    let mut today = None;
    let mut divider = line.divider;
    let mut before: Option<Message> = None;

    for row in &line.rows {
        let message = row.message.get_untracked();
        let mut joined = before.as_ref().is_some_and(|b| same_breath(b, &message));
        let this_day = day(message.created_at);
        if today != Some(this_day) {
            today = Some(this_day);
            joined = false;
            items.push(Item::Day(message.created_at));
        }
        if divider.is_some_and(|seq| message.seq > seq) {
            divider = None;
            joined = false;
            items.push(Item::Unread);
        }
        match items.last_mut() {
            Some(Item::Sheet(rows)) if joined => rows.push(row.clone()),
            _ if message.kind == MessageKind::System => items.push(Item::Note(row.clone())),
            _ => items.push(Item::Sheet(vec![row.clone()])),
        }
        before = Some(message);
    }
    items
}

/// The end of the list, with at least so many messages.
pub fn latest(items: &[Item], wanted: usize) -> &[Item] {
    let mut seen = 0;
    let from = items.iter().rposition(|item| {
        seen += match item {
            Item::Sheet(rows) => rows.len(),
            Item::Note(_) => 1,
            Item::Day(_) | Item::Unread => 0,
        };
        seen >= wanted
    });
    &items[from.unwrap_or(0)..]
}

/// Whether something that the same person says right now belongs to this message.
pub fn goes_on(last: &Message, at: Millis) -> bool {
    last.kind == MessageKind::Text
        && at - last.created_at < SAME_BREATH
        && last.via.is_none()
        && last.card.is_none()
        && !last.deleted
}

fn same_breath(a: &Message, b: &Message) -> bool {
    a.kind == b.kind
        && a.kind != MessageKind::System
        && a.sender.as_ref().map(|s| s.id) == b.sender.as_ref().map(|s| s.id)
        && b.created_at - a.created_at < SAME_BREATH
        && a.via == b.via
        && a.card.is_none()
        && b.card.is_none()
        && !a.deleted
        && !b.deleted
}

#[cfg(test)]
mod tests {
    use hubbub_protocol::{Uuid, user::UserBrief};

    use super::*;

    fn said(seq: i64, who: u128, minute: i64) -> Message {
        let user = UserBrief {
            id: Uuid::from_u128(who),
            username: "u".into(),
            name: "U".into(),
            avatar: None,
            bot: false,
        };
        serde_json::from_value(serde_json::json!({
            "id": Uuid::from_u128(1000 + seq as u128), "chat_id": Uuid::nil(), "seq": seq, "kind": "text",
            "sender": user, "body": format!("message {seq}"), "edited_at": null, "created_at": minute * 60_000,
        }))
        .unwrap()
    }

    fn page(messages: Vec<Message>) -> MessagePage {
        MessagePage { messages, has_older: true, has_newer: false }
    }

    /// `[` opens a sheet, `]` closes it, `|` is a new day, `~` the line above new messages.
    fn draw(line: &Timeline) -> String {
        show(&arrange(line, |at| at / 86_400_000))
    }

    fn show(items: &[Item]) -> String {
        items
            .iter()
            .map(|item| match item {
                Item::Day(_) => "|".to_owned(),
                Item::Unread => "~".to_owned(),
                Item::Note(row) => format!("({})", row.seq),
                Item::Sheet(rows) => {
                    format!("[{}]", rows.iter().map(|r| r.seq.to_string()).collect::<Vec<_>>().join(","))
                }
            })
            .collect()
    }

    #[test]
    fn the_end_of_a_chat_can_be_drawn_first() {
        let mut line = Timeline::default();
        line.fill(page(vec![said(1, 1, 0), said(2, 1, 1), said(3, 2, 2), said(4, 2, 3), said(5, 1, 4)]));
        let all = arrange(&line, |at| at / 86_400_000);
        assert_eq!(show(&all), "|[1,2][3,4][5]");
        assert_eq!(show(latest(&all, 1)), "[5]");
        assert_eq!(show(latest(&all, 2)), "[3,4][5]", "what belongs together stays together");
        assert_eq!(show(latest(&all, 4)), "[1,2][3,4][5]");
        assert_eq!(show(latest(&all, 50)), show(&all), "there are no more than that");
        assert_eq!(show(latest(&[], 5)), "");
    }

    #[test]
    fn groups_what_one_person_says_in_one_breath() {
        let mut line = Timeline::default();
        line.fill(page(vec![said(1, 1, 0), said(2, 1, 1), said(3, 2, 2), said(4, 1, 3), said(5, 1, 30)]));
        assert_eq!(draw(&line), "|[1,2][3][4][5]");

        line.divider = Some(1);
        assert_eq!(draw(&line), "|[1]~[2][3][4][5]");
    }

    #[test]
    fn a_new_day_and_system_notes_break_the_sheet() {
        let mut note = said(3, 1, 2);
        note.kind = MessageKind::System;
        let mut line = Timeline::default();
        line.fill(page(vec![said(1, 1, 0), said(2, 1, 1), note, said(4, 1, 3), said(5, 1, 24 * 60)]));
        assert_eq!(draw(&line), "|[1,2](3)[4]|[5]");
    }

    #[test]
    fn late_and_repeated_messages_land_in_order() {
        let mut line = Timeline::default();
        line.fill(page(vec![said(5, 1, 0), said(7, 1, 1)]));
        assert!(line.put(said(6, 1, 1)), "a late message goes where it belongs");
        let mut edited = said(7, 1, 1);
        edited.body = "edited".into();
        assert!(!line.put(edited), "a known message is only updated");
        assert_eq!(line.rows.iter().map(|r| r.seq).collect::<Vec<_>>(), [5, 6, 7]);
        assert_eq!(line.rows[2].message.get_untracked().body, "edited");

        line.older(page(vec![said(3, 1, 0), said(4, 1, 0), said(5, 1, 0)]));
        assert_eq!(line.rows.iter().map(|r| r.seq).collect::<Vec<_>>(), [3, 4, 5, 6, 7]);
        assert!(line.has(4) && !line.has(9));
    }
}
