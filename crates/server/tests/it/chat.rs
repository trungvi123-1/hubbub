use std::time::Duration;

use futures_util::future::join_all;
use hubbub_protocol::{
    Uuid,
    chat::{ChatKind, Message, MessagePage, SendMessage},
    event::{ChatEvent, ClientFrame, ServerFrame, SyncRequest, SyncResponse},
};
use reqwest::Method;
use serde_json::json;

use crate::common::Server;

#[tokio::test]
async fn a_message_arrives_live_and_counts_as_unread() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    assert_eq!(lan.direct(&ann).await, chat, "two people have one direct chat only");
    assert!(!lan.chats().await.iter().any(|c| c.id == chat) || lan.chat(chat).await.last_seq == 0);

    let mut on_lan = lan.connect().await;
    let mut on_ann = ann.connect().await;
    let sent = ann.say(chat, "  Hello **Lan** there  ").await;
    assert_eq!(sent.body, "Hello **Lan** there");
    let received = on_lan.wait_message("Hello **Lan** there").await;
    assert_eq!((received.id, received.seq), (sent.id, 1));
    assert_eq!(received.sender.unwrap().name, "Ann Lee");

    let seen = lan.chat(chat).await;
    assert_eq!((seen.unread, seen.title.as_str()), (1, "Ann Lee"));
    assert_eq!(seen.last_message.unwrap().text, "Hello Lan there", "previews carry no formatting");
    assert_eq!(ann.chat(chat).await.unread, 0, "your own messages do not count as unread");

    lan.ok(Method::POST, &format!("/chats/{chat}/read"), json!({ "seq": 1 })).await;
    on_ann
        .wait("the read mark", |f| matches!(f, ServerFrame::Read { seq: 1, user_id, .. } if *user_id == lan.id()))
        .await;
    assert_eq!(lan.chat(chat).await.unread, 0);
    assert_eq!(ann.chat(chat).await.peers_read_seq, 1);
    // Reading past the newest message or backwards does not upset the counter.
    lan.ok(Method::POST, &format!("/chats/{chat}/read"), json!({ "seq": 999 })).await;
    lan.ok(Method::POST, &format!("/chats/{chat}/read"), json!({ "seq": 0 })).await;
    ann.say(chat, "second message").await;
    assert_eq!(lan.chat(chat).await.unread, 1);
}

#[tokio::test]
async fn resending_after_a_network_error_does_not_duplicate() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let message = SendMessage { client_id: Uuid::new_v4(), body: "only once".into(), ..Default::default() };
    let path = format!("/chats/{chat}/messages");
    let sends = (0..8).map(|_| ann.post::<Message>(&path, &message));
    let ids: Vec<Uuid> = join_all(sends).await.into_iter().map(|m| m.id).collect();
    assert!(ids.iter().all(|id| *id == ids[0]));
    assert_eq!(ann.messages(chat).await.len(), 1);
}

#[tokio::test]
async fn numbering_has_no_gaps_when_everyone_talks_at_once() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let chat = ann.group("Noisy", &[&lan, &minh]).await;
    let start = ann.chat(chat).await;
    let mut on_ann = ann.connect().await;

    let everyone = [&ann, &lan, &minh];
    let sends = (0..60).map(|i| everyone[i % 3].say(chat, "talk"));
    let mut seqs: Vec<i64> = join_all(sends).await.into_iter().map(|m| m.seq).collect();
    seqs.sort_unstable();
    assert_eq!(seqs, (start.last_seq + 1..=start.last_seq + 60).collect::<Vec<_>>());

    // Events reach the device in order as well, without gaps. On a busy machine, those from
    // before it connected can still come in late. Devices skip them, and so does this test.
    let mut events = Vec::new();
    while events.len() < 60 {
        match on_ann.next(Duration::from_secs(8)).await {
            Some(ServerFrame::Event { chat_id, event, .. }) if chat_id == chat && event > start.last_event => {
                events.push(event);
            }
            Some(_) => {}
            None => panic!("only {} events came", events.len()),
        }
    }
    assert_eq!(events, (start.last_event + 1..=start.last_event + 60).collect::<Vec<_>>());
}

#[tokio::test]
async fn history_pages_in_both_directions() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let chat = ann.chat_of(ChatKind::Saved).await.id;
    for i in 1..=25 {
        ann.say(chat, &format!("note {i}")).await;
    }
    let bodies = |page: &MessagePage| page.messages.iter().map(|m| m.seq).collect::<Vec<_>>();
    let latest: MessagePage = ann.get(&format!("/chats/{chat}/messages?limit=10")).await;
    assert_eq!((bodies(&latest), latest.has_older, latest.has_newer), ((16..=25).collect(), true, false));
    let older: MessagePage = ann.get(&format!("/chats/{chat}/messages?limit=10&before=6")).await;
    assert_eq!((bodies(&older), older.has_older), ((1..=5).collect(), false));
    let newer: MessagePage = ann.get(&format!("/chats/{chat}/messages?limit=10&after=20")).await;
    assert_eq!((bodies(&newer), newer.has_newer), ((21..=25).collect(), false));
    let around: MessagePage = ann.get(&format!("/chats/{chat}/messages?limit=6&around=12")).await;
    assert_eq!((bodies(&around), around.has_older, around.has_newer), ((9..=15).collect(), true, true));
}

#[tokio::test]
async fn edit_and_delete() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let mut on_lan = lan.connect().await;
    let message = ann.say(chat, "see you at 7").await;
    let path = format!("/messages/{}", message.id);

    assert_eq!(lan.fails(Method::PATCH, &path, json!({ "body": "see you at 9" })).await.0, 403);
    assert_eq!(lan.fails(Method::DELETE, &path, json!({})).await.0, 403);

    let edited: Message = ann.send(Method::PATCH, &path, json!({ "body": "see you at 8" })).await;
    assert!(edited.edited_at.is_some());
    on_lan
        .wait_event("the edit", |e| matches!(e, ChatEvent::MessageEdited { body, .. } if body == "see you at 8"))
        .await;

    let reply = SendMessage { body: "ok".into(), reply_to: Some(message.id), ..Default::default() };
    let reply = lan.say_with(chat, reply).await;
    assert_eq!(reply.reply_to.as_ref().unwrap().text, "see you at 8");

    ann.ok(Method::DELETE, &path, json!({})).await;
    on_lan.wait_event("the deletion", |e| matches!(e, ChatEvent::MessageDeleted { .. })).await;
    assert_eq!(ann.fails(Method::PATCH, &path, json!({ "body": "back to life" })).await.0, 404);
    let left = lan.messages(chat).await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].reply_to.as_ref().unwrap().words(), "This message was deleted");
}

#[tokio::test]
async fn reactions_toggle_and_notify_the_author() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let message = ann.say(chat, "good news").await;
    let mut on_ann = ann.connect().await;
    let path = format!("/messages/{}/reactions/🎉", message.id);

    lan.ok(Method::PUT, &path, json!({})).await;
    lan.ok(Method::PUT, &path, json!({})).await;
    ann.ok(Method::PUT, &path, json!({})).await;
    on_ann.wait("the activity notice", |f| matches!(f, ServerFrame::ActivityChanged { unread: 1 })).await;
    let seen = lan.message(chat, message.id).await;
    assert_eq!((seen.reactions[0].count, seen.reactions[0].mine), (2, true));

    lan.ok(Method::DELETE, &path, json!({})).await;
    on_ann
        .wait("the notice that it was taken back", |f| matches!(f, ServerFrame::ActivityChanged { unread: 0 }))
        .await;
    let seen = lan.message(chat, message.id).await;
    assert_eq!((seen.reactions[0].count, seen.reactions[0].mine), (1, false));
    let bad = format!("/messages/{}/reactions/abc", message.id);
    assert_eq!(lan.fails(Method::PUT, &bad, json!({})).await.0, 400);
}

#[tokio::test]
async fn typing_is_shown_to_others_only() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let chat = ann.direct(&lan).await;
    let (mut on_ann, mut on_lan, mut on_minh) = (ann.connect().await, lan.connect().await, minh.connect().await);
    on_ann.send(&ClientFrame::Typing { chat_id: chat, thread_root: None }).await;
    let is_typing = |f: &ServerFrame| matches!(f, ServerFrame::Typing { .. });
    on_lan.wait("typing", is_typing).await;
    on_ann.never("my own typing", is_typing).await;
    // Outsiders cannot pretend to type in other people's chats.
    on_minh.send(&ClientFrame::Typing { chat_id: chat, thread_root: None }).await;
    on_lan.never("an outsider typing", is_typing).await;
}

#[tokio::test]
async fn presence_follows_connections() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let mut on_ann = ann.connect().await;
    let on_lan = lan.connect().await;
    let is_lan = |online: bool| {
        let id = lan.id();
        move |f: &ServerFrame| matches!(f, ServerFrame::Presence { user_id, online: o, .. } if *user_id == id && *o == online)
    };
    on_ann.wait("Lan coming online", is_lan(true)).await;
    assert!(ann.chat(chat).await.peer.unwrap().online);
    drop(on_lan);
    on_ann.wait("Lan leaving", is_lan(false)).await;
    let peer = ann.chat(chat).await.peer.unwrap();
    assert!(!peer.online && peer.last_seen.is_some());
}

#[tokio::test]
async fn outsiders_see_nothing() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let chat = ann.direct(&lan).await;
    let message = ann.say(chat, "secret").await;
    let mut on_minh = minh.connect().await;
    ann.say(chat, "another secret").await;
    on_minh.never("other people's messages", |f| matches!(f, ServerFrame::Event { .. })).await;

    let id = message.id;
    for (method, path) in [
        (Method::GET, format!("/chats/{chat}")),
        (Method::GET, format!("/chats/{chat}/messages")),
        (Method::GET, format!("/chats/{chat}/members")),
        (Method::GET, format!("/chats/{chat}/pins")),
        (Method::GET, format!("/chats/{chat}/files?kind=photo")),
        (Method::GET, format!("/messages/{id}/thread")),
        (Method::PUT, format!("/messages/{id}/reactions/👍")),
        (Method::PUT, format!("/messages/{id}/pin")),
        (Method::DELETE, format!("/messages/{id}")),
    ] {
        assert_eq!(minh.fails(method, &path, json!({})).await.0, 404, "{path}");
    }
    let send = json!({ "client_id": Uuid::new_v4(), "body": "chen ngang" });
    assert_eq!(minh.fails(Method::POST, &format!("/chats/{chat}/messages"), send).await.0, 404);
    let forward = json!({ "to": [minh.chat_of(ChatKind::Saved).await.id] });
    assert_eq!(minh.fails(Method::POST, &format!("/messages/{id}/forward"), forward).await.0, 404);
}

#[tokio::test]
async fn cannot_reply_across_chats() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let direct = ann.direct(&lan).await;
    let secret = ann.say(direct, "private matters").await;
    let saved = ann.chat_of(ChatKind::Saved).await.id;
    for field in ["reply_to", "thread_root"] {
        let mut body = json!({ "client_id": Uuid::new_v4(), "body": "x" });
        body[field] = json!(secret.id);
        assert_eq!(ann.fails(Method::POST, &format!("/chats/{saved}/messages"), body).await.0, 404, "{field}");
    }
}

#[tokio::test]
async fn forwarding_keeps_the_original_author() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let message = lan.say(chat, "the soup recipe").await;
    let saved = ann.chat_of(ChatKind::Saved).await.id;
    ann.ok(Method::POST, &format!("/messages/{}/forward", message.id), json!({ "to": [saved] })).await;
    let copy = ann.messages(saved).await.pop().unwrap();
    assert_eq!((copy.body.as_str(), copy.forwarded_from.as_deref()), ("the soup recipe", Some("Nguyễn Lan")));
    // Forwarding again still names the first author, and nobody can edit another person's words.
    ann.ok(Method::POST, &format!("/messages/{}/forward", copy.id), json!({ "to": [chat] })).await;
    let again = ann.messages(chat).await.pop().unwrap();
    assert_eq!(again.forwarded_from.as_deref(), Some("Nguyễn Lan"));
    let edit = json!({ "body": "the noodle recipe" });
    assert_eq!(ann.fails(Method::PATCH, &format!("/messages/{}", again.id), edit).await.0, 403);
}

#[tokio::test]
async fn a_device_catches_up_after_being_offline() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    ann.say(chat, "one").await;
    let known = lan.chat(chat).await.last_event;

    let second = ann.say(chat, "hai").await;
    ann.ok(Method::PATCH, &format!("/messages/{}", second.id), json!({ "body": "two (edited)" })).await;
    ann.ok(Method::PUT, &format!("/messages/{}/reactions/👍", second.id), json!({})).await;

    let have = |event: i64| SyncRequest { have: [(chat, event)].into() };
    let missed: SyncResponse = lan.post("/sync", have(known)).await;
    assert!(missed.reload.is_empty());
    let events: Vec<i64> = missed.missed.iter().map(|m| m.event).collect();
    assert_eq!(events, [known + 1, known + 2, known + 3]);
    assert!(matches!(&missed.missed[1].data, ChatEvent::MessageEdited { body, .. } if body == "two (edited)"));

    let nothing: SyncResponse = lan.post("/sync", have(known + 3)).await;
    assert!(nothing.missed.is_empty() && nothing.reload.is_empty());
    // Impossible numbers (say, the server was restored from an old backup) mean loading from scratch.
    let strange: SyncResponse = lan.post("/sync", have(known + 99)).await;
    assert_eq!(strange.reload, [chat]);
    let minh = server.user("minh").await;
    let outsider: SyncResponse = minh.post("/sync", have(0)).await;
    assert!(outsider.missed.is_empty() && outsider.reload.is_empty(), "outsiders cannot get the log");
}

#[tokio::test]
async fn missing_too_much_asks_for_a_reload() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let chat = ann.chat_of(ChatKind::Saved).await.id;
    for chunk in 0..4 {
        join_all((0..80).map(|i| ann.say(chat, "x").then_ignore(chunk * i))).await;
    }
    let response: SyncResponse = ann.post("/sync", SyncRequest { have: [(chat, 0)].into() }).await;
    assert_eq!((response.missed.len(), response.reload), (0, vec![chat]));
}

trait ThenIgnore: Future + Sized {
    async fn then_ignore(self, _: usize) {
        self.await;
    }
}
impl<F: Future> ThenIgnore for F {}

#[tokio::test]
async fn my_settings_follow_me_to_other_devices() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let phone = server.login("ann_1").await;
    let chat = ann.direct(&lan).await;
    lan.say(chat, "alo").await;
    let mut on_phone = phone.connect().await;
    ann.ok(Method::PATCH, &format!("/chats/{chat}/me"), json!({ "muted": true, "archived": true })).await;
    on_phone.wait("the changed setting", |f| matches!(f, ServerFrame::ChatChanged { .. })).await;
    let seen = phone.chat(chat).await;
    assert!(seen.muted && seen.archived && !seen.pinned);
    lan.say(chat, "while muted it stays in the archive").await;
    assert!(ann.chat(chat).await.archived);
    ann.ok(Method::PATCH, &format!("/chats/{chat}/me"), json!({ "muted": false })).await;
    lan.say(chat, "unmuted, a new message brings it back").await;
    assert!(!ann.chat(chat).await.archived);
}

#[tokio::test]
async fn limits_on_message_size() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let path = format!("/chats/{}/messages", ann.chat_of(ChatKind::Saved).await.id);
    let body = |text: String| json!({ "client_id": Uuid::new_v4(), "body": text });
    assert_eq!(ann.fails(Method::POST, &path, body("   ".into())).await.0, 400);
    assert_eq!(ann.fails(Method::POST, &path, body("é".repeat(8_001))).await.0, 400);
    ann.ok(Method::POST, &path, body("é".repeat(8_000))).await;
    assert_eq!(ann.fails(Method::POST, &path, body("a".repeat(300_000))).await.0, 413);
}
