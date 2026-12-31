//! What bots say by themselves, at the same time on some days of the week.

use axum::{
    extract::{Path, State},
    http::StatusCode,
};
use hubbub_protocol::{
    ChatId, UserId, Uuid,
    bot::{Bot, SetAlarm, fill},
    limits,
};

use super::{load_one, require_owner};
use crate::{
    auth::Auth,
    chats::Access,
    error::{ApiError, ApiResult, Json},
    messages::{self, Draft},
    state::App,
};

/// Returns the text without the spaces around it.
async fn check(app: &App, owner: UserId, bot: UserId, alarm: &SetAlarm) -> ApiResult<String> {
    require_owner(app, owner, bot).await?;
    let body = alarm.body.trim();
    if body.is_empty() {
        return Err(ApiError::invalid(t!("Write what the bot should say")));
    }
    if body.chars().count() > limits::BOT_TEXT_MAX {
        let max = limits::BOT_TEXT_MAX;
        return Err(ApiError::invalid(t!("An answer can have {max} characters at most", max)));
    }
    if !(0..1_440).contains(&alarm.minute) || !(1..128).contains(&alarm.days) {
        return Err(ApiError::invalid(t!("Pick a time and at least one day")));
    }
    // Whoever is not in a chat has nothing to say there, not even through a bot.
    Access::load(&app.db, alarm.chat_id, owner).await?;
    let there = Access::load(&app.db, alarm.chat_id, bot).await;
    let access = there.map_err(|_| ApiError::invalid(t!("Add the bot to this chat first")))?;
    if !access.can_post() {
        return Err(ApiError::invalid(t!("Make the bot an admin first. Only admins can post in this channel")));
    }
    Ok(body.to_owned())
}

/// PostgreSQL knows every time zone and all their clock changes.
fn wrong_zone(error: sqlx::Error) -> ApiError {
    match error.as_database_error().and_then(|e| e.code()) {
        Some(code) if code == "22023" => ApiError::invalid(t!("This time zone is not known here")),
        _ => error.into(),
    }
}

pub async fn create(
    State(app): State<App>,
    auth: Auth,
    Path(bot): Path<UserId>,
    Json(req): Json<SetAlarm>,
) -> ApiResult<Json<Bot>> {
    let body = check(&app, auth.user, bot, &req).await?;
    let count: i64 = sqlx::query_scalar("select count(*) from bot_alarms where bot_id = $1")
        .bind(bot)
        .fetch_one(&app.db)
        .await?;
    if count >= limits::BOT_ALARMS_MAX as i64 {
        let max = limits::BOT_ALARMS_MAX;
        return Err(ApiError::invalid(t!("A bot can have {max} fixed times at most", max)));
    }
    sqlx::query(
        "insert into bot_alarms (id, bot_id, chat_id, body, minute, days, zone, next_at)
         values ($1, $2, $3, $4, $5, $6, $7, next_ring($5, $6, $7, now()))",
    )
    .bind(Uuid::now_v7())
    .bind(bot)
    .bind(req.chat_id)
    .bind(body)
    .bind(req.minute)
    .bind(req.days)
    .bind(&req.zone)
    .execute(&app.db)
    .await
    .map_err(wrong_zone)?;
    load_one(&app, auth.user, bot).await.map(Json)
}

pub async fn change(
    State(app): State<App>,
    auth: Auth,
    Path((bot, alarm)): Path<(UserId, Uuid)>,
    Json(req): Json<SetAlarm>,
) -> ApiResult<Json<Bot>> {
    let body = check(&app, auth.user, bot, &req).await?;
    sqlx::query(
        "update bot_alarms set chat_id = $3, body = $4, minute = $5, days = $6, zone = $7,
                next_at = next_ring($5, $6, $7, now())
         where id = $1 and bot_id = $2",
    )
    .bind(alarm)
    .bind(bot)
    .bind(req.chat_id)
    .bind(body)
    .bind(req.minute)
    .bind(req.days)
    .bind(&req.zone)
    .execute(&app.db)
    .await
    .map_err(wrong_zone)?;
    load_one(&app, auth.user, bot).await.map(Json)
}

pub async fn remove(
    State(app): State<App>,
    auth: Auth,
    Path((bot, alarm)): Path<(UserId, Uuid)>,
) -> ApiResult<StatusCode> {
    require_owner(&app, auth.user, bot).await?;
    sqlx::query("delete from bot_alarms where id = $1 and bot_id = $2")
        .bind(alarm)
        .bind(bot)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Says everything whose time has come.
pub async fn ring(app: &App) -> ApiResult<()> {
    loop {
        let mut tx = app.db.begin().await?;
        let due: Option<(Uuid, UserId, ChatId, String, bool)> = sqlx::query_as(
            "select id, bot_id, chat_id, body, next_at > now() - interval '30 minutes' from bot_alarms
             where next_at <= now() order by next_at limit 1 for update skip locked",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some((alarm, bot, chat, body, fresh)) = due else { return Ok(()) };
        match Access::load(&mut *tx, chat, bot).await {
            // After a night without power, nobody needs to hear yesterday's reminders.
            Ok(access) => {
                sqlx::query("update bot_alarms set next_at = next_ring(minute, days, zone, now()) where id = $1")
                    .bind(alarm)
                    .execute(&mut *tx)
                    .await?;
                if fresh && access.can_post() {
                    let body = fill(&body, "", &access.title);
                    let draft = Draft { chat, sender: Some(bot), body, ..Draft::default() };
                    messages::insert(&mut tx, draft).await?;
                }
            }
            // The bot is not there any more.
            Err(_) => {
                sqlx::query("delete from bot_alarms where id = $1").bind(alarm).execute(&mut *tx).await?;
            }
        }
        tx.commit().await?;
    }
}
