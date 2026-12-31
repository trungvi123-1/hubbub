//! Signing in with Google.
//!
//! 1. `/api/auth/google` notes in a sealed cookie what it asks for, and sends the browser to Google.
//! 2. Google sends it back to `/api/auth/google/callback` with a code, which the server swaps for who this is.
//! 3. Whoever has an account here is signed in. For everyone else, who they are waits in a second sealed cookie: until they
//!    have picked a username, or until the app has connected it to the account they are signed in to.
//!
//! Only the number Google has for a person counts. E-mail addresses can change hands, so they are there to be shown and
//! never decide who somebody is.

use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use axum::{
    Router,
    extract::{Query, RawQuery, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Response},
    routing::{get, post},
};
use base64::prelude::*;
use chrono::Utc;
use hubbub_protocol::{
    UserId, limits,
    text::{ellipsize, suggest_username, valid_username},
    user::{Join, Me, Newcomer},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::{Position, Url, form_urlencoded};

use crate::{
    auth::{self, Auth, Client},
    config::GoogleConfig,
    error::{ApiError, ApiResult, Json},
    limiter,
    state::App,
    users,
};

const VISIT: &str = "hubbub_google_visit";
const GUEST: &str = "hubbub_google_guest";
/// How long people can take, at Google and then to pick a username.
const MINUTES: i64 = 15;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/auth/google", get(start))
        .route("/auth/google/callback", get(finish))
        .route("/auth/google/newcomer", get(newcomer).post(join))
        .route("/me/google", post(connect).delete(disconnect))
}

/// Why somebody goes to Google.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Aim {
    /// To sign in or up.
    #[default]
    Enter,
    /// To connect their Google account, being signed in already.
    Connect,
    /// To show that it is still them, before they set their first password.
    Password,
}

/// What we asked Google for. It stays in the browser that asked, so nobody can finish what somebody else has started.
#[derive(Serialize, Deserialize)]
struct Visit {
    state: String,
    nonce: String,
    verifier: String,
    aim: Aim,
    /// The account they want to do something about, which is the one they were signed in to when they left.
    user: Option<UserId>,
    /// Where in the app to go afterwards.
    to: String,
}

/// Who somebody is at Google. They have just shown it.
#[derive(Debug, Serialize, Deserialize)]
struct Guest {
    subject: String,
    email: String,
    name: String,
    /// The account they have shown it for, if they were signed in.
    user: Option<UserId>,
}

// ---- Cookies that only this server can write and read ----

#[derive(Serialize, Deserialize)]
struct Sealed<T> {
    until: i64,
    content: T,
}

/// `Lax` is for the cookie that has to come along when Google sends people back.
fn seal<T: Serialize>(app: &App, name: &str, content: T, same_site: &str) -> ApiResult<HeaderValue> {
    let sealed = Sealed { until: Utc::now().timestamp() + MINUTES * 60, content };
    let sealed = app.vault.seal(&serde_json::to_string(&sealed)?, name)?;
    let value = BASE64_URL_SAFE_NO_PAD.encode(sealed);
    Ok(auth::cookie(app, name, &value, MINUTES * 60, same_site))
}

fn unseal<T: DeserializeOwned>(app: &App, name: &str, headers: &HeaderMap) -> Option<T> {
    let sealed = BASE64_URL_SAFE_NO_PAD.decode(auth::cookie_from(headers, name)?).ok()?;
    let sealed: Sealed<T> = serde_json::from_str(&app.vault.unseal(&sealed, name).ok()?).ok()?;
    (sealed.until > Utc::now().timestamp()).then_some(sealed.content)
}

fn drop_cookie(app: &App, name: &str) -> HeaderValue {
    auth::cookie(app, name, "", 0, "Lax")
}

/// Only what they have shown for the same account counts. Otherwise somebody could leave their own Google account waiting on
/// a shared device, and have it end up in the account of whoever signs in next.
fn guest(app: &App, headers: &HeaderMap, user: Option<UserId>) -> ApiResult<Guest> {
    unseal(app, GUEST, headers)
        .filter(|guest: &Guest| guest.user == user)
        .ok_or_else(|| ApiError::conflict("show_google", t!("That took a while. Go to Google once more")))
}

// ---- There and back ----

fn settings(app: &App) -> ApiResult<&GoogleConfig> {
    app.config
        .google
        .as_ref()
        .ok_or_else(|| ApiError::not_found(t!("This server does not let people sign in with Google")))
}

/// Google has to know this address, letter by letter.
pub fn callback_url(app: &App) -> String {
    let mut url = app.config.public_url.clone();
    url.set_path("/api/auth/google/callback");
    url.into()
}

/// Leads only to places in this app. Otherwise a link to our sign-in could send people to any other website.
fn place(public: &Url, to: &str) -> String {
    match public.join(to) {
        // `//name` would be another website again.
        Ok(url) if url.origin() == public.origin() && !url.path().starts_with("//") => {
            url[Position::BeforePath..Position::AfterQuery].to_owned()
        }
        _ => "/".to_owned(),
    }
}

/// Back into the app, which finds out from `google=…` how it went.
fn back(app: &App, to: &str, how: &str, cookies: impl IntoIterator<Item = HeaderValue>) -> Response {
    let public = &app.config.public_url;
    let mut url = public.join(&place(public, to)).unwrap_or_else(|_| public.clone());
    if !how.is_empty() {
        url.query_pairs_mut().append_pair("google", how);
    }
    go(&url[Position::BeforePath..], cookies)
}

fn go(address: &str, cookies: impl IntoIterator<Item = HeaderValue>) -> Response {
    let cookies =
        AppendHeaders(cookies.into_iter().map(|cookie| (header::SET_COOKIE, cookie)).collect::<Vec<_>>());
    let headers = [(header::LOCATION, address), (header::CACHE_CONTROL, "no-store")];
    (StatusCode::SEE_OTHER, headers, cookies).into_response()
}

/// Something nobody can guess, in 43 characters.
fn secret() -> String {
    BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

#[derive(Deserialize)]
struct Start {
    #[serde(default)]
    aim: Aim,
    #[serde(default)]
    to: String,
    /// The language Google should speak.
    lang: Option<String>,
    moved: Option<String>,
}

async fn start(
    State(app): State<App>,
    auth: ApiResult<Auth>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
    Query(query): Query<Start>,
) -> ApiResult<Response> {
    let google = settings(&app)?;
    let public = &app.config.public_url;
    // Google sends people back to the public address, and cookies do not travel from one address to another.
    let host = headers.get(header::HOST).and_then(|host| host.to_str().ok()).unwrap_or_default();
    if query.moved.is_none() && host != &public[Position::BeforeHost..Position::AfterPort] {
        let mut url = public.clone();
        url.set_path("/api/auth/google");
        url.set_query(raw.as_deref());
        url.query_pairs_mut().append_pair("moved", "1");
        return Ok(go(url.as_str(), []));
    }

    let to = place(public, &query.to);
    // The way back comes from another website, so the browser keeps to itself who is signed in. Now it still tells.
    let user = match query.aim {
        Aim::Enter => None,
        Aim::Connect | Aim::Password => match auth {
            Ok(auth) => Some(auth.user),
            // They have to sign in first, which they can do there.
            Err(_) => return Ok(go(&to, [])),
        },
    };
    let visit = Visit { state: secret(), nonce: secret(), verifier: secret(), aim: query.aim, user, to };
    let mut url = google.auth_url.clone();
    url.query_pairs_mut()
        .append_pair("client_id", &google.client_id)
        .append_pair("redirect_uri", &callback_url(&app))
        .append_pair("response_type", "code")
        .append_pair("scope", "openid email profile")
        .append_pair("state", &visit.state)
        .append_pair("nonce", &visit.nonce)
        .append_pair("code_challenge", &BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(&visit.verifier)))
        .append_pair("code_challenge_method", "S256")
        // Many people have more than one account there.
        .append_pair("prompt", "select_account");
    if let Some(lang) = &query.lang {
        url.query_pairs_mut().append_pair("hl", lang);
    }
    Ok(go(url.as_str(), [seal(&app, VISIT, visit, "Lax")?]))
}

#[derive(Deserialize)]
struct Finish {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

async fn finish(
    State(app): State<App>,
    client: Client,
    headers: HeaderMap,
    Query(query): Query<Finish>,
) -> ApiResult<Response> {
    let google = settings(&app)?;
    // Every visit works once.
    let over = drop_cookie(&app, VISIT);
    let visit = unseal::<Visit>(&app, VISIT, &headers);
    let Some(visit) = visit.filter(|visit| query.state.as_ref() == Some(&visit.state)) else {
        return Ok(back(&app, "/", "expired", [over]));
    };
    let guest = match (&query.code, query.error.as_deref()) {
        (Some(code), None) => match app.limiter.check(limiter::LOGIN_BY_IP, client.ip) {
            Ok(()) => ask(&app, google, code, &visit).await,
            Err(error) => Err(anyhow::anyhow!("too many sign-ins from {}: {}", client.ip, error.message)),
        },
        (_, Some("access_denied")) => return Ok(back(&app, &visit.to, "", [over])),
        (_, error) => Err(anyhow::anyhow!("Google sent people back with {error:?}")),
    };
    let guest = match guest {
        Ok(guest) => Guest { user: visit.user, ..guest },
        Err(error) => {
            tracing::warn!(error = format!("{error:#}"), "signing in with Google failed");
            return Ok(back(&app, &visit.to, "failed", [over]));
        }
    };
    let how = match visit.aim {
        Aim::Connect => "connect",
        Aim::Password => "password",
        Aim::Enter => {
            // Their address may have changed since last time.
            let known: Option<UserId> =
                sqlx::query_scalar("update google_accounts set email = $2 where subject = $1 returning user_id")
                    .bind(&guest.subject)
                    .bind(&guest.email)
                    .fetch_optional(&app.db)
                    .await?;
            if let Some(user) = known {
                let session = auth::open_session(&app, user, &client).await?;
                return Ok(back(&app, &visit.to, "", [over, session]));
            }
            if !app.config.signup_open {
                return Ok(back(&app, &visit.to, "closed", [over]));
            }
            "new"
        }
    };
    Ok(back(&app, &visit.to, how, [over, seal(&app, GUEST, guest, "Strict")?]))
}

/// Swaps the code for who it was.
async fn ask(app: &App, google: &GoogleConfig, code: &str, visit: &Visit) -> Result<Guest> {
    #[derive(Deserialize)]
    struct Answer {
        id_token: String,
    }

    let form = form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("code", code)
        .append_pair("client_id", &google.client_id)
        .append_pair("client_secret", &google.client_secret)
        .append_pair("redirect_uri", &callback_url(app))
        .append_pair("code_verifier", &visit.verifier)
        .finish();
    let response = app
        .outbound
        .client()
        .post(google.token_url.clone())
        .timeout(Duration::from_secs(15))
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .context("Google cannot be reached")?;
    let status = response.status();
    if !status.is_success() {
        bail!("Google answered {status}: {}", ellipsize(&response.text().await.unwrap_or_default(), 300));
    }
    let answer: Answer = response.json().await.context("Google sent no ID token")?;
    read_token(&answer.id_token, &google.client_id, &visit.nonce, Utc::now().timestamp())
}

/// What an ID token says. It came straight from Google over HTTPS and in return for our secret, so its signature has
/// nothing to add (OpenID Connect Core, 3.1.3.7). Everything else is checked.
fn read_token(token: &str, client_id: &str, nonce: &str, now: i64) -> Result<Guest> {
    #[derive(Deserialize)]
    struct Claims {
        iss: String,
        aud: Value,
        exp: i64,
        nonce: Option<String>,
        sub: String,
        #[serde(default)]
        email: String,
        #[serde(default)]
        name: String,
    }

    let content = token.split('.').nth(1).context("this is not an ID token")?;
    let claims: Claims = serde_json::from_slice(&BASE64_URL_SAFE_NO_PAD.decode(content.trim_end_matches('='))?)?;
    ensure!(
        matches!(claims.iss.as_str(), "https://accounts.google.com" | "accounts.google.com"),
        "the ID token comes from {}",
        claims.iss
    );
    let is_for_us = match &claims.aud {
        Value::String(one) => one == client_id,
        Value::Array(several) => several.iter().any(|one| one == client_id),
        _ => false,
    };
    ensure!(is_for_us, "the ID token is for {}", claims.aud);
    ensure!(claims.exp > now - 60, "the ID token is too old");
    ensure!(claims.nonce.as_deref() == Some(nonce), "the ID token belongs to another visit");
    ensure!((1..=255).contains(&claims.sub.len()), "the ID token does not say who it is about");
    Ok(Guest { subject: claims.sub, email: claims.email, name: claims.name, user: None })
}

// ---- New people ----

async fn newcomer(State(app): State<App>, headers: HeaderMap) -> ApiResult<Json<Newcomer>> {
    let guest = guest(&app, &headers, None)?;
    let username = free_username(&app, &guest).await?;
    let name = users::clean_name(&ellipsize(&guest.name, limits::DISPLAY_NAME_MAX)).unwrap_or_default();
    Ok(Json(Newcomer { name, email: guest.email, username }))
}

/// Close to their name and not taken yet.
async fn free_username(app: &App, guest: &Guest) -> ApiResult<String> {
    let mailbox = guest.email.split('@').next().unwrap_or_default();
    let base = [guest.name.as_str(), mailbox]
        .map(suggest_username)
        .into_iter()
        .find(|name| valid_username(name))
        .unwrap_or_else(|| "friend".to_owned());
    // Room for a number.
    let short: String = base.chars().take(limits::USERNAME_MAX - 4).collect();
    let mut names = vec![base];
    names.extend((2..=9).map(|n| format!("{short}{n}")));
    names.extend((0..5).map(|_| format!("{short}{}", rand::random_range(100..10_000))));
    let taken: Vec<String> = sqlx::query_scalar("select username from users where username = any($1)")
        .bind(&names)
        .fetch_all(&app.db)
        .await?;
    Ok(names.into_iter().find(|name| !taken.contains(name) && !auth::is_reserved(name)).unwrap_or_default())
}

async fn join(
    State(app): State<App>,
    client: Client,
    headers: HeaderMap,
    Json(req): Json<Join>,
) -> ApiResult<Response> {
    auth::may_sign_up(&app, &client)?;
    let guest = guest(&app, &headers, None)?;
    let username = auth::clean_username(&req.username)?;
    let display_name = users::clean_name(&req.display_name)?;

    let mut tx = app.db.begin().await?;
    let user = auth::create_account(&mut tx, &username, &display_name, None).await?;
    link(&mut tx, user, &guest).await?;
    tx.commit().await?;
    let session = auth::open_session(&app, user, &client).await?;
    let me: Me = users::load_me(&app, user).await?;
    let cookies = [session, drop_cookie(&app, GUEST)].map(|cookie| (header::SET_COOKIE, cookie));
    Ok((AppendHeaders(cookies), Json(me)).into_response())
}

/// For people who came with Google and turned out to have an account already. The caller has made sure that it is theirs.
/// The cookie has to go out with the answer.
pub async fn connect_newcomer(app: &App, user: UserId, headers: &HeaderMap) -> ApiResult<HeaderValue> {
    connect_to(app, user, guest(app, headers, None)?).await
}

async fn connect_to(app: &App, user: UserId, guest: Guest) -> ApiResult<HeaderValue> {
    let connected: Option<String> = sqlx::query_scalar("select subject from google_accounts where user_id = $1")
        .bind(user)
        .fetch_optional(&app.db)
        .await?;
    match connected {
        Some(subject) if subject == guest.subject => {}
        Some(_) => {
            let message = t!("Another Google account is connected already. Disconnect it first");
            return Err(ApiError::conflict("google_connected", message));
        }
        None => link(&mut *app.db.acquire().await?, user, &guest).await?,
    }
    Ok(drop_cookie(app, GUEST))
}

async fn link(conn: &mut sqlx::PgConnection, user: UserId, guest: &Guest) -> ApiResult<()> {
    let linked = sqlx::query(
        "insert into google_accounts (subject, user_id, email) values ($1, $2, $3) on conflict do nothing",
    )
    .bind(&guest.subject)
    .bind(user)
    .bind(&guest.email)
    .execute(conn)
    .await?;
    if linked.rows_affected() == 0 {
        let message = t!("This Google account already belongs to another account here");
        return Err(ApiError::conflict("google_taken", message));
    }
    Ok(())
}

// ---- For people who are signed in ----

/// They are signed in here and have just shown their Google account, so there is nothing left to ask them. Someone else on
/// a device that was left open could connect theirs as well. The owner sees it in the settings and can disconnect it, and
/// nobody gets to change the password that way.
async fn connect(State(app): State<App>, auth: Auth, headers: HeaderMap) -> ApiResult<Response> {
    let done = connect_to(&app, auth.user, guest(&app, &headers, Some(auth.user))?).await?;
    Ok(([(header::SET_COOKIE, done)], StatusCode::NO_CONTENT).into_response())
}

async fn disconnect(State(app): State<App>, auth: Auth) -> ApiResult<StatusCode> {
    let gone = sqlx::query(
        "delete from google_accounts g using users u
         where g.user_id = $1 and u.id = g.user_id and u.password_hash is not null",
    )
    .bind(auth.user)
    .execute(&app.db)
    .await?;
    if gone.rows_affected() == 0 {
        let message = t!("Set a password first. Without one you could not sign in anymore");
        return Err(ApiError::conflict("no_password", message));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Fails unless somebody has just shown the Google account that is connected to theirs.
pub async fn check_shown(app: &App, user: UserId, headers: &HeaderMap) -> ApiResult<()> {
    let guest = guest(app, headers, Some(user))?;
    let is_theirs: bool =
        sqlx::query_scalar("select exists(select 1 from google_accounts where user_id = $1 and subject = $2)")
            .bind(user)
            .bind(guest.subject)
            .fetch_one(&app.db)
            .await?;
    if !is_theirs {
        return Err(ApiError::forbidden(t!("This is not the Google account that is connected to yours")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_fresh_tokens_for_this_visit_count() {
        let good = json!({
            "iss": "https://accounts.google.com", "aud": "us", "exp": 1_000, "nonce": "n", "sub": "7",
            "email": "ann@example.com", "email_verified": true, "name": "Ann Lee", "iat": 1,
        });
        let read = |claims: &Value| {
            let content = BASE64_URL_SAFE_NO_PAD.encode(claims.to_string());
            read_token(&format!("e30.{content}.c2ln"), "us", "n", 900)
        };
        let guest = read(&good).unwrap();
        assert_eq!((guest.subject.as_str(), guest.name.as_str()), ("7", "Ann Lee"));

        let with = |key: &str, value: Value| {
            let mut claims = good.clone();
            claims[key] = value;
            read(&claims)
        };
        assert!(with("aud", json!(["them", "us"])).is_ok() && with("iss", json!("accounts.google.com")).is_ok());
        for (key, value) in [
            ("iss", json!("https://evil.example")),
            ("aud", json!("them")),
            ("aud", json!(["them"])),
            ("aud", Value::Null),
            ("exp", json!(800)),
            ("nonce", json!("other")),
            ("nonce", Value::Null),
            ("sub", json!("")),
            ("sub", json!("7".repeat(256))),
        ] {
            assert!(with(key, value.clone()).is_err(), "{key}: {value}");
        }
        assert!(read_token("abc", "us", "n", 900).is_err() && read_token("a.!.c", "us", "n", 900).is_err());
    }

    #[test]
    fn the_way_back_never_leaves_the_app() {
        let public: Url = "https://chat.example.com".parse().unwrap();
        for (to, place_) in [
            ("/invite/aB3-_x", "/invite/aB3-_x"),
            ("/c/1?message=3#x", "/c/1?message=3"),
            ("settings/devices", "/settings/devices"),
            ("", "/"),
            ("https://evil.example/x", "/"),
            ("//evil.example", "/"),
            ("/\\evil.example", "/"),
            ("/.//evil.example", "/"),
            ("/x/..//evil.example", "/"),
            ("javascript:alert(1)", "/"),
            ("https://chat.example.com:444/", "/"),
        ] {
            assert_eq!(place(&public, to), place_, "{to}");
        }
    }
}
