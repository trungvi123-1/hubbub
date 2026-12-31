//! Languages. The code is written in English and English is what people see until they pick something else.
//!
//! Every other language is one file, `locales/<code>.json`, that maps the English text to its translation.
//! There are no keys to invent: `t!("Save")` is both the text and the way to look it up. A test walks the
//! source code and fails when a language file misses a text, keeps a stale one or drops a placeholder.
//!
//! To add a language: add a variant to [`Lang`], fill in the `match`es the compiler points at, and create the
//! language file.

use std::{fmt::Display, sync::OnceLock};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    En,
    Vi,
}

impl Lang {
    pub const ALL: [Self; 2] = [Self::En, Self::Vi];

    /// The tag used in files, headers and the `lang` attribute.
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Vi => "vi",
        }
    }

    /// The name its own speakers use, for the language menu.
    pub fn name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Vi => "Tiếng Việt",
        }
    }

    /// The name to use when talking to an AI model.
    pub fn english_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::Vi => "Vietnamese",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        let code = code.trim().to_ascii_lowercase();
        let main = code.split(['-', '_']).next().unwrap_or_default();
        Self::ALL.into_iter().find(|l| l.code() == main)
    }

    /// The first language in an `Accept-Language` header that the app speaks.
    pub fn accept(header: &str) -> Self {
        header.split(',').find_map(|part| Self::from_code(part.split(';').next()?)).unwrap_or_default()
    }
}

static READER: OnceLock<fn() -> Lang> = OnceLock::new();

/// Tells this crate how to find out who is reading: the app has one reader, the server has one per request.
pub fn set_reader(f: fn() -> Lang) {
    let _ = READER.set(f);
}

/// The language of whoever will read the text being written right now.
pub fn current() -> Lang {
    READER.get().map_or(Lang::En, |f| f())
}

/// Behind `t!("Save")`.
pub fn say(text: &'static str) -> &'static str {
    tables::find(current(), text, 0).unwrap_or(text)
}

/// Behind `t!("Delete {name}?", name)`.
pub fn fill(text: &'static str, args: &[(&str, &dyn Display)]) -> String {
    weave(say(text), args)
}

/// Behind `tn!(count, "1 member", "{n} members")`. Translations are looked up by the plural text.
pub fn count(n: i64, one: &'static str, many: &'static str, args: &[(&str, &dyn Display)]) -> String {
    let english = if n == 1 { one } else { many };
    let mut all: Vec<(&str, &dyn Display)> = vec![("n", &n)];
    all.extend_from_slice(args);
    weave(tables::find(current(), many, n).unwrap_or(english), &all)
}

/// Puts the values into a text. Values are never searched for placeholders themselves.
fn weave(text: &str, args: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|close| {
            args.iter().find(|(name, _)| *name == &after[..close]).map(|(_, value)| (value, close))
        });
        out.push_str(&rest[..open]);
        match value {
            Some((value, close)) => {
                out.push_str(&value.to_string());
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(feature = "locales")]
mod tables {
    use std::{collections::HashMap, sync::LazyLock};

    use serde::Deserialize;

    use super::Lang;

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Text(String),
        /// One text per plural form, for languages that need it.
        Forms(HashMap<String, String>),
    }

    type Table = HashMap<String, Entry>;

    /// Which plural form a number takes, named as in the Unicode plural rules.
    fn category(lang: Lang, n: i64) -> &'static str {
        match lang {
            Lang::En if n == 1 => "one",
            Lang::En | Lang::Vi => "other",
        }
    }

    fn read(json: &str) -> Table {
        serde_json::from_str(json).expect("a language file is broken")
    }

    static VI: LazyLock<Table> = LazyLock::new(|| read(include_str!("../../../locales/vi.json")));

    pub fn find(lang: Lang, text: &str, n: i64) -> Option<&'static str> {
        let table: &'static Table = match lang {
            Lang::En => return None,
            Lang::Vi => &VI,
        };
        match table.get(text)? {
            Entry::Text(text) => Some(text),
            Entry::Forms(forms) => forms.get(category(lang, n)).or_else(|| forms.get("other")).map(String::as_str),
        }
    }
}

/// Plugins run without the language files: their scripts carry their own translations.
#[cfg(not(feature = "locales"))]
mod tables {
    pub fn find(_: super::Lang, _: &str, _: i64) -> Option<&'static str> {
        None
    }
}

/// A text in the reader's language: `t!("Save")`, `t!("Delete {name}?", name)`, `t!("{who} left", who = user.name)`.
#[macro_export]
macro_rules! t {
    ($text:literal) => {
        $crate::lang::say($text)
    };
    ($text:literal, $($name:ident $(= $value:expr)?),+ $(,)?) => {
        $crate::lang::fill($text, &[$((stringify!($name), &$crate::t!(@value $name $(= $value)?) as &dyn ::core::fmt::Display)),+])
    };
    (@value $name:ident) => { $name };
    (@value $name:ident = $value:expr) => { $value };
}

/// A text that depends on a number: `tn!(count, "1 member", "{n} members")`.
#[macro_export]
macro_rules! tn {
    ($n:expr, $one:literal, $many:literal $(, $name:ident $(= $value:expr)?)* $(,)?) => {
        $crate::lang::count(
            $n as i64,
            $one,
            $many,
            &[$((stringify!($name), &$crate::t!(@value $name $(= $value)?) as &dyn ::core::fmt::Display)),*],
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_supported_language() {
        assert_eq!(Lang::accept("vi-VN,vi;q=0.9,en;q=0.8"), Lang::Vi);
        assert_eq!(Lang::accept("fr, en-GB;q=0.7, vi;q=0.3"), Lang::En);
        assert_eq!(Lang::accept(""), Lang::En);
        assert_eq!(Lang::from_code("VI"), Some(Lang::Vi));
        assert_eq!(Lang::from_code("xx"), None);
    }

    #[test]
    fn fills_in_values() {
        let name = "{who}";
        assert_eq!(t!("{who} added {name}", who = "Ann", name), "Ann added {who}");
        assert_eq!(weave("a { b } {x", &[("x", &1)]), "a { b } {x");
    }

    #[test]
    fn counts() {
        assert_eq!(tn!(1, "1 member", "{n} members"), "1 member");
        assert_eq!(tn!(0_usize, "1 member", "{n} members"), "0 members");
        assert_eq!(tn!(3, "1 reply to {name}", "{n} replies to {name}", name = "Ann"), "3 replies to Ann");
    }
}
