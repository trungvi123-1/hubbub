use hubbub_protocol::{
    event::ServerFrame,
    user::{Me, SessionInfo},
};
use reqwest::{Client, Method};
use serde_json::{Value, json};

use crate::common::{PASSWORD, Server};

#[tokio::test]
async fn register_login_and_personal_chats() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    assert_eq!(ann.me.user.display_name, "Ann Lee");
    let titles: Vec<String> = ann.chats().await.into_iter().map(|c| c.title).collect();
    assert!(titles.contains(&"Saved messages".into()) && titles.contains(&"My assistant".into()), "{titles:?}");

    let again = server.login("ann_1").await;
    assert_eq!(again.id(), ann.id());
    assert_ne!(again.cookie, ann.cookie, "every sign-in is a session of its own");

    // Capitals and a leading @ still sign in.
    let response = Client::new()
        .post(format!("{}/api/auth/login", server.url))
        .json(&json!({ "username": " @ANN_1 ", "password": PASSWORD }))
        .send()
        .await
        .unwrap();
    assert!(response.status().is_success());
}

#[tokio::test]
async fn bad_input_is_explained() {
    let server = Server::start().await;
    server.user("lan").await;
    let register = |body: Value| {
        let url = format!("{}/api/auth/register", server.url);
        async move {
            let response = Client::new().post(url).json(&body).send().await.unwrap();
            (
                response.status().as_u16(),
                response.json::<Value>().await.unwrap()["code"].as_str().unwrap().to_owned(),
            )
        }
    };
    let ok = json!({ "username": "minh", "display_name": "Minh", "password": PASSWORD });
    let with = |key: &str, value: &str| {
        let mut body = ok.clone();
        body[key] = json!(value);
        body
    };
    assert_eq!(register(with("username", "lan")).await, (409, "username_taken".into()));
    assert_eq!(register(with("username", "admin")).await, (409, "username_taken".into()));
    assert_eq!(register(with("username", "accént")).await, (400, "invalid".into()));
    assert_eq!(register(with("password", "ngan")).await, (400, "invalid".into()));
    assert_eq!(register(with("display_name", "   ")).await, (400, "invalid".into()));
    assert_eq!(register(json!({ "username": "minh" })).await, (400, "invalid".into()));
}

#[tokio::test]
async fn wrong_password_and_unknown_user_look_the_same() {
    let server = Server::start().await;
    server.user("lan").await;
    let mut answers = Vec::new();
    for username in ["lan", "khong_co_ai"] {
        let response = Client::new()
            .post(format!("{}/api/auth/login", server.url))
            .json(&json!({ "username": username, "password": "sai-mat-khau" }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 401);
        answers.push(response.text().await.unwrap());
    }
    assert_eq!(answers[0], answers[1]);
}

#[tokio::test]
async fn password_guessing_is_throttled() {
    let server = Server::with(|c| c.unlimited = false).await;
    server.user("lan").await;
    let mut statuses = Vec::new();
    for _ in 0..14 {
        let response = Client::new()
            .post(format!("{}/api/auth/login", server.url))
            .json(&json!({ "username": "lan", "password": "doan-mo" }))
            .send()
            .await
            .unwrap();
        statuses.push(response.status().as_u16());
    }
    assert_eq!(statuses[..10], [401; 10]);
    assert_eq!(statuses[10..], [429; 4], "{statuses:?}");
}

#[tokio::test]
async fn cookie_is_locked_down() {
    let https = Server::with(|c| c.public_url = "https://chat.example.com".parse().unwrap()).await;
    let response = Client::new()
        .post(format!("{}/api/auth/register", https.url))
        .json(&json!({ "username": "lan", "display_name": "Lan", "password": PASSWORD }))
        .send()
        .await
        .unwrap();
    let cookie = response.headers()["set-cookie"].to_str().unwrap();
    for flag in ["HttpOnly", "SameSite=Strict", "Secure", "Path=/"] {
        assert!(cookie.contains(flag), "{cookie}");
    }
}

#[tokio::test]
async fn other_websites_cannot_act_as_the_user() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let send = |origin: Option<&'static str>| {
        let mut request = Client::new()
            .post(format!("{}/api/chats", server.url))
            .header("cookie", &ann.cookie)
            .json(&json!({ "kind": "group", "title": "x" }));
        if let Some(origin) = origin {
            request = request.header("origin", origin);
        }
        async move { request.send().await.unwrap().status().as_u16() }
    };
    assert_eq!(send(Some("https://evil.example")).await, 403);
    assert_eq!(send(Some("null")).await, 403);
    assert_eq!(send(None).await, 200, "native apps do not send Origin");

    let upgrade = Client::new()
        .get(format!("{}/ws", server.url))
        .header("cookie", &ann.cookie)
        .header("origin", "https://evil.example")
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
        .send()
        .await
        .unwrap();
    assert_eq!(upgrade.status(), 403, "other websites must not listen in through the WebSocket");
}

#[tokio::test]
async fn everything_needs_a_login() {
    let server = Server::start().await;
    for path in
        ["/me", "/chats", "/activity", "/plugins", "/ai/connections", "/search?q=a", "/users?q=a", "/sessions"]
    {
        let response = reqwest::get(format!("{}/api{path}", server.url)).await.unwrap();
        assert_eq!(response.status(), 401, "{path}");
    }
    assert_eq!(reqwest::get(format!("{}/api/nothing-here", server.url)).await.unwrap().status(), 404);
}

#[tokio::test]
async fn devices_can_be_signed_out_remotely() {
    let server = Server::start().await;
    let laptop = server.user("ann_1").await;
    let phone = server.login("ann_1").await;
    let mut on_phone = phone.connect().await;

    let sessions: Vec<SessionInfo> = laptop.get("/sessions").await;
    assert_eq!(sessions.len(), 2);
    let other = sessions.iter().find(|s| !s.current).unwrap();
    laptop.ok(Method::DELETE, &format!("/sessions/{}", other.id), json!({})).await;

    on_phone.wait("being signed out", |f| matches!(f, ServerFrame::SignedOut)).await;
    assert!(on_phone.closed().await);
    assert_eq!(phone.fails(Method::GET, "/me", json!({})).await.0, 401);
    assert_eq!(laptop.get::<Me>("/me").await.user.username, "ann_1");
}

#[tokio::test]
async fn one_person_cannot_sign_out_another() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let sessions: Vec<SessionInfo> = lan.get("/sessions").await;
    let path = format!("/sessions/{}", sessions[0].id);
    assert_eq!(ann.fails(Method::DELETE, &path, json!({})).await.0, 404);
    lan.get::<Me>("/me").await;
}

#[tokio::test]
async fn changing_the_password_signs_out_other_devices() {
    let server = Server::start().await;
    let laptop = server.user("ann_1").await;
    let phone = server.login("ann_1").await;
    let change = |current: &str| json!({ "current": current, "new": "new-password-456" });
    assert_eq!(laptop.fails(Method::POST, "/me/password", change("wrong")).await.0, 403);
    laptop.ok(Method::POST, "/me/password", change(PASSWORD)).await;

    assert_eq!(phone.fails(Method::GET, "/me", json!({})).await.0, 401);
    laptop.get::<Me>("/me").await;
    let old = json!({ "username": "ann_1", "password": PASSWORD });
    let response = Client::new().post(format!("{}/api/auth/login", server.url)).json(&old).send().await.unwrap();
    assert_eq!(response.status(), 401);
}

#[tokio::test]
async fn logout_ends_the_session() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    ann.ok(Method::POST, "/auth/logout", json!({})).await;
    assert_eq!(ann.fails(Method::GET, "/me", json!({})).await.0, 401);
}

#[tokio::test]
async fn signup_can_be_closed() {
    let server = Server::with(|c| c.signup_open = false).await;
    let response = Client::new()
        .post(format!("{}/api/auth/register", server.url))
        .json(&json!({ "username": "lan", "display_name": "Lan", "password": PASSWORD }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 403);
}

#[tokio::test]
async fn profile_changes_reach_people_i_talk_to() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let chat = ann.direct(&lan).await;
    ann.say(chat, "hello").await;
    let mut on_lan = lan.connect().await;

    let me: Me = ann.send(Method::PATCH, "/me", json!({ "display_name": " Ann  Smith ", "bio": "SE" })).await;
    assert_eq!((me.user.display_name.as_str(), me.user.bio.as_str()), ("Ann Smith", "SE"));
    on_lan.wait("the new name", |f| matches!(f, ServerFrame::ChatChanged { chat_id } if *chat_id == chat)).await;
    assert_eq!(lan.chat(chat).await.title, "Ann Smith");
}
