//! Calls: who is in them, and passing on what their devices need to find each other. Sound and pictures go directly from
//! device to device, or through [`crate::relay`] where that does not work.

use std::collections::HashSet;

use anyhow::anyhow;
use aws_lc_rs::hmac;
use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use base64::prelude::*;
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    ChatId, FileId, UserId, Uuid,
    call::{
        Call, CallId, IceServer, JoinCall, JoinedCall, LeaveCall, RING_SECONDS, SEATS_MAX, Seat, SeatId,
        SendSignal, Sending,
    },
    chat::{ChatKind, SystemNote},
    event::ServerFrame,
    user::UserBrief,
};
use sqlx::{FromRow, PgConnection, PgExecutor};

use crate::{
    auth::Auth,
    bus::{self, Note},
    chats::Access,
    error::{ApiError, ApiResult, Json},
    limiter,
    messages::{self, Draft},
    push,
    state::{App, millis},
};

/// How long the password for the relay works.
const RELAY_HOURS: i64 = 12;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/calls", get(running))
        .route("/chats/{id}/call", post(join))
        .route("/calls/{id}/signal", post(pass_on))
        .route("/calls/{id}/seats/{seat}", patch(change))
        .route("/calls/{id}/leave", post(leave))
        .route("/calls/{id}/decline", post(decline))
}

#[derive(FromRow)]
struct CallRow {
    id: CallId,
    chat_id: ChatId,
    kind: String,
    started_by: UserId,
    video: bool,
    started_at: DateTime<Utc>,
    answered_at: Option<DateTime<Utc>>,
}

#[derive(FromRow)]
struct SeatRow {
    id: SeatId,
    user_id: UserId,
    username: String,
    display_name: String,
    avatar_id: Option<FileId>,
    sound: bool,
    camera: bool,
    screen: bool,
}

async fn seats(db: impl PgExecutor<'_>, call: CallId) -> sqlx::Result<Vec<Seat>> {
    let rows: Vec<SeatRow> = sqlx::query_as(
        "select s.id, s.user_id, u.username, u.display_name, u.avatar_id, s.sound, s.camera, s.screen
         from call_seats s join users u on u.id = s.user_id where s.call_id = $1 order by s.joined_at, s.id",
    )
    .bind(call)
    .fetch_all(db)
    .await?;
    let seat = |r: SeatRow| Seat {
        id: r.id,
        user: UserBrief {
            id: r.user_id,
            username: r.username,
            name: r.display_name,
            avatar: r.avatar_id,
            bot: false,
        },
        on: Sending { sound: r.sound, camera: r.camera, screen: r.screen },
    };
    Ok(rows.into_iter().map(seat).collect())
}

impl CallRow {
    /// The call that is going on in a chat.
    async fn in_chat(conn: &mut PgConnection, chat: ChatId) -> sqlx::Result<Option<Self>> {
        sqlx::query_as(
            "select c.id, c.chat_id, h.kind, c.started_by, c.video, c.started_at, c.answered_at
             from calls c join chats h on h.id = c.chat_id where c.chat_id = $1 and c.ended_at is null",
        )
        .bind(chat)
        .fetch_optional(conn)
        .await
    }

    fn is_direct(&self) -> bool {
        self.kind == ChatKind::Direct.as_str()
    }

    fn with(&self, seats: Vec<Seat>) -> Call {
        Call {
            id: self.id,
            chat_id: self.chat_id,
            video: self.video,
            started_by: self.started_by,
            started_at: millis(self.started_at),
            answered_at: self.answered_at.map(millis),
            seats,
        }
    }
}

/// Everything that changes a call waits here, so that two changes never cross. It is the lock that messages take too.
async fn lock(conn: &mut PgConnection, chat: ChatId) -> sqlx::Result<()> {
    sqlx::query("select from chats where id = $1 for update").bind(chat).execute(conn).await.map(drop)
}

async fn tell(conn: &mut PgConnection, chat: ChatId, call: Option<Call>) -> sqlx::Result<()> {
    let frame = ServerFrame::Call { chat_id: chat, call: call.map(Box::new) };
    bus::publish(conn, &Note::Members { chat, except: None, frame }).await
}

/// All calls that are going on in my chats, for a device that has just connected.
async fn running(State(app): State<App>, auth: Auth) -> ApiResult<Json<Vec<Call>>> {
    let rows: Vec<CallRow> = sqlx::query_as(
        "select c.id, c.chat_id, h.kind, c.started_by, c.video, c.started_at, c.answered_at
         from calls c join chats h on h.id = c.chat_id
         join chat_members m on m.chat_id = c.chat_id and m.user_id = $1 where c.ended_at is null",
    )
    .bind(auth.user)
    .fetch_all(&app.db)
    .await?;
    let mut calls = Vec::new();
    for row in rows {
        calls.push(row.with(seats(&app.db, row.id).await?));
    }
    Ok(Json(calls))
}

async fn join(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
    Json(req): Json<JoinCall>,
) -> ApiResult<Json<JoinedCall>> {
    app.limiter.check(limiter::CALL, auth.user)?;
    let access = Access::load(&app.db, chat, auth.user).await?;
    if !matches!(access.kind, ChatKind::Direct | ChatKind::Group) {
        return Err(ApiError::invalid(t!("You can call people and groups")));
    }
    let to_a_bot: bool =
        sqlx::query_scalar("select exists (select 1 from chat_members where chat_id = $1 and bot) and $2")
            .bind(chat)
            .bind(access.kind == ChatKind::Direct)
            .fetch_one(&app.db)
            .await?;
    if to_a_bot {
        return Err(ApiError::invalid(t!("Bots cannot take calls")));
    }

    let mut tx = app.db.begin().await?;
    lock(&mut tx, chat).await?;
    let before = CallRow::in_chat(&mut tx, chat).await?;
    let begins = before.is_none();
    if begins {
        sqlx::query("insert into calls (id, chat_id, started_by, video) values ($1, $2, $3, $4)")
            .bind(Uuid::now_v7())
            .bind(chat)
            .bind(auth.user)
            .bind(req.video)
            .execute(&mut *tx)
            .await?;
    }
    let mut row = CallRow::in_chat(&mut tx, chat).await?.ok_or_else(|| anyhow!("the call is gone"))?;
    let taken = seats(&mut *tx, row.id).await?;
    if taken.len() >= SEATS_MAX && taken.iter().all(|s| s.id != req.seat) {
        return Err(ApiError::invalid(t!("This call is full. {max} devices can take part", max = SEATS_MAX)));
    }
    // A device that lost its network for a while takes the same seat again.
    let seated = sqlx::query(
        "insert into call_seats (id, call_id, user_id, sound, camera, screen) values ($1, $2, $3, $4, $5, $6)
         on conflict (id) do update set seen_at = now(), sound = $4, camera = $5, screen = $6
         where call_seats.call_id = $2 and call_seats.user_id = $3",
    )
    .bind(req.seat)
    .bind(row.id)
    .bind(auth.user)
    .bind(req.on.sound)
    .bind(req.on.camera)
    .bind(req.on.screen)
    .execute(&mut *tx)
    .await?;
    if seated.rows_affected() == 0 {
        return Err(ApiError::invalid(t!("This call cannot be joined like this")));
    }
    if row.answered_at.is_none() && taken.iter().any(|s| s.user.id != auth.user) {
        row.answered_at =
            sqlx::query_scalar("update calls set answered_at = now() where id = $1 returning answered_at")
                .bind(row.id)
                .fetch_one(&mut *tx)
                .await?;
    }
    let call = row.with(seats(&mut *tx, row.id).await?);
    tell(&mut tx, chat, Some(call.clone())).await?;
    tx.commit().await?;

    if begins && row.is_direct() {
        push::ring(&app, &call);
    }
    Ok(Json(JoinedCall {
        ice: ice_servers(&app, req.seat),
        relay_only: app.config.calls.relay_only,
        through_server: app.config.calls.through_server,
        call,
    }))
}

/// Where devices can ask for a way to each other. The password for the relay is made for one seat and stops working by
/// itself, the way coturn wants it (`use-auth-secret`).
fn ice_servers(app: &App, seat: SeatId) -> Vec<IceServer> {
    let calls = &app.config.calls;
    let mut servers = Vec::new();
    if !calls.stun.is_empty() && !calls.relay_only {
        servers.push(IceServer { urls: calls.stun.clone(), username: None, credential: None });
    }
    if !calls.turn.is_empty() {
        let username = format!("{}:{seat}", Utc::now().timestamp() + RELAY_HOURS * 3_600);
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, calls.turn_secret.as_bytes());
        let credential = BASE64_STANDARD.encode(hmac::sign(&key, username.as_bytes()));
        servers.push(IceServer {
            urls: calls.turn.clone(),
            username: Some(username),
            credential: Some(credential),
        });
    }
    servers
}

async fn pass_on(
    State(app): State<App>,
    auth: Auth,
    Path(call): Path<CallId>,
    Json(req): Json<SendSignal>,
) -> ApiResult<StatusCode> {
    app.limiter.check(limiter::SIGNAL, auth.user)?;
    let to: Option<UserId> = sqlx::query_scalar(
        "select t.user_id from call_seats f join call_seats t on t.call_id = f.call_id
         where f.id = $1 and f.user_id = $2 and f.call_id = $3 and t.id = $4",
    )
    .bind(req.from)
    .bind(auth.user)
    .bind(call)
    .bind(req.to)
    .fetch_optional(&app.db)
    .await?;
    let to = to.ok_or_else(over)?;
    let frame = ServerFrame::Signal { call, from: req.from, to: req.to, signal: req.signal };
    app.tell_people(vec![to], frame).await;
    Ok(StatusCode::NO_CONTENT)
}

fn over() -> ApiError {
    ApiError::not_found(t!("This call is over"))
}

/// The chat of a call that I may know about.
async fn chat_of(app: &App, call: CallId, user: UserId) -> ApiResult<ChatId> {
    sqlx::query_scalar(
        "select c.chat_id from calls c join chat_members m on m.chat_id = c.chat_id and m.user_id = $2
         where c.id = $1 and c.ended_at is null",
    )
    .bind(call)
    .bind(user)
    .fetch_optional(&app.db)
    .await?
    .ok_or_else(over)
}

/// Turned the microphone, the camera or the screen on or off.
async fn change(
    State(app): State<App>,
    auth: Auth,
    Path((id, seat)): Path<(CallId, SeatId)>,
    Json(on): Json<Sending>,
) -> ApiResult<StatusCode> {
    app.limiter.check(limiter::SIGNAL, auth.user)?;
    let chat = chat_of(&app, id, auth.user).await?;
    let mut tx = app.db.begin().await?;
    lock(&mut tx, chat).await?;
    let changed = sqlx::query(
        "update call_seats set sound = $4, camera = $5, screen = $6, seen_at = now()
         where id = $1 and call_id = $2 and user_id = $3",
    )
    .bind(seat)
    .bind(id)
    .bind(auth.user)
    .bind(on.sound)
    .bind(on.camera)
    .bind(on.screen)
    .execute(&mut *tx)
    .await?;
    if changed.rows_affected() == 0 {
        return Err(over());
    }
    if let Some(row) = CallRow::in_chat(&mut tx, chat).await? {
        let seats = seats(&mut *tx, row.id).await?;
        tell(&mut tx, chat, Some(row.with(seats))).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn leave(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<CallId>,
    Json(req): Json<LeaveCall>,
) -> ApiResult<StatusCode> {
    // It may have ended by itself in the meantime.
    let Ok(chat) = chat_of(&app, id, auth.user).await else { return Ok(StatusCode::NO_CONTENT) };
    let mut tx = app.db.begin().await?;
    lock(&mut tx, chat).await?;
    let left = sqlx::query("delete from call_seats where id = $1 and call_id = $2 and user_id = $3")
        .bind(req.seat)
        .bind(id)
        .bind(auth.user)
        .execute(&mut *tx)
        .await?;
    if left.rows_affected() > 0 {
        settle(&mut tx, chat).await?;
    }
    tx.commit().await?;
    if left.rows_affected() > 0 {
        app.relay.put_out(id, req.seat);
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Says no to a call from one person. In groups, the others go on without me.
async fn decline(State(app): State<App>, auth: Auth, Path(id): Path<CallId>) -> ApiResult<StatusCode> {
    let Ok(chat) = chat_of(&app, id, auth.user).await else { return Ok(StatusCode::NO_CONTENT) };
    let mut tx = app.db.begin().await?;
    lock(&mut tx, chat).await?;
    if let Some(row) = CallRow::in_chat(&mut tx, chat).await?
        && row.is_direct()
        && row.answered_at.is_none()
        && row.started_by != auth.user
    {
        end(&mut tx, &row).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// After somebody left: ends the call when nobody is there to talk to, or tells everyone who is still in it. The chat has to
/// be locked.
async fn settle(conn: &mut PgConnection, chat: ChatId) -> ApiResult<()> {
    let Some(row) = CallRow::in_chat(conn, chat).await? else { return Ok(()) };
    let seats = seats(&mut *conn, row.id).await?;
    let people: HashSet<UserId> = seats.iter().map(|s| s.user.id).collect();
    // In a group, others can come in at any time.
    let alone = row.is_direct()
        && if row.answered_at.is_some() { people.len() < 2 } else { !people.contains(&row.started_by) };
    if seats.is_empty() || alone {
        end(conn, &row).await
    } else {
        Ok(tell(conn, chat, Some(row.with(seats))).await?)
    }
}

async fn end(conn: &mut PgConnection, row: &CallRow) -> ApiResult<()> {
    let there: Vec<UserId> = sqlx::query_scalar("delete from call_seats where call_id = $1 returning user_id")
        .bind(row.id)
        .fetch_all(&mut *conn)
        .await?;
    sqlx::query("update calls set ended_at = now() where id = $1").bind(row.id).execute(&mut *conn).await?;
    tell(conn, row.chat_id, None).await?;

    let millis = row.answered_at.map(|since| (Utc::now() - since).num_milliseconds());
    let draft = Draft {
        chat: row.chat_id,
        sender: Some(row.started_by),
        system: Some(SystemNote::Call { video: row.video, millis }),
        ..Draft::default()
    };
    let message = messages::insert(conn, draft).await?;
    if millis.is_some() {
        // For those who were in it until now, the note is no news.
        sqlx::query(
            "update chat_members set last_read_seq = $3
             where chat_id = $1 and user_id = any($2) and last_read_seq = $3 - 1",
        )
        .bind(row.chat_id)
        .bind(there)
        .bind(message.seq)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Whether this device of this person is in the call right now.
pub async fn is_seated(app: &App, call: CallId, seat: SeatId, user: UserId) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "select exists (select 1 from call_seats s join calls c on c.id = s.call_id
         where s.id = $1 and s.call_id = $2 and s.user_id = $3 and c.ended_at is null)",
    )
    .bind(seat)
    .bind(call)
    .bind(user)
    .fetch_one(&app.db)
    .await
}

/// A device in a call says that it is still there.
pub async fn beat(app: &App, user: UserId, seat: SeatId) -> sqlx::Result<()> {
    sqlx::query("update call_seats set seen_at = now() where id = $1 and user_id = $2")
        .bind(seat)
        .bind(user)
        .execute(&app.db)
        .await
        .map(drop)
}

/// Somebody who is no longer in the chat is not in its call either. The chat has to be locked.
pub async fn remove_person(conn: &mut PgConnection, chat: ChatId, user: UserId) -> ApiResult<()> {
    let gone = sqlx::query(
        "delete from call_seats s using calls c where c.id = s.call_id and c.chat_id = $1 and s.user_id = $2",
    )
    .bind(chat)
    .bind(user)
    .execute(&mut *conn)
    .await?;
    if gone.rows_affected() > 0 { settle(conn, chat).await } else { Ok(()) }
}

/// Clears seats of devices that vanished without a word, and calls that nobody answers.
pub async fn sweep(app: &App) -> ApiResult<()> {
    let stale: Vec<ChatId> = sqlx::query_scalar(
        "select chat_id from calls c where ended_at is null and (
            exists (select 1 from call_seats s where s.call_id = c.id and s.seen_at < now() - interval '45 seconds')
            or (answered_at is null and started_at < now() - make_interval(secs => $1)
                and exists (select 1 from chats h where h.id = c.chat_id and h.kind = 'direct')))",
    )
    .bind((RING_SECONDS + 10) as f64)
    .fetch_all(&app.db)
    .await?;
    for chat in stale {
        let mut tx = app.db.begin().await?;
        lock(&mut tx, chat).await?;
        let Some(row) = CallRow::in_chat(&mut tx, chat).await? else { continue };
        sqlx::query("delete from call_seats where call_id = $1 and seen_at < now() - interval '45 seconds'")
            .bind(row.id)
            .execute(&mut *tx)
            .await?;
        let rang_for = (Utc::now() - row.started_at).num_seconds();
        if row.is_direct() && row.answered_at.is_none() && rang_for >= RING_SECONDS + 10 {
            end(&mut tx, &row).await?;
        } else {
            settle(&mut tx, chat).await?;
        }
        tx.commit().await?;
    }
    Ok(())
}
