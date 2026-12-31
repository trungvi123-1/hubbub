//! Widgets: pages that run right inside a message, see `hubbub_protocol::widget`.
//!
//! They run in the browser of whoever looks at them. The server only keeps their source and what people save in them.

use axum::{
    Router,
    extract::{Path, State},
    routing::{get, post},
};
use hubbub_protocol::{
    ChatId, MessageId, UserId,
    chat::{ChatKind, Message, Via},
    event::ServerFrame,
    widget::{
        ChangeWidget, DATA_MAX, Data, Heading, OWN_MAX, Part, SOURCE_MAX, SendWidget, Widget, WidgetChange, apply,
        check_size,
    },
};
use sqlx::{PgConnection, types::Json as Sql};

use crate::{
    auth::Auth,
    bus::{self, Note},
    chats::Access,
    error::{ApiError, ApiResult, Json},
    limiter,
    messages::{self, Draft},
    state::App,
};

pub fn routes() -> Router<App> {
    Router::new().route("/chats/{id}/widgets", post(send)).route("/messages/{id}/widget", get(load).post(change))
}

fn no_widget() -> ApiError {
    ApiError::not_found(t!("This message has no widget"))
}

async fn send(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
    Json(req): Json<SendWidget>,
) -> ApiResult<Json<Message>> {
    app.limiter.check(limiter::SEND, auth.user)?;
    let access = Access::load(&app.db, chat, auth.user).await?;
    access.require_post(req.thread_root.is_some())?;
    if access.kind == ChatKind::Assistant {
        return Err(ApiError::invalid(t!("Widgets do not work in this chat")));
    }
    // PostgreSQL cannot store that character.
    let source = req.source.trim().replace('\0', "");
    if source.is_empty() {
        return Err(ApiError::invalid(t!("This widget is empty")));
    }
    if source.len() > SOURCE_MAX {
        return Err(ApiError::invalid(t!("A widget can be {max} KB at most", max = SOURCE_MAX / 1024)));
    }
    check_size(&req.data, DATA_MAX).map_err(ApiError::invalid)?;
    messages::check_thread_root(&app.db, chat, req.thread_root).await?;
    messages::check_reply(&app.db, chat, req.reply_to).await?;

    let heading = Heading::of(&source);
    let mut tx = app.db.begin().await?;
    let draft = Draft {
        chat,
        sender: Some(auth.user),
        reply_to: req.reply_to,
        thread_root: req.thread_root,
        card: Some(heading.card(req.height)),
        via: Some(Via::Widget { name: heading.title, icon: heading.icon }),
        ..Draft::default()
    };
    let message = messages::insert(&mut tx, draft).await?;
    sqlx::query("insert into widgets (message_id, source, data) values ($1, $2, $3)")
        .bind(message.id)
        .bind(source)
        .bind(Sql(&req.data))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(message))
}

/// Gives a forwarded widget a fresh start in its new chat.
pub async fn copy(conn: &mut PgConnection, from: MessageId, to: MessageId) -> sqlx::Result<()> {
    sqlx::query("insert into widgets (message_id, source) select $2, source from widgets where message_id = $1")
        .bind(from)
        .bind(to)
        .execute(conn)
        .await?;
    Ok(())
}

async fn load(State(app): State<App>, auth: Auth, Path(id): Path<MessageId>) -> ApiResult<Json<Widget>> {
    messages::load_with_access(&app, auth, id).await?;
    let row: Option<(String, Sql<Data>, i64)> =
        sqlx::query_as("select source, data, revision from widgets where message_id = $1")
            .bind(id)
            .fetch_optional(&app.db)
            .await?;
    let (source, Sql(data), revision) = row.ok_or_else(no_widget)?;
    // Asking for the parts second means they can only be newer than the revision, and taking in a change twice is fine.
    let parts: Vec<(UserId, String, Sql<Data>)> = sqlx::query_as(
        "select p.user_id, u.display_name, p.data from widget_parts p join users u on u.id = p.user_id
         where p.message_id = $1 order by p.created_at, p.user_id",
    )
    .bind(id)
    .fetch_all(&app.db)
    .await?;
    let parts = parts.into_iter().map(|(user_id, name, Sql(data))| Part { user_id, name, data }).collect();
    Ok(Json(Widget { source, data, parts, revision }))
}

/// Everyone who can read the chat can use its widgets, also in channels where only admins write.
async fn change(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<MessageId>,
    Json(req): Json<ChangeWidget>,
) -> ApiResult<Json<WidgetChange>> {
    app.limiter.check(limiter::WIDGET, auth.user)?;
    let (message, _) = messages::load_with_access(&app, auth, id).await?;
    let mut tx = app.db.begin().await?;
    // The row stays locked until the end, so changes come one after the other and none is lost.
    let row: Option<(Sql<Data>, i64)> =
        sqlx::query_as("select data, revision from widgets where message_id = $1 for update")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
    let (Sql(mut data), revision) = row.ok_or_else(no_widget)?;
    let changed = apply(&mut data, &req.data, DATA_MAX).map_err(ApiError::invalid)?;
    let part = if req.mine.is_empty() { None } else { Some(change_own(&mut tx, id, auth.user, &req).await?) };
    let revision: i64 = sqlx::query_scalar(
        "update widgets set data = $2, revision = $3 + 1 where message_id = $1 returning revision",
    )
    .bind(id)
    .bind(Sql(&data))
    .bind(revision)
    .fetch_one(&mut *tx)
    .await?;
    let change = WidgetChange { id: req.id, revision, data: changed, part };
    let frame = ServerFrame::WidgetChanged { chat_id: message.chat_id, message_id: id, change: change.clone() };
    bus::publish(&mut tx, &Note::Members { chat: message.chat_id, except: None, frame }).await?;
    tx.commit().await?;
    Ok(Json(change))
}

async fn change_own(conn: &mut PgConnection, id: MessageId, user: UserId, req: &ChangeWidget) -> ApiResult<Part> {
    let own: Option<Sql<Data>> =
        sqlx::query_scalar("select data from widget_parts where message_id = $1 and user_id = $2")
            .bind(id)
            .bind(user)
            .fetch_optional(&mut *conn)
            .await?;
    let mut own = own.map(|Sql(data)| data).unwrap_or_default();
    apply(&mut own, &req.mine, OWN_MAX).map_err(ApiError::invalid)?;
    if own.is_empty() {
        sqlx::query("delete from widget_parts where message_id = $1 and user_id = $2")
            .bind(id)
            .bind(user)
            .execute(&mut *conn)
            .await?;
    } else {
        sqlx::query(
            "insert into widget_parts (message_id, user_id, data) values ($1, $2, $3)
             on conflict (message_id, user_id) do update set data = excluded.data",
        )
        .bind(id)
        .bind(user)
        .bind(Sql(&own))
        .execute(&mut *conn)
        .await?;
    }
    let name: String = sqlx::query_scalar("select display_name from users where id = $1")
        .bind(user)
        .fetch_one(&mut *conn)
        .await?;
    Ok(Part { user_id: user, name, data: own })
}
