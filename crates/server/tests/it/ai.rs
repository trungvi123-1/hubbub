use std::{sync::LazyLock, time::Duration};

use hubbub_protocol::{
    ChatId, Uuid,
    ai::{AiConnection, AiFrame, AiModel, AiStep, AiUsage},
    chat::{ChatKind, MessageKind, Via},
    event::ServerFrame,
};
use reqwest::Method;
use serde_json::{Value, json};

use crate::common::{Server, Socket, User};

/// One pretend AI for all tests, on a thread of its own.
static MOCK: LazyLock<String> = LazyLock::new(|| {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            tx.send(format!("http://{}", listener.local_addr().unwrap())).unwrap();
            axum::serve(listener, hubbub_mock_llm::router(Duration::from_millis(1))).await.unwrap();
        });
    });
    rx.recv().unwrap()
});

/// Connects an AI that speaks `chat/completions`.
pub async fn connect_ai(user: &User, key: &str) {
    let body = json!({
        "provider": "open_ai_compatible", "label": "Pretend", "base_url": format!("{}/v1", *MOCK),
        "api_key": key, "model": "pretend-1",
    });
    user.ok(Method::POST, "/ai/connections", body).await;
}

async fn connect_claude(user: &User, key: &str) {
    let body = json!({ "provider": "anthropic", "label": "Claude", "api_key": key, "model": "claude-opus-5-6" });
    user.ok(Method::POST, "/ai/connections", body).await;
}

async fn claude_server() -> Server {
    Server::with(|c| c.anthropic_base_url = Some(MOCK.clone())).await
}

async fn run(user: &User, chat: Option<ChatId>, task: Value) -> Uuid {
    let started: Value = user.post("/ai/runs", json!({ "chat_id": chat, "task": task })).await;
    serde_json::from_value(started["run_id"].clone()).unwrap()
}

/// Waits for a run to end; returns the pieces that streamed by and the final result.
async fn finish(socket: &mut Socket, run: Option<Uuid>) -> (Vec<String>, Result<String, String>) {
    let mut pieces = Vec::new();
    loop {
        let frame = socket
            .wait("the AI finishing", |f| matches!(f, ServerFrame::Ai(a) if run.is_none_or(|r| a.run_id == r)))
            .await;
        let ServerFrame::Ai(AiFrame { step, .. }) = frame else { unreachable!() };
        match step {
            AiStep::Started { .. } => {}
            AiStep::Delta { text } => pieces.push(text),
            AiStep::Done { text } => return (pieces, Ok(text)),
            AiStep::Failed { message } => return (pieces, Err(message)),
        }
    }
}

#[tokio::test]
async fn keys_are_checked_sealed_and_never_shown_again() {
    let server = claude_server().await;
    let ann = server.user("ann_1").await;
    let probe = |key: &str| json!({ "provider": "anthropic", "api_key": key });
    let (_, error) = ann.fails(Method::POST, "/ai/probe", probe("wrong")).await;
    assert!(error.message.contains("API key is wrong"), "{}", error.message);
    let models: Vec<AiModel> = ann.post("/ai/probe", probe("sk-ant-good")).await;
    assert_eq!((models[0].id.as_str(), models[0].name.as_str()), ("claude-opus-5-6", "Claude Opus 5.6"));

    let secret = "sk-ant-api03-TOP-SECRET-9876";
    connect_claude(&ann, secret).await;
    let text = ann.request(Method::GET, "/ai/connections").send().await.unwrap().text().await.unwrap();
    assert!(!text.contains("TOP-SECRET") && text.contains("…9876"), "{text}");

    // The key does not show in the database either.
    let db = sqlx::PgPool::connect(server.database_url()).await.unwrap();
    let sealed: Vec<u8> =
        sqlx::query_scalar("select key_sealed from ai_connections").fetch_one(&db).await.unwrap();
    assert!(!sealed.windows(10).any(|w| w == &secret.as_bytes()[..10]));

    // Moving Ann's key to Lan's account inside the database does not make it usable.
    let lan = server.user("lan").await;
    connect_claude(&lan, "sk-ant-of-lan").await;
    sqlx::query("update ai_connections set key_sealed = $1 where user_id = $2")
        .bind(&sealed)
        .bind(lan.id())
        .execute(&db)
        .await
        .unwrap();
    let task = json!({ "task": { "t": "rewrite", "text": "a", "style": "fix" } });
    assert_eq!(lan.fails(Method::POST, "/ai/runs", task).await.1.code, "no_ai");
}

#[tokio::test]
async fn connections_can_be_switched_and_removed() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let nothing = json!({ "task": { "t": "rewrite", "text": "a", "style": "fix" } });
    assert_eq!(ann.fails(Method::POST, "/ai/runs", nothing).await.1.code, "no_ai");

    connect_ai(&ann, "one").await;
    connect_ai(&ann, "two").await;
    let all: Vec<AiConnection> = ann.get("/ai/connections").await;
    assert_eq!(all.iter().filter(|c| c.is_default).count(), 1);
    let (current, other) = (all[0].id, all[1].id);
    let path = |id: Uuid| format!("/ai/connections/{id}");
    assert_eq!(lan.fails(Method::DELETE, &path(current), json!({})).await.0, 404);
    let all: Vec<AiConnection> =
        ann.send(Method::PATCH, &path(other), json!({ "make_default": true, "model": "pretend-2" })).await;
    assert_eq!((all[0].id, all[0].is_default, all[0].model.as_str()), (other, true, "pretend-2"));
    let all: Vec<AiConnection> = ann.send(Method::DELETE, &path(other), json!({})).await;
    assert_eq!(
        (all.len(), all[0].id, all[0].is_default),
        (1, current, true),
        "when the default goes, the other one takes its place"
    );
}

#[tokio::test]
async fn private_question_streams_to_me_only() {
    for server in [claude_server().await, Server::start().await] {
        let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
        if server.url.is_empty() {
            unreachable!()
        }
        let chat = ann.direct(&lan).await;
        lan.say(chat, "7 pm at the usual place").await;
        // The same flow works with the Claude SDK and with chat/completions.
        let probe = json!({ "provider": "anthropic", "api_key": "test" });
        let is_claude = ann.request(Method::POST, "/ai/probe").json(&probe).send().await.unwrap().status() == 200;
        if is_claude {
            connect_claude(&ann, "test").await
        } else {
            connect_ai(&ann, "test").await
        }

        let (mut on_ann, mut on_lan) = (ann.connect().await, lan.connect().await);
        let id = run(&ann, Some(chat), json!({ "t": "ask", "question": "What time is it?" })).await;
        let (pieces, answer) = finish(&mut on_ann, Some(id)).await;
        let answer = answer.unwrap();
        assert!(answer.contains("[#1]"), "{answer}");
        // The last piece travels in the final frame, so what streamed is the beginning of the answer.
        let live = pieces.concat();
        assert!(!live.trim().is_empty() && answer.starts_with(live.trim_end()), "{live} / {answer}");
        on_lan.never("Ann's private question", |f| matches!(f, ServerFrame::Ai(_))).await;
        assert_eq!(lan.messages(chat).await.len(), 1);

        let usage: Vec<AiUsage> = ann.get("/ai/usage").await;
        assert_eq!(usage[0].runs, 1);
        assert!(usage[0].input_tokens > 0 && usage[0].output_tokens > 0, "{usage:?}");
    }
}

#[tokio::test]
async fn assistant_chat_keeps_the_conversation() {
    let server = claude_server().await;
    let ann = server.user("ann_1").await;
    let chat = ann.chat_of(ChatKind::Assistant).await.id;
    let mut on_ann = ann.connect().await;

    ann.say(chat, "hi there").await;
    let (_, failed) = finish(&mut on_ann, None).await;
    assert!(failed.unwrap_err().contains("have not connected an AI"));

    connect_claude(&ann, "test").await;
    ann.say(chat, "how are you").await;
    finish(&mut on_ann, None).await.1.unwrap();
    let messages = ann.messages(chat).await;
    let answer = messages.last().unwrap();
    assert_eq!((messages.len(), answer.kind), (3, MessageKind::Assistant));
    assert!(answer.body.contains("how are you"), "{}", answer.body);
    assert_eq!(answer.via, Some(Via::Ai { model: "claude-opus-5-6".into() }));
}

#[tokio::test]
async fn public_answer_is_streamed_to_the_whole_group() {
    let server = claude_server().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let group = ann.group("Group", &[&lan]).await;
    connect_claude(&ann, "test").await;
    let mut on_lan = lan.connect().await;

    let id = run(&ann, Some(group), json!({ "t": "public", "prompt": "The capital of Australia?" })).await;
    on_lan.wait_message("The capital of Australia?").await;
    let started = on_lan.wait("the AI starting", |f| matches!(f, ServerFrame::Ai(a) if a.run_id == id)).await;
    let ServerFrame::Ai(frame) = started else { unreachable!() };
    assert_eq!(frame.public_by.unwrap().name, "Ann Lee");
    finish(&mut on_lan, Some(id)).await.1.unwrap();

    let answer = lan.messages(group).await.pop().unwrap();
    assert_eq!(answer.client_id, Some(id), "devices use this id to replace the live bubble");
    assert_eq!(answer.reply_to.unwrap().text, "The capital of Australia?");
    assert!(matches!(answer.via, Some(Via::Ai { .. })));
}

#[tokio::test]
async fn helpers_suggest_rewrite_translate_summarise() {
    let server = claude_server().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let message = lan.say(chat, "Wanna eat?").await;
    connect_claude(&ann, "test").await;
    let mut on_ann = ann.connect().await;

    let id = run(&ann, Some(chat), json!({ "t": "suggest" })).await;
    assert_eq!(finish(&mut on_ann, Some(id)).await.1.unwrap().lines().count(), 3);
    let id = run(&ann, None, json!({ "t": "rewrite", "text": "helo there", "style": "fix" })).await;
    assert_eq!(finish(&mut on_ann, Some(id)).await.1.unwrap(), "helo there ✨");
    let id = run(&ann, None, json!({ "t": "translate", "message_id": message.id, "to": "fr" })).await;
    assert_eq!(finish(&mut on_ann, Some(id)).await.1.unwrap(), "Wanna eat? ✨");
    let id = run(&ann, Some(chat), json!({ "t": "catch_up", "since": 0 })).await;
    assert!(finish(&mut on_ann, Some(id)).await.1.unwrap().contains("Waiting for you"));
}

#[tokio::test]
async fn a_chat_can_opt_out_of_ai() {
    let server = claude_server().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let group = ann.group("Sensitive", &[&lan]).await;
    let message = ann.say(group, "secret").await;
    connect_claude(&lan, "test").await;
    let path = format!("/chats/{group}");
    assert_eq!(lan.fails(Method::PATCH, &path, json!({ "ai_allowed": true })).await.0, 403);
    ann.ok(Method::PATCH, &path, json!({ "ai_allowed": false })).await;

    for task in [
        json!({ "t": "ask", "question": "what is it?" }),
        json!({ "t": "catch_up" }),
        json!({ "t": "suggest" }),
        json!({ "t": "public", "prompt": "what is it?" }),
        json!({ "t": "translate", "message_id": message.id, "to": "fr" }),
        json!({ "t": "write_widget", "request": "a vote", "message": "secret" }),
    ] {
        let (_, error) = lan.fails(Method::POST, "/ai/runs", json!({ "chat_id": group, "task": task })).await;
        assert_eq!(error.code, "ai_blocked");
    }

    // In a direct chat either side can switch it off.
    let direct = ann.direct(&lan).await;
    lan.ok(Method::PATCH, &format!("/chats/{direct}"), json!({ "ai_allowed": false })).await;
    assert!(!ann.chat(direct).await.ai_allowed);
}

#[tokio::test]
async fn provider_problems_are_explained() {
    let server = claude_server().await;
    let ann = server.user("ann_1").await;
    let mut on_ann = ann.connect().await;
    for (key, expected) in [("wrong", "API key is wrong"), ("broke", "out of credit"), ("refuse", "declined")] {
        for claude in [true, false] {
            if key == "refuse" && !claude {
                continue;
            }
            if claude {
                connect_claude(&ann, key).await
            } else {
                connect_ai(&ann, key).await
            }
            let id = run(&ann, None, json!({ "t": "rewrite", "text": "a b c", "style": "fix" })).await;
            let error = finish(&mut on_ann, Some(id)).await.1.unwrap_err();
            assert!(error.contains(expected), "{key}, Claude: {claude} → {error}");
        }
    }
}

#[tokio::test]
async fn only_the_asker_learns_why_a_public_answer_failed() {
    let server = claude_server().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let (mut on_ann, mut on_lan) = (ann.connect().await, lan.connect().await);
    connect_claude(&ann, "broke").await;
    let id = run(&ann, Some(chat), json!({ "t": "public", "prompt": "what is it?" })).await;
    let error = finish(&mut on_ann, Some(id)).await.1.unwrap_err();
    assert!(error.contains("out of credit"), "{error}");
    assert_eq!(finish(&mut on_lan, Some(id)).await.1.unwrap_err(), "");
}

#[tokio::test]
async fn services_without_token_counting_still_work() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    connect_ai(&ann, "no-usage").await;
    let mut on_ann = ann.connect().await;
    let id = run(&ann, None, json!({ "t": "rewrite", "text": "a", "style": "fix" })).await;
    assert_eq!(finish(&mut on_ann, Some(id)).await.1.unwrap(), "a ✨");
}

#[tokio::test]
async fn servers_open_to_strangers_block_internal_addresses() {
    let server = Server::with(|c| c.allow_private_network = false).await;
    let ann = server.user("ann_1").await;
    for url in ["http://169.254.169.254/latest", "https://127.0.0.1/v1", "https://localhost/v1", MOCK.as_str()] {
        let body = json!({ "provider": "open_ai_compatible", "label": "x", "base_url": url, "api_key": "a", "model": "m" });
        assert_eq!(ann.fails(Method::POST, "/ai/connections", &body).await.0, 400, "{url}");
        assert_eq!(ann.fails(Method::POST, "/ai/probe", &body).await.0, 400, "{url}");
    }
}

#[tokio::test]
async fn personal_instructions_are_private() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    ann.ok(Method::PUT, "/ai/prefs", json!({ "instructions": " Call me boss " })).await;
    assert_eq!(ann.get::<Value>("/ai/prefs").await["instructions"], "Call me boss");
    assert_eq!(lan.get::<Value>("/ai/prefs").await["instructions"], "");
    assert_eq!(ann.fails(Method::PUT, "/ai/prefs", json!({ "instructions": "a".repeat(2_001) })).await.0, 400);
}

#[tokio::test]
async fn builds_widgets_and_answers_them() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    connect_ai(&ann, "any").await;
    let mut socket = ann.connect().await;

    let wish = json!({ "t": "write_widget", "request": "A wheel that picks who pays" });
    let id = run(&ann, None, wish).await;
    let page = finish(&mut socket, Some(id)).await.1.unwrap();
    assert!(
        page.starts_with("<!-- 🎡 Who pays? -->") && page.ends_with("</script>"),
        "only the page is left: {page}"
    );

    let wish = json!({ "t": "write_widget", "request": "Another name", "source": page, "message": "Who pays?" });
    let group = ann.group("Lake", &[]).await;
    let id = run(&ann, Some(group), wish).await;
    assert!(finish(&mut socket, Some(id)).await.1.unwrap().starts_with("<!-- 🎡 Who pays this time? -->"));
    let long = json!({ "t": "write_widget", "request": "Shorter", "source": "x".repeat(129 * 1024) });
    assert_eq!(ann.fails(Method::POST, "/ai/runs", json!({ "chat_id": null, "task": long })).await.0, 400);

    let id = run(&ann, None, json!({ "t": "answer", "prompt": "Name a fruit" })).await;
    assert_eq!(finish(&mut socket, Some(id)).await.1.unwrap(), "Pretend answer to: Name a fruit");
}
