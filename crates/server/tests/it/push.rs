//! Notifications while Hubbub is closed, with a push service of our own.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use aws_lc_rs::{
    aead::{AES_128_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    agreement::{self, ECDH_P256, PrivateKey, UnparsedPublicKey},
    error::Unspecified,
    hkdf::{HKDF_SHA256, KeyType, Salt},
};
use axum::{
    Router,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    routing::post,
};
use base64::prelude::*;
use hubbub_protocol::{
    Uuid,
    call::{JoinCall, JoinedCall, LeaveCall, Sending},
    chat::{Chat, ChatKind, Later, SendLater, SendMessage},
    push::{PushKey, PushNote, Subscribe, SubscribeKeys},
    secret::{Offer, Reply, SecretId, SendSealed, StartSecret},
};
use reqwest::Method;
use serde_json::json;
use sqlx::{Connection, PgConnection};
use tokio::net::TcpListener;

use crate::common::{PATIENCE, PUSH_AFTER, Server, User};

/// Long enough to be sure that nothing comes.
const NEVER: Duration = PUSH_AFTER.saturating_mul(2);

type Notes = Arc<Mutex<Vec<(String, HeaderMap, Vec<u8>)>>>;

/// Takes notes like the services of the browser makers. Browsers whose name begins with `gone` do not exist any more.
struct Service {
    url: String,
    notes: Notes,
}

impl Service {
    async fn start() -> Self {
        async fn take(
            State(notes): State<Notes>,
            Path(browser): Path<String>,
            headers: HeaderMap,
            body: Bytes,
        ) -> StatusCode {
            let gone = browser.starts_with("gone");
            notes.lock().unwrap().push((browser, headers, body.to_vec()));
            if gone { StatusCode::GONE } else { StatusCode::CREATED }
        }
        let notes = Notes::default();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new().route("/{browser}", post(take)).with_state(notes.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        Self { url, notes }
    }

    async fn browser(&self, user: &User, name: &str) -> Browser {
        let browser = Browser {
            name: name.to_owned(),
            private: PrivateKey::generate(&ECDH_P256).unwrap(),
            secret: [9; 16],
            notes: self.notes.clone(),
        };
        let key = browser.private.compute_public_key().unwrap();
        let encode = |bytes: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(bytes);
        let request = Subscribe {
            endpoint: format!("{}/{name}", self.url),
            keys: SubscribeKeys { p256dh: encode(key.as_ref()), auth: encode(&browser.secret) },
        };
        user.ok(Method::PUT, "/push", request).await;
        browser
    }
}

struct Browser {
    name: String,
    private: PrivateKey,
    secret: [u8; 16],
    notes: Notes,
}

impl Browser {
    fn take(&self) -> Option<(HeaderMap, Vec<u8>)> {
        let mut notes = self.notes.lock().unwrap();
        let at = notes.iter().position(|(name, ..)| *name == self.name)?;
        let (_, headers, body) = notes.remove(at);
        Some((headers, body))
    }

    async fn next(&self) -> PushNote {
        let started = std::time::Instant::now();
        loop {
            if let Some((_, body)) = self.take() {
                return serde_json::from_slice(&self.open(&body).expect("sealed for this browser")).unwrap();
            }
            assert!(started.elapsed() < PATIENCE, "no notification for {}", self.name);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn stays_quiet(&self, why: &str) {
        tokio::time::sleep(NEVER).await;
        assert!(self.take().is_none(), "{}: {why}", self.name);
    }

    /// What a browser does with a note, written from RFC 8291 and RFC 8188.
    fn open(&self, sealed: &[u8]) -> Result<Vec<u8>, Unspecified> {
        struct Length(usize);
        impl KeyType for Length {
            fn len(&self) -> usize {
                self.0
            }
        }
        let (salt, rest) = sealed.split_at(16);
        let (server, body) = rest[5..].split_at(usize::from(rest[4]));
        let public = self.private.compute_public_key()?;
        let mut secret = [0; 32];
        agreement::agree(&self.private, UnparsedPublicKey::new(&ECDH_P256, server), Unspecified, |shared| {
            let info = [b"WebPush: info\0".as_slice(), public.as_ref(), server];
            Salt::new(HKDF_SHA256, &self.secret).extract(shared).expand(&info, HKDF_SHA256)?.fill(&mut secret)
        })?;
        let seed = Salt::new(HKDF_SHA256, salt).extract(&secret);
        let (mut key, mut nonce) = ([0; 16], [0; 12]);
        seed.expand(&[b"Content-Encoding: aes128gcm\0"], Length(16))?.fill(&mut key)?;
        seed.expand(&[b"Content-Encoding: nonce\0"], Length(12))?.fill(&mut nonce)?;
        let mut body = body.to_vec();
        let plain = LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key)?).open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut body,
        )?;
        let end = plain.iter().rposition(|b| *b == 2).ok_or(Unspecified)?;
        Ok(plain[..end].to_vec())
    }
}

#[tokio::test]
async fn a_closed_browser_hears_about_messages() {
    let (server, service) = (Server::start().await, Service::start().await);
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let (phone, own) = (service.browser(&lan, "phone").await, service.browser(&ann, "own").await);

    let sent = ann.say(chat, "Are you **there**? Lunch at noon").await;
    let note = phone.next().await;
    assert_eq!((note.title.as_str(), note.body.as_str()), ("Ann Lee", "Are you there? Lunch at noon"));
    assert_eq!((note.tag, note.url), (chat.to_string(), format!("/c/{chat}?message={}", sent.seq)));
    own.stays_quiet("nobody is told about their own messages").await;

    // The service sees who sends it, and nothing of what it says.
    ann.say(chat, "Second").await;
    let started = std::time::Instant::now();
    let (headers, body) = loop {
        if let Some(note) = phone.take() {
            break note;
        }
        assert!(started.elapsed() < PATIENCE);
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(!String::from_utf8_lossy(&body).contains("Second"));
    let key: PushKey = lan.get("/push/key").await;
    let header = |name: &str| headers[name].to_str().unwrap().to_owned();
    assert!(header("authorization").starts_with("vapid t=") && header("authorization").ends_with(&key.key));
    assert_eq!((header("content-encoding").as_str(), header("urgency").as_str()), ("aes128gcm", "high"));

    // In their own language, whatever the sender speaks.
    let lan = lan.speaking("vi");
    let phone = service.browser(&lan, "phone").await;
    let group = ann.group("Lake", &[&lan]).await;
    ann.say(group, "Hello").await;
    assert_eq!(phone.next().await.title, "Ann Lee trong Lake");
}

#[tokio::test]
async fn only_what_matters_makes_a_sound() {
    let (server, service) = (Server::start().await, Service::start().await);
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let group = ann.group("Lake", &[&lan, &minh]).await;
    let (phone, other) = (service.browser(&lan, "lan").await, service.browser(&minh, "minh").await);

    // Read right away on another device.
    let sent = ann.say(group, "One").await;
    lan.ok(Method::POST, &format!("/chats/{group}/read"), json!({ "seq": sent.seq })).await;
    other.next().await;
    phone.stays_quiet("already read").await;

    lan.ok(Method::PATCH, &format!("/chats/{group}/me"), json!({ "muted": true })).await;
    ann.say(group, "Two").await;
    other.next().await;
    phone.stays_quiet("muted").await;
    ann.say(group, "Three for @lan").await;
    assert_eq!(phone.next().await.body, "Three for @lan");
    other.next().await;
    lan.ok(Method::PATCH, &format!("/chats/{group}/me"), json!({ "muted": false })).await;

    // Threads are for those who take part in them.
    let root = minh.say(group, "Who brings the tent?").await;
    phone.next().await;
    let reply = SendMessage {
        client_id: uuid::Uuid::new_v4(),
        body: "Me".into(),
        reply_to: None,
        thread_root: Some(root.id),
        files: Vec::new(),
    };
    ann.say_with(group, reply).await;
    let note = other.next().await;
    assert_eq!((note.body.as_str(), note.url), ("Me", format!("/c/{group}/thread/{}", root.id)));
    phone.stays_quiet("not in this thread").await;

    let gone = ann.say(group, "Oops").await;
    ann.ok(Method::DELETE, &format!("/messages/{}", gone.id), json!({})).await;
    phone.stays_quiet("deleted before anyone was told").await;
}

#[tokio::test]
async fn muting_a_space_mutes_its_channels() {
    let (server, service) = (Server::start().await, Service::start().await);
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let new = json!({ "kind": "space", "title": "Class of 2026", "members": [lan.id()], "channels": [
        { "kind": "group", "title": "general" }, { "kind": "group", "title": "homework" },
    ] });
    let space = ann.post::<Chat>("/chats", new).await.id;
    let inside: Vec<Chat> = ann.get(&format!("/chats?space={space}")).await;
    let channel = |title: &str| inside.iter().find(|c| c.title == title).unwrap().id;
    let phone = service.browser(&lan, "phone").await;

    ann.say(channel("general"), "Hello").await;
    let note = phone.next().await;
    assert_eq!((note.title.as_str(), note.body.as_str()), ("Ann Lee in general (Class of 2026)", "Hello"));

    lan.ok(Method::PATCH, &format!("/chats/{space}/me"), json!({ "muted": true })).await;
    ann.say(channel("homework"), "Number 4 is hard").await;
    phone.stays_quiet("the space is muted").await;
    ann.say(channel("homework"), "@lan any idea?").await;
    assert_eq!(phone.next().await.body, "@lan any idea?");
}

#[tokio::test]
async fn subscriptions_end_with_the_session() {
    let (server, service) = (Server::start().await, Service::start().await);
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;

    let old = service.browser(&lan, "gone").await;
    ann.say(chat, "One").await;
    old.next().await;
    ann.say(chat, "Two").await;
    old.stays_quiet("the service said that it is gone").await;

    let phone = service.browser(&lan, "phone").await;
    ann.say(chat, "Three").await;
    phone.next().await;
    lan.ok(Method::DELETE, "/push", json!({})).await;
    ann.say(chat, "Four").await;
    phone.stays_quiet("turned off").await;

    // Somebody else signs in on the same device.
    let shared = service.browser(&lan, "shared").await;
    let minh = server.user("minh").await;
    let shared_again = service.browser(&minh, "shared").await;
    ann.say(chat, "Five").await;
    shared.stays_quiet("this browser belongs to somebody else now").await;
    let phone = service.browser(&lan, "phone").await;
    lan.ok(Method::POST, "/auth/logout", json!({})).await;
    ann.say(chat, "Six").await;
    phone.stays_quiet("signed out").await;
    assert!(shared_again.take().is_none());

    let wrong = Subscribe {
        endpoint: format!("{}/x", service.url),
        keys: SubscribeKeys { p256dh: "AAAA".into(), auth: "AAAA".into() },
    };
    assert_eq!(ann.fails(Method::PUT, "/push", &wrong).await.0, 400);
    let strict = Server::with(|c| c.allow_private_network = false).await;
    let (_, error) = strict.user("ann_1").await.fails(Method::PUT, "/push", &wrong).await;
    assert!(error.message.contains("https://"), "never into our own network: {}", error.message);
}

/// The server does not know what is in there, so neither does the note.
#[tokio::test]
async fn secret_chats_only_say_that_there_is_something() {
    let server = Server::start().await;
    let service = Service::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let laptop = server.login("lan").await;
    let (phones, laptops) = (service.browser(&lan, "phone").await, service.browser(&laptop, "laptop").await);
    ann.direct(&lan).await;
    let offer = Offer { identity: "a".into(), once: "b".into() };
    let id: SecretId = ann.post("/secret", StartSecret { with: lan.id(), offer }).await;
    for browser in [&phones, &laptops] {
        let note = browser.next().await;
        assert_eq!((note.title.as_str(), note.body.as_str()), ("Ann Lee", "Invites you to a secret chat"));
        assert_eq!((note.url, note.tag), (format!("/s/{id}"), format!("secret-{id}")));
    }

    let reply = Reply { identity: "c".into(), hello: "d".into() };
    lan.ok(Method::POST, &format!("/secret/{id}/accept"), reply).await;
    let message = |quiet| SendSealed { id: Uuid::new_v4(), text: "sealed".into(), quiet };
    ann.ok(Method::POST, &format!("/secret/{id}/messages"), message(true)).await;
    phones.stays_quiet("it only says that something was read").await;
    ann.ok(Method::POST, &format!("/secret/{id}/messages"), message(false)).await;
    assert_eq!(phones.next().await.body, "Secret message");
    laptops.stays_quiet("the chat is on the other device").await;
}

#[tokio::test]
async fn a_call_rings_while_everything_is_closed() {
    let (server, service) = (Server::start().await, Service::start().await);
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    let phone = service.browser(&lan, "phone").await;
    let on = Sending { sound: true, camera: false, screen: false };
    let seat = Uuid::new_v4();
    let request = JoinCall { seat, video: false, on };
    let joined: JoinedCall = ann.post(&format!("/chats/{chat}/call"), request).await;
    let note = phone.next().await;
    assert_eq!((note.title.as_str(), note.body.as_str()), ("Ann Lee", "Incoming call"));
    assert_eq!((note.rings, note.tag, note.url), (Some(45), format!("call-{chat}"), format!("/c/{chat}")));

    ann.ok(Method::POST, &format!("/calls/{}/leave", joined.call.id), LeaveCall { seat }).await;
    let note = phone.next().await;
    assert_eq!((note.body.as_str(), note.rings), ("Missed call", None));
}

#[tokio::test]
async fn reminders_reach_a_closed_browser() {
    let (server, service) = (Server::start().await, Service::start().await);
    let ann = server.user("ann_1").await.speaking("vi");
    let phone = service.browser(&ann, "phone").await;
    let own = ann.chat_of(ChatKind::Saved).await.id;
    let at = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as i64;
    let message = SendMessage { client_id: Uuid::new_v4(), body: "Call the dentist".into(), ..Default::default() };
    let _: Later = ann.post(&format!("/chats/{own}/later"), SendLater { message, at }).await;
    let note = phone.next().await;
    assert_eq!((note.title.as_str(), note.body.as_str()), ("Nhắc nhở", "Call the dentist"));
    phone.stays_quiet("once is enough").await;
}

#[tokio::test]
async fn very_large_groups_only_ring_for_mentions() {
    let (server, service) = (Server::start().await, Service::start().await);
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let group = ann.group("Everybody", &[&lan]).await;
    let mut db = PgConnection::connect(server.database_url()).await.unwrap();
    sqlx::query("update chats set member_count = 5000 where id = $1").bind(group).execute(&mut db).await.unwrap();
    let phone = service.browser(&lan, "phone").await;
    ann.say(group, "One of very many messages").await;
    phone.stays_quiet("nobody could bear all of them").await;
    ann.say(group, "Can you help, @lan?").await;
    assert_eq!(phone.next().await.body, "Can you help, @lan?");
}
