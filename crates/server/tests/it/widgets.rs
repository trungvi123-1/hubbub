//! Widgets: pages that run inside a message, and what people keep in them.

use futures_util::future::join_all;
use hubbub_protocol::{
    ChatId, MessageId, Uuid,
    chat::{ChatKind, Message, Via},
    event::{ChatEvent, ServerFrame},
    widget::{HEIGHT_MAX, Widget, WidgetChange},
};
use reqwest::{Method, header};
use serde_json::{Value, json};

use crate::common::{Server, Socket, User};

const PAGE: &str = "<!-- 🎡 Who pays? -->\n<p>Spin!</p>\n<script>hubbub.add('spins')</script>";

async fn send(user: &User, chat: ChatId, extra: Value) -> Message {
    let mut widget = json!({ "source": PAGE, "height": 180 });
    widget.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
    user.post(&format!("/chats/{chat}/widgets"), widget).await
}

async fn open(user: &User, message: MessageId) -> Widget {
    user.get(&format!("/messages/{message}/widget")).await
}

async fn change(user: &User, message: MessageId, change: Value) -> WidgetChange {
    let mut change = change;
    change["id"] = json!(Uuid::new_v4());
    user.post(&format!("/messages/{message}/widget"), change).await
}

async fn next_change(socket: &mut Socket) -> WidgetChange {
    let frame = socket.wait("a change", |f| matches!(f, ServerFrame::WidgetChanged { .. })).await;
    let ServerFrame::WidgetChanged { change, .. } = frame else { unreachable!() };
    change
}

#[tokio::test]
async fn everyone_shares_what_a_widget_keeps() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Lake", &[&lan, &minh]).await;
    let mut on_lan = lan.connect().await;

    let sent = send(&ann, group, json!({ "data": { "names": ["Ann", "Lan"] } })).await;
    // The note that the group was made can still be on its way.
    let widget = |e: &ChatEvent| matches!(e, ChatEvent::MessageNew { message, .. } if message.card.is_some());
    let ChatEvent::MessageNew { message, .. } = on_lan.wait_event("the widget", widget).await else {
        unreachable!()
    };
    assert_eq!(message.via, Some(Via::Widget { name: "Who pays?".into(), icon: "🎡".into() }));
    assert_eq!((message.card.unwrap().page(), message.body.as_str()), (Some(180), ""));
    assert_eq!(lan.chat(group).await.last_message.unwrap().text, "Who pays?");
    let widget = open(&lan, sent.id).await;
    assert_eq!((widget.source.as_str(), widget.revision), (PAGE, 0));
    assert_eq!(Value::Object(widget.data), json!({ "names": ["Ann", "Lan"] }));

    // All at once: every number counts, every entry arrives, and everybody only changes their own part.
    join_all((0..12).map(|i| {
        let user = [&ann, &lan, &minh][i % 3];
        change(
            user,
            sent.id,
            json!({
                "data": [{ "op": "add", "key": "spins", "by": 1 }, { "op": "push", "key": "moves", "value": i }],
                "mine": [{ "op": "add", "key": "pressed", "by": 1 }],
            }),
        )
    }))
    .await;
    let widget = open(&minh, sent.id).await;
    assert_eq!((&widget.data["spins"], widget.revision), (&json!(12), 12));
    assert_eq!(widget.data["moves"].as_array().unwrap().len(), 12);
    let mut parts: Vec<_> = widget.parts.iter().map(|p| (p.name.as_str(), &p.data["pressed"])).collect();
    parts.sort_by_key(|(name, _)| *name);
    let four = json!(4);
    assert_eq!(parts, [("Ann Lee", &four), ("Nguyễn Lan", &four), ("Trần Minh", &four)]);

    // Whoever only listens ends up with the same.
    let mut mirror = Widget {
        source: PAGE.into(),
        data: json!({ "names": ["Ann", "Lan"] }).as_object().cloned().unwrap(),
        ..Widget::default()
    };
    let mut heard = Vec::new();
    for _ in 0..12 {
        heard.push(next_change(&mut on_lan).await);
    }
    heard.sort_by_key(|c| c.revision);
    assert!(heard.into_iter().all(|c| mirror.take(c)));
    assert_eq!((&mirror.data, mirror.revision), (&widget.data, 12));

    let removed = change(&ann, sent.id, json!({ "data": [{ "op": "set", "key": "names", "value": null }], "mine": [{ "op": "set", "key": "pressed", "value": null }] })).await;
    assert_eq!(removed.data["names"], Value::Null);
    let widget = open(&ann, sent.id).await;
    assert!(!widget.data.contains_key("names") && widget.parts.len() == 2, "{widget:?}");
}

#[tokio::test]
async fn outsiders_and_mistakes_are_turned_away() {
    let server = Server::start().await;
    let (ann, lan, stranger) =
        (server.user("ann_1").await, server.user("lan").await, server.user("stranger").await);
    let chat = ann.direct(&lan).await;
    let sent = send(&ann, chat, json!({})).await;
    let path = format!("/messages/{}/widget", sent.id);
    let add = json!({ "id": Uuid::new_v4(), "data": [{ "op": "add", "key": "n", "by": 1 }] });
    assert_eq!(stranger.fails(Method::GET, &path, json!({})).await.0, 404);
    assert_eq!(stranger.fails(Method::POST, &path, &add).await.0, 404);
    assert_eq!(
        stranger.fails(Method::POST, &format!("/chats/{chat}/widgets"), json!({ "source": PAGE })).await.0,
        404
    );

    let plain = ann.say(chat, "just words").await;
    // What a widget wants to change is loaded one by one when it is not on the screen.
    let one = format!("/messages/{}", plain.id);
    assert_eq!(lan.get::<Message>(&one).await.body, "just words");
    assert_eq!(stranger.fails(Method::GET, &one, json!({})).await.0, 404);
    assert_eq!(ann.fails(Method::GET, &format!("/messages/{}/widget", plain.id), json!({})).await.0, 404);
    let big = json!({ "id": Uuid::new_v4(), "data": [{ "op": "set", "key": "n", "value": "x".repeat(70_000) }] });
    assert_eq!(ann.fails(Method::POST, &path, big).await.0, 400);
    let big = json!({ "id": Uuid::new_v4(), "mine": [{ "op": "set", "key": "n", "value": "x".repeat(17_000) }] });
    assert_eq!(ann.fails(Method::POST, &path, big).await.0, 400);
    let odd = json!({ "id": Uuid::new_v4(), "data": [{ "op": "set", "key": "n", "value": "\0" }] });
    assert_eq!(ann.fails(Method::POST, &path, odd).await.0, 400);
    assert_eq!(open(&ann, sent.id).await.revision, 0, "nothing of that was kept");

    let refuse = |chat: ChatId, widget: Value| {
        let ann = &ann;
        async move { ann.fails(Method::POST, &format!("/chats/{chat}/widgets"), widget).await.0 }
    };
    assert_eq!(refuse(chat, json!({ "source": "  " })).await, 400);
    assert_eq!(refuse(chat, json!({ "source": "x".repeat(129 * 1024) })).await, 400);
    assert_eq!(refuse(chat, json!({ "source": PAGE, "reply_to": Uuid::new_v4() })).await, 404);
    assert_eq!(refuse(ann.chat_of(ChatKind::Assistant).await.id, json!({ "source": PAGE })).await, 400);
    let tall = send(&ann, chat, json!({ "height": 9_000 })).await;
    assert_eq!(tall.card.unwrap().page(), Some(HEIGHT_MAX));
}

#[tokio::test]
async fn readers_of_a_channel_can_press_too() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let channel = ann.community("channel", "News", &[&lan]).await;
    let sent = send(&ann, channel, json!({})).await;
    assert_eq!(
        lan.fails(Method::POST, &format!("/chats/{channel}/widgets"), json!({ "source": PAGE })).await.0,
        403
    );
    change(&lan, sent.id, json!({ "mine": [{ "op": "set", "key": "choice", "value": "pizza" }] })).await;
    assert_eq!(open(&ann, sent.id).await.parts[0].data["choice"], "pizza");
}

#[tokio::test]
async fn widgets_can_answer_travel_and_disappear() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let question = lan.say(chat, "Pizza or sushi?").await;
    let sent = send(&ann, chat, json!({ "reply_to": question.id, "data": { "spins": 3 } })).await;
    assert_eq!(sent.reply_to.unwrap().id, question.id);
    change(&lan, sent.id, json!({ "mine": [{ "op": "set", "key": "choice", "value": 1 }] })).await;

    let saved = lan.chat_of(ChatKind::Saved).await.id;
    lan.ok(Method::POST, &format!("/messages/{}/forward", sent.id), json!({ "to": [saved] })).await;
    let copy = lan.messages(saved).await.pop().unwrap();
    assert_eq!((copy.forwarded_from.as_deref(), copy.card.unwrap().page()), (Some("Ann Lee"), Some(180)));
    let fresh = open(&lan, copy.id).await;
    assert_eq!((fresh.source.as_str(), fresh.data.is_empty(), fresh.parts.is_empty()), (PAGE, true, true));

    ann.ok(Method::DELETE, &format!("/messages/{}", sent.id), json!({})).await;
    assert_eq!(ann.fails(Method::GET, &format!("/messages/{}/widget", sent.id), json!({})).await.0, 404);
    assert_eq!(open(&lan, copy.id).await.source, PAGE, "the copy lives on");
}

#[tokio::test]
async fn the_frame_is_sealed() {
    let server = Server::start().await;
    let response = reqwest::get(format!("{}/frame", server.url)).await.unwrap();
    let header = |name: &str| response.headers()[name].to_str().unwrap().to_owned();
    let policy = header(header::CONTENT_SECURITY_POLICY.as_str());
    for rule in ["sandbox allow-scripts", "default-src 'none'", "form-action 'none'", "frame-ancestors 'self'"] {
        assert!(policy.contains(rule), "{policy}");
    }
    for rule in ["allow-same-origin", "allow-top-navigation", "allow-popups", "connect-src", "http"] {
        assert!(!policy.contains(rule), "{policy}");
    }
    assert!(response.text().await.unwrap().contains("window.hubbub"));

    // The app itself still runs only its own code and cannot be framed by anyone.
    let app = reqwest::get(format!("{}/api/me", server.url)).await.unwrap();
    let policy = app.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(policy.contains("frame-src 'self'") && policy.contains("frame-ancestors 'none'"), "{policy}");
    let scripts = policy.split(';').find(|rule| rule.trim().starts_with("script-src")).unwrap();
    assert!(!scripts.contains("unsafe-inline"), "{policy}");
}
