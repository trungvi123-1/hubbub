//! Two servers on one database, as behind a load balancer.

use std::time::Duration;

use hubbub_protocol::{
    ai::AiStep,
    event::{ClientFrame, ServerFrame},
};
use reqwest::Method;
use serde_json::json;

use crate::{ai::connect_ai, common::Server};

#[tokio::test]
async fn people_on_different_servers_still_talk() {
    let first = Server::start().await;
    let second = Server::on(first.database_url(), |_| {}).await;
    let ann = first.user("ann_1").await;
    let lan = first.user("lan").await.through(&second);
    let chat = ann.direct(&lan).await;
    let (mut on_ann, mut on_lan) = (ann.connect().await, lan.connect().await);

    ann.say(chat, "from server one").await;
    on_lan.wait_message("from server one").await;
    lan.say(chat, "from server two").await;
    on_ann.wait_message("from server two").await;
    on_lan.send(&ClientFrame::Typing { chat_id: chat, thread_root: None }).await;
    on_ann.wait("typing", |f| matches!(f, ServerFrame::Typing { .. })).await;
}

#[tokio::test]
async fn ai_can_be_stopped_from_another_server() {
    let first = Server::start().await;
    let second = Server::on(first.database_url(), |_| {}).await;
    let ann = first.user("ann_1").await;
    connect_ai(&ann, "slow").await;
    let elsewhere = ann.through(&second);
    let mut phone = elsewhere.connect().await;

    let task =
        json!({ "task": { "t": "rewrite", "text": "one two three four five six seven eight", "style": "fix" } });
    let run: serde_json::Value = ann.post("/ai/runs", task).await;
    phone
        .wait("text streaming in", |f| matches!(f, ServerFrame::Ai(a) if matches!(a.step, AiStep::Delta { .. })))
        .await;
    elsewhere.ok(Method::DELETE, &format!("/ai/runs/{}", run["run_id"].as_str().unwrap()), json!({})).await;
    let done =
        phone.wait("the stop", |f| matches!(f, ServerFrame::Ai(a) if matches!(a.step, AiStep::Done { .. }))).await;
    let ServerFrame::Ai(frame) = done else { unreachable!() };
    let AiStep::Done { text } = frame.step else { unreachable!() };
    assert!(text.starts_with("one") && !text.contains("eight"), "it must stop halfway: {text}");
}

#[tokio::test]
async fn large_events_survive_the_notify_size_limit() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let mut on_lan = lan.connect().await;
    // 8000 accented letters are about 24 KB, three times what NOTIFY can carry.
    let long = "ắ".repeat(8_000);
    ann.say(chat, &long).await;
    on_lan.wait_message(&long).await;
    tokio::time::sleep(Duration::from_millis(1)).await;
}
