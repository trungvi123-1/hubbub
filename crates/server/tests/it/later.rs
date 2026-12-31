//! Messages that are sent when their time has come.

use hubbub_protocol::{
    ChatId, Millis, Uuid,
    chat::{ChangeLater, ChatKind, Later, Message, SendLater, SendMessage},
    event::ServerFrame,
    file::FileKind,
};
use reqwest::Method;
use serde_json::json;

use crate::{
    common::{Server, User},
    files::upload,
};

const HOUR: Millis = 3_600_000;

fn now() -> Millis {
    std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as Millis
}

fn later(body: &str, at: Millis) -> SendLater {
    let message = SendMessage { client_id: Uuid::new_v4(), body: body.into(), ..Default::default() };
    SendLater { message, at }
}

async fn plan(user: &User, chat: ChatId, body: &str, at: Millis) -> Later {
    user.post(&format!("/chats/{chat}/later"), later(body, at)).await
}

async fn list(user: &User, chat: ChatId) -> Vec<Later> {
    user.get(&format!("/chats/{chat}/later")).await
}

fn changed(chat: ChatId) -> impl Fn(&ServerFrame) -> bool {
    move |f| matches!(f, ServerFrame::LaterChanged { chat_id, .. } if *chat_id == chat)
}

#[tokio::test]
async fn arrives_when_its_time_has_come() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let laptop = server.login("ann_1").await;
    let chat = ann.direct(&lan).await;
    let (mut at_lan, mut at_laptop) = (lan.connect().await, laptop.connect().await);

    // Time enough for all the questions that come before.
    let request = later("Good morning!", now() + 5_000);
    let path = format!("/chats/{chat}/later");
    let planned: Later = ann.post(&path, &request).await;
    let again: Later = ann.post(&path, &request).await;
    assert_eq!(planned, again, "asking twice does no harm");
    at_laptop.wait("my other device", changed(chat)).await;
    assert_eq!(list(&laptop, chat).await, [planned]);
    assert!(list(&lan, chat).await.is_empty() && lan.messages(chat).await.is_empty(), "nobody else knows");
    lan.say(chat, "Are you awake?").await;

    let message = at_lan.wait_message("Good morning!").await;
    assert!(message.created_at >= request.at, "not too early");
    assert_eq!(message.sender.unwrap().id, ann.id());
    assert!(list(&ann, chat).await.is_empty());
    assert_eq!(ann.chat(chat).await.unread, 1, "it does not mean that she has read what came in between");
}

#[tokio::test]
async fn can_be_changed_until_then() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let path = format!("/chats/{chat}/later");
    for at in [0, now() - 5 * 60_000, now() + 400 * 24 * HOUR] {
        assert_eq!(ann.fails(Method::POST, &path, later("when?", at)).await.0, 400);
    }
    assert_eq!(ann.fails(Method::POST, &path, later("  ", now() + HOUR)).await.0, 400);
    let (second, first) =
        (plan(&ann, chat, "second", now() + 2 * HOUR).await, plan(&ann, chat, "first", now() + HOUR).await);
    assert_eq!(list(&ann, chat).await.iter().map(|l| l.body.as_str()).collect::<Vec<_>>(), ["first", "second"]);

    let one = format!("/later/{}", first.id);
    let change = ChangeLater { body: Some("first, but later".into()), at: Some(now() + 3 * HOUR) };
    let changed: Later = ann.send(Method::PATCH, &one, &change).await;
    assert_eq!((changed.body.as_str(), changed.at), ("first, but later", change.at.unwrap()));
    assert_eq!(list(&ann, chat).await[1].id, first.id);
    assert_eq!(ann.fails(Method::PATCH, &one, json!({ "body": "" })).await.0, 400);
    for (method, path) in [(Method::PATCH, one.clone()), (Method::POST, format!("{one}/send"))] {
        assert_eq!(lan.fails(method, &path, json!({})).await.0, 404, "it is not theirs");
    }
    lan.ok(Method::DELETE, &one, json!({})).await;
    assert_eq!(list(&ann, chat).await.len(), 2);

    let sent: Message = ann.post(&format!("{one}/send"), json!({})).await;
    assert_eq!((sent.body.as_str(), lan.messages(chat).await.len()), ("first, but later", 1));
    assert_eq!(ann.fails(Method::POST, &format!("{one}/send"), json!({})).await.0, 404, "only once");
    ann.ok(Method::DELETE, &format!("/later/{}", second.id), json!({})).await;
    assert!(list(&ann, chat).await.is_empty());
}

#[tokio::test]
async fn files_wait_too_and_problems_are_shown() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let group = ann.group("Lake", &[&lan]).await;
    let file = upload(&lan, FileKind::File, "map.txt", "text/plain", vec![1; 10]).await;
    let mut request = later("", now() + HOUR);
    request.message.files = vec![file.id];
    let planned: Later = lan.post(&format!("/chats/{group}/later"), request).await;
    assert_eq!((planned.files.len(), planned.preview().as_str()), (1, "map.txt"));
    assert_eq!(lan.fails(Method::DELETE, &format!("/files/{}", file.id), json!({})).await.0, 403, "it is needed");

    // Lan leaves the group before it is time.
    ann.ok(Method::DELETE, &format!("/chats/{group}/members/{}", lan.id()), json!({})).await;
    let mut at_lan = lan.connect().await;
    lan.ok(Method::PATCH, &format!("/later/{}", planned.id), json!({ "at": now() })).await;
    at_lan.wait("the change", changed(group)).await;
    at_lan.wait("the failure", changed(group)).await;
    let [failed] = list(&lan, group).await.try_into().unwrap();
    assert!(failed.failed && ann.messages(group).await.iter().all(|m| m.files.is_empty()));

    // Back in the group, one more try.
    ann.ok(Method::POST, &format!("/chats/{group}/members"), json!({ "user_ids": [lan.id()] })).await;
    let sent: Message = lan.post(&format!("/later/{}/send", planned.id), json!({})).await;
    assert_eq!(sent.files, [file]);
}

#[tokio::test]
async fn notes_to_oneself_are_reminders() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let own = ann.chat_of(ChatKind::Saved).await.id;
    let mut socket = ann.connect().await;
    plan(&ann, own, "Call the dentist", now() + 300).await;
    let reminds = |f: &ServerFrame| match f {
        ServerFrame::LaterChanged { reminder: Some(message), .. } => message.body == "Call the dentist",
        _ => false,
    };
    socket.wait("the reminder", reminds).await;
}
