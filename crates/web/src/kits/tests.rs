//! Fills in every kit and really runs what comes out.

use std::{collections::BTreeSet, rc::Rc};

use hubbub_protocol::{
    card::{Block, Card},
    chat::ChatKind,
    lang::Lang,
    plugin::{ABI_VERSION, HostCall, Invocation, Permission, Person, PluginEvent, PluginOutput},
};
use hubbub_script_runner::{Host, run};

use super::*;
use crate::prefs::use_lang;

/// 2026-12-31, half past five in the afternoon.
const NOW: i64 = 1_798_738_200_000;
const DATE: &str = "2026-12-31";

fn in_every_language(test: impl Fn(Lang)) {
    for lang in Lang::ALL {
        use_lang(lang);
        test(lang);
    }
    use_lang(Lang::En);
}

fn kit(id: &str) -> &'static Kit {
    KITS.iter().find(|kit| kit.id == id).unwrap()
}

/// Kits as they go into a chat.
fn widget(id: &str, values: &[(&'static str, &str)]) -> Filled {
    Filled { widget: true, ..filled(id, values) }
}

/// The example of a kit with some blanks filled in differently.
fn filled(id: &str, values: &[(&'static str, &str)]) -> Filled {
    let mut filled = Filled::example(kit(id), DATE);
    for (key, text) in values {
        assert!(filled.values.insert(key, (*text).to_owned()).is_some(), "{id} has no blank called {key}");
    }
    filled
}

struct Play {
    script: String,
    command: String,
    lang: Lang,
    now: i64,
    state: Value,
}

impl Play {
    fn new(filled: &Filled) -> Self {
        assert!(filled.is_ready(), "{}", filled.source());
        Self {
            script: filled.source(),
            command: filled.command.clone(),
            lang: lang::current(),
            now: NOW,
            state: Value::Null,
        }
    }

    fn send(&mut self, who: &str, event: PluginEvent) -> PluginOutput {
        let person = |name: &str| Person { id: format!("id-{name}"), name: name.into() };
        // The AI answers with the question, which shows what it was asked.
        let host: Host = Rc::new(|call| match call {
            HostCall::Ai { prompt } => Ok(json!(prompt)),
            other => panic!("a kit asked for {other:?}"),
        });
        let output = run(
            Invocation {
                abi: ABI_VERSION,
                event,
                actor: person(who),
                owner: person("Ann"),
                chat_kind: ChatKind::Group,
                lang: self.lang,
                utc_offset: 0,
                state: self.state.clone(),
                now: self.now,
                seed: 7,
                script: Some(self.script.clone()),
            },
            host,
        )
        .unwrap_or_else(|error| panic!("{error}\n{}", self.script));
        if let Some(card) = &output.card {
            card.check().unwrap_or_else(|error| panic!("{error}\n{card:?}"));
        }
        if let Some(state) = &output.state {
            self.state = state.clone();
        }
        output
    }

    fn call(&mut self, args: &str) -> PluginOutput {
        self.send("Ann", PluginEvent::Command { name: self.command.clone(), args: args.into() })
    }

    fn press(&mut self, who: &str, id: &str) -> PluginOutput {
        self.send(who, PluginEvent::Action { id: id.into(), value: String::new() })
    }

    fn write(&mut self, who: &str, id: &str, value: &str) -> PluginOutput {
        self.send(who, PluginEvent::Action { id: id.into(), value: value.into() })
    }
}

fn card(output: &PluginOutput) -> &Card {
    output.card.as_ref().unwrap_or_else(|| panic!("expected a card, got {output:?}"))
}

fn title(output: &PluginOutput) -> &str {
    card(output).title.as_deref().unwrap_or_default()
}

fn texts(output: &PluginOutput) -> String {
    let texts = card(output).blocks.iter().filter_map(|block| match block {
        Block::Text { text, .. } => Some(text.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n")
}

fn facts(output: &PluginOutput) -> Vec<(String, String)> {
    let rows = card(output).blocks.iter().filter_map(|block| match block {
        Block::Facts { rows } => Some(rows),
        _ => None,
    });
    rows.flatten().map(|row| (row.label.clone(), row.value.clone())).collect()
}

/// The buttons, as (id, label).
fn buttons(output: &PluginOutput) -> Vec<(String, String)> {
    let rows = card(output).blocks.iter().filter_map(|block| match block {
        Block::Buttons { items } => Some(items),
        _ => None,
    });
    rows.flatten().map(|button| (button.id.clone(), button.label.clone())).collect()
}

/// The lines with a bar, as (label, value, detail).
fn meters(output: &PluginOutput) -> Vec<(String, f64, String)> {
    let rows = card(output).blocks.iter().filter_map(|block| match block {
        Block::Meter { label, value, detail, .. } => Some((label.clone(), *value, detail.clone())),
        _ => None,
    });
    rows.collect()
}

fn owned(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    rows.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
}

#[test]
fn every_kit_introduces_itself_in_every_language() {
    let ids: BTreeSet<_> = KITS.iter().map(|kit| kit.id).collect();
    assert_eq!(ids.len(), KITS.len());
    for kit in &KITS {
        let english = kit.manifest();
        for lang in Lang::ALL.into_iter().filter(|lang| *lang != Lang::En) {
            let own = english.localized(lang);
            assert!(own.name != english.name && own.about != english.about, "{} in {lang:?}", kit.id);
            let (own, english) = (&own.commands[0].usage, &english.commands[0].usage);
            assert!(english.is_empty() || own != english, "{} in {lang:?}", kit.id);
        }
    }
}

#[test]
fn every_example_is_a_working_plugin() {
    in_every_language(|lang| {
        let mut commands = BTreeSet::new();
        for kit in &KITS {
            let example = Filled::example(kit, DATE);
            assert!(commands.insert(example.command.clone()), "two kits suggest /{}", example.command);
            assert_eq!(tidy_command(&example.command), example.command, "{} in {lang:?}", kit.id);
            for field in (kit.fields)() {
                assert_eq!(example.problem(&field), None, "{} of {} in {lang:?}", field.key, kit.id);
            }

            let source = example.source();
            let manifest = Manifest::parse(&source).unwrap_or_else(|error| panic!("{error}\n{source}"));
            assert_eq!(manifest.name, example.get("title"));
            assert_eq!(manifest.commands[0].name, example.command);
            assert_eq!(manifest.permissions, kit.manifest().permissions);
            assert!(Filled::read(&source).is_some_and(|read| read == example), "{source}");

            let output = Play::new(&example).call("");
            assert!(output.card.is_some() || output.whisper.is_some(), "{} says nothing", kit.id);
        }
    });
}

#[test]
fn widgets_carry_their_title_on_the_card() {
    in_every_language(|lang| {
        for kit in KITS.iter().filter(|kit| kit.widget) {
            let mut form = Filled { widget: true, ..Filled::example(kit, DATE) };
            let long = "Which of these evenings would suit everyone best for the trip to the lake?";
            form.values.insert("title", long.into());
            assert!(form.is_ready(), "a card has more room than the name of a plugin");
            let source = form.source();
            let manifest = Manifest::parse(&source).unwrap();
            assert_eq!(manifest.localized(lang).name, kit.intro().name);
            assert!(manifest.permissions.is_empty(), "nobody is asked for permissions");
            assert!(
                Filled::read(&source).is_some_and(|read| read.widget && read.values == form.values),
                "{source}"
            );
            assert_eq!(title(&Play::new(&form).call("")), long, "{} in {lang:?}", kit.id);

            // Without a title the message above it, or the result, speaks for itself.
            form.values.insert("title", String::new());
            assert!(form.is_ready());
            assert!(Filled::read(&form.source()).is_some_and(|read| read.values == form.values));
            assert!(Play::new(&form).call("").card.is_some());
        }
    });
    let output = Play::new(&widget("pick", &[("title", "Lunch?"), ("items", "Pizza\nPizza")])).call("");
    assert_eq!((title(&output), texts(&output).as_str()), ("Lunch?", "**Pizza**\nOne of 2, picked for Ann"));
    let output = Play::new(&widget("countdown", &[("title", "Tết"), ("date", "2027-02-06")])).call("");
    assert_eq!((title(&output), texts(&output).as_str()), ("Tết", "**37 days to go**\n6 Feb 2027"));
}

#[test]
fn a_widget_can_become_a_command() {
    let saved = widget("vote", &[("title", "Which evening?")]).into_command();
    assert_eq!((saved.command.as_str(), saved.get("title")), ("which_evening", "Which evening?"));
    assert!(saved.is_ready() && Filled::read(&saved.source()).is_some_and(|read| read == saved));
    let as_it_was = widget("vote", &[]).into_command();
    assert_eq!(
        (as_it_was.command.as_str(), as_it_was.is_ready()),
        ("evening", true),
        "the example has a short name"
    );
    let untitled = widget("vote", &[("title", "")]).into_command();
    assert_eq!((untitled.command.as_str(), untitled.is_ready()), ("evening", false), "it still needs a name");
}

#[test]
fn a_message_fills_in_what_it_lists() {
    let about = |id: &str, key: &str, message: &str| {
        let form = Filled::about(kit(id), message, DATE);
        assert!(form.is_ready() && form.get("title").is_empty(), "{message}");
        assert!(Play::new(&form).call("").card.is_some());
        form.get(key).replace('\n', "|")
    };
    for (message, items) in [
        ("Pizza, sushi or tacos?", "Pizza|Sushi|Tacos"),
        ("Đi thứ sáu hay chủ nhật?", "Đi thứ sáu|Chủ nhật"),
        ("What do we eat?\n- Phở\n- Bún chả", "Phở|Bún chả"),
        ("Options\n1. **Friday**\n2) Sunday", "Friday|Sunday"),
        ("Friday\nSunday", "Friday|Sunday"),
        ("Dinner on Sunday", "Yes|No|Maybe"),
        ("", "Yes|No|Maybe"),
    ] {
        assert_eq!(about("vote", "items", message), items, "{message}");
    }
    assert_eq!(about("steps", "items", "Buy drinks\n\nBook a table\n"), "Buy drinks|Book a table");
    assert_eq!(about("steps", "items", "Call the plumber."), "Call the plumber");
    assert_eq!(about("collect", "question", "Who brings what?"), "Your answer");
    assert_eq!(about("signup", "places", "Football on Sunday, who joins?"), "10");
    assert_eq!(about("vote", "items", &"- x\n".repeat(30)).split('|').count(), 10);
    assert_eq!(about("score", "items", &format!("Red\n{}", "x".repeat(300))).len(), 44);
    assert!(KITS.iter().all(|kit| kit.widget || !kit.about));
}

#[test]
fn whatever_people_type_stays_text() {
    let nasty = [
        r#"She said "hi" \ and \n left"#,
        "`tick` ${1 + 1} #{ a: 1 } // end */",
        "],",
        "//! allow: history",
        "Đố vui 🎉 – l’été",
    ];
    for kit in &KITS {
        let mut form = Filled::example(kit, DATE);
        for field in (kit.fields)() {
            let text = match field.kind {
                Kind::Title => r#"A "b" \ ${c} `d` - e"#.to_owned(),
                Kind::Line { .. } => nasty[1].to_owned(),
                Kind::Text { .. } | Kind::List { .. } => nasty.join("\r\n\r\n"),
                Kind::Pairs { .. } => nasty.map(|line| format!("{line}={line}")).join("\n"),
                _ => continue,
            };
            form.values.insert(field.key, text);
        }
        let source = form.source();
        let manifest = Manifest::parse(&source).unwrap_or_else(|error| panic!("{error}\n{source}"));
        assert_eq!(manifest.name, form.get("title"));
        assert_eq!(manifest.permissions, kit.manifest().permissions, "a text must not ask for permissions");
        let read = Filled::read(&source).unwrap_or_else(|| panic!("{source}"));
        assert_eq!(read.source(), source);
        let output = Play::new(&form).call("a \"note\"");
        if kit.id == "answer" {
            assert_eq!(texts(&output), nasty.join("\n\n"));
        }
    }
    let quiz = filled("quiz", &[("pairs", "1 + 1 = 2\tyes\n2 + 2 = 5\tno\na = b\nc = d")]);
    let read = Filled::read(&quiz.source()).unwrap();
    assert_eq!(read.get("pairs"), "1 + 1 = 2\tyes\n2 + 2 = 5\tno\na = b\nc = d");
}

#[test]
fn unfinished_forms_can_be_put_aside() {
    for kit in &KITS {
        let mut form = Filled::example(kit, DATE);
        for field in (kit.fields)() {
            let blank = if matches!(field.kind, Kind::Switch | Kind::Choice(_)) { field.example } else { "" };
            form.values.insert(field.key, blank.to_owned());
        }
        form.command.clear();
        assert!(!form.is_ready() && form.command_problem().is_some());
        assert!(Filled::read(&form.source()).is_some_and(|read| read == form), "{}", form.source());
    }
}

#[test]
fn only_untouched_code_turns_back_into_a_form() {
    let source = filled("pick", &[]).source();
    assert!(Filled::read(&source).is_some());
    assert!(Filled::read(&source.replace('\n', "\r\n")).is_some(), "Windows line ends change nothing");
    for (from, to) in [("\"Pizza\"", "Pizza"), ("Pick again", "Once more"), ("//! about: Lets", "//! about: Let")]
    {
        let changed = source.replace(from, to);
        assert!(changed != source && Filled::read(&changed).is_none(), "{from}");
    }
    for other in ["", include_str!("../../../../docs/starter.rhai"), include_str!("../../../../plugins/poll.rhai")]
    {
        assert!(Filled::read(other).is_none());
    }
}

#[test]
fn says_what_is_missing() {
    let problem = |id: &str, key: &'static str, text: &str| {
        let form = filled(id, &[(key, text)]);
        let field = (form.kit.fields)().into_iter().find(|field| field.key == key).unwrap();
        form.problem(&field).unwrap_or_default()
    };
    assert_eq!(problem("pick", "title", "  "), "Write something here");
    assert_eq!(problem("pick", "title", &"x".repeat(41)), "Use 40 characters at most");
    assert_eq!(problem("pick", "items", "one\n\n"), "Write at least 2 lines");
    assert_eq!(problem("vote", "items", &"a\n".repeat(11)), "Use 10 lines at most");
    assert_eq!(
        problem("score", "items", &format!("Red\n{}", "x".repeat(41))),
        "Line 2 is too long. Use 40 characters at most"
    );
    assert_eq!(problem("quiz", "pairs", "a = b\nc"), "Line 2 needs a = between question and answer");
    assert_eq!(problem("signup", "places", "ten"), "Write a whole number from 0 to 60");
    assert_eq!(problem("signup", "places", "61"), "Write a whole number from 0 to 60");
    assert_eq!(problem("countdown", "date", ""), "Pick a date");
    assert_eq!(problem("countdown", "text", ""), "", "this one may stay empty");

    let mut form = filled("pick", &[]);
    for (command, fine) in [("lunch", true), ("a", false), ("2go", false), ("ai", false), ("", false)] {
        form.command = command.into();
        assert_eq!(form.command_problem().is_none(), fine, "{command}");
    }
}

#[test]
fn makes_commands_out_of_words() {
    for (typed, command) in [
        ("lunch", "lunch"),
        ("/Trưa nay ăn gì?", "trua_nay_an_gi"),
        ("  my - list ", "my_list_"),
        ("a_very_long_name_for_a_command", "a_very_long_name_for"),
        ("🎉", ""),
    ] {
        assert_eq!(tidy_command(typed), command, "{typed}");
    }
    for (title, command) in [
        ("What’s for lunch?", Some("what_s_for_lunch")),
        ("Đá bóng chủ nhật tuần này", Some("da_bong_chu_nhat")),
        ("2 cups of tea", Some("cups_of_tea")),
        ("Donaudampfschifffahrtsgesellschaft", Some("donaudampfschifffahr")),
        ("🎉", None),
        ("A", None),
    ] {
        assert_eq!(command_for(title).as_deref(), command, "{title}");
        assert!(command.is_none_or(|c| tidy_command(c) == c));
    }
}

#[test]
fn picks_something_else_the_next_time() {
    let mut lunch = Play::new(&filled("pick", &[("items", "Pizza\nSushi")]));
    let mut before = title(&lunch.call("")).to_owned();
    for _ in 0..5 {
        let output = lunch.press("Ben", "again");
        assert_ne!(title(&output), before, "two choices take turns");
        before = title(&output).to_owned();
    }
    assert_eq!(texts(&lunch.press("Maya", "again")), "Pick number 7, for Maya");
}

#[test]
fn votes_show_names_until_there_are_too_many() {
    let mut vote = Play::new(&filled("vote", &[("items", "Friday\nSunday")]));
    assert_eq!(title(&vote.call("Dinner at Maya’s")), "Dinner at Maya’s");
    vote.press("Ann", "0");
    vote.press("Ben", "0");
    let output = vote.press("Maya", "1");
    assert_eq!(output.toast.as_deref(), Some("You picked Sunday"));
    assert_eq!(
        meters(&output),
        [("Friday".into(), 2.0, "Ann, Ben".into()), ("Sunday".into(), 1.0, "Maya".into())]
    );
    for name in ["Tom", "Lin", "Kim"] {
        vote.press(name, "0");
    }
    assert_eq!(meters(&vote.press("Maya", "0"))[0].2, "6");
    assert_eq!(vote.press("Maya", "0").toast.as_deref(), Some("You took your vote back"));
    assert!(vote.press("Ben", "close").card.is_none(), "only whoever started it");
    assert_eq!(texts(&vote.press("Ann", "close")), "Closed with 5 votes");
    assert_eq!(vote.press("Maya", "1").toast.as_deref(), Some("This vote is closed"));

    let mut secret = Play::new(&filled("vote", &[("names", "false")]));
    secret.call("");
    assert_eq!(meters(&secret.press("Ann", "0"))[0].2, "1");
}

#[test]
fn latecomers_wait_until_someone_leaves() {
    let mut football = Play::new(&filled("signup", &[("places", "2")]));
    football.call("Sunday 8 am");
    football.press("Ann", "in");
    football.press("Ben", "in");
    let output = football.press("Maya", "in");
    assert_eq!(texts(&output), "1. Ann\n2. Ben\nWaiting for a place: Maya");
    assert_eq!(football.press("Maya", "in").toast.as_deref(), Some("You are on the list already"));
    assert_eq!(football.press("Tom", "out").toast.as_deref(), Some("You are not on the list"));
    let output = football.press("Ann", "out");
    assert_eq!(texts(&output), "1. Ben\n2. Maya\nFull. New names go on the waiting list");
    assert_eq!(meters(&output)[0].0, "2 of 2 places taken");

    let mut open = Play::new(&filled("signup", &[("places", "0")]));
    open.call("");
    for i in 0..60 {
        assert!(meters(&open.press(&format!("Person {i}"), "in")).is_empty(), "no bar without a limit");
    }
    assert_eq!(open.press("One more", "in").toast.as_deref(), Some("The list is full"));
}

#[test]
fn steps_remember_who_did_them() {
    let mut closing = Play::new(&filled("steps", &[("items", "Count the till\nLock up")]));
    closing.call("");
    let output = closing.press("Ben", "1");
    let Block::Checklist { items } = &card(&output).blocks[0] else { panic!() };
    assert_eq!((items[1].label.as_str(), items[1].done, items[0].done), ("Lock up (Ben)", true, false));
    assert_eq!(texts(&output), "1 of 2 done");
    assert_eq!(texts(&closing.press("Ann", "0")), "All done! 🎉");
    assert_eq!(texts(&closing.press("Ann", "1")), "1 of 2 done", "pressing again takes the tick back");
}

#[test]
fn an_order_adds_up_what_people_want() {
    let mut drinks = Play::new(&filled("collect", &[]));
    drinks.call("");
    drinks.write("Ann", "answer", "Iced tea");
    drinks.write("Ben", "answer", "Coffee");
    drinks.write("Ben", "answer", " iced TEA ");
    assert!(drinks.write("Tom", "answer", "  ").card.is_none());
    let output = drinks.write("Maya", "answer", "Water");
    assert_eq!(facts(&output), owned(&[("Ann", "Iced tea"), ("Ben", "iced TEA"), ("Maya", "Water")]));
    assert_eq!(drinks.press("Tom", "remove").toast.as_deref(), Some("You have not written anything yet"));
    assert!(drinks.press("Ben", "close").card.is_none(), "only whoever started it");
    assert_eq!(texts(&drinks.press("Ann", "close")), "2 × Iced tea\n1 × Water\nClosed with 3 answers");
    assert_eq!(drinks.write("Tom", "answer", "Milk").toast.as_deref(), Some("This list is closed"));
}

#[test]
fn counts_down_to_the_day() {
    let on = |date: &str, yearly: &str| {
        let output = Play::new(&filled("countdown", &[("date", date), ("yearly", yearly)])).call("");
        (title(&output).to_owned(), texts(&output))
    };
    assert_eq!(on("2027-01-01", "false"), ("Tomorrow!".into(), "1 Jan 2027".into()));
    assert_eq!(on("2027-01-10", "false").0, "10 days to go");
    assert_eq!(on("2026-12-31", "true"), ("Happy New Year! 🎉".into(), "31 Dec 2026".into()));
    assert_eq!(on("2026-12-30", "false").0, "That was yesterday");
    assert_eq!(on("2026-12-01", "false").0, "30 days ago");
    assert_eq!(on("1990-12-30", "true"), ("364 days to go".into(), "30 Dec 2027".into()), "a birthday");
    assert_eq!(on("2024-02-29", "true").1, "1 Mar 2027");

    let mut plain = Play::new(&filled("countdown", &[("date", DATE), ("text", "")]));
    assert_eq!(title(&plain.call("")), "Today!");
}

#[test]
fn keeps_the_score() {
    let mut game = Play::new(&filled("score", &[]));
    game.call("Final");
    game.press("Ann", "0");
    game.press("Ben", "1");
    let output = game.press("Ann", "1");
    assert_eq!(meters(&output), [("Red".into(), 1.0, "1".into()), ("👑 Blue".into(), 2.0, "2".into())]);
    assert_eq!(meters(&game.press("Ann", "undo"))[1].1, 1.0);
    game.press("Ann", "undo");
    game.press("Ann", "undo");
    assert_eq!(game.press("Ann", "undo").toast.as_deref(), Some("There is nothing to take back"));
}

#[test]
fn a_quiz_goes_through_every_question() {
    let answers =
        [("France", "Paris"), ("Japan", "Tokyo"), ("Kenya", "Nairobi"), ("Peru", "Lima"), ("Vietnam", "Hanoi")];
    let mut quiz = Play::new(&filled("quiz", &[]));
    let mut output = quiz.call("");
    let mut asked = BTreeSet::new();
    for round in 0..5 {
        let question = title(&output).to_owned();
        let answer = answers.iter().find(|(q, _)| *q == question).unwrap().1;
        assert!(asked.insert(question), "no question comes twice");
        let options: Vec<_> = buttons(&output).into_iter().filter(|(id, _)| id != "show").collect();
        assert_eq!(options.len(), 4);
        let right = &options.iter().find(|(_, label)| label == answer).unwrap().0;
        let wrong = &options.iter().find(|(_, label)| label != answer).unwrap().0;
        assert_eq!(quiz.press("Ben", wrong).toast.as_deref(), Some("Not quite"));
        assert_eq!(quiz.press("Ben", right).toast.as_deref(), Some("You only get one try per question"));
        let solved = quiz.press(if round < 3 { "Ann" } else { "Maya" }, right);
        assert!(texts(&solved).starts_with(&format!("**{answer}**")), "{}", texts(&solved));
        assert_eq!(quiz.press("Tom", right).toast.as_deref(), Some("This question is over"));
        if round == 4 {
            assert_eq!(facts(&solved), owned(&[("Ann", "3"), ("Maya", "2")]));
        }
        output = quiz.press("Tom", "next");
    }
    assert!(asked.contains(title(&output)), "then it starts over");
    assert!(texts(&quiz.press("Ann", "show")).starts_with("**"));
}

#[test]
fn turns_move_on_by_themselves() {
    // Monday, December 28.
    let form = filled("turns", &[("date", "2026-12-28")]);
    let mut dishes = Play::new(&form);
    let output = dishes.call("");
    assert_eq!(title(&output), "This week: Ann");
    assert_eq!(facts(&output), owned(&[("4 Jan 2027", "Ben"), ("11 Jan 2027", "Maya")]));
    dishes.now += 4 * 86_400_000;
    assert_eq!(title(&dishes.call("")), "This week: Ben");
    dishes.now += 14 * 86_400_000;
    assert_eq!(title(&dishes.call("")), "This week: Ann");

    let daily = |date: &str| Play::new(&filled("turns", &[("date", date), ("every", "day")])).call("");
    assert_eq!(title(&daily(DATE)), "Today: Ann");
    let output = daily("2026-12-30");
    assert_eq!((title(&output), facts(&output)[0].clone()), ("Today: Ben", ("1 Jan 2027".into(), "Maya".into())));
    let output = daily("2027-01-02");
    assert_eq!(
        (title(&output), facts(&output)[0].clone()),
        ("Ann starts on 2 Jan 2027", ("3 Jan 2027".into(), "Ben".into()))
    );
}

#[test]
fn the_ai_gets_the_instruction_and_the_text() {
    for (place, pick) in [
        ("draft", (|o| o.draft) as fn(PluginOutput) -> Option<String>),
        ("me", |o| o.whisper),
        ("chat", |o| o.text),
    ] {
        let form = filled("ai", &[("text", "Shout it"), ("place", place)]);
        let mut shout = Play::new(&form);
        assert_eq!(Manifest::parse(&shout.script).unwrap().permissions, [Permission::Ai]);
        assert_eq!(
            pick(shout.call("good morning")).unwrap(),
            "Shout it\n\nThe text:\n\"\"\"\ngood morning\n\"\"\""
        );
        let event = PluginEvent::Message { id: "run".into(), text: "hello".into(), author: "Ben".into() };
        assert!(pick(shout.send("Ann", event)).unwrap().contains("hello"));
        assert!(shout.call("").whisper.unwrap().contains("`/polite`"));
    }
}
