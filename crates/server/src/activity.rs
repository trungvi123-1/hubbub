//! Activity: who mentioned me, replied in my threads or reacted to me.

use axum::{Router, extract::State, http::StatusCode, routing::get};
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    ChatId, FileId, MessageId, UserId, Uuid,
    chat::{Activity, ActivityKind},
    event::ServerFrame,
    user::UserBrief,
};
use serde::Deserialize;
use sqlx::{FromRow, PgConnection};

use crate::{
    auth::Auth,
    bus::{self, Note},
    error::{ApiResult, Json},
    messages,
    state::{App, millis},
};

pub fn routes() -> Router<App> {
    Router::new().route("/activity", get(list).post(mark_read))
}

pub async fn add(
    conn: &mut PgConnection,
    to: &[UserId],
    kind: ActivityKind,
    actor: UserId,
    chat: ChatId,
    message: MessageId,
    emoji: Option<&str>,
) -> ApiResult<()> {
    if to.is_empty() {
        return Ok(());
    }
    let ids: Vec<Uuid> = to.iter().map(|_| Uuid::now_v7()).collect();
    sqlx::query(
        "insert into activity (id, user_id, kind, actor_id, chat_id, message_id, emoji)
         select t.id, t.user_id, $3, $4, $5, $6, $7 from unnest($1::uuid[], $2::uuid[]) as t(id, user_id)",
    )
    .bind(&ids)
    .bind(to)
    .bind(kind.as_str())
    .bind(actor)
    .bind(chat)
    .bind(message)
    .bind(emoji)
    .execute(&mut *conn)
    .await?;
    announce_in(conn, to).await
}

/// Taking a reaction back removes its line too.
pub async fn forget_reaction(
    conn: &mut PgConnection,
    user: UserId,
    actor: UserId,
    message: MessageId,
    emoji: &str,
) -> ApiResult<()> {
    sqlx::query(
        "delete from activity where user_id = $1 and actor_id = $2 and message_id = $3
         and kind = 'reaction' and emoji = $4",
    )
    .bind(user)
    .bind(actor)
    .bind(message)
    .bind(emoji)
    .execute(&mut *conn)
    .await?;
    announce_in(conn, &[user]).await
}

/// Tells every device of these people their new unread count.
async fn announce_in(conn: &mut PgConnection, users: &[UserId]) -> ApiResult<()> {
    let counts: Vec<(UserId, i64)> = sqlx::query_as(
        "select u, (select count(*) from activity a where a.user_id = u and a.read_at is null)
         from unnest($1::uuid[]) as u",
    )
    .bind(users)
    .fetch_all(&mut *conn)
    .await?;
    for (user, unread) in counts {
        let frame = ServerFrame::ActivityChanged { unread };
        bus::publish(conn, &Note::People { to: vec![user], frame }).await?;
    }
    Ok(())
}

pub async fn announce(app: &App, user: UserId) -> ApiResult<()> {
    announce_in(&mut *app.db.acquire().await?, &[user]).await
}

async fn list(State(app): State<App>, auth: Auth) -> ApiResult<Json<Vec<Activity>>> {
    #[derive(FromRow)]
    struct Row {
        id: Uuid,
        kind: String,
        emoji: Option<String>,
        created_at: DateTime<Utc>,
        unread: bool,
        actor_id: UserId,
        username: String,
        display_name: String,
        avatar_id: Option<FileId>,
        is_bot: bool,
        chat_id: ChatId,
        chat_kind: String,
        chat_title: String,
        message_id: MessageId,
        seq: i64,
        thread_root: Option<MessageId>,
        body: String,
        card: Option<String>,
        file: Option<String>,
    }
    let rows: Vec<Row> = sqlx::query_as(
        "select a.id, a.kind, a.emoji, a.created_at, a.read_at is null as unread,
                u.id as actor_id, u.username, u.display_name, u.avatar_id, u.is_bot,
                c.id as chat_id, c.kind as chat_kind, full_title(c) as chat_title,
                m.id as message_id, m.seq, m.thread_root, m.body,
                case when m.card is not null then coalesce(m.card ->> 'title', m.via ->> 'name') end as card,
                case when m.system is not null then 'call:' else
                (select f.kind || ':' || f.name from message_files mf join files f on f.id = mf.file_id
                 where mf.message_id = m.id order by mf.position limit 1) end as file
         from activity a
         join users u on u.id = a.actor_id
         join chats c on c.id = a.chat_id
         join chat_members cm on cm.chat_id = c.id and cm.user_id = $1
         join messages m on m.id = a.message_id
         where a.user_id = $1 order by a.created_at desc limit 100",
    )
    .bind(auth.user)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .filter_map(|row| {
                Some(Activity {
                    id: row.id,
                    kind: ActivityKind::parse(&row.kind)?,
                    actor: UserBrief {
                        id: row.actor_id,
                        username: row.username,
                        name: row.display_name.clone(),
                        avatar: row.avatar_id,
                        bot: row.is_bot,
                    },
                    chat_id: row.chat_id,
                    chat_title: if row.chat_kind == "direct" { row.display_name } else { row.chat_title },
                    message_id: row.message_id,
                    message_seq: row.seq,
                    thread_root: row.thread_root,
                    text: messages::gist(&row.body, row.card.as_deref(), row.file.as_deref()),
                    emoji: row.emoji,
                    created_at: millis(row.created_at),
                    unread: row.unread,
                })
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
struct MarkActivity {
    /// Mark only what belongs to this thread. Empty means everything.
    #[serde(default)]
    thread_root: Option<MessageId>,
}

async fn mark_read(State(app): State<App>, auth: Auth, Json(req): Json<MarkActivity>) -> ApiResult<StatusCode> {
    let changed = sqlx::query(
        "update activity a set read_at = now() from messages m
         where a.user_id = $1 and a.read_at is null and m.id = a.message_id
           and ($2::uuid is null or m.thread_root = $2 or m.id = $2)",
    )
    .bind(auth.user)
    .bind(req.thread_root)
    .execute(&app.db)
    .await?;
    if changed.rows_affected() > 0 {
        announce(&app, auth.user).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}
