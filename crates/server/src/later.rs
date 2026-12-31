//! Messages that are sent later. They wait here, nobody else sees them, and when their time comes they are written like any
//! other message.

use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use chrono::{DateTime, Days, Duration, Utc};
use hubbub_protocol::{
    ChatId, FileId, MessageId, Millis, UserId, Uuid,
    chat::{ChangeLater, ChatKind, Later, Message, SendLater},
    event::ServerFrame,
    file::FileInfo,
    limits,
};
use sqlx::{FromRow, PgConnection, PgExecutor, types::Json as Sql};

use crate::{
    ai,
    auth::Auth,
    bus::{self, Note},
    chats::Access,
    error::{ApiError, ApiResult, Json},
    files, limiter,
    messages::{self, Draft},
    push,
    state::{App, millis},
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/chats/{id}/later", get(list).post(create))
        .route("/later/{id}", patch(change).delete(remove))
        .route("/later/{id}/send", post(send_now))
}

/// Everything about waiting messages that people see.
macro_rules! select_later {
    ($rest:literal) => {
        concat!(
            "select l.id, l.body, l.thread_root is not null as in_thread, l.send_at, l.failed,
                    (select coalesce(jsonb_agg(jsonb_build_object(
                                'id', f.id, 'kind', f.kind, 'name', f.name, 'mime', f.mime, 'size', f.size,
                                'width', f.width, 'height', f.height, 'voice', f.voice) order by lf.position), '[]')
                     from later_files lf join files f on f.id = lf.file_id where lf.later_id = l.id) as files
             from later_messages l ",
            $rest
        )
    };
}

#[derive(FromRow)]
struct Row {
    id: Uuid,
    body: String,
    in_thread: bool,
    send_at: DateTime<Utc>,
    failed: bool,
    files: Sql<Vec<FileInfo>>,
}

impl Row {
    fn later(self) -> Later {
        Later {
            id: self.id,
            body: self.body,
            files: self.files.0,
            in_thread: self.in_thread,
            at: millis(self.send_at),
            failed: self.failed,
        }
    }
}

fn gone() -> ApiError {
    ApiError::not_found(t!("This message was sent or deleted already"))
}

async fn load(db: impl PgExecutor<'_>, user: UserId, id: Uuid) -> ApiResult<Later> {
    let row: Option<Row> = sqlx::query_as(select_later!("where l.id = $1 and l.user_id = $2"))
        .bind(id)
        .bind(user)
        .fetch_optional(db)
        .await?;
    row.map(Row::later).ok_or_else(gone)
}

async fn tell(
    conn: &mut PgConnection,
    user: UserId,
    chat_id: ChatId,
    reminder: Option<Box<Message>>,
) -> ApiResult<()> {
    let frame = ServerFrame::LaterChanged { chat_id, reminder };
    bus::publish(conn, &Note::People { to: vec![user], frame }).await?;
    Ok(())
}

fn check_time(at: Millis) -> ApiResult<DateTime<Utc>> {
    let time = DateTime::from_timestamp_millis(at);
    let now = Utc::now();
    let latest = now + Days::new(limits::LATER_DAYS as u64);
    // A minute of patience for clocks that are not quite right, and for slow fingers.
    time.filter(|at| (now - Duration::minutes(1)..latest).contains(at))
        .ok_or_else(|| ApiError::invalid(t!("Pick a time within the next year")))
}

async fn list(State(app): State<App>, auth: Auth, Path(chat): Path<ChatId>) -> ApiResult<Json<Vec<Later>>> {
    let rows: Vec<Row> =
        sqlx::query_as(select_later!("where l.chat_id = $1 and l.user_id = $2 order by l.send_at"))
            .bind(chat)
            .bind(auth.user)
            .fetch_all(&app.db)
            .await?;
    Ok(Json(rows.into_iter().map(Row::later).collect()))
}

async fn create(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
    Json(SendLater { message: req, at }): Json<SendLater>,
) -> ApiResult<Json<Later>> {
    app.limiter.check(limiter::SEND, auth.user)?;
    Access::load(&app.db, chat, auth.user).await?.require_post(req.thread_root.is_some())?;
    let body = messages::check_body(&req.body, !req.files.is_empty())?;
    let at = check_time(at)?;
    let mut tx = app.db.begin().await?;
    messages::check_thread_root(&mut *tx, chat, req.thread_root).await?;
    messages::check_reply(&mut *tx, chat, req.reply_to).await?;
    files::check_attachable(&mut *tx, auth.user, &req.files).await?;
    let waiting: i64 =
        sqlx::query_scalar("select count(*) from later_messages where user_id = $1 and chat_id = $2")
            .bind(auth.user)
            .bind(chat)
            .fetch_one(&mut *tx)
            .await?;
    if waiting >= limits::LATER_PER_CHAT {
        let max = limits::LATER_PER_CHAT;
        return Err(ApiError::invalid(t!("{max} messages can wait in one chat at most", max)));
    }
    let new = sqlx::query(
        "insert into later_messages (id, chat_id, user_id, body, reply_to, thread_root, send_at)
         values ($1, $2, $3, $4, $5, $6, $7) on conflict do nothing",
    )
    .bind(req.client_id)
    .bind(chat)
    .bind(auth.user)
    .bind(body)
    .bind(req.reply_to)
    .bind(req.thread_root)
    .bind(at)
    .execute(&mut *tx)
    .await?;
    // Somebody whose connection broke asks again.
    if new.rows_affected() > 0 {
        for (position, file) in req.files.iter().enumerate() {
            sqlx::query("insert into later_files (later_id, file_id, position) values ($1, $2, $3)")
                .bind(req.client_id)
                .bind(file)
                .bind(position as i16)
                .execute(&mut *tx)
                .await?;
        }
        tell(&mut tx, auth.user, chat, None).await?;
    }
    tx.commit().await?;
    load(&app.db, auth.user, req.client_id).await.map(Json)
}

async fn change(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<Uuid>,
    Json(req): Json<ChangeLater>,
) -> ApiResult<Json<Later>> {
    let before = load(&app.db, auth.user, id).await?;
    let body = req.body.map(|body| messages::check_body(&body, !before.files.is_empty())).transpose()?;
    let at = req.at.map(check_time).transpose()?;
    let mut tx = app.db.begin().await?;
    let chat: Option<ChatId> = sqlx::query_scalar(
        "update later_messages set body = coalesce($3, body), send_at = coalesce($4, send_at), failed = false
         where id = $1 and user_id = $2 returning chat_id",
    )
    .bind(id)
    .bind(auth.user)
    .bind(body)
    .bind(at)
    .fetch_optional(&mut *tx)
    .await?;
    tell(&mut tx, auth.user, chat.ok_or_else(gone)?, None).await?;
    tx.commit().await?;
    load(&app.db, auth.user, id).await.map(Json)
}

async fn remove(State(app): State<App>, auth: Auth, Path(id): Path<Uuid>) -> ApiResult<StatusCode> {
    let mut tx = app.db.begin().await?;
    let chat: Option<ChatId> =
        sqlx::query_scalar("delete from later_messages where id = $1 and user_id = $2 returning chat_id")
            .bind(id)
            .bind(auth.user)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(chat) = chat {
        tell(&mut tx, auth.user, chat, None).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A waiting message, with everything needed to send it.
#[derive(FromRow)]
struct Waiting {
    id: Uuid,
    chat_id: ChatId,
    user_id: UserId,
    body: String,
    reply_to: Option<MessageId>,
    thread_root: Option<MessageId>,
    files: Vec<FileId>,
}

/// Locks the row, so that two servers never send the same message.
macro_rules! take_waiting {
    ($rest:literal) => {
        concat!(
            "select l.id, l.chat_id, l.user_id, l.body, l.reply_to, l.thread_root,
                    array(select file_id from later_files where later_id = l.id order by position) as files
             from later_messages l ",
            $rest,
            " for update of l skip locked"
        )
    };
}

async fn send_now(State(app): State<App>, auth: Auth, Path(id): Path<Uuid>) -> ApiResult<Json<Message>> {
    let mut tx = app.db.begin().await?;
    let waiting: Option<Waiting> = sqlx::query_as(take_waiting!("where l.id = $1 and l.user_id = $2"))
        .bind(id)
        .bind(auth.user)
        .fetch_optional(&mut *tx)
        .await?;
    let (message, access) = write(&app, &mut tx, waiting.ok_or_else(gone)?, false).await?;
    tx.commit().await?;
    afterwards(&app, auth.user, access.kind, &message, false).await;
    Ok(Json(message))
}

/// Turns a waiting message into a real one.
async fn write(
    app: &App,
    conn: &mut PgConnection,
    waiting: Waiting,
    on_time: bool,
) -> ApiResult<(Message, Access)> {
    let Waiting { id, chat_id, user_id, body, reply_to, thread_root, files } = waiting;
    let access = Access::load(&app.db, chat_id, user_id).await?;
    access.require_post(thread_root.is_some())?;
    messages::check_thread_root(&mut *conn, chat_id, thread_root).await?;
    // Without the message it answers, it still says something.
    let reply_to = match messages::check_reply(&mut *conn, chat_id, reply_to).await {
        Ok(()) => reply_to,
        Err(_) => None,
    };
    files::check_attachable(&mut *conn, user_id, &files).await?;
    let draft = Draft {
        chat: chat_id,
        sender: Some(user_id),
        client_id: Some(id),
        body,
        reply_to,
        thread_root,
        files,
        unattended: on_time,
        ..Draft::default()
    };
    let message = messages::insert(conn, draft).await?;
    sqlx::query("delete from later_messages where id = $1").bind(id).execute(&mut *conn).await?;
    let reminder = (on_time && access.kind == ChatKind::Saved).then(|| Box::new(message.clone()));
    tell(conn, user_id, chat_id, reminder).await?;
    Ok((message, access))
}

/// What happens once it is written for good.
async fn afterwards(app: &App, user: UserId, kind: ChatKind, message: &Message, on_time: bool) {
    match kind {
        ChatKind::Assistant => ai::runs::answer_in_assistant_chat(app, user, message.chat_id).await,
        ChatKind::Saved if on_time => push::remind(app, user, message),
        _ => {}
    }
}

/// Sends everything whose time has come.
pub async fn send_due(app: &App) -> ApiResult<()> {
    loop {
        let mut tx = app.db.begin().await?;
        let due: Option<Waiting> =
            sqlx::query_as(take_waiting!("where l.send_at <= now() and not l.failed order by l.send_at limit 1"))
                .fetch_optional(&mut *tx)
                .await?;
        let Some(waiting) = due else { return Ok(()) };
        let (id, user, chat) = (waiting.id, waiting.user_id, waiting.chat_id);
        match write(app, &mut tx, waiting, true).await {
            Ok((message, access)) => {
                tx.commit().await?;
                afterwards(app, user, access.kind, &message, true).await;
            }
            // The server is in trouble, not the message. It stays where it is until the next round.
            Err(error) if error.status.is_server_error() => return Err(error),
            Err(error) => {
                tx.rollback().await?;
                tracing::info!(reason = %error.message, "a scheduled message could not be sent");
                let mut tx = app.db.begin().await?;
                sqlx::query("update later_messages set failed = true where id = $1")
                    .bind(id)
                    .execute(&mut *tx)
                    .await?;
                tell(&mut tx, user, chat, None).await?;
                tx.commit().await?;
            }
        }
    }
}
