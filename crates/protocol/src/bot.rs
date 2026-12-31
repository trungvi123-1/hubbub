//! Bots: accounts that answer by themselves. Their owner says how without writing any code, or lets a program speak for
//! them.

use serde::{Deserialize, Serialize};

use crate::{
    ChatId, FileId, Millis, Uuid,
    chat::{ChatKind, Message},
    limits,
    plugin::{Permission, RESERVED_COMMANDS},
    t,
    text::{ellipsize, fold},
    user::{User, UserBrief},
};

/// The keys that programs use begin with this, so that they are easy to tell from others.
pub const KEY_PREFIX: &str = "hubbub_bot_";

/// What a bot says, and when.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Habits {
    /// To whoever comes into a group, or opens a chat with the bot. Empty for nothing.
    pub welcome: String,
    /// Looked through from top to bottom. The first one that fits counts.
    pub replies: Vec<Reply>,
    /// Answers everything else with the AI of its owner, when somebody talks to it.
    pub mind: Option<Mind>,
    /// How often it uses that AI on one day, because its owner pays for it.
    pub daily: u32,
}

impl Default for Habits {
    fn default() -> Self {
        Self { welcome: String::new(), replies: Vec::new(), mind: None, daily: 100 }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Reply {
    /// Each of these calls for the answer: words that appear in a message, or a command such as `/rules`.
    pub on: Vec<String>,
    /// One of them, picked by chance.
    pub say: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Mind {
    /// What the bot is there for, in the words of its owner.
    pub instructions: String,
}

impl Reply {
    /// The commands among them, without the slash.
    pub fn commands(&self) -> impl Iterator<Item = &str> {
        self.on.iter().filter_map(|on| on.strip_prefix('/'))
    }

    /// The same without empty lines, spaces too many and words that are there twice.
    pub fn tidy(&self) -> Self {
        let mut on: Vec<String> = Vec::new();
        for words in &self.on {
            let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
            let words = match words.strip_prefix('/') {
                Some(name) => format!("/{}", name.to_lowercase()),
                None => words,
            };
            if !words.is_empty() && !on.contains(&words) {
                on.push(words);
            }
        }
        let say = self.say.iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
        Self { on, say }
    }

    /// Nothing is filled in yet.
    pub fn is_blank(&self) -> bool {
        self.on.is_empty() && self.say.is_empty()
    }

    /// What is still missing before the bot can use it.
    pub fn problem(&self) -> Option<String> {
        let max = limits::BOT_CHOICES_MAX;
        match (self.on.first(), self.say.first()) {
            (None, None) => return None,
            (None, Some(say)) => {
                return Some(t!("Say which words call for the answer “{answer}”", answer = ellipsize(say, 40)));
            }
            (Some(words), None) => return Some(t!("Write an answer for “{words}”", words)),
            _ if self.on.len() > max || self.say.len() > max => {
                return Some(t!("Up to {max} choices fit into one answer", max));
            }
            _ => {}
        }
        for words in &self.on {
            match words.strip_prefix('/') {
                Some(name) if RESERVED_COMMANDS.contains(&name) => {
                    return Some(t!("/{name} belongs to Hubbub, pick another name", name));
                }
                Some(name) if !is_command(name) => {
                    return Some(t!("“/{name}” can only have lowercase letters a to z, digits and _", name));
                }
                None if words.chars().count() > limits::BOT_WORDS_MAX => {
                    return Some(t!("Keep the words that call for an answer short").into());
                }
                _ => {}
            }
        }
        let max = limits::BOT_TEXT_MAX;
        let long = self.say.iter().any(|say| say.chars().count() > max);
        long.then(|| t!("An answer can have {max} characters at most", max))
    }

    fn fits(&self, command: Option<&str>, text: &str, words: &[String]) -> bool {
        self.on.iter().any(|on| match on.strip_prefix('/') {
            Some(name) => command == Some(name),
            None => {
                let wanted = words_of(on);
                // An emoji has no words in it.
                if wanted.is_empty() {
                    return !on.trim().is_empty() && text.contains(on.trim());
                }
                words.windows(wanted.len()).any(|part| part == wanted)
            }
        })
    }
}

impl Habits {
    /// Finds what is written down for a message. `command` is the one it begins with, if any.
    pub fn reply_to(&self, command: Option<&str>, text: &str) -> Option<&Reply> {
        let words = words_of(text);
        self.replies.iter().find(|reply| !reply.say.is_empty() && reply.fits(command, text, &words))
    }
}

/// Upper case, accents and punctuation make no difference.
fn words_of(text: &str) -> Vec<String> {
    fold(text).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// The command a message begins with: `/roll@dicebot 2d6` is `("roll", Some("dicebot"), "2d6")`.
pub fn command_in(text: &str) -> Option<(&str, Option<&str>, &str)> {
    let rest = text.trim_start().strip_prefix('/')?;
    let (called, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let (name, bot) = match called.split_once('@') {
        Some((name, bot)) => (name, Some(bot)),
        None => (called, None),
    };
    is_command(name).then_some((name, bot, args.trim()))
}

/// The same names that commands of plugins can have.
pub fn is_command(name: &str) -> bool {
    (1..=24).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Puts in whom an answer is for, and where it is given. The blanks can be written in Vietnamese too.
pub fn fill(text: &str, name: &str, group: &str) -> String {
    let mut text = text.to_owned();
    for (blank, value) in [("{name}", name), ("{tên}", name), ("{group}", group), ("{nhóm}", group)] {
        text = text.replace(blank, value);
    }
    text
}

/// A bot, for its owner.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Bot {
    pub user: User,
    /// Everyone on this server can add it to their chats.
    pub public: bool,
    pub habits: Habits,
    /// There is a key with which a program can speak for it.
    pub has_key: bool,
    pub webhook: Option<String>,
    /// Plugins that everybody in its chats can use through it.
    pub plugins: Vec<Uuid>,
    pub alarms: Vec<Alarm>,
    /// Where it is, as far as its owner is there too.
    pub chats: Vec<BotPlace>,
    /// Answers of the AI since midnight.
    pub answers_today: i32,
    /// What went wrong last, until something works again.
    pub trouble: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotPlace {
    pub id: ChatId,
    pub title: String,
    pub kind: ChatKind,
}

/// A bot, for everybody else.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BotCard {
    pub user: User,
    pub owner: UserBrief,
    pub public: bool,
    pub commands: Vec<BotCommand>,
}

/// Something to write after `/` in a chat where the bot is.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BotCommand {
    pub bot: UserBrief,
    pub name: String,
    /// What to write after it, such as `[2d6]`.
    #[serde(default)]
    pub usage: String,
    pub about: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBot {
    pub name: String,
    /// Without one, it gets one that is close to its name.
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub habits: Habits,
}

/// Only what is set changes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UpdateBot {
    pub username: Option<String>,
    pub name: Option<String>,
    pub about: Option<String>,
    pub avatar: Option<FileId>,
    pub public: Option<bool>,
    pub habits: Option<Habits>,
    /// Empty to take it away.
    pub webhook: Option<String>,
}

/// Shown once. The server only keeps a fingerprint of it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BotKey {
    pub key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CarryPlugin {
    pub grant: Vec<Permission>,
}

/// Something a bot says by itself, at the same time on some days of the week.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Alarm {
    pub id: Uuid,
    pub chat_id: ChatId,
    pub body: String,
    /// Minutes after midnight.
    pub minute: i16,
    /// One bit for every day, Monday first.
    pub days: i16,
    /// Such as `Asia/Ho_Chi_Minh`.
    pub zone: String,
    pub next_at: Millis,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetAlarm {
    pub chat_id: ChatId,
    pub body: String,
    pub minute: i16,
    pub days: i16,
    pub zone: String,
}

/// What a program hears from its bot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Update {
    /// They grow. Asking for what comes after one says that everything up to it has arrived.
    pub id: i64,
    #[serde(flatten)]
    pub news: News,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum News {
    /// Somebody wrote.
    Message { chat: BotPlace, message: Box<Message> },
    /// Somebody came into the chat. That can be the bot itself.
    Joined { chat: BotPlace, person: UserBrief },
}

/// What a webhook can answer right away.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebhookAnswer {
    #[serde(default)]
    pub body: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn habits(replies: &[(&[&str], &str)]) -> Habits {
        let list = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect();
        let replies = replies.iter().map(|(on, say)| Reply { on: list(on), say: list(&[say]) }).collect();
        Habits { replies, ..Habits::default() }
    }

    #[test]
    fn words_count_wherever_they_stand() {
        let bot = habits(&[(&["giờ học", "lịch học"], "7h30"), (&["wifi"], "guest / 12345678"), (&["👋"], "Hi!")]);
        let answer = |text: &str| bot.reply_to(None, text).map(|r| r.say[0].as_str());
        assert_eq!(answer("Mấy giờ học vậy cả nhà?"), Some("7h30"));
        assert_eq!(answer("may GIO HOC the"), Some("7h30"), "without accents, in capitals");
        assert_eq!(answer("what's the Wi-Fi? wifi!"), Some("guest / 12345678"));
        assert_eq!(answer("hello 👋"), Some("Hi!"));
        for nothing in ["học lúc mấy giờ", "wifis", "", "giờ"] {
            assert_eq!(answer(nothing), None, "{nothing}");
        }
    }

    #[test]
    fn what_people_fill_in_is_tidied_up() {
        let reply = |on: &[&str], say: &[&str]| {
            let list = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect();
            Reply { on: list(on), say: list(say) }.tidy()
        };
        let tidy = reply(&[" giờ   học ", "", "/Rules", "giờ học"], &["  7:30 ", ""]);
        assert_eq!((tidy.on, tidy.say), (vec!["giờ học".into(), "/rules".into()], vec!["7:30".into()]));
        assert!(reply(&["", " "], &[" "]).is_blank());
        for (on, say) in [("wifi", ""), ("", "guest"), ("/ai", "x"), ("/lịch", "x"), ("/", "x")] {
            assert!(reply(&[on], &[say]).problem().is_some(), "{on:?} {say:?}");
        }
        assert_eq!(reply(&["/wifi", "wi-fi", "👋"], &["guest"]).problem(), None);
    }

    #[test]
    fn commands_only_count_at_the_beginning() {
        assert_eq!(command_in("/roll 2d6 "), Some(("roll", None, "2d6")));
        assert_eq!(command_in(" /roll@dicebot"), Some(("roll", Some("dicebot"), "")));
        for not in ["roll", "/", "/ roll", "/Roll", "see /roll", "/usr/bin/env"] {
            assert_eq!(command_in(not), None, "{not}");
        }
        let bot = habits(&[(&["/rules", "rules"], "Be kind")]);
        assert!(bot.reply_to(Some("rules"), "/rules").is_some());
        assert!(bot.reply_to(None, "what are the rules here?").is_some());
        assert!(bot.reply_to(Some("rule"), "/rule").is_none());
        assert_eq!(bot.replies[0].commands().collect::<Vec<_>>(), ["rules"]);
    }

    #[test]
    fn blanks_are_filled_in() {
        assert_eq!(fill("Hi {name}, this is {group}", "Lan", "K19"), "Hi Lan, this is K19");
        assert_eq!(fill("Chào {tên} đến với {nhóm}!", "Lan", "K19"), "Chào Lan đến với K19!");
        assert_eq!(fill("{x} {", "Lan", "K19"), "{x} {");
    }

    #[test]
    fn a_program_can_read_what_it_gets() {
        let chat = BotPlace { id: Uuid::nil(), title: "K19".into(), kind: ChatKind::Group };
        let person =
            UserBrief { id: Uuid::nil(), username: "lan".into(), name: "Lan".into(), avatar: None, bot: false };
        let update = Update { id: 7, news: News::Joined { chat, person } };
        let json = serde_json::to_value(&update).unwrap();
        assert_eq!((json["id"].as_i64(), json["type"].as_str()), (Some(7), Some("joined")));
        assert_eq!(serde_json::from_value::<Update>(json).unwrap(), update);
    }
}
