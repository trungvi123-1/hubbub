//! Calls: ringing, answering, leaving. The devices themselves are pretended.

use std::time::Duration;

use hubbub_protocol::{
    ChatId, Uuid,
    call::{Call, IceServer, JoinCall, JoinedCall, LeaveCall, SEATS_MAX, SeatId, SendSignal, Sending, Signal},
    chat::{ChatKind, Message, SystemNote},
    event::{ClientFrame, ServerFrame},
};
use reqwest::Method;
use serde_json::json;
use sqlx::{Connection, PgConnection};

use crate::common::{Server, Socket, User};

const TALKING: Sending = Sending { sound: true, camera: false, screen: false };

async fn join(user: &User, chat: ChatId) -> (SeatId, JoinedCall) {
    let seat = Uuid::new_v4();
    let joined = user.post(&format!("/chats/{chat}/call"), JoinCall { seat, video: false, on: TALKING }).await;
    (seat, joined)
}

async fn leave(user: &User, call: &Call, seat: SeatId) {
    user.ok(Method::POST, &format!("/calls/{}/leave", call.id), LeaveCall { seat }).await;
}

/// Waits until the call in the chat looks like this.
async fn call_with(socket: &mut Socket, seats: usize) -> Call {
    let frame = socket
        .wait("a call", |f| matches!(f, ServerFrame::Call { call: Some(call), .. } if call.seats.len() == seats))
        .await;
    match frame {
        ServerFrame::Call { call: Some(call), .. } => *call,
        _ => unreachable!(),
    }
}

async fn call_over(socket: &mut Socket) {
    socket.wait("the end of the call", |f| matches!(f, ServerFrame::Call { call: None, .. })).await;
}

async fn last(user: &User, chat: ChatId) -> Message {
    user.messages(chat).await.pop().unwrap()
}

#[tokio::test]
async fn two_people_call_each_other() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let (mut at_ann, mut at_lan) = (ann.connect().await, lan.connect().await);

    let (caller, started) = join(&ann, chat).await;
    assert_eq!((started.call.answered_at, started.call.seats.len()), (None, 1));
    assert_eq!(started.call.started_by, ann.id());
    let ringing = call_with(&mut at_lan, 1).await;
    assert_eq!(ringing, started.call);
    assert_eq!(lan.get::<Vec<Call>>("/calls").await, [ringing], "for somebody who opens the app now");

    // The newcomer hears who is there and makes the first step.
    let (callee, joined) = join(&lan, chat).await;
    assert!(joined.call.answered_at.is_some());
    assert_eq!(joined.call.seats.iter().map(|s| s.id).collect::<Vec<_>>(), [caller, callee]);
    call_with(&mut at_ann, 2).await;
    let path = format!("/calls/{}/signal", joined.call.id);
    // Longer than a note of the database can be.
    let offer = Signal::Offer { sdp: "v=0 ".repeat(4_000) };
    let signal = |from, to| SendSignal { from, to, signal: offer.clone() };
    lan.ok(Method::POST, &path, signal(callee, caller)).await;
    let heard = at_ann.wait("an offer", |f| matches!(f, ServerFrame::Signal { .. })).await;
    assert_eq!(
        heard,
        ServerFrame::Signal { call: joined.call.id, from: callee, to: caller, signal: offer.clone() }
    );
    assert_eq!(
        lan.fails(Method::POST, &path, signal(caller, callee)).await.0,
        404,
        "not from somebody else's seat"
    );
    assert_eq!(lan.fails(Method::POST, &path, signal(callee, Uuid::new_v4())).await.0, 404);

    let on = Sending { sound: false, camera: true, screen: false };
    lan.ok(Method::PATCH, &format!("/calls/{}/seats/{callee}", joined.call.id), on).await;
    at_ann
        .wait("the camera", |f| matches!(f, ServerFrame::Call { call: Some(c), .. } if c.seats[1].on == on))
        .await;

    // One of two leaves, and it is over for both.
    leave(&ann, &joined.call, caller).await;
    call_over(&mut at_lan).await;
    let note = last(&lan, chat).await;
    assert!(matches!(note.system, Some(SystemNote::Call { video: false, millis: Some(0..5_000) })), "{note:?}");
    assert_eq!((note.sender.as_ref().unwrap().id, note.preview().as_str()), (ann.id(), "Call, 0:00"));
    assert_eq!(lan.chat(chat).await.unread, 0, "they were there");
    assert!(lan.get::<Vec<Call>>("/calls").await.is_empty());

    // The note is not a text to work with.
    let path = format!("/messages/{}", note.id);
    assert_eq!(ann.fails(Method::PATCH, &path, json!({ "body": "x" })).await.0, 403);
    assert_eq!(ann.fails(Method::POST, &format!("{path}/forward"), json!({ "to": [chat] })).await.0, 400);
    let reply = json!({ "client_id": Uuid::new_v4(), "body": "Good to hear you", "reply_to": note.id });
    let reply: Message = lan.post(&format!("/chats/{chat}/messages"), reply).await;
    assert_eq!(reply.reply_to.unwrap().words(), "Call");
    ann.ok(Method::DELETE, &path, json!({})).await;
}

#[tokio::test]
async fn nobody_answers() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let chat = ann.direct(&lan).await;
    let mut at_ann = ann.connect().await;

    // Said no.
    let (_, started) = join(&ann, chat).await;
    let decline = format!("/calls/{}/decline", started.call.id);
    minh.ok(Method::POST, &decline, json!({})).await;
    ann.ok(Method::POST, &decline, json!({})).await;
    assert_eq!(lan.get::<Vec<Call>>("/calls").await.len(), 1, "only the other one can say no");
    lan.ok(Method::POST, &decline, json!({})).await;
    call_over(&mut at_ann).await;
    assert_eq!(last(&lan, chat).await.preview(), "Missed call");
    assert_eq!(lan.chat(chat).await.unread, 1);

    // Gave up.
    let (seat, started) = join(&ann, chat).await;
    leave(&ann, &started.call, seat).await;
    leave(&ann, &started.call, seat).await;
    call_over(&mut at_ann).await;
    assert_eq!(lan.chat(chat).await.unread, 2, "one note for every call");

    // Outsiders cannot tell that there is a call.
    let path = format!("/chats/{chat}/call");
    let request = JoinCall { seat: Uuid::new_v4(), video: false, on: TALKING };
    assert_eq!(minh.fails(Method::POST, &path, &request).await.0, 404);
    let own = ann.chat_of(ChatKind::Saved).await.id;
    assert_eq!(
        ann.fails(Method::POST, &format!("/chats/{own}/call"), &request).await.0,
        400,
        "nobody there to call"
    );
    let channel = ann.community("channel", "News", &[&lan]).await;
    assert_eq!(ann.fails(Method::POST, &format!("/chats/{channel}/call"), &request).await.0, 400);
}

#[tokio::test]
async fn groups_talk_as_long_as_somebody_is_there() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Lake", &[&lan, &minh]).await;
    let mut at_minh = minh.connect().await;

    let (first, started) = join(&ann, group).await;
    lan.ok(Method::POST, &format!("/calls/{}/decline", started.call.id), json!({})).await;
    let (second, _) = join(&lan, group).await;
    leave(&ann, &started.call, first).await;
    call_with(&mut at_minh, 2).await;
    assert_eq!(call_with(&mut at_minh, 1).await.seats[0].user.name, "Nguyễn Lan");

    // Full. Whoever has a seat already can still come back to it.
    for _ in 1..SEATS_MAX {
        join(&ann, group).await;
    }
    let path = format!("/chats/{group}/call");
    let request = |seat| JoinCall { seat, video: false, on: TALKING };
    let (_, error) = minh.fails(Method::POST, &path, request(Uuid::new_v4())).await;
    assert!(error.message.contains("full"), "{}", error.message);
    let back: JoinedCall = lan.post(&path, request(second)).await;
    assert_eq!(back.call.seats.len(), SEATS_MAX);
    assert_eq!(minh.fails(Method::POST, &path, request(second)).await.0, 400, "a seat belongs to one person");

    call_with(&mut at_minh, SEATS_MAX).await;

    // Whoever is removed from the group is not in its call either.
    ann.ok(Method::DELETE, &format!("/chats/{group}/members/{}", lan.id()), json!({})).await;
    let left = call_with(&mut at_minh, SEATS_MAX - 1).await;
    assert!(left.seats.iter().all(|s| s.user.id == ann.id()));
    for seat in &left.seats {
        leave(&ann, &left, seat.id).await;
    }
    call_over(&mut at_minh).await;
    assert!(matches!(last(&minh, group).await.system, Some(SystemNote::Call { millis: Some(_), .. })));
}

#[tokio::test]
async fn devices_that_vanish_leave_their_seat() {
    let server = Server::with(|c| {
        c.calls.stun = vec!["stun:stun.example.com".into()];
        c.calls.turn = vec!["turn:turn.example.com".into()];
        c.calls.turn_secret = "secret".into();
    })
    .await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let group = ann.group("Lake", &[&lan]).await;
    let (mut at_ann, mut at_lan) = (ann.connect().await, lan.connect().await);
    let (here, joined) = join(&ann, group).await;
    let (_gone, _) = join(&lan, group).await;

    let [stun, relay] = joined.ice.as_slice() else { panic!("{:?}", joined.ice) };
    assert_eq!(*stun, IceServer { urls: vec!["stun:stun.example.com".into()], username: None, credential: None });
    assert!(relay.username.as_ref().unwrap().ends_with(&here.to_string()) && relay.credential.is_some());

    // As if both had been silent for a minute, and then one of them says something.
    let mut db = PgConnection::connect(server.database_url()).await.unwrap();
    sqlx::query("update call_seats set seen_at = now() - interval '1 minute'").execute(&mut db).await.unwrap();
    at_ann.send(&ClientFrame::InCall { seat: here }).await;
    call_with(&mut at_lan, 2).await;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let calls: Vec<Call> = lan.get("/calls").await;
        if let [seat] = calls[0].seats.as_slice() {
            return assert_eq!(seat.id, here);
        }
    }
    panic!("the seat of the silent device is still there");
}
