//! Signing in with Google, against a pretend one that checks what the real one checks.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use axum::{Form, Router, extract::State, routing::post};
use base64::prelude::*;
use hubbub_protocol::user::{Me, MyLogins, Newcomer, SignInOptions};
use hubbub_server::config::GoogleConfig;
use reqwest::{Method, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

use crate::common::{PASSWORD, Server, User};

#[derive(Clone)]
struct Pretend {
    url: String,
    /// What a code stands for: the challenge of the visit it belongs to, and who said yes.
    codes: Arc<Mutex<HashMap<String, (String, Value)>>>,
}

impl Pretend {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let google = Self { url: format!("http://{}", listener.local_addr().unwrap()), codes: Arc::default() };
        let app = Router::new().route("/token", post(token)).with_state(google.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        google
    }

    fn config(&self) -> Option<GoogleConfig> {
        Some(GoogleConfig {
            client_id: "us".into(),
            client_secret: "hush".into(),
            auth_url: format!("{}/auth", self.url).parse().unwrap(),
            token_url: format!("{}/token", self.url).parse().unwrap(),
            returns: Vec::new(),
        })
    }

    async fn server(&self) -> Server {
        Server::with(|c| c.google = self.config()).await
    }
}

async fn token(State(google): State<Pretend>, Form(form): Form<HashMap<String, String>>) -> (StatusCode, String) {
    let visit = google.codes.lock().unwrap().remove(&form["code"]);
    let proof = BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&form["code_verifier"]));
    let is = |name: &str, value: &str| form[name] == value;
    match visit {
        Some((challenge, claims))
            if proof == challenge
                && is("client_id", "us")
                && is("client_secret", "hush")
                && is("grant_type", "authorization_code")
                && form["redirect_uri"].ends_with("/api/auth/google/callback") =>
        {
            let content = BASE64_URL_SAFE_NO_PAD.encode(claims.to_string());
            (StatusCode::OK, json!({ "id_token": format!("e30.{content}.c2ln"), "expires_in": 3599 }).to_string())
        }
        _ => (StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant" }).to_string()),
    }
}

/// Keeps cookies like a browser, and tells where it is sent.
struct Browser {
    http: reqwest::Client,
    base: String,
    cookies: HashMap<String, String>,
}

struct Page {
    status: u16,
    location: String,
    body: String,
}

impl Page {
    fn read<T: serde::de::DeserializeOwned>(&self) -> T {
        assert_eq!(self.status, 200, "{}", self.body);
        serde_json::from_str(&self.body).unwrap()
    }

    fn code(&self) -> (u16, String) {
        let error: Value = serde_json::from_str(&self.body).unwrap();
        (self.status, error["code"].as_str().unwrap().to_owned())
    }
}

impl Browser {
    fn new(server: &Server) -> Self {
        let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        Self { http, base: server.url.clone(), cookies: HashMap::new() }
    }

    fn of(server: &Server, user: &User) -> Self {
        let mut browser = Self::new(server);
        let (name, value) = user.cookie.split_once('=').unwrap();
        browser.cookies.insert(name.into(), value.into());
        browser
    }

    async fn ask(&mut self, method: Method, path: &str, body: Value) -> Page {
        let cookies: Vec<String> = self.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
        let mut request = self.http.request(method.clone(), format!("{}{path}", self.base));
        if !cookies.is_empty() {
            request = request.header("cookie", cookies.join("; "));
        }
        if method != Method::GET {
            request = request.header("origin", &self.base).json(&body);
        }
        let response = request.send().await.unwrap();
        for cookie in response.headers().get_all("set-cookie") {
            let cookie = cookie.to_str().unwrap();
            assert!(cookie.contains("HttpOnly"), "{cookie}");
            let (name, value) = cookie.split(';').next().unwrap().split_once('=').unwrap();
            match cookie.contains("Max-Age=0") {
                true => self.cookies.remove(name),
                false => self.cookies.insert(name.into(), value.into()),
            };
        }
        let text =
            |name: &str| response.headers().get(name).map(|v| v.to_str().unwrap().to_owned()).unwrap_or_default();
        Page {
            status: response.status().as_u16(),
            location: text("location"),
            body: response.text().await.unwrap(),
        }
    }

    async fn get(&mut self, path: &str) -> Page {
        self.ask(Method::GET, path, Value::Null).await
    }

    /// Goes to Google, where `person` says yes. The answer is the address Google sends the browser back to.
    async fn visit(&mut self, google: &Pretend, query: &str, person: &Value) -> String {
        let away = self.get(&format!("/api/auth/google?{query}")).await;
        assert_eq!(away.status, 303, "{}", away.body);
        let away: url::Url = away.location.parse().unwrap();
        assert!(away.as_str().starts_with(&format!("{}/auth?", google.url)));
        let asked: HashMap<_, _> = away.query_pairs().into_owned().collect();
        assert_eq!(
            (asked["scope"].as_str(), asked["code_challenge_method"].as_str()),
            ("openid email profile", "S256")
        );
        assert_eq!(asked["redirect_uri"], format!("{}/api/auth/google/callback", self.base));

        let mut claims = json!({ "iss": "https://accounts.google.com", "aud": "us", "exp": 9_999_999_999_i64, "nonce": asked["nonce"] });
        claims.as_object_mut().unwrap().extend(person.as_object().unwrap().clone());
        let code = format!("code-{}", uuid::Uuid::new_v4());
        google.codes.lock().unwrap().insert(code.clone(), (asked["code_challenge"].clone(), claims));
        format!("/api/auth/google/callback?state={}&code={code}", asked["state"])
    }

    /// There and back. The answer is where in the app that leads.
    async fn google(&mut self, google: &Pretend, query: &str, person: &Value) -> String {
        let back = self.visit(google, query, person).await;
        let page = self.get(&back).await;
        assert_eq!(page.status, 303, "{}", page.body);
        page.location
    }

    async fn me(&mut self) -> Me {
        self.get("/api/me").await.read()
    }

    async fn logins(&mut self) -> MyLogins {
        self.get("/api/me/logins").await.read()
    }
}

fn ann() -> Value {
    json!({ "sub": "1001", "email": "ann.lee@example.com", "name": "Ann Lee" })
}

#[tokio::test]
async fn new_people_pick_a_username_and_then_one_press_is_enough() {
    let google = Pretend::start().await;
    let server = google.server().await;
    server.user("annlee").await;

    let mut laptop = Browser::new(&server);
    let options: SignInOptions = laptop.get("/api/auth/options").await.read();
    assert_eq!(options, SignInOptions { signup: true, google: true });
    assert_eq!(laptop.google(&google, "to=/invite/aB3", &ann()).await, "/invite/aB3?google=new");
    assert_eq!(laptop.get("/api/me").await.status, 401, "not an account yet");

    let newcomer: Newcomer = laptop.get("/api/auth/google/newcomer").await.read();
    assert_eq!((newcomer.name.as_str(), newcomer.email.as_str()), ("Ann Lee", "ann.lee@example.com"));
    assert_eq!(newcomer.username, "annlee2", "annlee is taken");
    let join = |username: &str| json!({ "username": username, "display_name": "Ann Lee" });
    let path = "/api/auth/google/newcomer";
    assert_eq!(laptop.ask(Method::POST, path, join("annlee")).await.code(), (409, "username_taken".into()));
    assert_eq!(laptop.ask(Method::POST, path, join("Ann!")).await.code(), (400, "invalid".into()));
    let me: Me = laptop.ask(Method::POST, path, join("ann_l")).await.read();
    assert_eq!((me.user.username.as_str(), laptop.me().await.user.id), ("ann_l", me.user.id));
    assert_eq!(laptop.cookies.len(), 1, "only the session is left: {:?}", laptop.cookies);
    assert_eq!(laptop.ask(Method::POST, path, join("ann_2")).await.code(), (409, "show_google".into()));

    // With another address, on another device. It is still the same person.
    let mut phone = Browser::new(&server);
    let renamed = json!({ "sub": "1001", "email": "ann@example.org", "name": "Ann Smith" });
    assert_eq!(phone.google(&google, "", &renamed).await, "/");
    assert_eq!(phone.me().await.user.id, me.user.id);
    let logins = phone.logins().await;
    assert_eq!(logins, MyLogins { password: false, google: Some("ann@example.org".into()), google_offered: true });

    // There is no password that somebody could guess.
    for password in ["", "null", PASSWORD] {
        let login = json!({ "username": "ann_l", "password": password });
        assert_eq!(Browser::new(&server).ask(Method::POST, "/api/auth/login", login).await.status, 401);
    }
}

#[tokio::test]
async fn a_visit_counts_once_and_only_where_it_began() {
    let google = Pretend::start().await;
    let server = google.server().await;
    let mut browser = Browser::new(&server);

    let back = browser.visit(&google, "to=/activity", &ann()).await;
    assert_eq!(Browser::new(&server).get(&back).await.location, "/?google=expired", "somebody else's browser");
    let code = back.split_once("&code=").unwrap().1.to_owned();
    let forged = format!("/api/auth/google/callback?state=guessed&code={code}");
    assert_eq!(browser.get(&forged).await.location, "/?google=expired");
    assert_eq!(browser.get(&back).await.location, "/?google=expired", "the visit ended with the wrong answer");

    let back = browser.visit(&google, "to=/activity", &ann()).await;
    let state = back.split_once("state=").unwrap().1.split_once('&').unwrap().0.to_owned();
    let cancelled = format!("/api/auth/google/callback?state={state}&error=access_denied");
    assert_eq!(browser.get(&cancelled).await.location, "/activity", "changing one's mind is not an error");

    // Whatever is not meant for us, or not for this visit.
    for person in [
        json!({ "sub": "1001", "aud": "another app" }),
        json!({ "sub": "1001", "nonce": "of another visit" }),
        json!({ "sub": "1001", "iss": "https://evil.example" }),
        json!({ "sub": "1001", "exp": 1 }),
        json!({ "email": "ann.lee@example.com" }),
    ] {
        assert_eq!(browser.google(&google, "to=/activity", &person).await, "/activity?google=failed", "{person}");
    }
    let back = browser.visit(&google, "", &ann()).await;
    google.codes.lock().unwrap().clear();
    assert_eq!(browser.get(&back).await.location, "/?google=failed", "Google does not know the code");
    assert!(browser.cookies.is_empty(), "{:?}", browser.cookies);

    for to in ["https://evil.example/", "//evil.example", "/.//evil.example"] {
        assert_eq!(browser.google(&google, &format!("to={to}"), &ann()).await, "/?google=new", "{to}");
    }
}

#[tokio::test]
async fn connecting_google_takes_one_press() {
    let google = Pretend::start().await;
    let server = google.server().await;
    let (ann_1, lan) = (server.user("ann_1").await, server.user("lan").await);
    let mut browser = Browser::of(&server, &ann_1);

    let unseen = browser.ask(Method::POST, "/api/me/google", Value::Null).await;
    assert_eq!(unseen.code(), (409, "show_google".into()));
    let to = "aim=connect&to=/settings/devices";
    let stranger = Browser::new(&server).get(&format!("/api/auth/google?{to}")).await;
    assert_eq!((stranger.status, stranger.location.as_str()), (303, "/settings/devices"), "connect it to what?");
    assert_eq!(browser.google(&google, to, &ann()).await, "/settings/devices?google=connect");
    assert_eq!(browser.logins().await.google, None);
    assert_eq!(browser.ask(Method::POST, "/api/me/google", Value::Null).await.status, 204);
    assert_eq!(browser.logins().await.google, Some("ann.lee@example.com".into()));

    let mut phone = Browser::new(&server);
    assert_eq!(phone.google(&google, "", &ann()).await, "/");
    assert_eq!(phone.me().await.user.id, ann_1.id());

    // One Google account opens one account here, and the other way round.
    let mut other = Browser::of(&server, &lan);
    let back = other.google(&google, to, &ann()).await;
    assert_eq!(back, "/settings/devices?google=connect", "never switches accounts");
    assert_eq!(other.me().await.user.id, lan.id());
    let taken = other.ask(Method::POST, "/api/me/google", Value::Null).await;
    assert_eq!(taken.code(), (409, "google_taken".into()));
    let second = json!({ "sub": "1002", "email": "work@example.com", "name": "Ann" });
    browser.google(&google, to, &second).await;
    let twice = browser.ask(Method::POST, "/api/me/google", Value::Null).await;
    assert_eq!(twice.code(), (409, "google_connected".into()));

    assert_eq!(browser.ask(Method::DELETE, "/api/me/google", Value::Null).await.status, 204);
    assert_eq!(browser.logins().await, MyLogins { password: true, google: None, google_offered: true });
    assert_eq!(Browser::new(&server).google(&google, "", &ann()).await, "/?google=new", "a stranger again");
}

#[tokio::test]
async fn an_older_account_is_connected_while_signing_in() {
    let google = Pretend::start().await;
    let server = google.server().await;
    let ann_1 = server.user("ann_1").await;
    let login = |password: &str, connect_google: bool| json!({ "username": "ann_1", "password": password, "connect_google": connect_google });

    let mut browser = Browser::new(&server);
    let unseen = browser.ask(Method::POST, "/api/auth/login", login(PASSWORD, true)).await;
    assert_eq!(unseen.code(), (409, "show_google".into()));
    assert!(browser.cookies.is_empty());

    assert_eq!(browser.google(&google, "", &ann()).await, "/?google=new");
    let wrong = browser.ask(Method::POST, "/api/auth/login", login("wrong", true)).await;
    assert_eq!(wrong.code(), (401, "bad_credentials".into()));
    browser.ask(Method::POST, "/api/auth/login", login(PASSWORD, true)).await.read::<Me>();
    assert_eq!(browser.logins().await.google, Some("ann.lee@example.com".into()));
    assert_eq!(browser.cookies.keys().collect::<Vec<_>>(), ["hubbub_session"], "nothing is left waiting");

    let mut phone = Browser::new(&server);
    assert_eq!(phone.google(&google, "", &ann()).await, "/", "Google is enough now");
    assert_eq!(phone.me().await.user.id, ann_1.id());
}

#[tokio::test]
async fn what_others_leave_on_a_shared_device_stays_theirs() {
    let google = Pretend::start().await;
    let server = google.server().await;
    server.user("ann_1").await;
    let mallory = server.user("mallory").await;
    let theirs = json!({ "sub": "6666", "email": "mallory@example.com", "name": "Mallory" });
    let login = json!({ "username": "ann_1", "password": PASSWORD });

    // Once as somebody new, and once from the settings of their own account.
    for (mut browser, aim) in
        [(Browser::new(&server), "aim=enter"), (Browser::of(&server, &mallory), "aim=connect")]
    {
        browser.google(&google, aim, &theirs).await;
        assert!(browser.cookies.contains_key("hubbub_google_guest"));
        browser.ask(Method::POST, "/api/auth/login", login.clone()).await.read::<Me>();
        let connect = browser.ask(Method::POST, "/api/me/google", Value::Null).await;
        assert_eq!(connect.code(), (409, "show_google".into()), "after {aim}");
        assert_eq!(browser.logins().await.google, None);
    }
}

#[tokio::test]
async fn the_first_password_takes_a_look_at_google() {
    let google = Pretend::start().await;
    let server = google.server().await;
    let mut browser = Browser::new(&server);
    browser.google(&google, "", &ann()).await;
    let join = json!({ "username": "ann_l", "display_name": "Ann Lee" });
    browser.ask(Method::POST, "/api/auth/google/newcomer", join).await.read::<Me>();

    let gone = browser.ask(Method::DELETE, "/api/me/google", Value::Null).await;
    assert_eq!(gone.code(), (409, "no_password".into()), "nobody can lock themselves out");
    let new = json!({ "new": "a-new-password-1" });
    let unasked = browser.ask(Method::POST, "/api/me/password", new.clone()).await;
    assert_eq!(unasked.code(), (409, "show_google".into()), "an open laptop is not enough");
    let to = "aim=password&to=/settings/devices";
    browser.google(&google, to, &json!({ "sub": "1002", "email": "someone@example.com" })).await;
    let other = browser.ask(Method::POST, "/api/me/password", new.clone()).await;
    assert_eq!(other.code(), (403, "forbidden".into()), "another Google account proves nothing");
    assert_eq!(browser.google(&google, to, &ann()).await, "/settings/devices?google=password");
    assert_eq!(browser.ask(Method::POST, "/api/me/password", new).await.status, 204);

    let login = json!({ "username": "ann_l", "password": "a-new-password-1" });
    Browser::new(&server).ask(Method::POST, "/api/auth/login", login).await.read::<Me>();
    // From now on it takes the old password, whatever Google says.
    let again = json!({ "current": "wrong", "new": "another-password-2" });
    assert_eq!(browser.ask(Method::POST, "/api/me/password", again).await.status, 403);
    assert_eq!(browser.ask(Method::DELETE, "/api/me/google", Value::Null).await.status, 204);
}

#[tokio::test]
async fn a_closed_server_only_lets_in_people_it_knows() {
    let google = Pretend::start().await;
    let open = google.server().await;
    let mut browser = Browser::of(&open, &open.user("ann_1").await);
    browser.google(&google, "aim=connect", &ann()).await;
    browser.ask(Method::POST, "/api/me/google", Value::Null).await;

    let closed = Server::on(open.database_url(), |c| (c.google, c.signup_open) = (google.config(), false)).await;
    let mut known = Browser::new(&closed);
    assert_eq!(known.google(&google, "", &ann()).await, "/");
    assert_eq!(known.me().await.user.username, "ann_1");
    let mut stranger = Browser::new(&closed);
    assert_eq!(stranger.google(&google, "", &json!({ "sub": "1002" })).await, "/?google=closed");
    assert!(stranger.cookies.is_empty());
    let options: SignInOptions = stranger.get("/api/auth/options").await.read();
    assert_eq!(options, SignInOptions { signup: false, google: true });
}

#[tokio::test]
async fn without_a_client_nothing_leads_to_google() {
    let server = Server::start().await;
    let mut browser = Browser::of(&server, &server.user("ann_1").await);
    let options: SignInOptions = browser.get("/api/auth/options").await.read();
    assert_eq!(options, SignInOptions { signup: true, google: false });
    assert_eq!(browser.get("/api/auth/google").await.status, 404);
    assert_eq!(browser.get("/api/auth/google/callback?code=x&state=y").await.status, 404);
    assert_eq!(browser.logins().await, MyLogins { password: true, google: None, google_offered: false });
}

#[tokio::test]
async fn people_start_from_the_public_address() {
    let google = Pretend::start().await;
    let server = google.server().await;
    let mut browser = Browser::new(&server);
    let public = server.url.clone();
    browser.base = public.replace("127.0.0.1", "localhost");
    let moved = browser.get("/api/auth/google?to=/activity").await;
    assert_eq!(moved.location, format!("{public}/api/auth/google?to=/activity&moved=1"));
    assert!(browser.cookies.is_empty(), "the cookie would not find its way back");
    let away = browser.get("/api/auth/google?to=/activity&moved=1").await;
    assert!(away.location.starts_with(&google.url), "a proxy that hides the address does not lead in circles");
}
