//! Secret chats: introduces two devices to each other and carries their sealed messages. It cannot read them, and forgets
//! them once they have arrived.

use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get, post},
};
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    FileId, SessionId, UserId, Uuid,
    event::ServerFrame,
    secret::{
        Arrived, Offer, Reply, SEALED_MAX, Sealed, SecretChat, SecretId, SendSealed, StartSecret, WAITING_MAX,
    },
    user::UserBrief,
};
use sqlx::{FromRow, PgConnection, types::Json as Sql};

use crate::{
    auth::Auth,
    bus::{self, Note},
    error::{ApiError, ApiResult, Json},
    limiter, push,
    state::{App, millis},
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/secret", get(list).post(start))
        .route("/secret/arrived", post(arrived))
        .route("/secret/{id}", delete(end))
        .route("/secret/{id}/accept", post(accept))
        .route("/secret/{id}/messages", post(carry))
}

fn over() -> ApiError {
    ApiError::not_found(t!("This secret chat is over"))
}

async fn tell(conn: &mut PgConnection, people: Vec<UserId>) -> sqlx::Result<()> {
    bus::publish(conn, &Note::People { to: people, frame: ServerFrame::SecretChanged }).await
}

/// The secret chats of this device with everything that waits for it, and the invitations that any of my devices can open.
async fn list(State(app): State<App>, auth: Auth) -> ApiResult<Json<Vec<SecretChat>>> {
    #[derive(FromRow)]
    struct Row {
        id: SecretId,
        mine: bool,
        peer_id: UserId,
        username: String,
        display_name: String,
        avatar_id: Option<FileId>,
        offer: Sql<Offer>,
        reply: Option<Sql<Reply>>,
        created_at: DateTime<Utc>,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "select c.id, c.from_session = $2 as mine, u.id as peer_id, u.username, u.display_name, u.avatar_id,
                c.offer, c.reply, c.created_at
         from secret_chats c
         join users u on u.id = case when c.from_session = $2 then c.to_user else c.from_user end
         where c.from_session = $2 or c.to_session = $2 or (c.to_user = $1 and c.to_session is null)
         order by c.created_at",
    )
    .bind(auth.user)
    .bind(auth.session)
    .fetch_all(&app.db)
    .await?;
    let waiting: Vec<(SecretId, Uuid, String, DateTime<Utc>)> = sqlx::query_as(
        "select chat_id, id, sealed, created_at from secret_messages where session_id = $1 order by number limit 500",
    )
    .bind(auth.session)
    .fetch_all(&app.db)
    .await?;
    let chats = rows.into_iter().map(|row| SecretChat {
        waiting: waiting
            .iter()
            .filter(|(chat, ..)| *chat == row.id)
            .map(|(_, id, text, at)| Sealed { id: *id, text: text.clone(), at: millis(*at) })
            .collect(),
        id: row.id,
        peer: UserBrief {
            id: row.peer_id,
            username: row.username,
            name: row.display_name,
            avatar: row.avatar_id,
            bot: false,
        },
        mine: row.mine,
        offer: row.offer.0,
        reply: row.reply.map(|r| r.0),
        created_at: millis(row.created_at),
    });
    Ok(Json(chats.collect()))
}

async fn start(State(app): State<App>, auth: Auth, Json(req): Json<StartSecret>) -> ApiResult<Json<SecretId>> {
    app.limiter.check(limiter::CREATE, auth.user)?;
    if req.offer.identity.len() > 200 || req.offer.once.len() > 200 {
        return Err(ApiError::invalid(t!("These are not keys")));
    }
    // Nobody can do this to strangers: the two have to have a chat already.
    let known: bool = sqlx::query_scalar(
        "select exists (select 1 from chats c
             join chat_members a on a.chat_id = c.id and a.user_id = $1
             join chat_members b on b.chat_id = c.id and b.user_id = $2 and not b.bot
             where c.kind = 'direct')",
    )
    .bind(auth.user)
    .bind(req.with)
    .fetch_one(&app.db)
    .await?;
    if !known || req.with == auth.user {
        return Err(ApiError::not_found(t!("This person was not found")));
    }
    let id = Uuid::now_v7();
    let mut tx = app.db.begin().await?;
    sqlx::query(
        "insert into secret_chats (id, from_user, from_session, to_user, offer) values ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(auth.user)
    .bind(auth.session)
    .bind(req.with)
    .bind(Sql(req.offer))
    .execute(&mut *tx)
    .await?;
    tell(&mut tx, vec![req.with]).await?;
    tx.commit().await?;
    push::invite(&app, id, auth.user, req.with);
    Ok(Json(id))
}

/// The first device that says yes gets the chat.
async fn accept(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<SecretId>,
    Json(req): Json<Reply>,
) -> ApiResult<StatusCode> {
    if req.identity.len() > 200 || req.hello.len() > SEALED_MAX {
        return Err(ApiError::invalid(t!("These are not keys")));
    }
    let mut tx = app.db.begin().await?;
    let from: Option<UserId> = sqlx::query_scalar(
        "update secret_chats set to_session = $3, reply = $4 where id = $1 and to_user = $2 and to_session is null
         returning from_user",
    )
    .bind(id)
    .bind(auth.user)
    .bind(auth.session)
    .bind(Sql(req))
    .fetch_optional(&mut *tx)
    .await?;
    let from = from
        .ok_or_else(|| ApiError::not_found(t!("This invitation was taken back, or opened on another device")))?;
    tell(&mut tx, vec![from, auth.user]).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn carry(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<SecretId>,
    Json(req): Json<SendSealed>,
) -> ApiResult<StatusCode> {
    app.limiter.check(limiter::SECRET, auth.user)?;
    if req.text.is_empty() || req.text.len() > SEALED_MAX {
        return Err(ApiError::invalid(t!("This message is too long")));
    }
    let other: Option<(UserId, SessionId)> = sqlx::query_as(
        "select case when from_session = $2 then to_user else from_user end,
                case when from_session = $2 then to_session else from_session end
         from secret_chats where id = $1 and to_session is not null and $2 in (from_session, to_session)",
    )
    .bind(id)
    .bind(auth.session)
    .fetch_optional(&app.db)
    .await?;
    let (user, session) = other.ok_or_else(over)?;
    let waiting: i64 = sqlx::query_scalar("select count(*) from secret_messages where session_id = $1")
        .bind(session)
        .fetch_one(&app.db)
        .await?;
    if waiting >= WAITING_MAX {
        return Err(ApiError::invalid(t!(
            "The other device has been away for too long. Write in the ordinary chat"
        )));
    }
    let mut tx = app.db.begin().await?;
    let new = sqlx::query(
        "insert into secret_messages (id, chat_id, session_id, sealed) values ($1, $2, $3, $4) on conflict do nothing",
    )
    .bind(req.id)
    .bind(id)
    .bind(session)
    .bind(req.text)
    .execute(&mut *tx)
    .await?;
    if new.rows_affected() > 0 {
        tell(&mut tx, vec![user]).await?;
    }
    tx.commit().await?;
    if new.rows_affected() > 0 && !req.quiet {
        push::sealed(&app, req.id, auth.user, session);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn arrived(State(app): State<App>, auth: Auth, Json(req): Json<Arrived>) -> ApiResult<StatusCode> {
    sqlx::query("delete from secret_messages where session_id = $1 and id = any($2)")
        .bind(auth.session)
        .bind(req.ids)
        .execute(&app.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Either of the two ends it, or somebody turns an invitation down.
async fn end(State(app): State<App>, auth: Auth, Path(id): Path<SecretId>) -> ApiResult<StatusCode> {
    let mut tx = app.db.begin().await?;
    let people: Option<(UserId, UserId)> = sqlx::query_as(
        "delete from secret_chats
         where id = $1 and (from_session = $2 or to_session = $2 or (to_user = $3 and to_session is null))
         returning from_user, to_user",
    )
    .bind(id)
    .bind(auth.session)
    .bind(auth.user)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((from, to)) = people {
        tell(&mut tx, vec![from, to]).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Tells the other ends that these devices are about to sign out, which ends their secret chats.
pub async fn before_sign_out(conn: &mut PgConnection, sessions: &[SessionId]) -> sqlx::Result<()> {
    let people: Vec<UserId> = sqlx::query_scalar(
        "delete from secret_chats where from_session = any($1) or to_session = any($1)
         returning case when from_session = any($1) then to_user else from_user end",
    )
    .bind(sessions)
    .fetch_all(&mut *conn)
    .await?;
    if people.is_empty() { Ok(()) } else { tell(conn, people).await }
}
