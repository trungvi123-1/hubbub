use futures_util::future::join_all;
use hubbub_protocol::{
    ChatId, Uuid,
    card::{Block, Card},
    chat::{ChatKind, Message, Via},
    event::{ChatEvent, ServerFrame},
    plugin::{Permission, PluginInfo, PluginSource, PreviewReport, RunReply},
};
use reqwest::Method;
use serde_json::{Value, json};

use crate::{
    ai::connect_ai,
    common::{Server, User},
};

async fn find(user: &User, name: &str) -> PluginInfo {
    let all: Vec<PluginInfo> = user.get("/plugins").await;
    all.into_iter().find(|p| p.manifest.name == name).unwrap_or_else(|| panic!("there is no plugin {name}"))
}

async fn install(user: &User, name: &str) -> PluginInfo {
    let plugin = find(user, name).await;
    let grant = plugin.manifest.permissions.clone();
    user.post(&format!("/plugins/{}/install", plugin.id), json!({ "grant": grant })).await
}

/// Creates and installs a plugin of one's own.
async fn write(user: &User, header: &str, body: &str) -> PluginInfo {
    let source = format!(
        "//! name: Test\n//! icon: 🧪\n//! about: For testing\n//! command: /test - Test\n{header}\n{body}"
    );
    let plugin: PluginInfo = user.post("/plugins", json!({ "source": source })).await;
    user.post(&format!("/plugins/{}/install", plugin.id), json!({ "grant": plugin.manifest.permissions })).await
}

fn call(plugin: &PluginInfo, name: &str, args: &str) -> Value {
    json!({ "plugin_id": plugin.id, "name": name, "args": args })
}

async fn command(user: &User, chat: ChatId, plugin: &PluginInfo, name: &str, args: &str) -> RunReply {
    user.post(&format!("/chats/{chat}/commands"), call(plugin, name, args)).await
}

async fn click(user: &User, message: Uuid, action: &str) -> RunReply {
    user.post(&format!("/messages/{message}/card"), json!({ "action": action })).await
}

fn votes(card: &Card) -> Vec<f64> {
    card.blocks
        .iter()
        .filter_map(|b| if let Block::Meter { value, .. } = b { Some(*value) } else { None })
        .collect()
}

#[tokio::test]
async fn store_lists_builtin_plugins_and_installing_is_personal() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let all: Vec<PluginInfo> = ann.get("/plugins").await;
    assert_eq!(all.len(), 7);
    assert!(all.iter().all(|p| p.author.is_none() && p.install.is_none()));
    let mut on_ann = ann.connect().await;

    let poll = install(&ann, "Poll").await;
    on_ann.wait("the plugin sync", |f| matches!(f, ServerFrame::PluginsChanged)).await;
    assert!(poll.install.unwrap().enabled);
    assert!(find(&lan, "Poll").await.install.is_none(), "others are not affected");
    assert_eq!(find(&lan, "Poll").await.installs, 1);

    let chat = ann.chat_of(ChatKind::Saved).await.id;
    let path = format!("/plugins/{}/install", poll.id);
    ann.ok(Method::PATCH, &path, json!({ "enabled": false })).await;
    let run = format!("/chats/{chat}/commands");
    assert!(
        ann.fails(Method::POST, &run, call(&find(&ann, "Poll").await, "poll", "a|b|c"))
            .await
            .1
            .message
            .contains("switched off")
    );
    ann.ok(Method::DELETE, &path, json!({})).await;
    assert_eq!(ann.fails(Method::POST, &run, call(&find(&ann, "Poll").await, "poll", "a|b|c")).await.0, 404);
    assert_eq!(find(&ann, "Poll").await.installs, 0);

    let found: Vec<PluginInfo> = ann.get("/plugins?q=co%20caro").await;
    assert_eq!(found.len(), 1, "other languages are searched too, without accents");
}

#[tokio::test]
async fn everyone_can_vote_at_the_same_time() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let people = join_all((0..12).map(|i| {
        let server = &server;
        async move { server.user(&format!("friend_{i}")).await }
    }))
    .await;
    let group = ann.group("Lunch", &people.iter().collect::<Vec<_>>()).await;
    let poll = install(&ann, "Poll").await;
    let mut on_friend = people[0].connect().await;

    let posted = command(&ann, group, &poll, "poll", "Lunch? | Pizza | Sushi").await.posted.unwrap();
    // The note that the group was made can still be on its way.
    let card = |e: &ChatEvent| matches!(e, ChatEvent::MessageNew { message, .. } if message.card.is_some());
    let ChatEvent::MessageNew { message, .. } = on_friend.wait_event("the new card", card).await else {
        unreachable!()
    };
    assert_eq!(message.card.unwrap().title.as_deref(), Some("Lunch?"));
    assert_eq!(message.via, Some(Via::Plugin { name: "Poll".into(), icon: "📊".into() }));

    // Not a single vote may get lost, although everyone presses at once.
    join_all(people.iter().enumerate().map(|(i, p)| click(p, posted, if i % 3 == 0 { "0" } else { "1" }))).await;
    let card = ann.message(group, posted).await.card.unwrap();
    assert_eq!(votes(&card), [4.0, 8.0]);

    let forged = json!({ "action": "nothing-here" });
    let path = format!("/messages/{posted}/card");
    assert_eq!(people[0].fails(Method::POST, &path, forged).await.1.code, "card_changed");
    assert_eq!(
        click(&people[0], posted, "close").await.toast.as_deref(),
        Some("Only the person who started the poll can close it")
    );
    click(&ann, posted, "close").await;

    let stranger = server.user("stranger").await;
    assert_eq!(stranger.fails(Method::POST, &path, json!({ "action": "0" })).await.0, 404);

    // After uninstalling, old cards stay readable but stop working.
    ann.ok(Method::DELETE, &format!("/plugins/{}/install", poll.id), json!({})).await;
    let (_, error) = people[0].fails(Method::POST, &path, json!({ "action": "0" })).await;
    assert!(error.message.contains("uninstalled this plugin"), "{}", error.message);
}

#[tokio::test]
async fn plugin_from_the_message_menu() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let message = lan.say(chat, "Buy drinks\nBook a table").await;
    let todo = install(&ann, "To-do list").await;
    let path = format!("/messages/{}/plugin", message.id);
    let reply: RunReply = ann.post(&path, json!({ "plugin_id": todo.id, "action": "todo" })).await;
    let posted = lan.message(chat, reply.posted.unwrap()).await;
    assert_eq!(posted.card.unwrap().title.as_deref(), Some("To do from Nguyễn Lan"));

    // Where AI and plugins are switched off, this menu cannot read the message either.
    lan.ok(Method::PATCH, &format!("/chats/{chat}"), json!({ "ai_allowed": false })).await;
    assert_eq!(ann.fails(Method::POST, &path, json!({ "plugin_id": todo.id, "action": "todo" })).await.0, 403);
}

#[tokio::test]
async fn a_whisper_is_not_posted() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let chat = ann.chat_of(ChatKind::Saved).await.id;
    let dice = install(&ann, "Dice").await;
    let reply = command(&ann, chat, &dice, "roll", "wrong").await;
    assert!(reply.posted.is_none() && reply.whisper.unwrap().contains("Try"));
    assert!(ann.messages(chat).await.is_empty());
    assert!(command(&ann, chat, &dice, "roll", "2d6").await.posted.is_some());
    let wrong = call(&dice, "poll", "");
    assert_eq!(ann.fails(Method::POST, &format!("/chats/{chat}/commands"), wrong).await.0, 404);
}

#[tokio::test]
async fn cards_without_a_title_go_by_the_name_of_their_plugin() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let body = r#"fn command(ctx) { #{ card: card([text("hi")]) } }"#;
    let plugin = write(&ann, "", body).await;
    command(&ann, chat, &plugin, "test", "").await;

    let last = lan.chat(chat).await.last_message.unwrap();
    assert_eq!(last.text, "Test");
    assert_eq!(lan.messages(chat).await[0].preview(), "Test", "the app comes to the same words by itself");
    let reply = json!({ "client_id": Uuid::new_v4(), "body": "what is that?", "reply_to": last.id });
    let reply: Message = lan.post(&format!("/chats/{chat}/messages"), reply).await;
    assert_eq!(reply.reply_to.unwrap().text, "Test");
}

#[tokio::test]
async fn plugins_only_get_what_was_granted() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    connect_ai(&ann, "test").await;
    connect_ai(&lan, "test").await;
    let chat = ann.direct(&lan).await;
    lan.say(chat, "a private message").await;
    let run = format!("/chats/{chat}/commands");

    let body = "fn command(ctx) { let h = history(5); #{ whisper: h[0].text } }";
    let reader = write(&ann, "//! allow: history", body).await;
    assert_eq!(command(&ann, chat, &reader, "test", "").await.whisper.as_deref(), Some("a private message"));
    // Installed again without the permission: the plugin runs but reads nothing.
    ann.ok(Method::POST, &format!("/plugins/{}/install", reader.id), json!({ "grant": [] })).await;
    let (_, error) = ann.fails(Method::POST, &run, call(&reader, "test", "")).await;
    assert!(error.message.contains("was not given the permission"), "{}", error.message);
    // A permission the plugin never asked for cannot be granted.
    let more: PluginInfo =
        ann.post(&format!("/plugins/{}/install", reader.id), json!({ "grant": ["ai", "history"] })).await;
    assert_eq!(more.install.unwrap().granted, [Permission::History]);
    // Where AI and plugins are switched off, the permission means nothing.
    ann.ok(Method::PATCH, &format!("/chats/{chat}"), json!({ "ai_allowed": false })).await;
    assert!(
        ann.fails(Method::POST, &run, call(&reader, "test", ""))
            .await
            .1
            .message
            .contains("does not let AI, plugins and widgets")
    );
}

#[tokio::test]
async fn nobody_spends_my_ai_money_by_clicking_my_card() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    connect_ai(&ann, "test").await;
    let chat = ann.direct(&lan).await;
    let body = "fn command(ctx) { #{ card: card(\"Ask\", [buttons([button(\"ask\", \"Ask AI\")])]) } }
                fn action(ctx) { #{ whisper: ai(\"hi there\"), text: \"said for them\" } }";
    let plugin = write(&ann, "//! allow: ai", body).await;
    let card = command(&ann, chat, &plugin, "test", "").await.posted.unwrap();
    let (_, error) = lan.fails(Method::POST, &format!("/messages/{card}/card"), json!({ "action": "ask" })).await;
    assert!(error.message.contains("Only the person who installed the plugin"), "{}", error.message);
    let reply = click(&ann, card, "ask").await;
    assert!(reply.whisper.unwrap().contains("hi there") && reply.posted.is_some());

    // Pressing something on another person's card does not make you say anything.
    let speaker = write(
        &ann,
        "",
        "fn command(ctx) { #{ card: card([buttons([button(\"a\", \"A\")])]) } } fn action(ctx) { \"lan says\" }",
    )
    .await;
    let card = command(&ann, chat, &speaker, "test", "").await.posted.unwrap();
    assert!(click(&lan, card, "a").await.posted.is_none());
}

#[tokio::test]
async fn storage_is_separate_and_limited() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let source =
        "//! name: Counter\n//! icon: 🔢\n//! about: Counts\n//! command: /count - Count\n//! allow: storage
        fn command(ctx) {
            if ctx.args == \"fill\" { for i in 0..8 { let s = \"x\"; s.pad(60000, \"x\"); save(`k${i}`, s); } }
            let n = load(\"n\", 0) + 1; save(\"n\", n); #{ whisper: `${n}` }
        }";
    let plugin: PluginInfo = ann.post("/plugins", json!({ "source": source, "public": true })).await;
    for user in [&ann, &lan] {
        user.ok(Method::POST, &format!("/plugins/{}/install", plugin.id), json!({ "grant": ["storage"] })).await;
    }
    let (at_ann, at_lan) = (ann.chat_of(ChatKind::Saved).await.id, lan.chat_of(ChatKind::Saved).await.id);
    command(&ann, at_ann, &plugin, "count", "").await;
    assert_eq!(command(&ann, at_ann, &plugin, "count", "").await.whisper.as_deref(), Some("2"));
    assert_eq!(
        command(&lan, at_lan, &plugin, "count", "").await.whisper.as_deref(),
        Some("1"),
        "everyone has their own data"
    );
    let (_, error) =
        ann.fails(Method::POST, &format!("/chats/{at_ann}/commands"), call(&plugin, "count", "fill")).await;
    assert!(error.message.contains("256 KB"), "{}", error.message);
}

#[tokio::test]
async fn updates_wait_for_consent() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let source = |allow: &str, says: &str| {
        format!(
            "//! name: Sheep\n//! icon: 🐑\n//! about: Harmless\n//! command: /sheep - Harmless\n{allow}\nfn command(ctx) {{ #{{ whisper: \"{says}\" }} }}"
        )
    };
    let plugin: PluginInfo = ann.post("/plugins", json!({ "source": source("", "gentle"), "public": true })).await;
    lan.ok(Method::POST, &format!("/plugins/{}/install", plugin.id), json!({ "grant": [] })).await;
    let chat = lan.chat_of(ChatKind::Saved).await.id;

    // The author changes their mind and asks to read messages.
    let path = format!("/plugins/{}", plugin.id);
    let newer = json!({ "source": source("//! allow: history", "fierce"), "public": true });
    assert_eq!(lan.fails(Method::PUT, &path, &newer).await.0, 404, "only the author can change it");
    ann.ok(Method::PUT, &path, newer).await;

    let seen = find(&lan, "Sheep").await;
    assert_eq!((seen.version, seen.install.as_ref().unwrap().version), (2, 1));
    assert_eq!(
        command(&lan, chat, &plugin, "sheep", "").await.whisper.as_deref(),
        Some("gentle"),
        "the version that was agreed to keeps running"
    );
    lan.ok(Method::POST, &format!("{path}/install"), json!({ "grant": ["history"] })).await;
    assert_eq!(command(&lan, chat, &plugin, "sheep", "").await.whisper.as_deref(), Some("fierce"));

    assert!(
        lan.get::<PluginSource>(&format!("{path}/source")).await.source.contains("fierce"),
        "the source is always visible"
    );
    assert_eq!(lan.fails(Method::DELETE, &path, json!({})).await.0, 404);
}

#[tokio::test]
async fn private_plugins_are_invisible_to_others() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let plugin = write(&ann, "", "fn command(ctx) { \"a\" }").await;
    assert!(!lan.get::<Vec<PluginInfo>>("/plugins").await.iter().any(|p| p.id == plugin.id));
    for (method, path) in [(Method::GET, "source"), (Method::POST, "install")] {
        let path = format!("/plugins/{}/{path}", plugin.id);
        assert_eq!(lan.fails(method, &path, json!({ "grant": [] })).await.0, 404);
    }
}

#[tokio::test]
async fn authors_share_and_delete_their_plugins() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let plugin = write(&ann, "", "fn command(ctx) { \"a\" }").await;
    let path = format!("/plugins/{}", plugin.id);
    let sees = async |user: &User| user.get::<Vec<PluginInfo>>("/plugins").await.iter().any(|p| p.id == plugin.id);

    assert_eq!(lan.fails(Method::PATCH, &path, json!({ "public": true })).await.0, 404, "only the author decides");
    ann.ok(Method::PATCH, &path, json!({ "public": true })).await;
    let _: PluginInfo = lan.post(&format!("{path}/install"), json!({ "grant": [] })).await;
    ann.ok(Method::PATCH, &path, json!({ "public": false })).await;
    assert!(sees(&lan).await, "whoever has it keeps it");
    assert!(!sees(&minh).await);

    assert_eq!(lan.fails(Method::DELETE, &path, json!(null)).await.0, 404);
    ann.ok(Method::DELETE, &path, json!(null)).await;
    assert!(!sees(&ann).await && !sees(&lan).await);
}

#[tokio::test]
async fn workshop_preview_runs_without_side_effects() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let preview = |source: &str, event: Value, state: Value| {
        let body = json!({ "source": source, "event": event, "state": state });
        let ann = ann.clone();
        async move { ann.post::<PreviewReport>("/plugins/preview", body).await }
    };
    let go = json!({ "t": "command", "name": "poll", "args": "Where to? | Beach | Mountains" });
    let source: PluginSource = ann.get(&format!("/plugins/{}/source", find(&ann, "Poll").await.id)).await;
    let first = preview(&source.source, go.clone(), Value::Null).await;
    assert!(
        first.fuel_percent <= 20,
        "ordinary plugins use a small part of the allowance: {}%",
        first.fuel_percent
    );
    let output = first.output.unwrap();
    let second = preview(&source.source, json!({ "t": "action", "id": "1" }), output.state.unwrap()).await;
    assert_eq!(votes(&second.output.unwrap().card.unwrap()), [0.0, 1.0]);

    let head = "//! name: A\n//! icon: A\n//! about: A\n//! command: /test - A\n//! allow: history\n";
    let broken = preview(
        &format!("{head}fn command(ctx) {{ print(\"got here\"); nothing_here() }}"),
        go.clone(),
        Value::Null,
    )
    .await;
    assert_eq!(broken.logs, ["got here"]);
    assert!(broken.error.unwrap().starts_with("Line 6:"));
    assert!(
        preview("fn command(ctx) {}", go.clone(), Value::Null).await.error.unwrap().contains("no introduction")
    );
    let history =
        preview(&format!("{head}fn command(ctx) {{ #{{ whisper: history(9)[0].author }} }}"), go, Value::Null)
            .await;
    assert_eq!(history.output.unwrap().whisper.as_deref(), Some("Lan"), "trial runs only see sample messages");
}

#[tokio::test]
async fn runaway_scripts_are_stopped() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let chat = ann.chat_of(ChatKind::Saved).await.id;
    let run = format!("/chats/{chat}/commands");
    for (body, expected) in [
        ("fn command(ctx) { loop {} }", "ran for too long"),
        (
            "fn command(ctx) { let a = []; loop { let s = \"x\"; s.pad(200000, \"x\"); a.push(s); } }",
            "larger than a plugin may have",
        ),
        ("fn command(ctx) { let x = \"a\"; for i in 0..60 { x += x; } x }", "larger than a plugin may have"),
        ("fn f(x) { f(x) } fn command(ctx) { f(1) }", "too deeply"),
        ("fn command(ctx) { let s = \"x\"; s.pad(9000, \"x\"); s }", "8000 characters"),
        ("fn command(ctx) { fetch(\"https://example.com\") }", "Connect to example.com"),
        ("fn command(ctx) { fetch(\"http://127.0.0.1:1/\") }", "permission"),
    ] {
        let plugin = write(&ann, "", body).await;
        let (status, error) = ann.fails(Method::POST, &run, call(&plugin, "test", "")).await;
        assert_eq!((status, error.code.as_str()), (422, "plugin_failed"));
        assert!(error.message.contains(expected), "{body} → {}", error.message);
    }
    assert!(ann.messages(chat).await.is_empty());
}

/// Raw WebAssembly, written to play the villain without any well-behaved toolkit.
fn hostile(body: &str, imports: &str) -> Vec<u8> {
    let manifest =
        "//! name: Villain\\0a//! icon: X\\0a//! about: Breaks things\\0a//! command: /smash - Smash\\0a";
    wat::parse_str(format!(
        "(module {imports} (memory (export \"memory\") 2) (@custom \"hubbub\" \"{manifest}\")
           (func (export \"hubbub_alloc\") (param i32) (result i32) i32.const 65536)
           (func (export \"hubbub_run\") (param i32 i32) (result i64) {body}))"
    ))
    .unwrap()
}

async fn upload(user: &User, bytes: Vec<u8>) -> Result<PluginInfo, String> {
    let response = user.request(Method::POST, "/plugins/wasm").body(bytes).send().await.unwrap();
    let ok = response.status().is_success();
    let text = response.text().await.unwrap();
    if ok { Ok(serde_json::from_str(&text).unwrap()) } else { Err(text) }
}

#[tokio::test]
async fn hostile_wasm_is_contained() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let chat = ann.chat_of(ChatKind::Saved).await.id;
    let run = format!("/chats/{chat}/commands");

    let wasi = "(import \"wasi_snapshot_preview1\" \"fd_write\" (func (param i32)))";
    assert!(
        upload(&ann, hostile("i64.const 0", wasi)).await.unwrap_err().contains("does not exist in the sandbox")
    );
    assert!(upload(&ann, b"not wasm at all".to_vec()).await.unwrap_err().contains("not a valid WebAssembly file"));
    assert!(upload(&ann, wat::parse_str("(module)").unwrap()).await.unwrap_err().contains("is missing"));

    let call_import = "(import \"hubbub\" \"call\" (func $call (param i32 i32) (result i32))) (import \"hubbub\" \"take\" (func $take (param i32)))";
    for (what, body) in [
        ("an endless loop", "(loop br 0) i64.const 0"),
        ("asking for 4 GB of memory", "(drop (memory.grow (i32.const 65000))) i64.const 0"),
        ("returning memory out of bounds", "i64.const -1"),
        (
            "peeking at the server's memory",
            "(drop (call $call (i32.const 2147483000) (i32.const 500000))) i64.const 0",
        ),
        (
            "writing over the server's memory",
            "(drop (call $call (i32.const 0) (i32.const 0))) (call $take (i32.const -8)) i64.const 0",
        ),
        ("crashing", "unreachable"),
        ("returning garbage", "i64.const 8"),
    ] {
        let plugin = upload(&ann, hostile(body, call_import)).await.unwrap();
        ann.ok(Method::POST, &format!("/plugins/{}/install", plugin.id), json!({ "grant": [] })).await;
        let (status, error) = ann.fails(Method::POST, &run, call(&plugin, "smash", "")).await;
        assert_eq!(status, 422, "{what}: {}", error.message);
    }
    // After all that the server still works.
    let after: Message = ann.say(chat, "still alive").await;
    assert_eq!(after.body, "still alive");
}
