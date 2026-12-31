//! Bots with a program of their own.
//!
//! A program has a key, and with it the bot's place in its chats: it uses the same addresses as the app, as far as
//! [`is_open`] lets it. It hears about messages by asking again and again, or at a webhook.

use std::time::Duration;

use axum::{
    extract::{Path, Query, State},
    http::{Method, StatusCode, request::Parts},
};
use base64::prelude::*;
use hubbub_protocol::{
    UserId, Uuid,
    bot::{BotKey, KEY_PREFIX, News, Update, WebhookAnswer},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use sqlx::types::Json as Sql;
use tokio::time::{Instant, timeout_at};

use super::{
    require_owner,
    work::{Speaker, Spot, relief, speak, trouble},
};
use crate::{
    auth::Auth,
    bus::Note,
    error::{ApiError, ApiResult, Json},
    locale,
    state::App,
};

/// How long a program can wait for news in one request, in seconds.
const WAIT_MAX: u64 = 50;
const AT_ONCE: i64 = 100;
/// The longest answer of a webhook that is read.
const ANSWER_MAX: usize = 64 * 1024;

fn fingerprint(key: &str) -> Vec<u8> {
    Sha256::digest(key.as_bytes()).to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub async fn make_key(State(app): State<App>, auth: Auth, Path(bot): Path<UserId>) -> ApiResult<Json<BotKey>> {
    require_owner(&app, auth.user, bot).await?;
    let key = format!("{KEY_PREFIX}{}", BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()));
    sqlx::query("update bots set token_hash = $2 where user_id = $1")
        .bind(bot)
        .bind(fingerprint(&key))
        .execute(&app.db)
        .await?;
    Ok(Json(BotKey { key }))
}

pub async fn drop_key(State(app): State<App>, auth: Auth, Path(bot): Path<UserId>) -> ApiResult<StatusCode> {
    require_owner(&app, auth.user, bot).await?;
    sqlx::query("update bots set token_hash = null, webhook = null where user_id = $1")
        .bind(bot)
        .execute(&app.db)
        .await?;
    sqlx::query("delete from bot_updates where bot_id = $1").bind(bot).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn check_webhook(app: &App, bot: UserId, address: &str) -> ApiResult<String> {
    let address = app.outbound.check(address)?;
    let has_key: bool = sqlx::query_scalar("select token_hash is not null from bots where user_id = $1")
        .bind(bot)
        .fetch_one(&app.db)
        .await?;
    if !has_key {
        return Err(ApiError::invalid(t!("Make a key first. With it, your program can tell who is calling")));
    }
    Ok(address.into())
}

// ---- What a program can do ----

/// Signs a program in as its bot.
pub async fn sign_in(app: &App, parts: &Parts, key: &str) -> ApiResult<Auth> {
    if !is_open(&parts.method, parts.uri.path()) {
        return Err(ApiError::forbidden(t!("Bots cannot do this")));
    }
    let bot: Option<UserId> = sqlx::query_scalar("select user_id from bots where token_hash = $1")
        .bind(fingerprint(key))
        .fetch_optional(&app.db)
        .await?;
    let auth = Auth { user: bot.ok_or_else(ApiError::unauthorized)?, session: Uuid::nil() };
    if parts.method.is_safe() && is_closed_chat(app, parts.uri.path()).await? {
        return Err(ApiError::forbidden(t!("The admins of this chat do not let bots read along")));
    }
    Ok(auth)
}

/// Where the admins do not let AI and plugins read along, a program only gets what its bot is told.
async fn is_closed_chat(app: &App, path: &str) -> ApiResult<bool> {
    let path: Vec<&str> = path.trim_matches('/').split('/').collect();
    let (id, sql) = match path.as_slice() {
        ["chats", id, "messages" | "pins" | "files"] => (id, "select not ai_allowed from chats where id = $1"),
        ["messages", id, ..] => {
            (id, "select not c.ai_allowed from messages m join chats c on c.id = m.chat_id where m.id = $1")
        }
        _ => return Ok(false),
    };
    let Ok(id) = id.parse::<Uuid>() else { return Ok(false) };
    Ok(sqlx::query_scalar(sql).bind(id).fetch_optional(&app.db).await?.unwrap_or(false))
}

/// Reading and writing where the bot is, and nothing else: no new chats, no looking for people, no settings.
fn is_open(method: &Method, path: &str) -> bool {
    let path: Vec<&str> = path.trim_matches('/').split('/').collect();
    match method.as_str() {
        "GET" | "HEAD" => matches!(
            path.as_slice(),
            ["me" | "chats"]
                | ["bot", "updates"]
                | ["chats", _]
                | ["chats", _, "messages" | "members" | "pins" | "files"]
                | ["messages" | "users" | "files", _]
                | ["messages", _, "thread"]
                | ["files", _, "thumb"]
        ),
        "POST" => {
            matches!(path.as_slice(), ["files"] | ["files", _, "complete"] | ["chats", _, "messages" | "read"])
        }
        "PUT" => matches!(path.as_slice(), ["files", _, "content"] | ["messages", _, "reactions", _]),
        "PATCH" => matches!(path.as_slice(), ["messages", _]),
        "DELETE" => matches!(path.as_slice(), ["messages", _] | ["messages", _, "reactions", _]),
        _ => false,
    }
}

// ---- What a program hears ----

/// Passes something on to the program behind a bot, if there is one.
pub async fn tell(app: &App, bot: &Speaker, spot: Spot, news: News) -> ApiResult<()> {
    let Some(key) = &bot.token_hash else { return Ok(()) };
    if let Some(address) = &bot.webhook {
        let id: i64 = sqlx::query_scalar("select nextval(pg_get_serial_sequence('bot_updates', 'id'))")
            .fetch_one(&app.db)
            .await?;
        let (app, id_of_bot, address, key) = (app.clone(), bot.me.id, address.clone(), hex(key));
        tokio::spawn(locale::keep(async move {
            deliver(&app, id_of_bot, &address, &key, spot, Update { id, news }).await;
        }));
        return Ok(());
    }
    sqlx::query("insert into bot_updates (bot_id, data) values ($1, $2)")
        .bind(bot.me.id)
        .bind(Sql(news))
        .execute(&app.db)
        .await?;
    app.tell(Note::BotNews { bot: bot.me.id }).await;
    Ok(())
}

#[derive(Deserialize)]
pub struct Wanted {
    /// Everything up to this one has arrived and can be forgotten.
    #[serde(default)]
    after: i64,
    /// How many seconds to wait when there is nothing yet.
    #[serde(default)]
    wait: u64,
}

pub async fn updates(
    State(app): State<App>,
    auth: Auth,
    Query(wanted): Query<Wanted>,
) -> ApiResult<Json<Vec<Update>>> {
    // People have a session. This is only for programs, which have none.
    if !auth.is_program() {
        return Err(ApiError::forbidden(t!("Only the program behind a bot can ask for this")));
    }
    sqlx::query("delete from bot_updates where bot_id = $1 and id <= $2")
        .bind(auth.user)
        .bind(wanted.after)
        .execute(&app.db)
        .await?;
    // From now on nothing can slip through between looking and waiting.
    let mut news = app.bot_news.subscribe();
    let until = Instant::now() + Duration::from_secs(wanted.wait.min(WAIT_MAX));
    loop {
        let rows: Vec<(i64, Sql<News>)> =
            sqlx::query_as("select id, data from bot_updates where bot_id = $1 and id > $2 order by id limit $3")
                .bind(auth.user)
                .bind(wanted.after)
                .bind(AT_ONCE)
                .fetch_all(&app.db)
                .await?;
        if !rows.is_empty() {
            return Ok(Json(rows.into_iter().map(|(id, Sql(news))| Update { id, news }).collect()));
        }
        loop {
            match timeout_at(until, news.recv()).await {
                Err(_) => return Ok(Json(Vec::new())),
                Ok(Ok(bot)) if bot != auth.user => {}
                // Too much was going on to follow all of it, or there is something: look again.
                Ok(_) => break,
            }
        }
    }
}

/// Calls a webhook, a few times if it has to be. What it answers is written into the chat.
async fn deliver(app: &App, bot: UserId, address: &str, key: &str, spot: Spot, update: Update) {
    let mut problem = String::new();
    for pause in [0, 1, 5] {
        tokio::time::sleep(Duration::from_secs(pause)).await;
        match call(app, address, key, &update).await {
            Ok(answer) => {
                let done = async {
                    relief(app, bot).await?;
                    match Speaker::load(app, bot).await? {
                        Some(bot) => speak(app, &bot, spot, answer).await,
                        None => Ok(()),
                    }
                };
                if let Err(error) = done.await {
                    tracing::warn!(%bot, ?error, "cannot pass on what a webhook says");
                }
                return;
            }
            Err(why) => problem = why,
        }
    }
    let error = ApiError::invalid(t!("Your program did not take a message: {why}", why = problem));
    if let Err(error) = trouble(app, bot, &error).await {
        tracing::warn!(%bot, ?error, "cannot leave a note about a webhook");
    }
}

async fn call(app: &App, address: &str, key: &str, update: &Update) -> Result<String, String> {
    use aws_lc_rs::hmac::{HMAC_SHA256, Key, sign};

    let address = app.outbound.check(address).map_err(|error| error.message.into_owned())?;
    let body = serde_json::to_vec(update).map_err(|error| error.to_string())?;
    let signature = sign(&Key::new(HMAC_SHA256, key.as_bytes()), &body);
    let request = app
        .outbound
        .client()
        .post(address)
        .timeout(Duration::from_secs(15))
        .header("content-type", "application/json")
        .header("x-hubbub-signature", format!("sha256={}", hex(signature.as_ref())))
        .body(body);
    let mut response = request.send().await.map_err(|error| {
        if error.is_timeout() { t!("it took too long").to_owned() } else { t!("nobody answers there").to_owned() }
    })?;
    if !response.status().is_success() {
        return Err(t!("it answered with error code {code}", code = response.status().as_u16()));
    }
    let mut answer = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        answer.extend_from_slice(&chunk);
        if answer.len() > ANSWER_MAX {
            return Ok(String::new());
        }
    }
    // Most webhooks only say that they are fine.
    Ok(serde_json::from_slice::<WebhookAnswer>(&answer).unwrap_or_default().body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_stay_in_the_chats_of_their_bot() {
        let open = |method: &str, path: &str| is_open(&method.parse().unwrap(), path);
        for (method, path) in [
            ("GET", "/me"),
            ("GET", "/bot/updates"),
            ("GET", "/chats/1/messages"),
            ("POST", "/chats/1/messages"),
            ("PATCH", "/messages/1"),
            ("PUT", "/messages/1/reactions/%F0%9F%91%8D"),
            ("PUT", "/files/1/content"),
        ] {
            assert!(open(method, path), "{method} {path}");
        }
        for (method, path) in [
            ("PATCH", "/me"),
            ("POST", "/me/password"),
            ("GET", "/me/logins"),
            ("GET", "/users"),
            ("POST", "/chats"),
            ("POST", "/chats/direct/1"),
            ("POST", "/chats/1/members"),
            ("DELETE", "/chats/1"),
            ("PATCH", "/chats/1"),
            ("GET", "/ws"),
            ("GET", "/sessions"),
            ("GET", "/bots"),
            ("POST", "/bots/1/key"),
            ("POST", "/ai/runs"),
            ("GET", "/chats/1/messages/../../me"),
        ] {
            assert!(!open(method, path), "{method} {path}");
        }
    }

    #[test]
    fn keys_are_known_by_their_fingerprint() {
        assert_eq!(hex(&fingerprint("abc"))[..16], *"ba7816bf8f01cfea");
    }
}
