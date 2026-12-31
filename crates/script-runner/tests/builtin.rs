//! Tries every built-in plugin the way people use it.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use hubbub_protocol::{
    card::{Block, Card, Tone},
    chat::ChatKind,
    lang::Lang,
    plugin::{ABI_VERSION, HostCall, Invocation, Manifest, Person, PluginEvent, PluginOutput},
};
use hubbub_script_runner::{Host, run};
use serde_json::{Value, json};

fn read(path: &str) -> String {
    let path = format!("{}/../../{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn person(name: &str) -> Person {
    Person { id: format!("id-{name}"), name: name.into() }
}

fn silent() -> Host {
    Rc::new(|call| panic!("the plugin must not ask for {call:?}"))
}

struct Play {
    script: String,
    lang: Lang,
    state: Value,
}

impl Play {
    fn new(plugin: &str) -> Self {
        Self::of(read(&format!("plugins/{plugin}.rhai")))
    }

    fn of(script: String) -> Self {
        Self { script, lang: Lang::En, state: Value::Null }
    }

    fn in_vietnamese(mut self) -> Self {
        self.lang = Lang::Vi;
        self
    }

    fn send(&mut self, who: &str, event: PluginEvent, host: Host) -> PluginOutput {
        let output = run(
            Invocation {
                abi: ABI_VERSION,
                event,
                actor: person(who),
                owner: person("Ann Lee"),
                chat_kind: ChatKind::Group,
                lang: self.lang,
                utc_offset: 0,
                state: self.state.clone(),
                now: 1_767_100_000_000,
                seed: 42,
                script: Some(self.script.clone()),
            },
            host,
        )
        .unwrap_or_else(|e| panic!("{e}"));
        if let Some(card) = &output.card {
            card.check().expect("a valid card");
        }
        if let Some(state) = &output.state {
            self.state = state.clone();
        }
        output
    }

    fn command(&mut self, name: &str, args: &str) -> PluginOutput {
        self.send("Ann Lee", PluginEvent::Command { name: name.into(), args: args.into() }, silent())
    }

    fn click(&mut self, who: &str, id: &str) -> PluginOutput {
        self.send(who, PluginEvent::Action { id: id.into(), value: String::new() }, silent())
    }
}

fn card(output: &PluginOutput) -> &Card {
    output.card.as_ref().unwrap_or_else(|| panic!("expected a card, got {output:?}"))
}

fn texts(output: &PluginOutput) -> String {
    card(output)
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Everything people can read on a card or around it.
fn all_words(output: &PluginOutput) -> String {
    let mut words = vec![output.whisper.clone(), output.toast.clone(), output.text.clone()];
    if let Some(card) = &output.card {
        words.push(card.title.clone());
        words.push(serde_json::to_string(&card.blocks).ok());
    }
    words.into_iter().flatten().collect::<Vec<_>>().join("\n")
}

#[test]
fn every_builtin_plugin_introduces_itself_in_every_language() {
    let mut commands: HashMap<String, String> = HashMap::new();
    let mut count = 0;
    for entry in std::fs::read_dir(format!("{}/../../plugins", env!("CARGO_MANIFEST_DIR"))).unwrap() {
        let path = entry.unwrap().path();
        let manifest = Manifest::parse(&std::fs::read_to_string(&path).unwrap())
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for command in &manifest.commands {
            if let Some(other) = commands.insert(command.name.clone(), manifest.name.clone()) {
                panic!("/{} belongs to both {other} and {}", command.name, manifest.name);
            }
        }
        for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
            let own = manifest.localized(lang);
            assert_ne!((&own.name, &own.about), (&manifest.name, &manifest.about), "{lang:?}");
            assert_eq!(own.commands.len(), manifest.commands.len());
            for (own, english) in own.commands.iter().zip(&manifest.commands) {
                assert_ne!(own.about, english.about, "/{} in {lang:?}", own.name);
            }
            for (own, english) in own.actions.iter().zip(&manifest.actions) {
                assert_ne!(own.label, english.label, "{} in {lang:?}", own.id);
            }
        }
        count += 1;
    }
    assert_eq!(count, 7);
}

#[test]
fn poll_counts_votes_and_lets_people_change_their_mind() {
    let mut poll = Play::new("poll");
    assert!(poll.command("poll", "Not enough options").whisper.is_some());

    let output = poll.command("poll", "Lunch? | Pizza | Sushi");
    assert_eq!(card(&output).title.as_deref(), Some("Lunch?"));

    assert!(texts(&poll.click("Lan", "0")).contains("1 person has voted"));
    poll.click("Ben", "0");
    poll.click("Ann Lee", "1");
    let output = poll.click("Ben", "1");
    assert_eq!(output.toast.as_deref(), Some("You picked Sushi"));
    let Block::Meter { value, max, detail, active, .. } = &card(&output).blocks[1] else { panic!() };
    assert_eq!((*value, *max, detail.as_str(), *active), (2.0, 3.0, "2 votes, 66%", false));

    let output = poll.click("Ben", "1");
    assert_eq!(output.toast.as_deref(), Some("You took your vote back"));
    assert!(texts(&output).contains("2 people have voted"), "{}", texts(&output));

    let refused = poll.click("Lan", "close").toast;
    assert_eq!(refused.as_deref(), Some("Only the person who started the poll can close it"));
    let output = poll.click("Ann Lee", "close");
    assert!(texts(&output).contains("Closed with 2 votes"));
    let winners = card(&output).blocks.iter().filter(|b| matches!(b, Block::Meter { active: true, .. })).count();
    assert_eq!(winners, 2, "in a tie both win");
    assert_eq!(poll.click("Lan", "1").toast.as_deref(), Some("This poll is closed"));
}

#[test]
fn gomoku_plays_a_full_game() {
    let mut game = Play::new("five-in-a-row");
    game.command("gomoku", "");
    // X takes the first row, O the second.
    for i in 0..4 {
        game.click("Ann Lee", &i.to_string());
        if i == 0 {
            assert_eq!(game.click("Ann Lee", "50").toast.as_deref(), Some("Wait for someone else to join"));
        }
        game.click("Lan", &(10 + i).to_string());
    }
    assert_eq!(game.click("Lan", "20").toast.as_deref(), Some("It’s not your turn yet"));
    assert_eq!(game.click("Ben", "20").toast.as_deref(), Some("This game already has two players"));
    assert_eq!(game.click("Ann Lee", "10").toast.as_deref(), Some("That square is taken"));

    let output = game.click("Ann Lee", "4");
    assert!(texts(&output).contains("🏆 Ann Lee won after 9 moves"), "{}", texts(&output));
    let Block::Grid { cells, .. } = &card(&output).blocks[1] else { panic!() };
    let bright: Vec<_> = (0..cells.len()).filter(|&i| cells[i].tone == Tone::Good).collect();
    assert_eq!(bright, [0, 1, 2, 3, 4], "the winning five stand out");
    assert_eq!(game.click("Lan", "30").toast.as_deref(), Some("This game is over"));
    assert!(texts(&game.click("Lan", "again")).contains("Next: ✕"));
}

#[test]
fn gomoku_does_not_wrap_around_the_edge() {
    let mut game = Play::new("five-in-a-row");
    game.command("gomoku", "");
    // 7, 8, 9 end the first row and 10, 11 start the second: not five in a row.
    for (x, o) in [(7, 50), (8, 52), (9, 54), (10, 56)] {
        game.click("Ann Lee", &x.to_string());
        game.click("Lan", &o.to_string());
    }
    let output = game.click("Ann Lee", "11");
    assert!(texts(&output).contains("Next: ◯"), "{}", texts(&output));
}

#[test]
fn bill_splits_to_the_cent_and_tracks_payment() {
    let mut bill = Play::new("split-bill");
    let output = bill.command("split", "$50 Ann, Ben, Chloe");
    assert_eq!(card(&output).title.as_deref(), Some("Split $50"));
    let Block::Checklist { items } = &card(&output).blocks[1] else { panic!() };
    assert_eq!(items[1].label, "Ben: $16.67");
    assert_eq!(items.iter().map(|i| i.done).collect::<Vec<_>>(), [true, false, false], "Ann paid the bill");
    assert!(texts(&output).contains("$33.34 still missing"));

    bill.click("Ben", "1");
    assert!(texts(&bill.click("Ann Lee", "1")).contains("$33.34"), "pressing again takes the tick back");
    bill.click("Ann Lee", "1");
    assert!(texts(&bill.click("Chloe", "2")).contains("All paid"));

    let output = bill.command("split", "€90 for 4 people");
    let Block::Checklist { items } = &card(&output).blocks[1] else { panic!() };
    assert_eq!((items.len(), items[3].label.as_str()), (4, "Person 4: €22.50"));

    for bad in ["", "abc", "0", "$54", "$54 Ben"] {
        assert!(bill.command("split", bad).whisper.is_some(), "\"{bad}\" needs an explanation");
    }
}

#[test]
fn bill_in_dong_rounds_to_full_thousands() {
    let mut bill = Play::new("split-bill").in_vietnamese();
    let output = bill.command("split", "550k Lan, Minh, Lee");
    assert_eq!(card(&output).title.as_deref(), Some("Chia 550.000đ"));
    let Block::Checklist { items } = &card(&output).blocks[1] else { panic!() };
    assert_eq!((items[0].label.as_str(), items[2].done), ("Lan: 184.000đ", true));
    let output = bill.command("split", "1tr2 4 người");
    let Block::Checklist { items } = &card(&output).blocks[1] else { panic!() };
    assert_eq!(items[3].label, "Người 4: 300.000đ");
}

#[test]
fn todo_from_a_message() {
    let mut todo = Play::new("to-do");
    let event = PluginEvent::Message {
        id: "todo".into(),
        text: "Buy drinks\n\nBook a table".into(),
        author: "Lan".into(),
    };
    let output = todo.send("Ann Lee", event, silent());
    assert_eq!(card(&output).title.as_deref(), Some("To do from Lan"));

    let add = PluginEvent::Action { id: "add".into(), value: " Ask Ben ".into() };
    let output = todo.send("Lan", add, silent());
    let Block::Checklist { items } = &card(&output).blocks[0] else { panic!() };
    assert_eq!(items[2].label, "Ask Ben");

    let output = todo.click("Ben", "0");
    let Block::Checklist { items } = &card(&output).blocks[0] else { panic!() };
    assert_eq!((items[0].label.as_str(), items[0].done), ("Buy drinks (Ben)", true));
    assert!(texts(&output).contains("1 of 3 done"));
}

#[test]
fn dice_and_random_choice() {
    let mut dice = Play::new("dice");
    assert!(dice.command("roll", "").text.unwrap().starts_with("Rolled **"));
    let three = dice.command("roll", "3d8").text.unwrap();
    assert_eq!(three.matches(" + ").count(), 2, "{three}");
    for bad in ["0d6", "2d1", "99d6", "abc"] {
        assert!(dice.command("roll", bad).whisper.is_some(), "{bad}");
    }
    let picked = dice.command("pick", "pizza, sushi, tacos").text.unwrap();
    assert!(["pizza", "sushi", "tacos"].iter().any(|x| picked.contains(x)), "{picked}");
}

#[test]
fn rsvp_moves_people_between_lists() {
    let mut party = Play::new("rsvp");
    party.command("rsvp", "Tonight 7 pm");
    party.click("Lan", "yes");
    party.click("Ben", "yes");
    let output = party.click("Lan", "no");
    let Block::Facts { rows } = &card(&output).blocks[0] else { panic!() };
    assert_eq!((rows[0].label.as_str(), rows[0].value.as_str()), ("Coming (1)", "Ben"));
    assert_eq!((rows[1].label.as_str(), rows[1].value.as_str()), ("Maybe (0)", "nobody yet"));
    assert_eq!((rows[2].label.as_str(), rows[2].value.as_str()), ("Can’t come (1)", "Lan"));
}

#[test]
fn translation_uses_the_owners_ai_and_fills_the_draft() {
    let asked = Rc::new(RefCell::new(String::new()));
    let seen = asked.clone();
    let host: Host = Rc::new(move |call| match call {
        HostCall::Ai { prompt } => {
            *seen.borrow_mut() = prompt;
            Ok(json!("À demain"))
        }
        other => panic!("{other:?}"),
    });
    let mut plugin = Play::new("quick-translate");
    let event = PluginEvent::Command { name: "translate".into(), args: "fr See you tomorrow".into() };
    let output = plugin.send("Ann Lee", event, host);
    assert_eq!(output.draft.as_deref(), Some("À demain"));
    assert!(asked.borrow().contains("into French") && asked.borrow().ends_with("See you tomorrow"));
    let help = plugin.command("translate", "").whisper.unwrap();
    assert!(help.starts_with("Try `/translate fr See you tomorrow` (") && help.contains("ja"), "{help}");
}

/// Plays the same moves in every language: whatever the plugin says must change, so no text was forgotten.
#[test]
fn plugins_speak_the_language_of_whoever_calls_them() {
    let scenes: [(&str, &str, &[&str], &[&str]); 6] = [
        ("poll", "poll", &["", "A? | b | c"], &["0", "0", "close", "1"]),
        ("split-bill", "split", &["", "$90 3 people"], &["0"]),
        ("five-in-a-row", "gomoku", &[""], &["0", "1", "again"]),
        ("to-do", "todo", &["", "a | b"], &["0"]),
        ("dice", "roll", &["x", "99", "1"], &[]),
        ("rsvp", "rsvp", &["", "party"], &["yes"]),
    ];
    for (plugin, command, calls, clicks) in scenes {
        let mut english = Play::new(plugin);
        let mut vietnamese = Play::new(plugin).in_vietnamese();
        let compare = |step: &str, a: PluginOutput, b: PluginOutput| {
            let (a, b) = (all_words(&a), all_words(&b));
            assert_ne!(a, b, "{plugin} says the same in both languages at \"{step}\"");
        };
        for args in calls {
            compare(args, english.command(command, args), vietnamese.command(command, args));
        }
        for id in clicks {
            compare(id, english.click("Ann Lee", id), vietnamese.click("Ann Lee", id));
        }
    }
}

#[test]
fn the_starter_templates_work() {
    for (file, greeting, back) in [
        ("docs/starter.rhai", "Hello everyone!", "Said hello back: Lan, Ben"),
        ("docs/starter.vi.rhai", "Chào cả nhà!", "Đã chào lại: Lan, Ben"),
    ] {
        let script = read(file);
        Manifest::parse(&script).unwrap();
        let mut hello = Play::of(script);
        assert!(texts(&hello.command("hello", "")).contains(greeting));
        hello.click("Lan", "hello");
        hello.click("Lan", "hello");
        assert!(texts(&hello.click("Ben", "hello")).contains(back));
    }
}

/// Runs the first example of the guide, so the guide can never be wrong about it.
#[test]
fn the_example_in_the_guide_works() {
    let guide = read("docs/plugins.md");
    let script = guide.split("```rust\n").nth(1).and_then(|s| s.split("```").next()).expect("an example");
    let manifest = Manifest::parse(script).unwrap();
    let mut example = Play::of(script.to_owned());
    example.command(&manifest.commands[0].name, "");
    let output = example.click("Lan", "wave");
    assert!(all_words(&output).contains('1'), "{}", all_words(&output));
}

fn run_source(script: &str, host: Host) -> Result<PluginOutput, String> {
    run(
        Invocation {
            abi: ABI_VERSION,
            event: PluginEvent::Command { name: "test".into(), args: String::new() },
            actor: person("Ann"),
            owner: person("Ann"),
            chat_kind: ChatKind::Saved,
            lang: Lang::En,
            utc_offset: 420,
            state: Value::Null,
            now: 1_798_738_200_000,
            seed: 1,
            script: Some(script.into()),
        },
        host,
    )
}

#[test]
fn errors_point_at_the_line_to_fix() {
    let error = run_source("fn command(ctx) {\n  let x = 1;\n  nothing_here(x)\n}", silent()).unwrap_err();
    assert!(error.starts_with("Line 3:") && error.contains("nothing_here"), "{error}");

    let error = run_source("fn command(ctx) {\n  let x = ;\n}", silent()).unwrap_err();
    assert!(error.starts_with("Line 2:"), "{error}");

    let error = run_source("fn other(ctx) {}", silent()).unwrap_err();
    assert!(error.contains("fn command(ctx)"), "{error}");

    let error = run_source("fn command(ctx) { #{ txt: \"a\" } }", silent()).unwrap_err();
    assert!(error.contains("txt"), "{error}");

    let error = run_source("fn command(ctx) {\n\n throw \"broken\" }", silent()).unwrap_err();
    assert_eq!(error, "Line 3: broken");
}

#[test]
fn a_denied_permission_can_be_caught_by_the_script() {
    let host: Host = Rc::new(|_| Err("no permission for AI".into()));
    let error = run_source("fn command(ctx) { ai(\"x\") }", host.clone()).unwrap_err();
    assert!(error.contains("no permission for AI"), "{error}");

    let output =
        run_source("fn command(ctx) { try { return ai(\"x\"); } catch { return \"skipped\"; } }", host).unwrap();
    assert_eq!(output.text.as_deref(), Some("skipped"));
}

#[test]
fn scripts_cannot_escape_or_recurse_forever() {
    assert!(run_source("fn command(ctx) { eval(\"1\") }", silent()).is_err());
    assert!(run_source("import \"a\" as b; fn command(ctx) {}", silent()).is_err());
    let error = run_source("fn f(x) { f(x + 1) } fn command(ctx) { f(0) }", silent()).unwrap_err();
    assert!(error.contains("too deeply"), "{error}");
}

#[test]
fn functions_can_read_top_level_constants() {
    let script = "const SIZE = 3; let names = [\"a\", \"b\"];
        fn twice(SIZE) { SIZE * 2 }
        fn command(ctx) { `${SIZE * SIZE} ${names.len()} ${twice(5)}` }";
    assert_eq!(run_source(script, silent()).unwrap().text.as_deref(), Some("9 2 10"));
}

#[test]
fn times_are_those_of_the_caller() {
    let script = "fn command(ctx) { `${ctx.lang} ${day(ctx.now)} ${clock(ctx.now)}` }";
    assert_eq!(run_source(script, silent()).unwrap().text.as_deref(), Some("en 1 Jan 2027 00:30"));
}
