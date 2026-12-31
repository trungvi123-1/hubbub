//! Secret chats, as the server sees them. What is inside the messages is tested in the app.

use hubbub_protocol::{
    Uuid,
    event::ServerFrame,
    file::{FileInfo, FileKind, StartUpload, UploadTicket},
    secret::{Arrived, Offer, Reply, SecretChat, SecretId, SendSealed, StartSecret},
};
use reqwest::Method;
use serde_json::json;

use crate::common::{Server, User};

async fn start(from: &User, to: &User) -> SecretId {
    let offer = Offer { identity: "ann's key".into(), once: "for this chat".into() };
    from.post("/secret", StartSecret { with: to.id(), offer }).await
}

fn reply() -> Reply {
    Reply { identity: "lan's key".into(), hello: "sealed hello".into() }
}

async fn list(user: &User) -> Vec<SecretChat> {
    user.get("/secret").await
}

#[tokio::test]
async fn two_devices_find_each_other() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let phone = server.login("lan").await;
    let offer = Offer { identity: "a".into(), once: "b".into() };
    let request = StartSecret { with: lan.id(), offer };
    assert_eq!(ann.fails(Method::POST, "/secret", &request).await.0, 404, "not with strangers");
    ann.direct(&lan).await;
    let mut at_lan = lan.connect().await;
    let mut at_ann = ann.connect().await;

    let id = start(&ann, &lan).await;
    at_lan.wait("the invitation", |f| *f == ServerFrame::SecretChanged).await;
    for device in [&lan, &phone] {
        let [chat] = list(device).await.try_into().unwrap();
        assert_eq!((chat.id, chat.mine, chat.peer.name.as_str()), (id, false, "Ann Lee"));
        assert!(chat.reply.is_none() && chat.offer.identity == "ann's key");
    }
    assert!(list(&minh).await.is_empty());
    let accept = format!("/secret/{id}/accept");
    assert_eq!(minh.fails(Method::POST, &accept, reply()).await.0, 404);
    let message = |text: &str| SendSealed { id: Uuid::new_v4(), text: text.into(), quiet: false };
    let messages = format!("/secret/{id}/messages");
    assert_eq!(ann.fails(Method::POST, &messages, message("too early")).await.0, 404);

    // The first device that opens it gets the chat, and the other one does not see it any more.
    phone.ok(Method::POST, &accept, reply()).await;
    assert_eq!(lan.fails(Method::POST, &accept, reply()).await.0, 404);
    assert!(list(&lan).await.is_empty());
    at_ann.wait("the answer", |f| *f == ServerFrame::SecretChanged).await;
    assert_eq!(list(&ann).await[0].reply, Some(reply()));
    assert_eq!(lan.fails(Method::POST, &messages, message("not from here")).await.0, 404);

    // Messages wait for one device only, in the right order, and are forgotten once they have arrived.
    let first = message("one");
    for _ in 0..2 {
        ann.ok(Method::POST, &messages, &first).await;
    }
    ann.ok(Method::POST, &messages, message("two")).await;
    let waiting = list(&phone).await.remove(0).waiting;
    assert_eq!(waiting.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["one", "two"]);
    assert!(list(&ann).await[0].waiting.is_empty());
    let ids = Arrived { ids: waiting.iter().map(|m| m.id).collect() };
    ann.ok(Method::POST, "/secret/arrived", &ids).await;
    assert_eq!(list(&phone).await[0].waiting.len(), 2, "nobody else can throw them away");
    phone.ok(Method::POST, "/secret/arrived", &ids).await;
    assert!(list(&phone).await[0].waiting.is_empty());
    let long = message(&"x".repeat(70_000));
    assert_eq!(ann.fails(Method::POST, &messages, long).await.0, 400);

    // Signing out takes the keys away, so it is over for both.
    phone.ok(Method::POST, "/auth/logout", json!({})).await;
    at_ann.wait("the end", |f| *f == ServerFrame::SecretChanged).await;
    assert!(list(&ann).await.is_empty());
    assert_eq!(ann.fails(Method::POST, &messages, message("hello?")).await.0, 404);
}

#[tokio::test]
async fn invitations_can_be_turned_down_and_taken_back() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    ann.direct(&lan).await;
    let id = start(&ann, &lan).await;
    lan.ok(Method::DELETE, &format!("/secret/{id}"), json!({})).await;
    assert!(list(&ann).await.is_empty());
    let id = start(&ann, &lan).await;
    ann.ok(Method::DELETE, &format!("/secret/{id}"), json!({})).await;
    assert_eq!(lan.fails(Method::POST, &format!("/secret/{id}/accept"), reply()).await.0, 404);
}

#[tokio::test]
async fn sealed_files_are_for_the_two_of_them() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    ann.direct(&lan).await;
    let id = start(&ann, &lan).await;
    lan.ok(Method::POST, &format!("/secret/{id}/accept"), reply()).await;
    let request = |kind| StartUpload {
        kind,
        name: "sealed".into(),
        mime: "application/octet-stream".into(),
        size: 6,
        voice: None,
        secret: Some(id),
    };
    assert_eq!(minh.fails(Method::POST, "/files", request(FileKind::File)).await.0, 400);
    assert_eq!(
        ann.fails(Method::POST, "/files", request(FileKind::Photo)).await.0,
        400,
        "the server would look inside"
    );
    let ticket: UploadTicket = ann.post("/files", request(FileKind::File)).await;
    let path = ticket.url.strip_prefix("/api").unwrap();
    assert_eq!(ann.request(Method::PUT, path).body("sealed").send().await.unwrap().status(), 204);
    let file: FileInfo = ann.post(&format!("/files/{}/complete", ticket.file_id), json!({})).await;

    let path = format!("/files/{}", file.id);
    let got = lan.request(Method::GET, &path).send().await.unwrap().bytes().await.unwrap();
    assert_eq!(&got[..], b"sealed");
    assert_eq!(minh.fails(Method::GET, &path, json!({})).await.0, 404);
    ann.ok(Method::DELETE, &path, json!({})).await;
    assert_eq!(lan.fails(Method::GET, &path, json!({})).await.0, 404, "gone when the sender says so");
}
