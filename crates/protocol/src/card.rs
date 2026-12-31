//! Interactive cards that plugins post into a chat.
//!
//! A plugin only says *what* is on the card; drawing it is up to the app. That way every card fits the app in
//! light and dark, and no plugin can slip in HTML or code of its own.

use serde::{Deserialize, Serialize};

use crate::t;

pub const MAX_BLOCKS: usize = 40;
pub const MAX_TEXT: usize = 4_000;
pub const MAX_LABEL: usize = 160;
pub const MAX_ID: usize = 64;
pub const MAX_BUTTONS: usize = 12;
pub const MAX_CELLS: usize = 400;
pub const MAX_COLUMNS: u8 = 20;
pub const MAX_ROWS: usize = 50;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Card {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    #[default]
    Normal,
    Muted,
    Accent,
    Good,
    Warn,
    Bad,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    Buttons {
        items: Vec<Button>,
    },
    /// A line with a bar: votes, progress. It can be pressed when it has an `id`.
    Meter {
        #[serde(default)]
        id: Option<String>,
        label: String,
        value: f64,
        max: f64,
        #[serde(default)]
        detail: String,
        #[serde(default)]
        active: bool,
    },
    /// Game boards, calendars, pickers.
    Grid {
        columns: u8,
        cells: Vec<Cell>,
    },
    Checklist {
        items: Vec<CheckItem>,
    },
    Input {
        id: String,
        #[serde(default)]
        placeholder: String,
        #[serde(default)]
        button: String,
    },
    Facts {
        rows: Vec<Fact>,
    },
    Divider,
    /// Stands for a [`Widget`](crate::widget::Widget). Plugins cannot use it.
    Page {
        /// In pixels, a guess until the page has loaded.
        height: u16,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Button {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub tone: Tone,
    #[serde(default)]
    pub disabled: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Cell {
    /// A cell without an id cannot be pressed.
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub tone: Tone,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CheckItem {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Fact {
    pub label: String,
    pub value: String,
}

impl Card {
    /// Checks the limits. Someone else's code made this card, so it cannot be trusted.
    pub fn check(&self) -> Result<(), String> {
        if let Some(title) = &self.title {
            within(t!("The card title"), title, MAX_LABEL)?;
        }
        if self.title.is_none() && self.blocks.is_empty() {
            return Err(t!("The card is empty").into());
        }
        if self.blocks.len() > MAX_BLOCKS {
            return Err(t!("The card has too many blocks (max {max})", max = MAX_BLOCKS));
        }
        for block in &self.blocks {
            block.check()?;
        }
        Ok(())
    }

    /// Whether the card has something with this id that can be pressed right now, so nobody can make up an action.
    pub fn accepts(&self, action: &str) -> bool {
        !action.is_empty()
            && self.blocks.iter().any(|block| match block {
                Block::Buttons { items } => items.iter().any(|b| b.id == action && !b.disabled),
                Block::Meter { id, .. } => id.as_deref() == Some(action),
                Block::Grid { cells, .. } => cells.iter().any(|c| c.id == action),
                Block::Checklist { items } => items.iter().any(|i| i.id == action),
                Block::Input { id, .. } => id == action,
                Block::Text { .. } | Block::Facts { .. } | Block::Divider | Block::Page { .. } => false,
            })
    }

    /// The height of the widget on this card, if it is one.
    pub fn page(&self) -> Option<u16> {
        self.blocks.iter().find_map(|block| if let Block::Page { height } = block { Some(*height) } else { None })
    }

    /// One line of text for the card, used by search and by AI.
    pub fn summary(&self) -> String {
        if let Some(title) = self.title.as_deref().filter(|t| !t.trim().is_empty()) {
            return title.trim().to_owned();
        }
        self.blocks
            .iter()
            .find_map(|block| match block {
                Block::Text { text, .. } if !text.trim().is_empty() => Some(text.trim().to_owned()),
                _ => None,
            })
            .unwrap_or_default()
    }
}

impl Block {
    fn check(&self) -> Result<(), String> {
        match self {
            Self::Text { text, .. } => within(t!("A text"), text, MAX_TEXT),
            Self::Buttons { items } => {
                if items.is_empty() || items.len() > MAX_BUTTONS {
                    return Err(t!("A row of buttons needs 1 to {max} buttons", max = MAX_BUTTONS));
                }
                items.iter().try_for_each(|b| {
                    identifier(&b.id)?;
                    within(t!("A button label"), &b.label, MAX_LABEL)
                })
            }
            Self::Meter { id, label, value, max, detail, .. } => {
                if !value.is_finite() || !max.is_finite() {
                    return Err(t!("A meter needs finite numbers").into());
                }
                if let Some(id) = id {
                    identifier(id)?;
                }
                within(t!("A label"), label, MAX_LABEL)?;
                within(t!("A detail"), detail, MAX_LABEL)
            }
            Self::Grid { columns, cells } => {
                if *columns == 0 || *columns > MAX_COLUMNS {
                    return Err(t!("A grid needs 1 to {max} columns", max = MAX_COLUMNS));
                }
                if cells.len() > MAX_CELLS {
                    return Err(t!("The grid has too many cells (max {max})", max = MAX_CELLS));
                }
                cells.iter().try_for_each(|c| {
                    if !c.id.is_empty() {
                        identifier(&c.id)?;
                    }
                    within(t!("A cell label"), &c.label, 24)
                })
            }
            Self::Checklist { items } => {
                if items.len() > MAX_ROWS {
                    return Err(t!("The list is too long (max {max} rows)", max = MAX_ROWS));
                }
                items.iter().try_for_each(|i| {
                    identifier(&i.id)?;
                    within(t!("A list item"), &i.label, 300)
                })
            }
            Self::Input { id, placeholder, button } => {
                identifier(id)?;
                within(t!("A hint"), placeholder, MAX_LABEL)?;
                within(t!("A button label"), button, MAX_LABEL)
            }
            Self::Facts { rows } => {
                if rows.len() > MAX_ROWS {
                    return Err(t!("The table is too long (max {max} rows)", max = MAX_ROWS));
                }
                rows.iter().try_for_each(|r| {
                    within(t!("A label"), &r.label, MAX_LABEL)?;
                    within(t!("A value"), &r.value, 300)
                })
            }
            Self::Divider => Ok(()),
            Self::Page { .. } => Err(t!("A plugin cannot post a page").into()),
        }
    }
}

fn within(what: &str, text: &str, max: usize) -> Result<(), String> {
    if text.chars().count() > max {
        return Err(t!("{what} is too long (max {max} characters)", what, max));
    }
    Ok(())
}

fn identifier(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID {
        return Err(t!("An id needs 1 to {max} characters", max = MAX_ID));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(columns: u8, count: usize) -> Card {
        Card {
            title: Some("Board".into()),
            blocks: vec![Block::Grid {
                columns,
                cells: (0..count).map(|i| Cell { id: format!("c{i}"), ..Cell::default() }).collect(),
            }],
        }
    }

    #[test]
    fn accepts_only_actions_present_on_the_card() {
        let card = Card {
            title: None,
            blocks: vec![Block::Buttons {
                items: vec![
                    Button { id: "yes".into(), label: "Yes".into(), tone: Tone::Accent, disabled: false },
                    Button { id: "no".into(), label: "No".into(), tone: Tone::Normal, disabled: true },
                ],
            }],
        };
        assert!(card.accepts("yes"));
        assert!(!card.accepts("no"), "a disabled button cannot be pressed");
        assert!(!card.accepts("delete_all"));
        assert!(!card.accepts(""));
    }

    #[test]
    fn rejects_oversized_or_broken_cards() {
        assert!(grid(9, 81).check().is_ok());
        assert!(grid(0, 4).check().is_err());
        assert!(grid(20, 401).check().is_err());
        assert!(Card::default().check().is_err());

        let endless = Card {
            title: None,
            blocks: vec![Block::Meter {
                id: None,
                label: "x".into(),
                value: f64::NAN,
                max: 1.0,
                detail: String::new(),
                active: false,
            }],
        };
        assert!(endless.check().is_err());
    }

    #[test]
    fn minimal_json_from_a_plugin_is_enough() {
        let card: Card = serde_json::from_str(
            r#"{"blocks":[{"t":"text","text":"Hello"},{"t":"divider"},{"t":"buttons","items":[{"id":"a","label":"A"}]}]}"#,
        )
        .unwrap();
        assert!(card.check().is_ok());
        assert_eq!(card.summary(), "Hello");
    }
}
