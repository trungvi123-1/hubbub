//! Accounts and sessions.

use std::{
    net::{IpAddr, SocketAddr},
    sync::{LazyLock, OnceLock},
};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Router,
    extract::{ConnectInfo, FromRequestParts, Path, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::Next,
    response::{AppendHeaders, IntoResponse, Response},
    routing::{delete, get, post},
};
use base64::prelude::*;
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    SessionId, UserId, Uuid,
    bot::KEY_PREFIX,
    limits,
    text::{fold, suggest_username, valid_username},
    user::{ChangePassword, Login, Me, MyLogins, Register, SessionInfo, SignInOptions},
};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use tokio::sync::Semaphore;

use crate::{
    bots,
    bus::{self, Note},
    chats,
    error::{ApiError, ApiResult, Json},
    google, limiter, secret,
    state::{App, millis},
    users,
};

const COOKIE: &str = "hubbub_session";
const SESSION_DAYS: i64 = 90;

/// Names that could pass for someone from Hubbub.
const RESERVED: &[&str] = &["admin", "hubbub", "system", "support", "hotro", "root", "everyone", "all", "here"];

pub fn routes() -> Router<App> {
    Router::new()
        .route("/auth/options", get(options))
        .route("/auth/register", post(register))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/me/logins", get(my_logins))
        .route("/me/password", post(change_password))
        .route("/sessions", get(list_sessions))
        .route("/sessions/{id}", delete(revoke_session))
}

/// Who is calling. A handler that takes this requires signing in.
#[derive(Debug, Clone, Copy)]
pub struct Auth {
    pub user: UserId,
    /// Nil for the program behind a bot.
    pub session: SessionId,
}

impl Auth {
    /// This is not a person but the program behind a bot.
    pub fn is_program(&self) -> bool {
        self.session.is_nil()
    }
}

impl FromRequestParts<App> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> ApiResult<Self> {
        let token = token_from(&parts.headers).ok_or_else(ApiError::unauthorized)?;
        if token.starts_with(KEY_PREFIX) {
            return bots::program::sign_in(app, parts, token).await;
        }
        let row: Option<(SessionId, UserId, bool)> = sqlx::query_as(
            "select id, user_id, last_used_at < now() - interval '5 minutes'
             from sessions where token_hash = $1 and expires_at > now()",
        )
        .bind(hash_token(token))
        .fetch_optional(&app.db)
        .await?;
        let (session, user, stale) = row.ok_or_else(ApiError::unauthorized)?;
        if stale {
            sqlx::query(
                "update sessions set last_used_at = now(), expires_at = now() + make_interval(days => $2)
                 where id = $1",
            )
            .bind(session)
            .bind(SESSION_DAYS as i32)
            .execute(&app.db)
            .await?;
        }
        Ok(Self { user, session })
    }
}

fn token_from(headers: &HeaderMap) -> Option<&str> {
    if let Some(bearer) = headers.get(header::AUTHORIZATION) {
        return bearer.to_str().ok()?.strip_prefix("Bearer ");
    }
    cookie_from(headers, COOKIE)
}

pub fn cookie_from<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|pair| pair.trim().strip_prefix(name)?.strip_prefix('='))
}

fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Stops other websites from using someone's browser to call the API or open a WebSocket.
pub async fn same_origin_only(State(app): State<App>, req: Request, next: Next) -> Response {
    let reads_only = matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS);
    let is_websocket = req.headers().contains_key(header::SEC_WEBSOCKET_KEY);
    if reads_only && !is_websocket {
        return next.run(req).await;
    }
    // Browsers always send Origin here. Without it, this is a native app or curl, and those do not attach
    // someone's cookies on their own.
    if let Some(origin) = req.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
        let same_host = origin.split_once("://").is_some_and(|(_, o)| o.eq_ignore_ascii_case(host));
        let public = app.config.public_url.origin().ascii_serialization();
        if !same_host && !origin.eq_ignore_ascii_case(&public) {
            return ApiError::forbidden(t!("This request came from another website")).into_response();
        }
    }
    next.run(req).await
}

/// The device that is calling.
pub struct Client {
    pub ip: IpAddr,
    pub user_agent: String,
}

impl FromRequestParts<App> for Client {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, app: &App) -> Result<Self, Self::Rejection> {
        let direct =
            parts.extensions.get::<ConnectInfo<SocketAddr>>().map_or(IpAddr::from([127, 0, 0, 1]), |c| c.0.ip());
        // A trusted proxy adds the address it saw at the end. Everything before that is what the client claims.
        let forwarded = app
            .config
            .trust_proxy
            .then(|| parts.headers.get("x-forwarded-for")?.to_str().ok()?.rsplit(',').next()?.trim().parse().ok())
            .flatten();
        let agent = parts.headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default();
        Ok(Self { ip: forwarded.unwrap_or(direct), user_agent: agent.chars().take(300).collect() })
    }
}

/// "Chrome on Windows", in the reader's language.
fn device_name(agent: &str) -> String {
    let find = |table: &[(&str, &'static str)]| {
        table.iter().find(|(needle, _)| agent.contains(needle)).map(|(_, name)| *name)
    };
    let browser = find(&[
        ("Edg/", "Edge"),
        ("OPR/", "Opera"),
        ("Firefox/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let system = find(&[
        ("Android", "Android"),
        ("iPhone", "iPhone"),
        ("iPad", "iPad"),
        ("Windows", "Windows"),
        ("Mac OS X", "macOS"),
        ("Linux", "Linux"),
    ]);
    match (browser, system) {
        (Some(browser), Some(system)) => t!("{browser} on {system}", browser, system),
        (Some(name), None) | (None, Some(name)) => name.to_owned(),
        (None, None) => t!("Unknown device").to_owned(),
    }
}

// ---- Passwords ----

/// Every hash takes about 19 MB of memory, so only a few run at once.
static HASHING: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(8));

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> ApiResult<T> {
    let _permit = HASHING.acquire().await.expect("the semaphore never closes");
    tokio::task::spawn_blocking(work).await.map_err(|e| anyhow::Error::from(e).into())
}

async fn hash_password(password: String) -> ApiResult<String> {
    let hashed =
        blocking(move || Argon2::default().hash_password(password.as_bytes()).map(|h| h.to_string())).await?;
    hashed.map_err(|e| anyhow::anyhow!("cannot hash a password: {e}").into())
}

/// `stored` is empty when there is no such account, or when it has no password. One hash runs anyway, so nobody can tell
/// from the time it takes whether a name exists.
async fn verify_password(password: String, stored: Option<String>) -> ApiResult<bool> {
    static DECOY: OnceLock<String> = OnceLock::new();
    blocking(move || {
        let argon = Argon2::default();
        let known = stored.is_some();
        let stored = stored.unwrap_or_else(|| {
            DECOY.get_or_init(|| argon.hash_password(b"nobody").map(|h| h.to_string()).unwrap_or_default()).clone()
        });
        let matches =
            PasswordHash::new(&stored).is_ok_and(|hash| argon.verify_password(password.as_bytes(), &hash).is_ok());
        known && matches
    })
    .await
}

async fn stored_password(app: &App, user: UserId) -> ApiResult<Option<String>> {
    Ok(sqlx::query_scalar("select password_hash from users where id = $1").bind(user).fetch_one(&app.db).await?)
}

fn check_new_password(password: &str) -> ApiResult<()> {
    let length = password.chars().count();
    if !(limits::PASSWORD_MIN..=limits::PASSWORD_MAX).contains(&length) {
        return Err(ApiError::invalid(t!(
            "The password needs {min} to {max} characters",
            min = limits::PASSWORD_MIN,
            max = limits::PASSWORD_MAX
        )));
    }
    Ok(())
}

// ---- Signing up and in ----

async fn options(State(app): State<App>) -> Json<SignInOptions> {
    Json(SignInOptions { signup: app.config.signup_open, google: app.config.google.is_some() })
}

pub fn may_sign_up(app: &App, client: &Client) -> ApiResult<()> {
    if !app.config.signup_open {
        return Err(ApiError::forbidden(t!("This server does not accept new accounts")));
    }
    app.limiter.check(limiter::SIGNUP, client.ip)
}

/// Close to one of these names and not taken yet.
pub async fn free_username(app: &App, wishes: &[&str], otherwise: &str) -> ApiResult<String> {
    let base = wishes
        .iter()
        .map(|wish| suggest_username(wish))
        .find(|name| valid_username(name))
        .unwrap_or_else(|| otherwise.to_owned());
    // Room for a number.
    let short: String = base.chars().take(limits::USERNAME_MAX - 4).collect();
    let mut names = vec![base];
    names.extend((2..=9).map(|n| format!("{short}{n}")));
    names.extend((0..5).map(|_| format!("{short}{}", rand::random_range(100..10_000))));
    let taken: Vec<String> = sqlx::query_scalar("select username from users where username = any($1)")
        .bind(&names)
        .fetch_all(&app.db)
        .await?;
    Ok(names.into_iter().find(|name| !taken.contains(name) && !is_reserved(name)).unwrap_or_default())
}

pub fn username_taken() -> ApiError {
    ApiError::conflict("username_taken", t!("This username is taken, try another one"))
}

pub fn is_reserved(username: &str) -> bool {
    RESERVED.contains(&username)
}

pub fn clean_username(name: &str) -> ApiResult<String> {
    let username = name.trim().trim_start_matches('@').to_lowercase();
    if !valid_username(&username) {
        return Err(ApiError::invalid(t!(
            "Usernames have {min} to {max} characters: letters a to z, digits and _, starting with a letter",
            min = limits::USERNAME_MIN,
            max = limits::USERNAME_MAX
        )));
    }
    if is_reserved(&username) { Err(username_taken()) } else { Ok(username) }
}

/// Creates an account together with its first two chats. The names have to be clean already.
pub async fn create_account(
    conn: &mut PgConnection,
    username: &str,
    display_name: &str,
    password_hash: Option<String>,
) -> ApiResult<UserId> {
    let user = Uuid::now_v7();
    let inserted = sqlx::query(
        "insert into users (id, username, display_name, password_hash, search_text)
         values ($1, $2, $3, $4, $5) on conflict (username) do nothing",
    )
    .bind(user)
    .bind(username)
    .bind(display_name)
    .bind(password_hash)
    .bind(fold(display_name))
    .execute(&mut *conn)
    .await?;
    if inserted.rows_affected() == 0 {
        return Err(username_taken());
    }
    chats::create_personal(conn, user).await?;
    Ok(user)
}

async fn register(State(app): State<App>, client: Client, Json(req): Json<Register>) -> ApiResult<Response> {
    may_sign_up(&app, &client)?;
    let username = clean_username(&req.username)?;
    let display_name = users::clean_name(&req.display_name)?;
    check_new_password(&req.password)?;
    let password_hash = hash_password(req.password).await?;

    let mut tx = app.db.begin().await?;
    let user = create_account(&mut tx, &username, &display_name, Some(password_hash)).await?;
    tx.commit().await?;
    start_session(&app, user, &client).await
}

async fn login(
    State(app): State<App>,
    client: Client,
    headers: HeaderMap,
    Json(req): Json<Login>,
) -> ApiResult<Response> {
    let username = req.username.trim().trim_start_matches('@').to_lowercase();
    app.limiter.check(limiter::LOGIN_BY_IP, client.ip)?;
    app.limiter.check(limiter::LOGIN_BY_NAME, &username)?;

    let row: Option<(UserId, Option<String>)> =
        sqlx::query_as("select id, password_hash from users where username = $1")
            .bind(&username)
            .fetch_optional(&app.db)
            .await?;
    let (user, stored) = row.unzip();
    let stored = stored.flatten();
    match user {
        Some(user) if verify_password(req.password, stored).await? => {
            let connected = match req.connect_google {
                true => Some(google::connect_newcomer(&app, user, &headers).await?),
                false => None,
            };
            let session = start_session(&app, user, &client).await?;
            Ok((AppendHeaders(connected.map(|cookie| (header::SET_COOKIE, cookie))), session).into_response())
        }
        None if verify_password(String::new(), None).await? => unreachable!("the decoy never matches"),
        _ => {
            let message = t!("The username or password is not right");
            Err(ApiError::new(StatusCode::UNAUTHORIZED, "bad_credentials", message))
        }
    }
}

async fn start_session(app: &App, user: UserId, client: &Client) -> ApiResult<Response> {
    let session = open_session(app, user, client).await?;
    let me: Me = users::load_me(app, user).await?;
    Ok(([(header::SET_COOKIE, session)], Json(me)).into_response())
}

/// Signs this device in. The cookie has to go out with the answer.
pub async fn open_session(app: &App, user: UserId, client: &Client) -> ApiResult<HeaderValue> {
    let token = BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
    sqlx::query(
        "insert into sessions (id, user_id, token_hash, user_agent, ip, expires_at)
         values ($1, $2, $3, $4, $5, now() + make_interval(days => $6))",
    )
    .bind(Uuid::now_v7())
    .bind(user)
    .bind(hash_token(&token))
    .bind(&client.user_agent)
    .bind(client.ip.to_string())
    .bind(SESSION_DAYS as i32)
    .execute(&app.db)
    .await?;
    Ok(cookie(app, COOKIE, &token, SESSION_DAYS * 86_400, "Strict"))
}

/// Nothing but the browser gets to see it, and it never leaves an https:// address in the open.
pub fn cookie(app: &App, name: &str, value: &str, max_age: i64, same_site: &str) -> HeaderValue {
    let secure = if app.config.is_https() { "; Secure" } else { "" };
    format!("{name}={value}; Path=/; HttpOnly; SameSite={same_site}; Max-Age={max_age}{secure}")
        .parse()
        .expect("everything we put into cookies is plain base64url")
}

async fn logout(State(app): State<App>, auth: Auth) -> ApiResult<Response> {
    end_session(&app, auth.user, auth.session).await?;
    Ok(([(header::SET_COOKIE, cookie(&app, COOKIE, "", 0, "Strict"))], StatusCode::NO_CONTENT).into_response())
}

async fn end_session(app: &App, user: UserId, session: SessionId) -> ApiResult<()> {
    let mut tx = app.db.begin().await?;
    secret::before_sign_out(&mut tx, &[session]).await?;
    let gone = sqlx::query("delete from sessions where id = $1 and user_id = $2")
        .bind(session)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(ApiError::not_found(t!("This device was not found")));
    }
    bus::publish(&mut tx, &Note::Kick { session }).await?;
    tx.commit().await?;
    Ok(())
}

async fn my_logins(State(app): State<App>, auth: Auth) -> ApiResult<Json<MyLogins>> {
    let google = sqlx::query_scalar("select email from google_accounts where user_id = $1")
        .bind(auth.user)
        .fetch_optional(&app.db)
        .await?;
    let password = stored_password(&app, auth.user).await?.is_some();
    Ok(Json(MyLogins { password, google, google_offered: app.config.google.is_some() }))
}

async fn change_password(
    State(app): State<App>,
    auth: Auth,
    headers: HeaderMap,
    Json(req): Json<ChangePassword>,
) -> ApiResult<StatusCode> {
    app.limiter.check(limiter::LOGIN_BY_NAME, auth.user)?;
    check_new_password(&req.new)?;
    match stored_password(&app, auth.user).await? {
        // Nothing to compare with. But a device that was left open is not enough to lock its owner out.
        None => google::check_shown(&app, auth.user, &headers).await?,
        stored => {
            if !verify_password(req.current, stored).await? {
                let message = t!("The current password is not right");
                return Err(ApiError::new(StatusCode::FORBIDDEN, "bad_credentials", message));
            }
        }
    }
    let hashed = hash_password(req.new).await?;

    // A new password signs out every other device, in case it was changed because the old one leaked.
    let mut tx = app.db.begin().await?;
    sqlx::query("update users set password_hash = $2 where id = $1")
        .bind(auth.user)
        .bind(hashed)
        .execute(&mut *tx)
        .await?;
    let others: Vec<SessionId> = sqlx::query_scalar("select id from sessions where user_id = $1 and id <> $2")
        .bind(auth.user)
        .bind(auth.session)
        .fetch_all(&mut *tx)
        .await?;
    secret::before_sign_out(&mut tx, &others).await?;
    sqlx::query("delete from sessions where id = any($1)").bind(&others).execute(&mut *tx).await?;
    for session in others {
        bus::publish(&mut tx, &Note::Kick { session }).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_sessions(State(app): State<App>, auth: Auth) -> ApiResult<Json<Vec<SessionInfo>>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        id: SessionId,
        user_agent: String,
        ip: String,
        created_at: DateTime<Utc>,
        last_used_at: DateTime<Utc>,
    }

    let rows: Vec<Row> = sqlx::query_as(
        "select id, user_agent, ip, created_at, last_used_at from sessions
         where user_id = $1 and expires_at > now() order by last_used_at desc",
    )
    .bind(auth.user)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|row| SessionInfo {
                id: row.id,
                device: device_name(&row.user_agent),
                ip: row.ip,
                created_at: millis(row.created_at),
                last_used_at: millis(row.last_used_at),
                current: row.id == auth.session,
            })
            .collect(),
    ))
}

async fn revoke_session(
    State(app): State<App>,
    auth: Auth,
    Path(session): Path<SessionId>,
) -> ApiResult<StatusCode> {
    end_session(&app, auth.user, session).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_devices_in_plain_words() {
        let chrome = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
        assert_eq!(device_name(chrome), "Chrome on Windows");
        assert_eq!(device_name(&format!("{chrome} Edg/140.0")), "Edge on Windows");
        let iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 19_0 like Mac OS X) AppleWebKit/605.1.15 Version/19.0 Mobile/15E148 Safari/604.1";
        assert_eq!(device_name(iphone), "Safari on iPhone");
        assert_eq!(device_name("curl/8.0"), "Unknown device");
    }

    #[test]
    fn finds_the_token_among_other_cookies() {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, "a=1; hubbub_session=abc-_9; hubbub_session_x=zzz".parse().unwrap());
        assert_eq!(token_from(&headers), Some("abc-_9"));
        headers.insert(header::AUTHORIZATION, "Bearer xyz".parse().unwrap());
        assert_eq!(token_from(&headers), Some("xyz"));
        assert_eq!(token_from(&HeaderMap::new()), None);
    }
}
