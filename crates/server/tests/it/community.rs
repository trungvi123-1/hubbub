use hubbub_protocol::{
    Uuid,
    chat::{
        Activity, ActivityKind, ChatCard, ChatKind, Invite, Member, Role, SendMessage, SystemNote, ThreadPage,
    },
    event::{ChatEvent, ServerFrame},
    user::{Me, UserBrief},
};
use reqwest::Method;
use serde_json::json;

use crate::common::Server;

#[tokio::test]
async fn group_life_cycle() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Đà Lạt trip", &[&lan]).await;
    assert_eq!(ann.chat(group).await.member_count, 2);
    let mut on_lan = lan.connect().await;
    let mut on_minh = minh.connect().await;

    // Ordinary members can invite people but not rename the group.
    lan.ok(Method::POST, &format!("/chats/{group}/members"), json!({ "user_ids": [minh.id()] })).await;
    on_minh.wait_event("being added", |e| matches!(e, ChatEvent::MemberJoined { .. })).await;
    let path = format!("/chats/{group}");
    assert_eq!(lan.fails(Method::PATCH, &path, json!({ "title": "Beach trip" })).await.0, 403);
    ann.ok(Method::PATCH, &path, json!({ "title": "Beach trip" })).await;
    let renamed = SystemNote::Renamed { by: "Ann Lee".into(), title: "Beach trip".into() };
    on_lan
        .wait_event(
            "the note about the new name",
            |e| matches!(e, ChatEvent::MessageNew { message, .. } if message.system.as_ref() == Some(&renamed)),
        )
        .await;

    // Newcomers do not drown in unread messages.
    assert!(minh.chat(group).await.unread <= 1);

    let members: Vec<Member> = minh.get(&format!("/chats/{group}/members")).await;
    assert_eq!(members.len(), 3);
    assert_eq!((members[0].user.id, members[0].role), (ann.id(), Role::Owner));

    let kick = |who: Uuid| format!("/chats/{group}/members/{who}");
    assert_eq!(lan.fails(Method::DELETE, &kick(minh.id()), json!({})).await.0, 403);
    ann.ok(Method::PATCH, &kick(lan.id()), json!({ "role": "admin" })).await;
    assert_eq!(lan.fails(Method::DELETE, &kick(ann.id()), json!({})).await.0, 403, "the owner cannot be removed");
    lan.ok(Method::DELETE, &kick(minh.id()), json!({})).await;
    on_minh.wait("being removed", |f| matches!(f, ServerFrame::ChatGone { chat_id } if *chat_id == group)).await;
    assert_eq!(minh.fails(Method::GET, &path, json!({})).await.0, 404);

    // When the owner leaves, an admin takes over.
    ann.ok(Method::DELETE, &kick(ann.id()), json!({})).await;
    assert_eq!(lan.chat(group).await.role, Role::Owner);
    lan.ok(Method::DELETE, &kick(lan.id()), json!({})).await;
    assert_eq!(
        lan.fails(Method::GET, &path, json!({})).await.0,
        404,
        "the group is gone when the last person leaves"
    );
}

#[tokio::test]
async fn ownership_transfer_and_deletion() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let group = ann.group("Group", &[&lan]).await;
    ann.ok(Method::PATCH, &format!("/chats/{group}/members/{}", lan.id()), json!({ "role": "owner" })).await;
    assert_eq!((ann.chat(group).await.role, lan.chat(group).await.role), (Role::Admin, Role::Owner));
    assert_eq!(ann.fails(Method::DELETE, &format!("/chats/{group}"), json!({})).await.0, 403);
    let mut on_ann = ann.connect().await;
    lan.ok(Method::DELETE, &format!("/chats/{group}"), json!({})).await;
    on_ann.wait("the group being deleted", |f| matches!(f, ServerFrame::ChatGone { .. })).await;
}

#[tokio::test]
async fn channel_readers_answer_in_threads_only() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let channel = ann.community("channel", "Class news", &[&lan]).await;
    assert!(!lan.chat(channel).await.can_post);
    let path = format!("/chats/{channel}/messages");
    let body = json!({ "client_id": Uuid::new_v4(), "body": "spam" });
    assert_eq!(lan.fails(Method::POST, &path, body).await.0, 403);

    let post = ann.say(channel, "No class tomorrow").await;
    let reply = SendMessage { body: "Really?".into(), thread_root: Some(post.id), ..Default::default() };
    lan.say_with(channel, reply).await;
    let thread: ThreadPage = ann.get(&format!("/messages/{}/thread", post.id)).await;
    assert_eq!(thread.replies.len(), 1);
}

#[tokio::test]
async fn threads_stay_out_of_the_main_flow() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Project", &[&lan, &minh]).await;
    let root = ann.say(group, "Which colour?").await;
    let mut on_ann = ann.connect().await;
    let mut on_minh = minh.connect().await;

    let in_thread =
        |text: &str| SendMessage { body: text.into(), thread_root: Some(root.id), ..Default::default() };
    let reply = lan.say_with(group, in_thread("Green, please")).await;
    let event = on_minh
        .wait_event(
            "the reply in the thread",
            |e| matches!(e, ChatEvent::MessageNew { message, .. } if message.id == reply.id),
        )
        .await;
    let ChatEvent::MessageNew { thread, .. } = event else { unreachable!() };
    assert_eq!(thread.unwrap().replies, 1);

    // The author of the root message is told, people who are not involved are not.
    on_ann.wait("the reply notice", |f| matches!(f, ServerFrame::ActivityChanged { unread: 1 })).await;
    let inbox: Vec<Activity> = ann.get("/activity").await;
    assert_eq!((inbox[0].kind, inbox[0].text.as_str()), (ActivityKind::ThreadReply, "Green, please"));
    assert!(minh.get::<Vec<Activity>>("/activity").await.is_empty());

    assert!(!ann.messages(group).await.iter().any(|m| m.id == reply.id));
    assert_eq!(ann.message(group, root.id).await.thread.unwrap().replies, 1);
    assert_eq!(minh.chat(group).await.last_message.unwrap().text, "Which colour?");

    // No threads inside threads.
    let nested = json!({ "client_id": Uuid::new_v4(), "body": "x", "thread_root": reply.id });
    assert_eq!(ann.fails(Method::POST, &format!("/chats/{group}/messages"), nested).await.0, 404);

    // Opening the thread counts as seen.
    ann.ok(Method::POST, "/activity", json!({ "thread_root": root.id })).await;
    on_ann.wait("nothing new left", |f| matches!(f, ServerFrame::ActivityChanged { unread: 0 })).await;

    // Deleting the root keeps the thread below it; deleting a reply lowers the counter.
    ann.ok(Method::DELETE, &format!("/messages/{}", root.id), json!({})).await;
    let tombstone = minh.message(group, root.id).await;
    assert!(tombstone.deleted && tombstone.body.is_empty());
    lan.ok(Method::DELETE, &format!("/messages/{}", reply.id), json!({})).await;
    assert!(
        !minh.messages(group).await.iter().any(|m| m.id == root.id),
        "without replies the empty shell goes away too"
    );
}

#[tokio::test]
async fn mentions_reach_members_only() {
    let server = Server::start().await;
    let (ann, lan, _minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Group", &[&lan]).await;
    let mut on_lan = lan.connect().await;
    ann.say(group, "@lan and @minh please check and send it to a@lan.com").await;
    on_lan.wait("the mention", |f| matches!(f, ServerFrame::ActivityChanged { unread: 1 })).await;
    assert_eq!(lan.chat(group).await.mentions, 1);
    assert_eq!(server.login("minh").await.get::<Me>("/me").await.unread_activity, 0);

    let last = lan.chat(group).await.last_seq;
    lan.ok(Method::POST, &format!("/chats/{group}/read"), json!({ "seq": last })).await;
    on_lan.wait("seen", |f| matches!(f, ServerFrame::ActivityChanged { unread: 0 })).await;
    assert_eq!(lan.chat(group).await.mentions, 0);
}

#[tokio::test]
async fn invite_links() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Private", &[&lan]).await;
    let path = format!("/chats/{group}/invite");
    assert_eq!(lan.fails(Method::POST, &path, json!({})).await.0, 403);
    let first: Invite = ann.post(&path, json!({})).await;
    let peek: ChatCard = minh.get(&format!("/invites/{}", first.code)).await;
    assert_eq!((peek.title.as_str(), peek.joined, peek.member_count), ("Private", false, 2));

    let second: Invite = ann.post(&path, json!({})).await;
    assert_eq!(
        minh.fails(Method::POST, &format!("/invites/{}", first.code), json!({})).await.0,
        404,
        "the old link stops working"
    );
    minh.ok(Method::POST, &format!("/invites/{}", second.code), json!({})).await;
    minh.ok(Method::POST, &format!("/invites/{}", second.code), json!({})).await;
    assert_eq!(ann.chat(group).await.member_count, 3, "joining twice still counts once");
    ann.ok(Method::DELETE, &path, json!({})).await;
    assert_eq!(minh.fails(Method::GET, &format!("/invites/{}", second.code), json!({})).await.0, 404);
}

#[tokio::test]
async fn public_places_can_be_found_and_joined() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let open = json!({ "kind": "channel", "title": "Hội Rust", "handle": "@Rust_VN" });
    let channel: hubbub_protocol::chat::Chat = ann.post("/chats", open.clone()).await;
    assert_eq!(channel.handle.as_deref(), Some("rust_vn"));
    assert_eq!(lan.fails(Method::POST, "/chats", open).await.1.code, "handle_taken");
    let hidden = ann.group("Hidden group", &[]).await;

    for q in ["rust", "@rust_vn", "h%E1%BB%99i"] {
        let found: Vec<ChatCard> = lan.get(&format!("/discover?q={q}")).await;
        assert_eq!(found.iter().map(|c| c.id).collect::<Vec<_>>(), [channel.id], "{q}");
    }
    assert_eq!(lan.fails(Method::POST, &format!("/chats/{hidden}/join"), json!({})).await.0, 404);
    lan.ok(Method::POST, &format!("/chats/{}/join", channel.id), json!({})).await;
    assert_eq!(lan.chat(channel.id).await.kind, ChatKind::Channel);
}

#[tokio::test]
async fn pins() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let group = ann.group("Group", &[&lan]).await;
    let message = lan.say(group, "Wifi password: 12345678").await;
    let path = format!("/messages/{}/pin", message.id);
    assert_eq!(lan.fails(Method::PUT, &path, json!({})).await.0, 403);
    ann.ok(Method::PUT, &path, json!({})).await;
    ann.ok(Method::PUT, &path, json!({})).await;
    let pins: Vec<hubbub_protocol::chat::Message> = lan.get(&format!("/chats/{group}/pins")).await;
    assert_eq!(pins.iter().map(|m| m.id).collect::<Vec<_>>(), [message.id]);
    let notes =
        lan.messages(group).await.into_iter().filter(|m| matches!(m.system, Some(SystemNote::Pinned { .. })));
    assert_eq!(notes.count(), 1, "pinning it again adds no second note");
    ann.ok(Method::DELETE, &path, json!({})).await;
    assert!(lan.get::<Vec<hubbub_protocol::chat::Message>>(&format!("/chats/{group}/pins")).await.is_empty());
}

#[tokio::test]
async fn the_sender_can_see_who_has_read() {
    let server = Server::start().await;
    let (lan, minh, hoa) = (server.user("lan").await, server.user("minh").await, server.user("hoa").await);
    let group = lan.group("Đà Lạt trip", &[&minh, &hoa]).await;
    let message = lan.say(group, "be there at 7").await;
    let path = format!("/messages/{}/readers", message.id);
    assert!(lan.get::<Vec<UserBrief>>(&path).await.is_empty());

    minh.ok(Method::POST, &format!("/chats/{group}/read"), json!({ "seq": message.seq })).await;
    let readers: Vec<UserBrief> = lan.get(&path).await;
    assert_eq!(readers.iter().map(|r| r.id).collect::<Vec<_>>(), [minh.id()]);

    let (status, _) = hoa.fails(Method::GET, &path, json!(null)).await;
    assert_eq!(status, 403, "nobody can ask on the sender's behalf");
}
