//! Spaces and their channels.

use hubbub_protocol::{
    ChatId, Uuid,
    chat::{Activity, Chat, ChatCard, ChatKind, Invite, Member, Role, SearchHit, Section, SystemNote},
    event::{ChatEvent, ServerFrame},
};
use reqwest::Method;
use serde_json::json;

use crate::common::{Server, User};

/// A space with a channel for everyone, one where only admins write, and a private one.
struct Class {
    space: ChatId,
    general: ChatId,
    news: ChatId,
}

async fn class(owner: &User, members: &[&User]) -> Class {
    let members: Vec<Uuid> = members.iter().map(|m| m.id()).collect();
    let space: Chat = owner
        .post(
            "/chats",
            json!({
                "kind": "space", "title": "Class of 2026", "members": members,
                "channels": [
                    { "kind": "group", "title": "general" },
                    { "kind": "channel", "title": "News", "section": "Read this" },
                    { "kind": "group", "title": "Homework", "section": "Read this" },
                ],
            }),
        )
        .await;
    assert_eq!((space.kind, space.can_post, space.role), (ChatKind::Space, false, Role::Owner));
    let inside = channels(owner, space.id).await;
    assert_eq!(inside.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["general", "News", "Homework"]);
    Class { space: space.id, general: inside[0].id, news: inside[1].id }
}

/// What somebody sees in a space, in order.
async fn channels(user: &User, space: ChatId) -> Vec<Chat> {
    let mut list: Vec<Chat> = user.get(&format!("/chats?space={space}")).await;
    list.retain(|c| c.space.is_some());
    list.sort_by_key(|c| c.space.map(|s| s.position));
    list
}

async fn private(owner: &User, space: ChatId, title: &str, members: &[&User]) -> ChatId {
    let members: Vec<Uuid> = members.iter().map(|m| m.id()).collect();
    let new = json!({ "kind": "group", "title": title, "space": space, "private": true, "members": members });
    owner.post::<Chat>("/chats", new).await.id
}

#[tokio::test]
async fn everyone_in_a_space_is_in_its_open_channels() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let Class { space, general, news } = class(&ann, &[&lan]).await;
    let headings: Vec<Section> = lan.chat(space).await.sections;
    assert_eq!(headings.len(), 1, "two channels under the same heading");
    let under: Vec<Option<Uuid>> =
        channels(&lan, space).await.iter().map(|c| c.space.and_then(|s| s.section)).collect();
    assert_eq!(under, [None, Some(headings[0].id), Some(headings[0].id)]);

    // An app from before there were spaces asks as it always did. To it, the channels are ordinary chats.
    let old: Vec<Chat> = lan.get("/chats").await;
    assert!(old.iter().all(|c| c.kind != ChatKind::Space) && old.iter().any(|c| c.id == general));
    assert!(lan.chats().await.iter().any(|c| c.id == space));

    // They can write where members may write, and nowhere else.
    ann.say(general, "Welcome!").await;
    lan.say(general, "Thanks").await;
    assert!(!lan.chat(news).await.can_post && ann.chat(news).await.can_post);
    let body = json!({ "client_id": Uuid::new_v4(), "body": "hello?" });
    assert_eq!(lan.fails(Method::POST, &format!("/chats/{news}/messages"), &body).await.0, 403);
    assert_eq!(ann.fails(Method::POST, &format!("/chats/{space}/messages"), &body).await.0, 400);

    // Somebody new sees everything at once, without a pile of unread messages.
    let mut on_minh = minh.connect().await;
    lan.ok(Method::POST, &format!("/chats/{space}/members"), json!({ "user_ids": [minh.id()] })).await;
    on_minh.wait_event("being added", |e| matches!(e, ChatEvent::MemberJoined { .. })).await;
    let seen = channels(&minh, space).await;
    assert_eq!(seen.len(), 3);
    assert!(seen.iter().all(|c| c.member_count == 3 && c.unread == 0));
    let last = minh.chat(general).await.last_message.unwrap();
    assert_eq!(last.system, Some(SystemNote::Added { by: "Nguyễn Lan".into(), names: vec!["Trần Minh".into()] }));

    // New channels reach everyone too.
    let new = json!({ "kind": "group", "title": "Photos", "space": space });
    let photos: Chat = ann.post("/chats", &new).await;
    on_minh
        .wait("the new channel", |f| matches!(f, ServerFrame::ChatChanged { chat_id } if *chat_id == photos.id))
        .await;
    assert_eq!(minh.chat(photos.id).await.member_count, 3);
    assert_eq!(lan.fails(Method::POST, "/chats", new).await.0, 403, "only admins make channels");
}

#[tokio::test]
async fn private_channels_are_only_for_those_inside() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let hoa = server.user("hoa").await;
    let Class { space, general, .. } = class(&ann, &[&lan, &minh]).await;
    let secret = private(&ann, space, "Surprise party", &[&lan, &hoa]).await;
    assert_eq!(lan.chat(secret).await.member_count, 2, "Hoa is not in the space, so she is not in here either");
    assert!(lan.chat(secret).await.space.unwrap().private);
    assert_eq!(minh.fails(Method::GET, &format!("/chats/{secret}"), json!({})).await.0, 404);
    assert_eq!(channels(&minh, space).await.len(), 3);

    let path = format!("/chats/{secret}/members");
    assert_eq!(ann.fails(Method::POST, &path, json!({ "user_ids": [hoa.id()] })).await.0, 400);
    assert_eq!(lan.fails(Method::POST, &path, json!({ "user_ids": [minh.id()] })).await.0, 403);
    ann.ok(Method::POST, &path, json!({ "user_ids": [minh.id()] })).await;
    minh.say(secret, "Who brings the cake?").await;

    // An open channel cannot be left, a private one can. The owner of the space stays.
    let leave = |chat: ChatId, who: &User| format!("/chats/{chat}/members/{}", who.id());
    assert_eq!(minh.fails(Method::DELETE, &leave(general, &minh), json!({})).await.0, 400);
    assert_eq!(ann.fails(Method::DELETE, &leave(secret, &ann), json!({})).await.0, 400);
    minh.ok(Method::DELETE, &leave(secret, &minh), json!({})).await;
    assert_eq!(ann.chat(secret).await.member_count, 2);

    // Leaving the space leaves its channels as well.
    let mut on_ann = ann.connect().await;
    lan.ok(Method::DELETE, &leave(space, &lan), json!({})).await;
    on_ann
        .wait_event("Lan leaving", |e| matches!(e, ChatEvent::MemberLeft { user_id, .. } if *user_id == lan.id()))
        .await;
    for chat in [space, general, secret] {
        assert_eq!(lan.fails(Method::GET, &format!("/chats/{chat}"), json!({})).await.0, 404);
    }
    assert_eq!((ann.chat(general).await.member_count, ann.chat(secret).await.member_count), (2, 1));
}

#[tokio::test]
async fn roles_count_in_every_channel() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let Class { space, general, news } = class(&ann, &[&lan, &minh]).await;
    let hidden = private(&ann, space, "Teachers", &[]).await;
    let role = |who: &User| format!("/chats/{space}/members/{}", who.id());

    ann.ok(Method::PATCH, &role(&lan), json!({ "role": "admin" })).await;
    assert_eq!((lan.chat(news).await.role, lan.chat(news).await.can_post), (Role::Admin, true));
    lan.say(news, "No class tomorrow").await;
    let inside = format!("/chats/{general}/members/{}", minh.id());
    assert_eq!(ann.fails(Method::PATCH, &inside, json!({ "role": "admin" })).await.0, 400);
    assert_eq!(ann.fails(Method::DELETE, &inside, json!({})).await.0, 400);

    // Whoever comes later has the role of the space from the start.
    let photos: Chat = lan.post("/chats", json!({ "kind": "channel", "title": "Photos", "space": space })).await;
    let members: Vec<Member> = minh.get(&format!("/chats/{}/members", photos.id)).await;
    assert_eq!(members.iter().map(|m| m.role).collect::<Vec<_>>(), [Role::Owner, Role::Admin, Role::Member]);

    // The owner hands over by leaving. The new one can open what was hidden, so nothing is lost.
    assert_eq!(lan.fails(Method::GET, &format!("/chats/{hidden}"), json!({})).await.0, 404);
    ann.ok(Method::DELETE, &role(&ann), json!({})).await;
    for chat in [space, general, news, hidden] {
        assert_eq!(lan.chat(chat).await.role, Role::Owner);
    }
    assert_eq!(lan.chat(hidden).await.member_count, 1);

    // Admins can delete a channel, only the owner the whole space.
    assert_eq!(minh.fails(Method::DELETE, &format!("/chats/{general}"), json!({})).await.0, 403);
    lan.ok(Method::DELETE, &format!("/chats/{general}"), json!({})).await;
    assert_eq!(minh.fails(Method::DELETE, &format!("/chats/{space}"), json!({})).await.0, 403);
    let mut on_minh = minh.connect().await;
    lan.ok(Method::DELETE, &format!("/chats/{space}"), json!({})).await;
    on_minh
        .wait("the space being gone", |f| matches!(f, ServerFrame::ChatGone { chat_id } if *chat_id == space))
        .await;
    assert_eq!(minh.fails(Method::GET, &format!("/chats/{news}"), json!({})).await.0, 404);
}

#[tokio::test]
async fn admins_put_the_list_in_order() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let Class { space, general, news } = class(&ann, &[&lan]).await;
    ann.ok(Method::PATCH, &format!("/chats/{space}/members/{}", lan.id()), json!({ "role": "admin" })).await;
    let hidden = private(&ann, space, "Only Ann", &[]).await;
    let homework = channels(&ann, space).await[2].id;
    let old = ann.chat(space).await.sections[0].id;
    let fun = Uuid::new_v4();
    let layout = json!({
        "sections": [{ "id": fun, "title": "  Fun   and games " }],
        "channels": [
            { "id": homework, "section": null }, { "id": news, "section": old }, { "id": general, "section": fun },
        ],
    });
    let mut on_ann = ann.connect().await;
    let path = format!("/chats/{space}/layout");
    lan.ok(Method::PUT, &path, &layout).await;
    on_ann.wait_event("the new order", |e| matches!(e, ChatEvent::ChatUpdated)).await;

    assert_eq!(ann.chat(space).await.sections, [Section { id: fun, title: "Fun and games".into() }]);
    let list = channels(&lan, space).await;
    assert_eq!(list.iter().map(|c| c.id).collect::<Vec<_>>(), [homework, news, general]);
    let under: Vec<_> = list.iter().map(|c| c.space.unwrap().section).collect();
    assert_eq!(under, [None, None, Some(fun)], "the old heading is gone, so nothing stands under it");
    assert!(ann.chat(hidden).await.space.unwrap().position > 0, "what Lan cannot see is still there");

    ann.ok(Method::PATCH, &format!("/chats/{space}/members/{}", lan.id()), json!({ "role": "member" })).await;
    assert_eq!(lan.fails(Method::PUT, &path, &layout).await.0, 403);
    // Channels of other spaces cannot be pulled in.
    let other = class(&lan, &[]).await;
    let theft = json!({ "sections": [], "channels": [{ "id": general, "section": null }] });
    lan.ok(Method::PUT, &format!("/chats/{}/layout", other.space), theft).await;
    assert_eq!(ann.chat(general).await.space.unwrap().id, space);
}

#[tokio::test]
async fn links_and_public_names_lead_into_the_whole_space() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let Class { space, general, .. } = class(&ann, &[]).await;
    assert_eq!(ann.fails(Method::POST, &format!("/chats/{general}/invite"), json!({})).await.0, 400);
    let named = json!({ "handle": "class_2026" });
    assert_eq!(ann.fails(Method::PATCH, &format!("/chats/{general}"), &named).await.0, 400);

    let link: Invite = ann.post(&format!("/chats/{space}/invite"), json!({})).await;
    let card: ChatCard = lan.get(&format!("/invites/{}", link.code)).await;
    assert_eq!((card.kind, card.joined), (ChatKind::Space, false));
    let joined: Chat = lan.post(&format!("/invites/{}", link.code), json!({})).await;
    assert_eq!((joined.id, channels(&lan, space).await.len()), (space, 3));
    let note = lan.chat(general).await.last_message.unwrap().system;
    assert_eq!(note, Some(SystemNote::Joined { name: "Nguyễn Lan".into() }));

    ann.ok(Method::PATCH, &format!("/chats/{space}"), named).await;
    let found: Vec<ChatCard> = minh.get("/discover?q=class").await;
    assert_eq!(found.iter().map(|c| (c.id, c.kind)).collect::<Vec<_>>(), [(space, ChatKind::Space)]);
    minh.ok(Method::POST, &format!("/chats/{space}/join"), json!({})).await;
    minh.ok(Method::POST, &format!("/chats/{space}/join"), json!({})).await;
    assert_eq!((ann.chat(space).await.member_count, ann.chat(general).await.member_count), (3, 3));
}

#[tokio::test]
async fn a_group_becomes_a_space_and_keeps_everything() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Weekend trip", &[&lan]).await;
    let link: Invite = ann.post(&format!("/chats/{group}/invite"), json!({})).await;
    ann.ok(Method::PATCH, &format!("/chats/{group}"), json!({ "about": "Friday to Sunday", "handle": "weekend" }))
        .await;
    let old = lan.say(group, "I can drive").await;
    lan.ok(Method::PATCH, &format!("/chats/{group}/me"), json!({ "pinned": true, "muted": true })).await;

    let path = format!("/chats/{group}/split");
    assert_eq!(lan.fails(Method::POST, &path, json!({})).await.0, 403);
    let mut on_lan = lan.connect().await;
    let space: Chat = ann.post(&path, json!({})).await;
    on_lan.wait("the space", |f| matches!(f, ServerFrame::ChatChanged { chat_id } if *chat_id == space.id)).await;
    assert_eq!((space.title.as_str(), space.about.as_str()), ("Weekend trip", "Friday to Sunday"));
    assert_eq!((space.handle.as_deref(), space.member_count), (Some("weekend"), 2));

    let first = lan.chat(group).await;
    assert_eq!((first.title.as_str(), first.space.unwrap().id), ("general", space.id));
    assert_eq!((first.handle, first.pinned, first.muted), (None, false, false));
    assert!(lan.chat(space.id).await.muted, "Lan did not want to hear about it, and still does not");
    assert!(lan.messages(group).await.iter().any(|m| m.id == old.id && m.body == "I can drive"));
    let note = lan.messages(group).await.pop().unwrap().system;
    assert_eq!(note, Some(SystemNote::Moved { by: "Ann Lee".into(), space: "Weekend trip".into() }));

    // The old link leads into the space.
    minh.ok(Method::POST, &format!("/invites/{}", link.code), json!({})).await;
    assert_eq!(minh.chat(group).await.member_count, 3);
    assert_eq!(ann.fails(Method::POST, &path, json!({})).await.0, 400, "a channel cannot be split again");
}

#[tokio::test]
async fn many_people_can_join_at_the_same_moment() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let Class { space, general, news } = class(&ann, &[]).await;
    let link: Invite = ann.post(&format!("/chats/{space}/invite"), json!({})).await;
    let mut people = Vec::new();
    for n in 0..12 {
        people.push(server.user(&format!("guest_{n}")).await);
    }
    let path = format!("/invites/{}", link.code);
    let joins = people.iter().map(|p| p.post::<Chat>(&path, json!({})));
    // Meanwhile a channel is made, and the others are in use.
    let new = json!({ "kind": "group", "title": "Late", "space": space });
    let (_, late, _) =
        tokio::join!(futures_util::future::join_all(joins), ann.post::<Chat>("/chats", new), async {
            for n in 0..10 {
                ann.say(general, &format!("Message {n}")).await;
            }
        });
    for chat in [space, general, news, late.id] {
        assert_eq!(ann.chat(chat).await.member_count, 13);
        let members: Vec<Member> = ann.get(&format!("/chats/{chat}/members")).await;
        assert_eq!(members.len(), 13);
    }
}

#[tokio::test]
async fn the_switch_for_ai_counts_for_every_channel() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let Class { space, general, .. } = class(&ann, &[&lan]).await;
    let off = json!({ "ai_allowed": false });
    assert_eq!(lan.fails(Method::PATCH, &format!("/chats/{space}"), &off).await.0, 403);
    ann.ok(Method::PATCH, &format!("/chats/{space}"), off).await;
    assert!(channels(&lan, space).await.iter().all(|c| !c.ai_allowed));
    let notes = lan.messages(general).await;
    assert!(matches!(notes.last().unwrap().system, Some(SystemNote::AiAllowed { allowed: false, .. })));

    // A channel that is made later follows, until somebody changes it on its own.
    let new = json!({ "kind": "group", "title": "later", "space": space });
    let later: Chat = ann.post("/chats", new).await;
    assert!(!later.ai_allowed);
    ann.ok(Method::PATCH, &format!("/chats/{}", later.id), json!({ "ai_allowed": true })).await;
    let allowed = channels(&lan, space).await.into_iter().filter(|c| c.ai_allowed).map(|c| c.id);
    assert_eq!(allowed.collect::<Vec<_>>(), [later.id]);
}

#[tokio::test]
async fn elsewhere_a_channel_goes_by_both_names() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let Class { general, .. } = class(&ann, &[&lan]).await;
    // Nothing in a new channel is waiting to be read.
    let fresh = lan.chat(general).await;
    assert_eq!((fresh.unread, fresh.read_seq), (0, fresh.last_seq));

    ann.say(general, "@lan the exam moves to Friday").await;
    let found: Vec<SearchHit> = lan.get("/search?q=exam").await;
    assert_eq!(found[0].chat_title, "general (Class of 2026)");
    let heard: Vec<Activity> = lan.get("/activity").await;
    assert_eq!(heard[0].chat_title, "general (Class of 2026)");
}
