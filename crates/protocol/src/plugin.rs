//! Plugins: features people add themselves.
//!
//! A plugin is **one file**: a script (`.rhai`) or a WebAssembly module (`.wasm`). It introduces itself at the
//! top of the file, so copying it, sending it to a friend or asking an AI to write one is easy:
//!
//! ```text
//! //! name: Dice
//! //! icon: 🎲
//! //! about: Roll dice right in the chat
//! //! command: /roll [2d6] - Roll dice
//! //! allow: storage
//! ```
//!
//! Every line people read can be repeated for another language, such as `//! name.vi: Xúc xắc`.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ChatId, MessageId, Millis, Uuid, card::Card, chat::ChatKind, lang::Lang, t, user::UserBrief};

pub const MAX_COMMANDS: usize = 8;
pub const MAX_ACTIONS: usize = 4;
pub const MAX_HOSTS: usize = 5;

/// Commands of Hubbub itself. Plugins cannot use these names.
pub const RESERVED_COMMANDS: &[&str] = &["ai", "catchup", "suggest", "widget"];

/// What a plugin asks for and people grant when they install it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(try_from = "String", into = "String")]
pub enum Permission {
    /// Remember data between runs.
    Storage,
    /// Use my AI, which may cost API money.
    Ai,
    /// Read the latest messages where I call the plugin.
    History,
    /// Reach the internet, this one domain only.
    Net(String),
}

impl Permission {
    pub fn title(&self) -> String {
        match self {
            Self::Storage => t!("Remember data").into(),
            Self::Ai => t!("Use your AI").into(),
            Self::History => t!("Read recent messages").into(),
            Self::Net(host) => t!("Connect to {host}", host),
        }
    }

    pub fn explain(&self) -> &'static str {
        match self {
            Self::Storage => t!("Up to 256 KB of the plugin’s own data. Uninstalling deletes it."),
            Self::Ai => t!("Sends questions with your API key, which may cost you money."),
            Self::History => t!("Sees up to 50 of the latest messages in the chat where you call it."),
            Self::Net(_) => t!("Sends and receives data with this address only. All others are blocked."),
        }
    }

    /// Whether this can take data out of Hubbub.
    pub fn is_sensitive(&self) -> bool {
        !matches!(self, Self::Storage)
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage => f.write_str("storage"),
            Self::Ai => f.write_str("ai"),
            Self::History => f.write_str("history"),
            Self::Net(host) => write!(f, "net:{host}"),
        }
    }
}

impl From<Permission> for String {
    fn from(p: Permission) -> Self {
        p.to_string()
    }
}

impl TryFrom<String> for Permission {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        match s.trim() {
            "storage" => Ok(Self::Storage),
            "ai" => Ok(Self::Ai),
            "history" => Ok(Self::History),
            other => match other.strip_prefix("net:") {
                Some(host) if is_public_host(host) => Ok(Self::Net(host.to_ascii_lowercase())),
                Some(host) => Err(t!("Not a valid domain: {host}", host)),
                None => Err(t!("There is no permission called “{name}”", name = other)),
            },
        }
    }
}

/// Real domains only: no IP addresses, ports or `localhost`.
fn is_public_host(host: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    host.len() <= 253
        && labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && labels.last().is_some_and(|tld| tld.bytes().any(|b| b.is_ascii_alphabetic()))
        && !matches!(labels.last(), Some(&"local" | &"localhost" | &"internal"))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Manifest {
    pub name: String,
    pub icon: String,
    pub about: String,
    #[serde(default)]
    pub commands: Vec<CommandSpec>,
    /// Items added to the menu of every message.
    #[serde(default)]
    pub actions: Vec<ActionSpec>,
    #[serde(default)]
    pub permissions: Vec<Permission>,
    /// The same texts in other languages, by language code.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub translations: BTreeMap<String, Translation>,
}

/// Only what differs: anything left out stays in the plugin's main language.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Translation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<CommandSpec>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandSpec {
    /// Without the `/`.
    pub name: String,
    #[serde(default)]
    pub usage: String,
    #[serde(default)]
    pub about: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionSpec {
    pub id: String,
    pub label: String,
}

impl Manifest {
    /// Reads the introduction at the top of the file: lines like `//! key: value`.
    pub fn parse(source: &str) -> Result<Self, String> {
        let mut manifest = Self::default();
        let mut found = false;

        for line in source.trim_start_matches('\u{feff}').lines() {
            let line = line.trim();
            let Some(entry) = line.strip_prefix("//!") else {
                if line.is_empty() && !found {
                    continue;
                }
                break;
            };
            found = true;
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let (key, value) =
                entry.split_once(':').ok_or_else(|| t!("The line “{entry}” has no colon", entry))?;
            let value = value.trim();
            let key = key.trim();
            if let Some((key, lang)) = key.split_once('.') {
                manifest.translate(key, lang, value)?;
                continue;
            }
            match key {
                "name" => manifest.name = value.to_owned(),
                "icon" => manifest.icon = value.to_owned(),
                "about" => manifest.about = value.to_owned(),
                "command" => manifest.commands.push(parse_command(value)?),
                "action" => manifest.actions.push(parse_action(value)?),
                "allow" => {
                    for item in value.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        let permission = Permission::try_from(item.to_owned())?;
                        if !manifest.permissions.contains(&permission) {
                            manifest.permissions.push(permission);
                        }
                    }
                }
                other => return Err(t!("“{key}” means nothing in the introduction", key = other)),
            }
        }

        if !found {
            return Err(t!("The plugin has no introduction. Start the file with “//! name: …”").into());
        }
        manifest.check()?;
        Ok(manifest)
    }

    fn translate(&mut self, key: &str, lang: &str, value: &str) -> Result<(), String> {
        if !(2..=8).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') {
            return Err(t!("“{lang}” is not a language code", lang));
        }
        let translation = self.translations.entry(lang.to_owned()).or_default();
        match key {
            "name" => translation.name = Some(clip(value, 40)),
            "about" => translation.about = Some(clip(value, 160)),
            "command" => translation.commands.push(parse_command(value)?),
            "action" => translation.actions.push(parse_action(value)?),
            other => return Err(t!("“{key}” cannot be translated", key = other)),
        }
        Ok(())
    }

    /// The introduction in the reader's language, as far as the plugin has it.
    pub fn localized(&self, lang: Lang) -> Self {
        let mut own = Self { translations: BTreeMap::new(), ..self.clone() };
        let Some(translation) = self.translations.get(lang.code()) else { return own };
        if let Some(name) = translation.name.clone() {
            own.name = name;
        }
        if let Some(about) = translation.about.clone() {
            own.about = about;
        }
        for command in &mut own.commands {
            if let Some(same) = translation.commands.iter().find(|c| c.name == command.name) {
                *command = same.clone();
            }
        }
        for action in &mut own.actions {
            if let Some(same) = translation.actions.iter().find(|a| a.id == action.id) {
                *action = same.clone();
            }
        }
        own
    }

    pub fn check(&self) -> Result<(), String> {
        let name = self.name.chars().count();
        if name == 0 || name > 40 {
            return Err(t!("The plugin’s name needs 1 to 40 characters").into());
        }
        if self.icon.is_empty() || self.icon.chars().count() > 8 {
            return Err(t!("The plugin needs an icon, such as “//! icon: 🎲”").into());
        }
        if self.about.is_empty() || self.about.chars().count() > 160 {
            return Err(t!("“about” needs 1 to 160 characters").into());
        }
        if self.commands.is_empty() && self.actions.is_empty() {
            return Err(t!("The plugin needs at least one command or one action").into());
        }
        if self.commands.len() > MAX_COMMANDS || self.actions.len() > MAX_ACTIONS {
            return Err(t!(
                "A plugin can have {commands} commands and {actions} actions at most",
                commands = MAX_COMMANDS,
                actions = MAX_ACTIONS
            ));
        }
        for (i, command) in self.commands.iter().enumerate() {
            if RESERVED_COMMANDS.contains(&command.name.as_str()) {
                return Err(t!("/{name} belongs to Hubbub, pick another name", name = command.name));
            }
            if self.commands[..i].iter().any(|c| c.name == command.name) {
                return Err(t!("/{name} is declared twice", name = command.name));
            }
        }
        let hosts = self.permissions.iter().filter(|p| matches!(p, Permission::Net(_))).count();
        if hosts > MAX_HOSTS {
            return Err(t!("A plugin can ask for {max} domains at most", max = MAX_HOSTS));
        }
        Ok(())
    }
}

/// `/roll [2d6] - Roll dice`
fn parse_command(value: &str) -> Result<CommandSpec, String> {
    let (head, about) = split_about(value);
    let head = head.strip_prefix('/').ok_or_else(|| t!("A command starts with a slash: “{value}”", value))?;
    let (name, usage) = head.split_once(char::is_whitespace).unwrap_or((head, ""));
    let valid = (2..=20).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && name.as_bytes()[0].is_ascii_lowercase();
    if !valid {
        return Err(t!("“/{name}” can only have lowercase letters a to z, digits and _", name));
    }
    Ok(CommandSpec { name: name.to_owned(), usage: clip(usage.trim(), 60), about: clip(about, 100) })
}

/// `todo - Add to the to-do list`
fn parse_action(value: &str) -> Result<ActionSpec, String> {
    let (id, label) = split_about(value);
    if id.is_empty() || id.len() > 32 || label.is_empty() || label.chars().count() > 40 {
        return Err(t!("An action is an id, a dash and a label: “{value}”", value));
    }
    Ok(ActionSpec { id: id.to_owned(), label: label.to_owned() })
}

fn split_about(value: &str) -> (&str, &str) {
    [" - ", " – ", " — "]
        .iter()
        .find_map(|sep| value.split_once(sep))
        .map_or((value.trim(), ""), |(a, b)| (a.trim(), b.trim()))
}

fn clip(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Runtime {
    Script,
    Wasm,
}

impl Runtime {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Script => "script",
            Self::Wasm => "wasm",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "script" => Some(Self::Script),
            "wasm" => Some(Self::Wasm),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginInfo {
    pub id: Uuid,
    /// The newest version.
    pub manifest: Manifest,
    pub version: i32,
    pub runtime: Runtime,
    /// `None` for plugins that come with Hubbub.
    pub author: Option<UserBrief>,
    pub mine: bool,
    pub public: bool,
    pub installs: i32,
    pub updated_at: Millis,
    pub install: Option<Install>,
}

/// The version I have. New versions never install themselves: I have to press update.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Install {
    pub version: i32,
    pub manifest: Manifest,
    pub enabled: bool,
    pub granted: Vec<Permission>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavePlugin {
    pub source: String,
    #[serde(default)]
    pub public: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginSource {
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstallPlugin {
    /// The permissions the person agreed to.
    pub grant: Vec<Permission>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TogglePlugin {
    pub enabled: bool,
}

/// Lets everyone on the server install a plugin, or only its author.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct SharePlugin {
    pub public: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunCommand {
    pub plugin_id: Uuid,
    pub name: String,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub thread_root: Option<MessageId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunMessageAction {
    pub plugin_id: Uuid,
    pub action: String,
}

/// A card made right in a chat. It brings its own script and gets no permissions, so there is nothing to install.
/// The first command of the script draws it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SendCard {
    pub source: String,
    #[serde(default)]
    pub reply_to: Option<MessageId>,
    #[serde(default)]
    pub thread_root: Option<MessageId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CardAction {
    pub action: String,
    #[serde(default)]
    pub value: Option<String>,
}

/// What the person who called the plugin gets back. Public messages arrive over the WebSocket.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RunReply {
    #[serde(default)]
    pub posted: Option<MessageId>,
    /// Only I see it.
    #[serde(default)]
    pub whisper: Option<String>,
    /// Text to put in the composer.
    #[serde(default)]
    pub draft: Option<String>,
    #[serde(default)]
    pub toast: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewPlugin {
    pub source: String,
    pub event: PluginEvent,
    #[serde(default)]
    pub state: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PreviewReport {
    pub output: Option<PluginOutput>,
    pub error: Option<String>,
    pub logs: Vec<String>,
    /// How much of the computing allowance was used, in percent.
    pub fuel_percent: u32,
    pub millis: u32,
}

// ---- The contract between the server and a plugin in the sandbox ----

/// Version of the contract. Goes up with changes that old plugins cannot handle.
pub const ABI_VERSION: u32 = 1;

/// Everything a plugin gets to know in one run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Invocation {
    pub abi: u32,
    pub event: PluginEvent,
    /// Who typed the command or pressed the button.
    pub actor: Person,
    /// Who installed the plugin.
    pub owner: Person,
    pub chat_kind: ChatKind,
    /// The language to write in: the caller's, and on a card the one it was made in.
    #[serde(default)]
    pub lang: Lang,
    /// Minutes from UTC, chosen like the language.
    #[serde(default)]
    pub utc_offset: i32,
    /// What the last run of this card left behind.
    #[serde(default)]
    pub state: Value,
    pub now: Millis,
    /// Seed for randomness. The same seed gives the same result, so a run can be repeated.
    pub seed: i64,
    /// The source, when the script runner runs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Person {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum PluginEvent {
    Command {
        name: String,
        #[serde(default)]
        args: String,
    },
    /// Someone pressed something on the card.
    Action {
        id: String,
        #[serde(default)]
        value: String,
    },
    /// Someone picked the plugin from a message's menu.
    Message { id: String, text: String, author: String },
}

/// What a plugin returns. Hubbub acts on every field that is set.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PluginOutput {
    /// Posted as the caller's message.
    pub text: Option<String>,
    pub card: Option<Card>,
    /// Kept with the card and handed back at the next press.
    pub state: Option<Value>,
    pub whisper: Option<String>,
    pub draft: Option<String>,
    pub toast: Option<String>,
}

/// Something the plugin asks the server to do. Each one is checked against its permissions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum HostCall {
    Ai { prompt: String },
    History { limit: u32 },
    Load { key: String },
    Save { key: String, value: Value },
    Fetch { url: String },
    Log { text: String },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum HostReply {
    Ok(Value),
    Err(String),
}

/// A message handed to a plugin with the `history` permission.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HistoryItem {
    pub author: String,
    pub text: String,
    pub at: Millis,
}

/// Where a plugin was called. Used inside the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub chat_id: ChatId,
    pub thread_root: Option<MessageId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    const DICE: &str = "//! name: Dice
//! name.vi: Xúc xắc
//! icon: 🎲
//! about: Roll dice
//! command: /roll [2d6] - Roll dice
//! command: /pick [a, b] - Pick one
//! command.vi: /roll [2d6] - Tung xúc xắc
//! action: keep - Keep this message
//! allow: storage, net:api.example.com

fn command(ctx) { #{ text: \"6\" } }";

    #[test]
    fn reads_the_introduction() {
        let m = Manifest::parse(DICE).unwrap();
        assert_eq!(m.name, "Dice");
        assert_eq!(
            m.commands[0],
            CommandSpec { name: "roll".into(), usage: "[2d6]".into(), about: "Roll dice".into() }
        );
        assert_eq!(m.actions[0].label, "Keep this message");
        assert_eq!(m.permissions, [Permission::Storage, Permission::Net("api.example.com".into())]);
    }

    #[test]
    fn speaks_other_languages_where_it_can() {
        let m = Manifest::parse(DICE).unwrap().localized(Lang::Vi);
        assert_eq!((m.name.as_str(), m.about.as_str()), ("Xúc xắc", "Roll dice"));
        assert_eq!(m.commands.iter().map(|c| c.about.as_str()).collect::<Vec<_>>(), ["Tung xúc xắc", "Pick one"]);
        assert_eq!(Manifest::parse(DICE).unwrap().localized(Lang::En).name, "Dice");
        assert!(Manifest::parse(&DICE.replace("name.vi", "icon.vi")).unwrap_err().contains("icon"));
    }

    #[test]
    fn explains_what_is_wrong() {
        let missing = Manifest::parse("fn command(ctx) {}").unwrap_err();
        assert!(missing.contains("no introduction"), "{missing}");

        let reserved = DICE.replace("/roll", "/ai");
        assert!(Manifest::parse(&reserved).unwrap_err().contains("/ai"));

        let accent = DICE.replace("/roll", "/röll");
        assert!(Manifest::parse(&accent).unwrap_err().contains("a to z"));

        let unknown = DICE.replace("storage,", "camera,");
        assert!(Manifest::parse(&unknown).unwrap_err().contains("camera"));
    }

    #[test]
    fn network_permission_needs_a_real_domain() {
        for bad in ["net:localhost", "net:127.0.0.1", "net:a.com:8080", "net:*.com", "net:db.internal", "net:"] {
            assert!(Permission::try_from(bad.to_owned()).is_err(), "{bad} must be refused");
        }
        assert!(Permission::try_from("net:api.open-meteo.com".to_owned()).is_ok());
    }

    #[test]
    fn permissions_travel_as_plain_strings() {
        let json = serde_json::to_string(&Permission::Net("a.com".into())).unwrap();
        assert_eq!(json, r#""net:a.com""#);
        assert_eq!(serde_json::from_str::<Permission>(&json).unwrap(), Permission::Net("a.com".into()));
    }
}
