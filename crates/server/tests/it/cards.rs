//! Ready-made widgets: cards that people fill in right in a chat, without a plugin behind them.

use futures_util::future::join_all;
use hubbub_protocol::{
    ChatId, MessageId, Uuid,
    card::{Block, Card},
    chat::{ChatKind, Via},
    event::ChatEvent,
    lang::Lang,
    plugin::{PluginSource, RunReply},
};
use reqwest::Method;
use serde_json::{Value, json};

use crate::common::{Server, User};

/// Counts how often everyone pressed its button.
const COUNTER: &str = r##"//! name: Counter
//! name.vi: Bộ đếm
//! icon: 🔢
//! about: For testing
//! command: /count - Count

fn command(ctx) { #{ card: draw(#{}), state: #{ presses: #{} } } }

fn action(ctx) {
    let state = ctx.state;
    state.presses[ctx.me.name] = (state.presses[ctx.me.name] ?? 0) + 1;
    #{ card: draw(state.presses), state: state }
}

fn draw(presses) {
    let rows = [];
    for name in presses.keys() { rows.push(fact(name, presses[name])); }
    card(tr("How often?", #{ vi: "Mấy lần?" }), [facts(rows), buttons([button("more", "+1")])])
}
"##;

fn script(header: &str, body: &str) -> Value {
    json!({ "source": format!("//! name: Test\n//! icon: 🧪\n//! about: For testing\n{header}\n\n{body}") })
}

async fn send(user: &User, chat: ChatId, widget: Value) -> MessageId {
    let reply: RunReply = user.post(&format!("/chats/{chat}/cards"), widget).await;
    reply.posted.expect("a message")
}

async fn press(user: &User, message: MessageId) -> RunReply {
    user.post(&format!("/messages/{message}/card"), json!({ "action": "more" })).await
}

fn rows(card: &Card) -> Vec<(String, String)> {
    let Block::Facts { rows } = &card.blocks[0] else { panic!("{card:?}") };
    rows.iter().map(|row| (row.label.clone(), row.value.clone())).collect()
}

#[tokio::test]
async fn everyone_in_the_chat_can_use_a_widget() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Lake", &[&lan, &minh]).await;
    let mut on_lan = lan.connect().await;

    let posted = send(&ann, group, json!({ "source": COUNTER })).await;
    // The note that the group was made can still be on its way.
    let widget = |e: &ChatEvent| matches!(e, ChatEvent::MessageNew { message, .. } if message.card.is_some());
    let ChatEvent::MessageNew { message, .. } = on_lan.wait_event("the widget", widget).await else {
        unreachable!()
    };
    assert_eq!(message.via, Some(Via::Widget { name: "Counter".into(), icon: "🔢".into() }));
    assert_eq!(message.sender.unwrap().id, ann.id());

    // Nobody installed anything, and still every press counts, even when all come at once.
    join_all((0..9).map(|i| press([&ann, &lan, &minh][i % 3], posted))).await;
    let card = minh.message(group, posted).await.card.unwrap();
    assert!(rows(&card).iter().all(|(_, presses)| presses == "3"), "{card:?}");
    assert_eq!(rows(&card).len(), 3);
    on_lan
        .wait_event(
            "a fresh card",
            |e| matches!(e, ChatEvent::CardUpdated { message_id, .. } if *message_id == posted),
        )
        .await;

    let stranger = server.user("stranger").await;
    let path = format!("/messages/{posted}/card");
    assert_eq!(stranger.fails(Method::POST, &path, json!({ "action": "more" })).await.0, 404);
    let cards = format!("/chats/{group}/cards");
    assert_eq!(stranger.fails(Method::POST, &cards, json!({ "source": COUNTER })).await.0, 404);
}

#[tokio::test]
async fn a_widget_can_answer_a_message() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let question = lan.say(chat, "Friday or Sunday?").await;

    let posted = send(&ann, chat, json!({ "source": COUNTER, "reply_to": question.id })).await;
    let message = lan.message(chat, posted).await;
    assert_eq!(message.reply_to.unwrap().id, question.id);
    assert_eq!(lan.chat(chat).await.last_message.unwrap().text, "How often?");

    let in_thread = send(&lan, chat, json!({ "source": COUNTER, "thread_root": question.id })).await;
    let thread: Value = ann.get(&format!("/messages/{}/thread", question.id)).await;
    assert!(thread.to_string().contains(&in_thread.to_string()));

    let elsewhere = ann.chat_of(ChatKind::Saved).await.id;
    let stray = json!({ "source": COUNTER, "reply_to": question.id });
    assert_eq!(ann.fails(Method::POST, &format!("/chats/{elsewhere}/cards"), stray).await.0, 404);
}

#[tokio::test]
async fn widgets_get_no_permissions_and_have_to_show_something() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let path = format!("/chats/{}/cards", ann.chat_of(ChatKind::Saved).await.id);
    let refuse = |widget: Value| {
        let (ann, path) = (&ann, &path);
        async move { ann.fails(Method::POST, path, widget).await }
    };
    let command = "//! command: /test - Test";

    let (status, error) =
        refuse(script(&format!("{command}\n//! allow: storage"), "fn command(ctx) { \"hi\" }")).await;
    assert!(status == 400 && error.message.contains("cannot ask for permissions"), "{}", error.message);
    // Not asking does not help either.
    let (status, error) =
        refuse(script(command, "fn command(ctx) { save(\"a\", 1); card([text(\"hi\")]) }")).await;
    assert!(status == 422 && error.message.contains("permission"), "{}", error.message);
    for body in ["fn command(ctx) { \"only text\" }", "fn command(ctx) { #{ whisper: \"psst\" } }"] {
        assert_eq!(refuse(script(command, body)).await.1.message, "This widget has nothing to show");
    }
    assert_eq!(refuse(script("//! action: go - Go", "fn command(ctx) { }")).await.0, 400);
    assert_eq!(refuse(json!({ "source": "hello" })).await.0, 400);
    assert_eq!(refuse(script(command, &"/".repeat(33 * 1024))).await.0, 400);
    assert!(ann.messages(ann.chat_of(ChatKind::Saved).await.id).await.is_empty());
}

#[tokio::test]
async fn only_whoever_sent_a_widget_can_use_it_again() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let posted = send(&ann, chat, json!({ "source": COUNTER })).await;
    let path = format!("/messages/{posted}/card");

    let again: PluginSource = ann.get(&path).await;
    assert_eq!(again.source, COUNTER);
    assert_eq!(lan.fails(Method::GET, &path, json!({})).await.0, 404, "it may hold the answers of a quiz");
    let plain = ann.say(chat, "just words").await;
    assert_eq!(ann.fails(Method::GET, &format!("/messages/{}/card", plain.id), json!({})).await.0, 404);

    ann.ok(Method::DELETE, &format!("/messages/{posted}"), json!({})).await;
    assert_eq!(ann.fails(Method::GET, &path, json!({})).await.0, 404);
    let press = json!({ "action": "more" });
    assert!(lan.fails(Method::POST, &format!("/messages/{posted}/card"), press).await.0 >= 400);
}

#[tokio::test]
async fn a_widget_keeps_the_language_it_was_made_in() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let posted = send(&lan.speaking(Lang::Vi.code()), chat, json!({ "source": COUNTER })).await;
    press(&ann, posted).await;
    let message = ann.message(chat, posted).await;
    assert_eq!(message.via, Some(Via::Widget { name: "Bộ đếm".into(), icon: "🔢".into() }));
    assert_eq!(message.card.unwrap().title.as_deref(), Some("Mấy lần?"));
    assert_ne!(posted, Uuid::nil());
}
