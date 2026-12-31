//! Widgets: small web pages that run right inside a message.
//!
//! Someone says what they want, their AI writes one piece of HTML, and everyone in the chat can use it. The page runs in
//! a frame that is cut off from the app and from the network. Whatever it does with the chat goes through the app, which
//! asks the person first. `docs/widgets.md` tells what such a page can do.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};

use crate::{
    MessageId, UserId, Uuid,
    card::{Block, Card},
    t,
    text::ellipsize,
};

/// The longest page, in bytes.
pub const SOURCE_MAX: usize = 128 * 1024;
/// How much a widget can keep for everyone, in bytes of JSON.
pub const DATA_MAX: usize = 64 * 1024;
/// How much it can keep for each person.
pub const OWN_MAX: usize = 16 * 1024;
/// How much of the screen it can take, in pixels. What is longer scrolls inside.
pub const HEIGHT_MAX: u16 = 640;
const KEY_MAX: usize = 100;
const TITLE_MAX: usize = 60;

pub type Data = Map<String, Value>;

/// A widget with everything it keeps.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Widget {
    pub source: String,
    /// What it keeps for everyone.
    pub data: Data,
    pub parts: Vec<Part>,
    /// Goes up by one with every change, so that a device notices when it missed one.
    pub revision: i64,
}

/// What one person keeps in a widget: a vote, a score. Everyone can see it, only that person can change it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Part {
    pub user_id: UserId,
    pub name: String,
    pub data: Data,
}

/// A change to one key. That way people who press at the same time do not undo each other.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Step {
    /// `null` removes the key.
    Set {
        key: String,
        value: Value,
    },
    Add {
        key: String,
        by: Number,
    },
    /// Adds an entry to a list.
    Push {
        key: String,
        value: Value,
    },
    /// Takes every entry that equals `value` out of a list.
    Pull {
        key: String,
        value: Value,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SendWidget {
    pub source: String,
    #[serde(default)]
    pub data: Data,
    /// How tall it was for the sender, so that nothing jumps while it loads.
    #[serde(default)]
    pub height: u16,
    #[serde(default)]
    pub reply_to: Option<MessageId>,
    #[serde(default)]
    pub thread_root: Option<MessageId>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ChangeWidget {
    /// Comes back with the [`WidgetChange`], so that the device that made the change knows it when it sees it.
    pub id: Uuid,
    #[serde(default)]
    pub data: Vec<Step>,
    #[serde(default)]
    pub mine: Vec<Step>,
}

/// What a change came to, for everyone who has the widget in front of them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WidgetChange {
    pub id: Uuid,
    pub revision: i64,
    /// The keys that changed, `null` for those that are gone.
    pub data: Data,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<Part>,
}

impl Widget {
    /// Takes in a change. Returns `false` when one before it is missing.
    #[must_use]
    pub fn take(&mut self, change: WidgetChange) -> bool {
        if change.revision <= self.revision {
            return true;
        }
        if change.revision > self.revision + 1 {
            return false;
        }
        self.revision = change.revision;
        for (key, value) in change.data {
            put(&mut self.data, key, value);
        }
        if let Some(part) = change.part {
            match self.parts.iter_mut().find(|p| p.user_id == part.user_id) {
                Some(old) => *old = part,
                None => self.parts.push(part),
            }
            self.parts.retain(|p| !p.data.is_empty());
        }
        true
    }

    /// Makes a change on this device alone, for a widget that was not sent yet.
    pub fn change(&mut self, change: &ChangeWidget, me: UserId, name: &str) -> Result<WidgetChange, String> {
        let data = apply(&mut self.data.clone(), &change.data, DATA_MAX)?;
        let part = if change.mine.is_empty() {
            None
        } else {
            let mut own = self.parts.iter().find(|p| p.user_id == me).map(|p| p.data.clone()).unwrap_or_default();
            apply(&mut own, &change.mine, OWN_MAX)?;
            Some(Part { user_id: me, name: name.to_owned(), data: own })
        };
        let change = WidgetChange { id: change.id, revision: self.revision + 1, data, part };
        let _ = self.take(change.clone());
        Ok(change)
    }
}

/// Makes the changes and returns the keys they touched with their new value, `null` for those that are gone.
pub fn apply(data: &mut Data, steps: &[Step], max: usize) -> Result<Data, String> {
    let mut changed = Data::new();
    for step in steps {
        let (Step::Set { key, .. } | Step::Add { key, .. } | Step::Push { key, .. } | Step::Pull { key, .. }) =
            step;
        if key.is_empty() || key.chars().count() > KEY_MAX {
            return Err(t!("A widget can only keep things under a short name").into());
        }
        let value = match step {
            Step::Set { value, .. } => value.clone(),
            Step::Add { by, .. } => sum(data.get(key), by),
            Step::Push { value, .. } => {
                let mut list = data.remove(key).and_then(list_of).unwrap_or_default();
                list.push(value.clone());
                Value::Array(list)
            }
            Step::Pull { value, .. } => {
                let mut list = data.remove(key).and_then(list_of).unwrap_or_default();
                list.retain(|entry| entry != value);
                Value::Array(list)
            }
        };
        put(data, key.clone(), value.clone());
        changed.insert(key.clone(), value);
    }
    check_size(data, max)?;
    Ok(changed)
}

pub fn check_size(data: &Data, max: usize) -> Result<(), String> {
    let text = serde_json::to_string(data).unwrap_or_default();
    // The database cannot store that character.
    if text.len() > max || text.contains("\\u0000") {
        return Err(t!("A widget can keep {max} KB at most here", max = max / 1024));
    }
    Ok(())
}

fn put(data: &mut Data, key: String, value: Value) {
    if value.is_null() {
        data.remove(&key);
    } else {
        data.insert(key, value);
    }
}

fn list_of(value: Value) -> Option<Vec<Value>> {
    if let Value::Array(list) = value { Some(list) } else { None }
}

fn sum(before: Option<&Value>, by: &Number) -> Value {
    let before = before.and_then(Value::as_number).cloned().unwrap_or_else(|| 0.into());
    if let Some(whole) = before.as_i64().zip(by.as_i64()).and_then(|(a, b)| a.checked_add(b)) {
        return whole.into();
    }
    (before.as_f64().unwrap_or_default() + by.as_f64().unwrap_or_default()).into()
}

/// The icon and name that stand above a widget. They come from the comment that begins its page: `<!-- 🎡 Who pays? -->`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heading {
    pub icon: String,
    pub title: String,
}

impl Heading {
    pub fn of(source: &str) -> Self {
        let comment = source.trim_start().strip_prefix("<!--").and_then(|rest| rest.split_once("-->"));
        let line = comment.and_then(|(text, _)| text.trim().lines().next()).unwrap_or_default().trim();
        let (first, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let is_icon = !first.is_ascii() && first.len() <= 32 && !first.chars().any(char::is_alphanumeric);
        let (icon, title) = if is_icon { (first, rest.trim()) } else { ("🧩", line) };
        let title = if title.is_empty() { t!("Widget").to_owned() } else { ellipsize(title, TITLE_MAX) };
        Self { icon: icon.to_owned(), title }
    }

    /// What stands for the widget in its message.
    pub fn card(&self, height: u16) -> Card {
        Card { title: Some(self.title.clone()), blocks: vec![Block::Page { height: height.min(HEIGHT_MAX) }] }
    }
}

/// The page inside the answer of an AI: without an introduction and without ``` around it. Also works halfway.
pub fn page_in(answer: &str) -> &str {
    let inside = match answer.split_once("```") {
        Some((before, rest)) if !before.contains('<') => rest.split_once('\n').map_or("", |(_, page)| page),
        _ => answer,
    };
    let page = inside.find('<').map_or("", |at| &inside[at..]);
    page.rfind("\n```").map_or(page, |end| &page[..end]).trim_end()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn data(value: Value) -> Data {
        value.as_object().cloned().unwrap()
    }

    fn steps(value: Value) -> Vec<Step> {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn changes_touch_one_key_each() {
        let mut kept = data(json!({ "round": 2, "names": ["Ann"], "old": true }));
        let changed = apply(
            &mut kept,
            &steps(json!([
                { "op": "add", "key": "round", "by": 1 },
                { "op": "add", "key": "new", "by": 0.5 },
                { "op": "push", "key": "names", "value": "Ben" },
                { "op": "push", "key": "names", "value": "Ann" },
                { "op": "pull", "key": "names", "value": "Ann" },
                { "op": "push", "key": "moves", "value": { "x": 1 } },
                { "op": "set", "key": "old", "value": null },
                { "op": "pull", "key": "nothing", "value": 1 },
            ])),
            DATA_MAX,
        );
        let after = json!({ "round": 3, "new": 0.5, "names": ["Ben"], "moves": [{ "x": 1 }], "nothing": [] });
        assert_eq!(Value::Object(kept), after);
        let mut expected = data(after);
        expected.insert("old".into(), Value::Null);
        assert_eq!(changed.unwrap(), expected, "people hear about exactly what changed");
    }

    #[test]
    fn odd_values_do_no_harm() {
        let mut kept = data(json!({ "a": "text", "b": i64::MAX, "c": "text" }));
        let odd = steps(json!([
            { "op": "add", "key": "a", "by": 2 },
            { "op": "add", "key": "b", "by": 1 },
            { "op": "push", "key": "c", "value": 1 },
        ]));
        apply(&mut kept, &odd, DATA_MAX).unwrap();
        assert_eq!(
            Value::Object(kept.clone()),
            json!({ "a": 2, "b": 9_223_372_036_854_775_807_i64 as f64, "c": [1] })
        );

        let mut refuse = |value: Value| apply(&mut kept, &steps(json!([value])), 200).is_err();
        assert!(refuse(json!({ "op": "set", "key": "", "value": 1 })));
        assert!(refuse(json!({ "op": "set", "key": "k".repeat(101), "value": 1 })));
        assert!(refuse(json!({ "op": "set", "key": "k", "value": "x".repeat(200) })));
        assert!(refuse(json!({ "op": "set", "key": "k", "value": "\0" })));
    }

    #[test]
    fn everyone_ends_up_with_the_same() {
        let (ann, ben) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let mut first = Widget { data: data(json!({ "round": 1 })), ..Widget::default() };
        let mut second = first.clone();
        let press = |key: &str, value: Value| ChangeWidget {
            mine: steps(json!([{ "op": "set", "key": key, "value": value }])),
            ..ChangeWidget::default()
        };
        let one = first.change(&press("choice", json!("pizza")), ann, "Ann").unwrap();
        let two = first.change(&press("choice", json!("sushi")), ben, "Ben").unwrap();
        assert!(!second.clone().take(two.clone()), "a gap is noticed");
        assert!(second.take(one.clone()) && second.take(two) && second.take(one), "the same change twice is fine");
        assert_eq!(first, second);
        assert_eq!((second.revision, second.parts.len()), (2, 2));

        let gone = first.change(&press("choice", Value::Null), ann, "Ann").unwrap();
        assert!(second.take(gone));
        assert_eq!(second.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Ben"]);

        let too_much = ChangeWidget {
            data: steps(json!([{ "op": "set", "key": "k", "value": "x".repeat(DATA_MAX) }])),
            ..Default::default()
        };
        let before = first.clone();
        assert!(first.change(&too_much, ann, "Ann").is_err());
        assert_eq!(first, before, "a refused change leaves nothing behind");
    }

    #[test]
    fn the_first_comment_names_the_widget() {
        let name = |source: &str| {
            let Heading { icon, title } = Heading::of(source);
            (icon, title)
        };
        let is = |icon: &str, title: &str| (icon.to_owned(), title.to_owned());
        assert_eq!(name("<!-- 🎡 Who pays? -->\n<p>"), is("🎡", "Who pays?"));
        assert_eq!(name("  <!-- Ai trả tiền? -->"), is("🧩", "Ai trả tiền?"));
        assert_eq!(name("<!--\n👨‍👩‍👧 Family\nmore\n-->"), is("👨‍👩‍👧", "Family"));
        assert_eq!(name("<!-- 🎲 -->"), is("🎲", "Widget"));
        assert_eq!(name("<p>Hello</p>"), is("🧩", "Widget"));
        assert_eq!(Heading::of(&format!("<!-- {} -->", "x".repeat(200))).title.chars().count(), TITLE_MAX);
        assert_eq!(Heading::of("<!-- 🎡 Who pays? -->").card(9_000).page(), Some(HEIGHT_MAX));
    }

    #[test]
    fn finds_the_page_in_an_answer() {
        let page = "<!-- 🎡 Wheel -->\n<p>Hi</p>";
        for answer in [
            page.to_owned(),
            format!("{page}\n\n"),
            format!("```html\n{page}\n```"),
            format!("Here you go:\n\n```html\n{page}\n```\n\nPress the wheel to spin it."),
            format!("Sure!\n{page}"),
        ] {
            assert_eq!(page_in(&answer), page, "{answer}");
        }
        assert_eq!((page_in(""), page_in("```ht"), page_in("```html\n<!-- 🎡")), ("", "", "<!-- 🎡"), "halfway");
    }
}
