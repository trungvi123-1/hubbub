//! Choices about language, looks and notifications, kept on each device.

use std::cell::Cell;

use hubbub_protocol::lang::{self, Lang};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use crate::dom;

thread_local! {
    static LANG: Cell<Lang> = const { Cell::new(Lang::En) };
}

/// Reads the chosen language before anything is drawn. Changing it reloads the page, so it stays the same until then.
pub fn load_lang() {
    use_lang(dom::recall("lang").and_then(|code| Lang::from_code(&code)).unwrap_or_default());
    if let Some(root) = document().document_element() {
        let _ = root.set_attribute("lang", lang::current().code());
    }
}

pub fn use_lang(lang: Lang) {
    LANG.set(lang);
    lang::set_reader(|| LANG.get());
}

/// Drafts and unsent messages survive the reload, see `state::outbox`.
pub fn change_lang(lang: Lang) {
    if lang != lang::current() {
        dom::remember("lang", lang.code());
        let _ = window().location().reload();
    }
}

/// The language messages are translated into. It can differ from the app's: plenty of people read English apps
/// and still want translations in their own language.
pub fn translate_into() -> String {
    dom::recall("translate").unwrap_or_else(|| lang::current().code().to_owned())
}

pub fn set_translate_into(code: &str) {
    dom::remember("translate", code);
}

pub fn colors() -> [(&'static str, &'static str); 8] {
    [
        ("oxblood", t!("Oxblood")),
        ("teal", t!("Teal")),
        ("moss", t!("Moss")),
        ("indigo", t!("Indigo")),
        ("violet", t!("Violet")),
        ("lotus", t!("Lotus")),
        ("umber", t!("Umber")),
        ("graphite", t!("Graphite")),
    ]
}

pub fn modes() -> [(&'static str, &'static str); 3] {
    [("auto", t!("Like this device")), ("light", t!("Light")), ("dark", t!("Dark"))]
}

pub fn layouts() -> [(&'static str, &'static str); 2] {
    [("sheets", t!("Bubbles")), ("rows", t!("Rows"))]
}

pub fn backdrops() -> [(&'static str, &'static str); 3] {
    [("plain", t!("Plain")), ("grid", t!("Grid paper")), ("lines", t!("Lined paper"))]
}

/// The names of the fields match `static/theme.js`, which reads them before the page is drawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub color: String,
    pub mode: String,
    pub layout: String,
    pub backdrop: String,
}

impl Default for Look {
    fn default() -> Self {
        Self { color: "oxblood".into(), mode: "auto".into(), layout: "sheets".into(), backdrop: "plain".into() }
    }
}

impl Look {
    pub fn load() -> Self {
        dom::recall("look").and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
    }

    /// Keeps it for the next visit.
    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string(self) {
            dom::remember("look", &text);
        }
    }

    /// Puts it on the page.
    pub fn show(&self) {
        let Some(root) = document().document_element() else { return };
        for (name, value) in [("color", &self.color), ("layout", &self.layout), ("backdrop", &self.backdrop)] {
            let _ = root.set_attribute(&format!("data-{name}"), value);
        }
        match self.mode.as_str() {
            "auto" => {
                let _ = root.remove_attribute("data-mode");
            }
            mode => {
                let _ = root.set_attribute("data-mode", mode);
            }
        }
    }
}

pub fn alerts() -> bool {
    dom::recall("alerts").as_deref() == Some("on")
}

pub fn set_alerts(on: bool) {
    dom::remember("alerts", if on { "on" } else { "off" });
}
