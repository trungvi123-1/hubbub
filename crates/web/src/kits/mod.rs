//! Widgets and plugins without writing code: pick a kit, fill in the blanks, done.
//!
//! A kit is a script that reads what people filled in from a function called `form`. Filling it in writes that
//! function and the introduction. The result is one file, like any other plugin, and can go two ways: right into a
//! chat as a widget, or to the plugins as a command to use again. As long as nobody touches the code,
//! [`Filled::read`] turns the file back into the form.
//!
//! To add a kit, write its script and list its blanks in [`KITS`]. The tests try every kit in every language.

use std::collections::BTreeMap;

use hubbub_protocol::{
    lang,
    plugin::{Manifest, RESERVED_COMMANDS},
    richtext, t,
    text::fold,
    tn,
};
use serde_json::{Value, json};

pub struct Kit {
    pub id: &'static str,
    /// Whether it makes sense as a card that is sent once. The others only do as a command.
    pub widget: bool,
    /// Whether it can pick up what a message says.
    pub about: bool,
    script: &'static str,
    /// What to type after the slash in the example.
    command: fn() -> &'static str,
    pub fields: fn() -> Vec<Field>,
}

impl PartialEq for Kit {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

/// One blank to fill in, with an example that is there from the start.
pub struct Field {
    pub key: &'static str,
    pub kind: Kind,
    pub label: &'static str,
    pub hint: &'static str,
    pub example: &'static str,
    /// What to start with for a message that lists nothing. The example would have nothing to do with it.
    plain: &'static str,
}

impl Field {
    fn new(key: &'static str, kind: Kind, label: &'static str, example: &'static str) -> Self {
        Self { key, kind, label, hint: "", example, plain: example }
    }

    fn hint(self, hint: &'static str) -> Self {
        Self { hint, ..self }
    }

    fn plain(self, plain: &'static str) -> Self {
        Self { plain, ..self }
    }

    /// Whether it still holds what we put there.
    pub fn stands_in(&self, text: &str) -> bool {
        text == self.example || text == self.plain
    }
}

#[derive(Clone, Copy)]
pub enum Kind {
    /// The plugin's name.
    Title,
    Line {
        max: usize,
        optional: bool,
    },
    Text {
        max: usize,
    },
    /// One entry per line.
    List {
        min: usize,
        max: usize,
        width: usize,
    },
    /// One `question = answer` per line.
    Pairs {
        min: usize,
        max: usize,
        width: usize,
    },
    Number {
        min: i64,
        max: i64,
    },
    Date,
    Switch,
    Choice(fn() -> Vec<(&'static str, &'static str)>),
}

const NAME_MAX: usize = 40;
const HEADING_MAX: usize = 160;
const COMMAND_MAX: usize = 20;
/// In place of a date in an example.
const TODAY: &str = "today";
const NEW_YEAR: &str = "new year";

pub static KITS: [Kit; 11] = [
    Kit {
        id: "answer",
        widget: false,
        about: false,
        script: include_str!("answer.rhai"),
        command: || t!("wifi"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What is it about?"), t!("Wi-Fi at home")),
                Field::new(
                    "text",
                    Kind::Text { max: 2_000 },
                    t!("The text to send"),
                    t!("Network: **Lakeside**\nPassword: `pancakes-at-9`"),
                )
                .hint(t!("Two stars on both sides make words **bold**")),
            ]
        },
    },
    Kit {
        id: "pick",
        widget: true,
        about: true,
        script: include_str!("pick.rhai"),
        command: || t!("lunch"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What should chance decide?"), t!("What’s for lunch?")),
                Field::new(
                    "items",
                    Kind::List { min: 2, max: 50, width: 100 },
                    t!("Your choices"),
                    t!("Pizza\nSushi\nTacos\nNoodle soup"),
                )
                .hint(t!("One per line")),
            ]
        },
    },
    Kit {
        id: "vote",
        widget: true,
        about: true,
        script: include_str!("vote.rhai"),
        command: || t!("evening"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("Your question"), t!("Which evening suits you?")),
                Field::new(
                    "items",
                    Kind::List { min: 2, max: 10, width: 80 },
                    t!("Answers to pick from"),
                    t!("Friday\nSaturday\nSunday"),
                )
                .hint(t!("One per line"))
                .plain(t!("Yes\nNo\nMaybe")),
                Field::new("names", Kind::Switch, t!("Show who picked what"), "true"),
            ]
        },
    },
    Kit {
        id: "signup",
        widget: true,
        about: true,
        script: include_str!("signup.rhai"),
        command: || t!("football"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What can people sign up for?"), t!("Football on Sunday")),
                Field::new("places", Kind::Number { min: 0, max: 60 }, t!("How many places are there?"), "10")
                    .hint(t!("Whoever comes later goes on a waiting list. 0 means there is room for everyone")),
            ]
        },
    },
    Kit {
        id: "steps",
        widget: true,
        about: true,
        script: include_str!("steps.rhai"),
        command: || t!("closing"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What needs to be done?"), t!("Closing the shop")),
                Field::new(
                    "items",
                    Kind::List { min: 1, max: 30, width: 200 },
                    t!("The steps"),
                    t!("Count the till\nSwitch off the oven\nWater the plants\nLock both doors"),
                )
                .hint(t!("One per line")),
            ]
        },
    },
    Kit {
        id: "collect",
        widget: true,
        about: true,
        script: include_str!("collect.rhai"),
        command: || t!("drinks"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What do you collect?"), t!("Drinks order")),
                Field::new(
                    "question",
                    Kind::Line { max: 100, optional: false },
                    t!("What should everyone write?"),
                    t!("What would you like to drink?"),
                )
                .plain(t!("Your answer")),
            ]
        },
    },
    Kit {
        id: "countdown",
        widget: true,
        about: false,
        script: include_str!("countdown.rhai"),
        command: || t!("newyear"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What are you waiting for?"), t!("New Year")),
                Field::new("date", Kind::Date, t!("When is it?"), NEW_YEAR),
                Field::new("yearly", Kind::Switch, t!("Comes around every year"), "true"),
                Field::new(
                    "text",
                    Kind::Line { max: 100, optional: true },
                    t!("What to say on the day"),
                    t!("Happy New Year! 🎉"),
                ),
            ]
        },
    },
    Kit {
        id: "score",
        widget: true,
        about: true,
        script: include_str!("score.rhai"),
        command: || t!("score"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What are you playing?"), t!("Table football")),
                Field::new(
                    "items",
                    Kind::List { min: 2, max: 12, width: 40 },
                    t!("Players or teams"),
                    t!("Red\nBlue"),
                )
                .hint(t!("One per line")),
            ]
        },
    },
    Kit {
        id: "quiz",
        widget: true,
        about: false,
        script: include_str!("quiz.rhai"),
        command: || t!("capitals"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What is the quiz about?"), t!("Capitals")),
                Field::new(
                    "pairs",
                    Kind::Pairs { min: 4, max: 100, width: 100 },
                    t!("Questions and answers"),
                    t!("France = Paris\nJapan = Tokyo\nKenya = Nairobi\nPeru = Lima\nVietnam = Hanoi"),
                )
                .hint(t!("One per line, with = in between. The wrong choices come from your other lines")),
            ]
        },
    },
    Kit {
        id: "turns",
        widget: false,
        about: false,
        script: include_str!("turns.rhai"),
        command: || t!("dishes"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What do you take turns with?"), t!("Washing up")),
                Field::new(
                    "items",
                    Kind::List { min: 2, max: 20, width: 40 },
                    t!("Whose turn comes after whose?"),
                    t!("Ann\nBen\nMaya"),
                )
                .hint(t!("One per line")),
                Field::new(
                    "every",
                    Kind::Choice(|| vec![("day", t!("Every day")), ("week", t!("Every week"))]),
                    t!("How often does it change?"),
                    "week",
                ),
                Field::new("date", Kind::Date, t!("When does the first turn start?"), TODAY),
            ]
        },
    },
    Kit {
        id: "ai",
        widget: false,
        about: false,
        script: include_str!("ai.rhai"),
        command: || t!("polite"),
        fields: || {
            vec![
                Field::new("title", Kind::Title, t!("What does the button do?"), t!("Make it polite")),
                Field::new(
                    "text",
                    Kind::Text { max: 1_000 },
                    t!("What should your AI do with a text?"),
                    t!(
                        "Rewrite it so that it sounds friendly and polite. Keep the language. Answer with the new text only."
                    ),
                ),
                Field::new(
                    "place",
                    Kind::Choice(|| {
                        vec![
                            ("draft", t!("My message field")),
                            ("me", t!("Only to me")),
                            ("chat", t!("Into the chat")),
                        ]
                    }),
                    t!("Where does the answer go?"),
                    "draft",
                ),
            ]
        },
    },
];

impl Kit {
    fn manifest(&self) -> Manifest {
        Manifest::parse(self.script).expect("every kit is tested")
    }

    /// Its name, icon and purpose for the reader.
    pub fn intro(&self) -> Manifest {
        self.manifest().localized(lang::current())
    }

    fn head(&self) -> Vec<String> {
        self.script.lines().take_while(|line| line.starts_with("//!")).map(str::to_owned).collect()
    }

    /// The script without its introduction.
    fn body(&self) -> &'static str {
        let mut rest = self.script;
        while let Some((line, after)) = rest.split_once('\n') {
            if !line.starts_with("//!") && !line.trim().is_empty() {
                break;
            }
            rest = after;
        }
        rest
    }
}

/// A kit with everything people filled in, just as they typed it.
#[derive(Clone, PartialEq)]
pub struct Filled {
    pub kit: &'static Kit,
    /// Goes right into a chat, so it needs no command, and its title stands on the card.
    pub widget: bool,
    pub icon: String,
    /// Without the slash.
    pub command: String,
    pub values: BTreeMap<&'static str, String>,
}

impl Filled {
    /// The example every kit starts with. `today` is a date like `2026-12-31`.
    pub fn example(kit: &'static Kit, today: &str) -> Self {
        let values = (kit.fields)().into_iter().map(|field| {
            let text = match field.example {
                TODAY => today.to_owned(),
                NEW_YEAR => {
                    let year: i64 = today.split('-').next().and_then(|y| y.parse().ok()).unwrap_or(2026);
                    format!("{:04}-01-01", year + 1)
                }
                example => example.to_owned(),
            };
            (field.key, text)
        });
        let (icon, command) = (kit.manifest().icon, (kit.command)().to_owned());
        Self { kit, widget: false, icon, command, values: values.collect() }
    }

    /// The same thing as a command to use again and again.
    pub fn into_command(self) -> Self {
        let title = self.get("title");
        let example = (self.kit.fields)().iter().any(|f| matches!(f.kind, Kind::Title) && f.example == title);
        let command = command_for(title).filter(|_| !example).unwrap_or_else(|| (self.kit.command)().to_owned());
        Self { widget: false, command, ..self }
    }

    /// A widget about a message: whatever the message lists is filled in already. The message itself stands above
    /// the card, so there is no need for a title.
    pub fn about(kit: &'static Kit, message: &str, today: &str) -> Self {
        let mut filled = Self { widget: true, ..Self::example(kit, today) };
        let listed = entries(message);
        for field in (kit.fields)() {
            let text = match field.kind {
                Kind::Title => String::new(),
                Kind::List { min, max, width } if listed.len() >= min => {
                    let short = |line: &String| line.chars().take(width).collect::<String>();
                    listed.iter().take(max).map(short).collect::<Vec<_>>().join("\n")
                }
                Kind::List { .. } | Kind::Line { .. } => field.plain.to_owned(),
                _ => continue,
            };
            filled.values.insert(field.key, text);
        }
        filled
    }

    pub fn get(&self, key: &str) -> &str {
        self.values.get(key).map_or("", String::as_str)
    }

    /// The finished plugin. When something is still missing it is not a valid one yet, but [`read`](Self::read)
    /// understands it all the same, so an unfinished form can be put aside.
    pub fn source(&self) -> String {
        let mut lines = if self.widget { self.kit.head() } else { self.command_head() };
        lines.push(String::new());
        lines.push("// What was filled in. The form reads it from here.".into());
        lines.push("fn form() {".into());
        lines.push("    #{".into());
        lines.push(format!("        kit: \"{}\",", self.kit.id));
        for field in (self.kit.fields)().iter().filter(|f| self.widget || !matches!(f.kind, Kind::Title)) {
            lines.push(entry(field.key, &field.kind.value(self.get(field.key))));
        }
        lines.push("    }".into());
        lines.push("}".into());
        lines.push(String::new());
        lines.push(self.kit.body().to_owned());
        lines.join("\n")
    }

    /// The introduction of a command, which goes by the title people gave it.
    fn command_head(&self) -> Vec<String> {
        let intro = self.kit.manifest();
        let title = clean(self.get("title"));
        let mut lines = vec![
            format!("//! name: {title}"),
            format!("//! icon: {}", self.icon),
            format!("//! about: {}", intro.about),
        ];
        let command = |usage: &str| {
            let usage = if usage.is_empty() { String::new() } else { format!(" {usage}") };
            format!("/{}{usage} - {title}", self.command)
        };
        let usage = intro.commands.first().map_or("", |c| c.usage.as_str());
        lines.push(format!("//! command: {}", command(usage)));
        for (code, words) in &intro.translations {
            lines.extend(words.about.iter().map(|about| format!("//! about.{code}: {about}")));
            lines.extend(words.commands.iter().map(|c| format!("//! command.{code}: {}", command(&c.usage))));
        }
        lines.extend(intro.actions.iter().map(|action| format!("//! action: {} - {title}", action.id)));
        lines.extend(intro.permissions.iter().map(|permission| format!("//! allow: {permission}")));
        lines
    }

    /// Turns a plugin back into the form it came from. Gives nothing when it was written another way, or when
    /// someone changed the code since.
    pub fn read(source: &str) -> Option<Self> {
        let source = source.replace("\r\n", "\n");
        let (_, rest) = source.split_once("\nfn form() {\n    #{\n")?;
        let (form, _) = rest.split_once("\n    }\n}\n")?;
        let mut found = BTreeMap::new();
        let mut lines = form.lines().map(str::trim);
        while let Some(line) = lines.next() {
            let (key, value) = line.split_once(": ")?;
            let value = if value == "[" {
                let items: Option<Vec<Value>> = lines
                    .by_ref()
                    .take_while(|line| *line != "],")
                    .map(|line| serde_json::from_str(line.strip_suffix(',')?).ok())
                    .collect();
                Value::Array(items?)
            } else {
                serde_json::from_str(value.strip_suffix(',')?).ok()?
            };
            found.insert(key, value);
        }

        let kit = KITS.iter().find(|kit| found.get("kit").and_then(Value::as_str) == Some(kit.id))?;
        let head = |key: &str| source.lines().find_map(|line| line.strip_prefix(key));
        let widget = found.contains_key("title");
        let mut values = BTreeMap::new();
        for field in (kit.fields)() {
            let text = match field.kind {
                Kind::Title if !widget => head("//! name: ")?.to_owned(),
                kind => kind.text(found.get(field.key)?)?,
            };
            values.insert(field.key, text);
        }
        let command = head("//! command: /")?.split(' ').next()?.to_owned();
        let filled = Self { kit, widget, icon: head("//! icon: ")?.to_owned(), command, values };
        (filled.source() == source).then_some(filled)
    }

    /// What still has to change before it can be saved or sent.
    pub fn problem(&self, field: &Field) -> Option<String> {
        match field.kind {
            // The heading of a card has more room than the name of a plugin.
            Kind::Title if self.widget => {
                Kind::Line { max: HEADING_MAX, optional: true }.problem(self.get(field.key))
            }
            kind => kind.problem(self.get(field.key)),
        }
    }

    pub fn command_problem(&self) -> Option<String> {
        if self.widget {
            return None;
        }
        let name = self.command.as_str();
        if RESERVED_COMMANDS.contains(&name) {
            return Some(t!("/{name} belongs to Hubbub, pick another name", name));
        }
        let fine = (2..=COMMAND_MAX).contains(&name.len()) && name.starts_with(|c: char| c.is_ascii_lowercase());
        (!fine).then(|| t!("Write 2 to 20 characters, with a letter first").into())
    }

    pub fn is_ready(&self) -> bool {
        self.command_problem().is_none() && (self.kit.fields)().iter().all(|field| self.problem(field).is_none())
    }
}

impl Kind {
    /// What was typed, the way the script gets it.
    fn value(self, typed: &str) -> Value {
        match self {
            Self::Title | Self::Line { .. } | Self::Date | Self::Choice(_) => json!(clean(typed)),
            Self::Text { .. } => json!(clean_lines(typed)),
            Self::List { .. } => json!(filled_lines(typed)),
            Self::Pairs { .. } => filled_lines(typed).iter().map(|line| json!(pair(line))).collect(),
            Self::Number { .. } => typed.trim().parse::<i64>().map_or_else(|_| json!(clean(typed)), |n| json!(n)),
            Self::Switch => json!(typed == "true"),
        }
    }

    /// The way back from [`value`](Self::value).
    fn text(self, value: &Value) -> Option<String> {
        let strings = |value: &Value| -> Option<Vec<String>> {
            value.as_array()?.iter().map(|v| v.as_str().map(str::to_owned)).collect()
        };
        match (self, value) {
            (Self::List { .. }, _) => strings(value).map(|lines| lines.join("\n")),
            (Self::Pairs { .. }, _) => {
                let line = |pair: &Value| {
                    let halves = strings(pair)?;
                    // A question with a = of its own can only be told apart by a tab.
                    let between = if halves.first()?.contains('=') { "\t" } else { " = " };
                    Some(halves.join(between))
                };
                let lines: Option<Vec<String>> = value.as_array()?.iter().map(line).collect();
                lines.map(|lines| lines.join("\n"))
            }
            (Self::Switch, Value::Bool(on)) => Some(on.to_string()),
            (Self::Number { .. }, Value::Number(n)) => Some(n.to_string()),
            (_, Value::String(text)) => Some(text.clone()),
            _ => None,
        }
    }

    fn problem(self, typed: &str) -> Option<String> {
        let too_long = |max: usize| t!("Use {max} characters at most", max);
        let in_lines = |lines: usize, min: usize, max: usize| {
            if lines < min {
                Some(tn!(min as i64, "Write at least 1 line", "Write at least {n} lines"))
            } else {
                (lines > max).then(|| t!("Use {max} lines at most", max))
            }
        };
        let long_line = |lines: &[String], width: usize| {
            lines
                .iter()
                .position(|line| line.chars().count() > width)
                .map(|i| t!("Line {line} is too long. Use {max} characters at most", line = i + 1, max = width))
        };
        match self {
            Self::Title | Self::Line { .. } | Self::Text { .. } => {
                let (max, optional) = match self {
                    Self::Line { max, optional } => (max, optional),
                    Self::Text { max } => (max, false),
                    _ => (NAME_MAX, false),
                };
                if typed.trim().is_empty() {
                    return (!optional).then(|| t!("Write something here").into());
                }
                (typed.trim().chars().count() > max).then(|| too_long(max))
            }
            Self::List { min, max, width } => {
                let lines = filled_lines(typed);
                in_lines(lines.len(), min, max).or_else(|| long_line(&lines, width))
            }
            Self::Pairs { min, max, width } => {
                let lines = filled_lines(typed);
                let broken = lines.iter().position(|line| pair(line).len() < 2);
                broken
                    .map(|i| t!("Line {line} needs a = between question and answer", line = i + 1))
                    .or_else(|| in_lines(lines.len(), min, max))
                    .or_else(|| long_line(&lines, width))
            }
            Self::Number { min, max } => {
                let fine = typed.trim().parse::<i64>().is_ok_and(|n| (min..=max).contains(&n));
                (!fine).then(|| t!("Write a whole number from {min} to {max}", min, max))
            }
            Self::Date => (typed.len() != 10).then(|| t!("Pick a date").into()),
            Self::Switch | Self::Choice(_) => None,
        }
    }
}

/// `key: value,` as it stands in the script. Long lists get a line for every entry.
fn entry(key: &str, value: &Value) -> String {
    let Value::Array(items) = value else { return format!("        {key}: {value},") };
    let items: Vec<String> = items
        .iter()
        .map(|item| match item {
            Value::Array(parts) => {
                format!("[{}]", parts.iter().map(Value::to_string).collect::<Vec<_>>().join(", "))
            }
            other => other.to_string(),
        })
        .collect();
    let short = items.join(", ");
    if short.chars().count() <= 80 {
        return format!("        {key}: [{short}],");
    }
    let rows: String = items.iter().map(|item| format!("            {item},\n")).collect();
    format!("        {key}: [\n{rows}        ],")
}

/// One line without anything invisible.
fn clean(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_owned()
}

fn clean_lines(text: &str) -> String {
    text.trim()
        .lines()
        .map(|line| line.replace(|c: char| c.is_control(), " ").trim_end().to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn filled_lines(text: &str) -> Vec<String> {
    // Tabs stay, lists copied from a spreadsheet have them between question and answer.
    text.lines()
        .map(|line| line.replace(|c: char| c.is_control() && c != '\t', " ").trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect()
}

/// What a message lists: its lines, or the choices in "Pizza, sushi or tacos?".
fn entries(message: &str) -> Vec<String> {
    let lines: Vec<(bool, String)> = filled_lines(message)
        .iter()
        .map(|line| {
            let bare = without_marker(line);
            (bare.len() < line.len(), clean(&richtext::plain(bare)))
        })
        .filter(|(_, line)| !line.is_empty())
        .collect();
    if lines.len() > 1 {
        // "What do we need?" on top of a list is not a part of it.
        let heading = !lines[0].0 && (lines[0].1.ends_with([':', '?']) || lines[1..].iter().all(|line| line.0));
        return lines.into_iter().skip(usize::from(heading)).map(|(_, line)| line).collect();
    }
    let Some((_, line)) = lines.first() else { return Vec::new() };
    let mut parts = vec![line.trim_end_matches(['?', '.', '!', ' '])];
    for word in [" | ", "; ", ", ", " / ", " or ", " hoặc ", " hay "] {
        parts = parts.into_iter().flat_map(|part| part.split(word)).collect();
    }
    let sentence = |part: &str| {
        let mut letters = part.trim().chars();
        letters.next().map(|first| first.to_uppercase().chain(letters).collect::<String>())
    };
    parts.into_iter().filter_map(sentence).collect()
}

/// Takes the bullet or number off a line of a list.
fn without_marker(line: &str) -> &str {
    let bullet = ["- ", "* ", "+ ", "• ", "[ ] "].iter().find_map(|mark| line.strip_prefix(mark));
    let number = || {
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let rest = line[digits..].strip_prefix(['.', ')'])?;
        rest.strip_prefix(' ').filter(|_| (1..=3).contains(&digits))
    };
    bullet.or_else(number).unwrap_or(line).trim()
}

/// Splits `France = Paris`. Two cells copied from a spreadsheet work as well.
fn pair(line: &str) -> Vec<String> {
    let halves = line.split_once('\t').or_else(|| line.split_once('='));
    match halves {
        Some((question, answer)) if !question.trim().is_empty() && !answer.trim().is_empty() => {
            vec![clean(question), clean(answer)]
        }
        _ => vec![clean(line)],
    }
}

/// Makes a command out of anything people type: `Trưa nay` becomes `trua_nay`.
pub fn tidy_command(typed: &str) -> String {
    let mut command = String::new();
    for c in fold(typed).chars() {
        match c {
            'a'..='z' | '0'..='9' => command.push(c),
            ' ' | '-' | '_' if !command.is_empty() && !command.ends_with('_') => command.push('_'),
            _ => {}
        }
    }
    command.truncate(COMMAND_MAX);
    command
}

/// Suggests a command for a title: as many of its words as fit.
pub fn command_for(title: &str) -> Option<String> {
    let folded = fold(title);
    let words = folded.split(|c: char| !c.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
    let mut command = String::new();
    for word in words.skip_while(|word| word.starts_with(|c: char| c.is_ascii_digit())) {
        if command.is_empty() {
            command.extend(word.chars().take(COMMAND_MAX));
        } else if command.len() + word.len() < COMMAND_MAX {
            command = format!("{command}_{word}");
        } else {
            break;
        }
    }
    (command.len() > 1).then_some(command)
}

#[cfg(test)]
mod tests;
