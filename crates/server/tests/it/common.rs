//! Starts a real Hubbub server with a PostgreSQL database of its own for every test.
//!
//! Needs `TEST_DATABASE_URL`, a PostgreSQL where databases can be created
//! (`cargo xtask test` takes care of that).

use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use hubbub_protocol::{
    ApiErrorBody, ChatId, MessageId, Uuid,
    chat::{Chat, ChatKind, Message, MessagePage, SendMessage},
    event::{ChatEvent, ClientFrame, ServerFrame},
    limits,
    user::Me,
};
use hubbub_server::config::{CallsConfig, Config};
use reqwest::{Method, Response, StatusCode};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{AssertSqlSafe, Connection, PgConnection};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message as Ws, client::IntoClientRequest},
};

pub const PASSWORD: &str = "mat-khau-dai-123";
/// How long to wait for what has to come. Long, because many tests keep the machine busy at the same time.
pub const PATIENCE: Duration = Duration::from_secs(30);
/// How soon closed browsers hear about a message that nobody has read.
pub const PUSH_AFTER: Duration = Duration::from_secs(1);

fn admin_url() -> String {
    std::env::var("TEST_DATABASE_URL").unwrap_or_else(|_| "postgres://hubbub@127.0.0.1:54329/postgres".into())
}

/// A temporary database that is dropped when the test ends.
pub struct Database {
    name: String,
    pub url: String,
}

impl Database {
    pub async fn create() -> Self {
        let name = format!("hubbub_test_{}", Uuid::now_v7().simple());
        let admin = admin_url();
        let mut conn = PgConnection::connect(&admin)
            .await
            .unwrap_or_else(|e| panic!("cannot connect to PostgreSQL for testing ({admin}): {e}"));
        sqlx::query(AssertSqlSafe(format!("create database {name}"))).execute(&mut conn).await.unwrap();
        let mut url = url::Url::parse(&admin).unwrap();
        url.set_path(&name);
        Self { name, url: url.into() }
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        let name = self.name.clone();
        let _ = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
                if let Ok(mut conn) = PgConnection::connect(&admin_url()).await {
                    let sql = format!("drop database if exists {name} with (force)");
                    let _ = sqlx::query(AssertSqlSafe(sql)).execute(&mut conn).await;
                }
            });
        })
        .join();
    }
}

pub struct Server {
    pub url: String,
    _data: tempfile::TempDir,
    task: JoinHandle<()>,
    stop: Option<oneshot::Sender<()>>,
    database: Option<Database>,
}

impl Server {
    pub async fn start() -> Self {
        Self::with(|_| {}).await
    }

    pub async fn with(change: impl FnOnce(&mut Config)) -> Self {
        let database = Database::create().await;
        let mut server = Self::on(&database.url, change).await;
        server.database = Some(database);
        server
    }

    /// Another server on the same database.
    pub async fn on(database_url: &str, change: impl FnOnce(&mut Config)) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let data = tempfile::tempdir().unwrap();
        let mut config = Config {
            database_url: database_url.to_owned(),
            listen: address,
            public_url: format!("http://{address}").parse().unwrap(),
            data_dir: data.path().to_owned(),
            master_key: Some([7; 32]),
            signup_open: true,
            trust_proxy: false,
            google: None,
            s3: None,
            max_file: limits::FILE_MAX_BYTES,
            calls: CallsConfig { through_server: true, ..CallsConfig::default() },
            allow_private_network: true,
            anthropic_base_url: None,
            push_after: PUSH_AFTER,
            unlimited: true,
        };
        change(&mut config);
        let (stop, stopped) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let shutdown = async {
                let _ = stopped.await;
            };
            hubbub_server::serve(config, listener, shutdown).await.expect("the server stopped with an error");
        });
        let server =
            Self { url: format!("http://{address}"), _data: data, task, stop: Some(stop), database: None };
        let started = Instant::now();
        while started.elapsed() < PATIENCE {
            if reqwest::get(format!("{}/readyz", server.url)).await.is_ok_and(|r| r.status().is_success()) {
                return server;
            }
            assert!(!server.task.is_finished(), "the server did not start");
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        panic!("the server takes too long to start");
    }

    pub fn database_url(&self) -> &str {
        &self.database.as_ref().unwrap().url
    }

    /// Signs up a new person.
    pub async fn user(&self, username: &str) -> User {
        let body = json!({ "username": username, "display_name": name_for(username), "password": PASSWORD });
        self.enter("/auth/register", &body).await
    }

    pub async fn login(&self, username: &str) -> User {
        self.enter("/auth/login", &json!({ "username": username, "password": PASSWORD })).await
    }

    async fn enter(&self, path: &str, body: &Value) -> User {
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        let response = http.post(format!("{}/api{path}", self.url)).json(body).send().await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{}", response.text().await.unwrap());
        let cookie = response.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_owned();
        let me: Me = response.json().await.unwrap();
        User { http, base: self.url.clone(), cookie, me, language: "en" }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        self.task.abort();
    }
}

fn name_for(username: &str) -> String {
    match username {
        "ann_1" => "Ann Lee".into(),
        "lan" => "Nguyễn Lan".into(),
        "minh" => "Trần Minh".into(),
        other => format!("Friend {other}"),
    }
}

/// Someone who is signed in and calls the API like a browser.
#[derive(Clone)]
pub struct User {
    http: reqwest::Client,
    pub base: String,
    pub cookie: String,
    pub me: Me,
    /// Goes out as `Accept-Language`.
    language: &'static str,
}

impl User {
    pub fn id(&self) -> Uuid {
        self.me.user.id
    }

    /// The same person, through another server.
    pub fn through(&self, server: &Server) -> Self {
        Self { base: server.url.clone(), ..self.clone() }
    }

    pub fn speaking(&self, language: &'static str) -> Self {
        Self { language, ..self.clone() }
    }

    pub fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(method, format!("{}/api{path}", self.base))
            .header("cookie", &self.cookie)
            .header("origin", &self.base)
            .header("accept-language", self.language)
    }

    pub async fn send<T: DeserializeOwned>(&self, method: Method, path: &str, body: impl Serialize) -> T {
        let response = self.request(method, path).json(&body).send().await.unwrap();
        read(path, response).await
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> T {
        read(path, self.request(Method::GET, path).send().await.unwrap()).await
    }

    pub async fn post<T: DeserializeOwned>(&self, path: &str, body: impl Serialize) -> T {
        self.send(Method::POST, path, body).await
    }

    /// Calls and only cares that it worked.
    pub async fn ok(&self, method: Method, path: &str, body: impl Serialize) {
        let response = self.request(method.clone(), path).json(&body).send().await.unwrap();
        let status = response.status();
        assert!(status.is_success(), "{method} {path} → {status}: {}", response.text().await.unwrap());
    }

    /// Calls and expects to be refused.
    pub async fn fails(&self, method: Method, path: &str, body: impl Serialize) -> (u16, ApiErrorBody) {
        let response = self.request(method.clone(), path).json(&body).send().await.unwrap();
        let status = response.status();
        assert!(!status.is_success(), "{method} {path} should have been refused");
        (status.as_u16(), response.json().await.unwrap())
    }

    pub async fn chats(&self) -> Vec<Chat> {
        self.get("/chats?spaces=true").await
    }

    pub async fn chat(&self, id: ChatId) -> Chat {
        self.get(&format!("/chats/{id}")).await
    }

    pub async fn chat_of(&self, kind: ChatKind) -> Chat {
        self.chats().await.into_iter().find(|c| c.kind == kind).unwrap()
    }

    pub async fn direct(&self, other: &User) -> ChatId {
        self.post::<Chat>(&format!("/chats/direct/{}", other.id()), json!({})).await.id
    }

    pub async fn group(&self, title: &str, members: &[&User]) -> ChatId {
        self.community("group", title, members).await
    }

    pub async fn community(&self, kind: &str, title: &str, members: &[&User]) -> ChatId {
        let members: Vec<Uuid> = members.iter().map(|m| m.id()).collect();
        self.post::<Chat>("/chats", json!({ "kind": kind, "title": title, "members": members })).await.id
    }

    pub async fn say(&self, chat: ChatId, text: &str) -> Message {
        self.say_with(chat, SendMessage { body: text.into(), ..Default::default() }).await
    }

    pub async fn say_with(&self, chat: ChatId, message: SendMessage) -> Message {
        let message = SendMessage { client_id: Uuid::new_v4(), ..message };
        self.post(&format!("/chats/{chat}/messages"), message).await
    }

    pub async fn messages(&self, chat: ChatId) -> Vec<Message> {
        self.get::<MessagePage>(&format!("/chats/{chat}/messages")).await.messages
    }

    pub async fn message(&self, chat: ChatId, id: MessageId) -> Message {
        self.messages(chat).await.into_iter().find(|m| m.id == id).unwrap()
    }

    pub async fn connect(&self) -> Socket {
        let mut request = format!("{}/ws", self.base.replace("http", "ws")).into_client_request().unwrap();
        request.headers_mut().insert("cookie", self.cookie.parse().unwrap());
        request.headers_mut().insert("origin", self.base.parse().unwrap());
        let (stream, _) = connect_async(request).await.unwrap();
        let mut socket = Socket { stream, seen: Vec::new() };
        socket.wait("the greeting", |f| matches!(f, ServerFrame::Ready { .. })).await;
        socket
    }
}

async fn read<T: DeserializeOwned>(path: &str, response: Response) -> T {
    let status = response.status();
    let text = response.text().await.unwrap();
    assert!(status.is_success(), "{path} → {status}: {text}");
    let text = if text.is_empty() { "null" } else { &text };
    serde_json::from_str(text).unwrap_or_else(|e| panic!("{path}: {e}\n{text}"))
}

pub struct Socket {
    stream: WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>,
    /// Every frame so far, for readable errors.
    pub seen: Vec<ServerFrame>,
}

impl Socket {
    pub async fn send(&mut self, frame: &ClientFrame) {
        self.stream.send(Ws::text(serde_json::to_string(frame).unwrap())).await.unwrap();
    }

    /// The next frame, or `None` when the connection closed or nothing came within `limit`.
    pub async fn next(&mut self, limit: Duration) -> Option<ServerFrame> {
        let deadline = Instant::now() + limit;
        loop {
            let left = deadline.checked_duration_since(Instant::now())?;
            match tokio::time::timeout(left, self.stream.next()).await.ok()?? {
                Ok(Ws::Text(text)) => {
                    let frame: ServerFrame = serde_json::from_str(&text).unwrap();
                    self.seen.push(frame.clone());
                    return Some(frame);
                }
                Ok(Ws::Close(_)) | Err(_) => return None,
                Ok(_) => {}
            }
        }
    }

    pub async fn wait(&mut self, what: &str, matches: impl Fn(&ServerFrame) -> bool) -> ServerFrame {
        while let Some(frame) = self.next(PATIENCE).await {
            if matches(&frame) {
                return frame;
            }
        }
        panic!("{what} never came. Received: {:#?}", self.seen);
    }

    pub async fn wait_event(&mut self, what: &str, matches: impl Fn(&ChatEvent) -> bool) -> ChatEvent {
        let frame = self.wait(what, |f| matches!(f, ServerFrame::Event { data, .. } if matches(data))).await;
        let ServerFrame::Event { data, .. } = frame else { unreachable!() };
        *data
    }

    pub async fn wait_message(&mut self, body: &str) -> Message {
        let event = self
            .wait_event(body, |e| matches!(e, ChatEvent::MessageNew { message, .. } if message.body == body))
            .await;
        let ChatEvent::MessageNew { message, .. } = event else { unreachable!() };
        *message
    }

    /// Makes sure that no such frame comes for a while.
    pub async fn never(&mut self, what: &str, matches: impl Fn(&ServerFrame) -> bool) {
        while let Some(frame) = self.next(Duration::from_millis(400)).await {
            assert!(!matches(&frame), "{what} should not have come: {frame:?}");
        }
    }

    pub async fn closed(&mut self) -> bool {
        loop {
            match tokio::time::timeout(PATIENCE, self.stream.next()).await {
                Ok(None | Some(Err(_) | Ok(Ws::Close(_)))) => return true,
                Ok(Some(Ok(_))) => {}
                Err(_) => return false,
            }
        }
    }
}
