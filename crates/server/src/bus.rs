//! The event channel between servers, built on PostgreSQL's `LISTEN/NOTIFY`.
//!
//! A note is sent in the same transaction as the data, so it only goes out once the data is saved: nobody can
//! ever see a message that the database does not have.

use std::time::Duration;

use anyhow::{Result, bail};
use hubbub_protocol::{
    ChatId, SessionId, UserId, Uuid,
    chat::MessageKind,
    event::{ChatEvent, ServerFrame},
    limits,
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection, postgres::PgListener, types::Json};
use tokio::sync::oneshot;

use crate::{
    bots, push,
    state::{App, millis},
    web,
};

const CHANNEL: &str = "hubbub";
/// PostgreSQL carries at most 8000 bytes per note.
const INLINE_LIMIT: usize = 7_900;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "n", rename_all = "snake_case")]
pub enum Note {
    /// A durable event that was just written to `chat_events`.
    Event {
        chat: ChatId,
        event: i64,
    },
    People {
        to: Vec<UserId>,
        frame: ServerFrame,
    },
    Members {
        chat: ChatId,
        except: Option<UserId>,
        frame: ServerFrame,
    },
    Kick {
        session: SessionId,
    },
    StopAi {
        run: Uuid,
        user: UserId,
    },
    /// Some bot has something in its inbox.
    Bots,
    /// The program behind this bot has something to fetch.
    BotNews {
        bot: UserId,
    },
    /// Too big for a note; the content waits in the `bus_parcels` table.
    Parcel {
        id: Uuid,
    },
}

pub async fn publish(conn: &mut PgConnection, note: &Note) -> sqlx::Result<()> {
    let mut payload = serde_json::to_string(note).map_err(|e| sqlx::Error::Encode(e.into()))?;
    if payload.len() > INLINE_LIMIT {
        let id = Uuid::now_v7();
        sqlx::query("insert into bus_parcels (id, payload) values ($1, $2)")
            .bind(id)
            .bind(&payload)
            .execute(&mut *conn)
            .await?;
        payload = serde_json::to_string(&Note::Parcel { id }).map_err(|e| sqlx::Error::Encode(e.into()))?;
    }
    sqlx::query("select pg_notify($1, $2)").bind(CHANNEL).bind(payload).execute(conn).await?;
    Ok(())
}

/// Writes a durable event and tells every member.
///
/// `also_to` are people who are no longer members but still have to know.
pub async fn append(
    conn: &mut PgConnection,
    chat: ChatId,
    event: &ChatEvent,
    also_to: &[UserId],
) -> sqlx::Result<i64> {
    let number: i64 =
        sqlx::query_scalar("update chats set last_event = last_event + 1 where id = $1 returning last_event")
            .bind(chat)
            .fetch_one(&mut *conn)
            .await?;
    sqlx::query("insert into chat_events (chat_id, event, data, also_to) values ($1, $2, $3, $4)")
        .bind(chat)
        .bind(number)
        .bind(Json(event))
        .bind(also_to)
        .execute(&mut *conn)
        .await?;
    publish(conn, &Note::Event { chat, event: number }).await?;
    Ok(number)
}

impl App {
    /// Sends something fleeting. A failure is only logged, because losing it does no harm.
    pub async fn tell(&self, note: Note) {
        let result = async { publish(&mut *self.db.acquire().await?, &note).await }.await;
        if let Err(error) = result {
            tracing::warn!(%error, "cannot send a note");
        }
    }

    pub async fn tell_people(&self, to: Vec<UserId>, frame: ServerFrame) {
        if !to.is_empty() {
            self.tell(Note::People { to, frame }).await;
        }
    }
}

/// Listens until the server stops. `ready` fires once it is listening.
pub async fn listen(app: App, ready: oneshot::Sender<()>) {
    let mut ready = Some(ready);
    loop {
        if let Err(error) = listen_once(&app, &mut ready).await {
            tracing::warn!(%error, "lost the event channel, reconnecting");
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn listen_once(app: &App, ready: &mut Option<oneshot::Sender<()>>) -> Result<()> {
    let mut listener = PgListener::connect_with(&app.db).await?;
    listener.listen(CHANNEL).await?;
    match ready.take() {
        Some(ready) => {
            let _ = ready.send(());
        }
        // Some events may have been missed meanwhile, so ask every device to catch up.
        None => {
            let (server_time, version) = (millis(chrono::Utc::now()), web::version());
            app.hub.send_to_everyone(|user_id| ServerFrame::Ready { user_id, server_time, app: version.clone() });
        }
    }
    while let Some(notification) = listener.try_recv().await? {
        if let Err(error) = deliver(app, notification.payload()).await {
            tracing::error!(%error, "cannot deliver an event");
        }
    }
    bail!("PostgreSQL closed the connection")
}

/// An event, and who should hear about it.
#[derive(FromRow)]
struct Happened {
    data: Json<ChatEvent>,
    also_to: Vec<UserId>,
    /// Not there in large chats.
    members: Option<Vec<UserId>>,
}

/// Up to this many members, it is less work to fetch all of them than to ask about everybody who is connected here.
fn few(app: &App) -> i32 {
    app.hub.size().max(limits::CROWD as usize) as i32
}

/// The members of a large chat who are connected to this server.
async fn members_here(app: &App, chat: ChatId) -> sqlx::Result<Vec<UserId>> {
    sqlx::query_scalar("select user_id from chat_members where chat_id = $1 and user_id = any($2)")
        .bind(chat)
        .bind(app.hub.connected_users())
        .fetch_all(&app.db)
        .await
}

async fn deliver(app: &App, payload: &str) -> Result<()> {
    let mut note: Note = serde_json::from_str(payload)?;
    if let Note::Parcel { id } = note {
        let body: Option<String> = sqlx::query_scalar("select payload from bus_parcels where id = $1")
            .bind(id)
            .fetch_optional(&app.db)
            .await?;
        match body {
            Some(body) => note = serde_json::from_str(&body)?,
            None => return Ok(()),
        }
    }

    match note {
        Note::Event { chat, event } => {
            let row: Option<Happened> = sqlx::query_as(
                "select e.data, e.also_to,
                        case when c.member_count <= $3
                             then array(select user_id from chat_members where chat_id = c.id) end as members
                 from chat_events e join chats c on c.id = e.chat_id where e.chat_id = $1 and e.event = $2",
            )
            .bind(chat)
            .bind(event)
            .bind(few(app))
            .fetch_optional(&app.db)
            .await?;
            if let Some(Happened { data: Json(data), also_to, members }) = row {
                let members = match members {
                    Some(members) => members,
                    None => members_here(app, chat).await?,
                };
                if let ChatEvent::MessageNew { message, .. } = &data
                    && message.kind != MessageKind::System
                {
                    push::soon(app, message.id);
                }
                let frame = ServerFrame::Event { chat_id: chat, event, data: Box::new(data) };
                app.hub.send(members.into_iter().chain(also_to), &frame);
            }
        }
        Note::People { to, frame } => app.hub.send(to, &frame),
        Note::Members { chat, except, frame } => {
            let members: Option<Vec<UserId>> = sqlx::query_scalar(
                "select case when member_count <= $2
                             then array(select user_id from chat_members where chat_id = $1) end
                 from chats where id = $1",
            )
            .bind(chat)
            .bind(few(app))
            .fetch_optional(&app.db)
            .await?
            .flatten();
            let members = match members {
                Some(members) => members,
                None => members_here(app, chat).await?,
            };
            app.hub.send(members.into_iter().filter(|m| Some(*m) != except), &frame);
        }
        Note::Kick { session } => app.hub.kick(session),
        Note::StopAi { run, user } => app.ai.stop(run, user),
        Note::Bots => bots::work::wake(app),
        // Nobody here may be waiting for it.
        Note::BotNews { bot } => drop(app.bot_news.send(bot)),
        Note::Parcel { .. } => bail!("a parcel inside a parcel"),
    }
    Ok(())
}
