//! Messages: sending, editing, deleting, threads, reactions, pins and forwarding.

use axum::{
    Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post, put},
};
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    ChatId, FileId, MessageId, UserId, Uuid,
    card::Card,
    chat::{
        self, ActivityKind, ChatKind, EditMessage, Forward, Message, MessageKind, MessagePage, Reaction,
        ReplyPreview, SendMessage, SystemNote, ThreadInfo, ThreadPage, Via,
    },
    event::ChatEvent,
    file::{FileInfo, FileKind},
    limits, richtext,
    text::{fold, mentions},
    user::UserBrief,
};
use serde::Deserialize;
use sqlx::{FromRow, PgConnection, PgExecutor, types::Json as Sql};

use crate::{
    activity, ai,
    auth::Auth,
    bots, bus,
    chats::Access,
    error::{ApiError, ApiResult, Json},
    files, limiter,
    state::{App, millis},
    widgets,
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/chats/{id}/messages", get(page).post(send))
        .route("/chats/{id}/pins", get(pins))
        .route("/messages/{id}", get(one).patch(edit).delete(remove))
        .route("/messages/{id}/thread", get(thread))
        .route("/messages/{id}/reactions/{emoji}", put(react).delete(unreact))
        .route("/messages/{id}/pin", put(pin).delete(unpin))
        .route("/messages/{id}/forward", post(forward))
        .route("/messages/{id}/readers", get(readers))
}

// ---- Reading ----

/// The start of every query that loads messages. `$1` is always the viewer.
macro_rules! select_messages {
    ($rest:literal) => {
        concat!(
            "select m.id, m.chat_id, m.seq, m.kind, m.body, m.thread_root, m.replies, m.last_reply_at,
                    m.forwarded_from, m.via, m.card, m.system, m.pinned_at is not null as pinned,
                    m.deleted_at is not null as deleted, m.edited_at, m.created_at, m.client_id,
                    u.id as sender_id, u.username as sender_username, u.display_name as sender_name,
                    u.avatar_id as sender_avatar, u.is_bot as sender_bot,
                    r.id as reply_id, r.seq as reply_seq, r.body as reply_body,
                    case when r.card is not null then coalesce(r.card ->> 'title', r.via ->> 'name') end as reply_card,
                    r.deleted_at is not null as reply_deleted, r.kind as reply_kind,
                    ru.display_name as reply_sender,
                    case when r.system is not null then 'call:' else
                        (select f.kind || ':' || f.name from message_files mf join files f on f.id = mf.file_id
                         where mf.message_id = r.id order by mf.position limit 1) end as reply_file,
                    (select coalesce(jsonb_agg(jsonb_build_object(
                                'id', f.id, 'kind', f.kind, 'name', f.name, 'mime', f.mime, 'size', f.size,
                                'width', f.width, 'height', f.height, 'voice', f.voice) order by mf.position), '[]')
                     from message_files mf join files f on f.id = mf.file_id
                     where mf.message_id = m.id) as files,
                    (select coalesce(jsonb_agg(jsonb_build_object(
                                'emoji', x.emoji, 'count', x.count, 'mine', x.mine) order by x.first), '[]')
                     from (select emoji, count(*) as count, bool_or(user_id = $1) as mine, min(created_at) as first
                           from reactions where message_id = m.id group by emoji) x) as reactions
             from messages m
             left join users u on u.id = m.sender_id
             left join messages r on r.id = m.reply_to
             left join users ru on ru.id = r.sender_id ",
            $rest
        )
    };
}
pub(crate) use select_messages;

#[derive(FromRow)]
pub struct MessageRow {
    id: MessageId,
    chat_id: ChatId,
    seq: i64,
    kind: String,
    body: String,
    thread_root: Option<MessageId>,
    replies: i32,
    last_reply_at: Option<DateTime<Utc>>,
    forwarded_from: Option<String>,
    via: Option<Sql<Via>>,
    card: Option<Sql<Card>>,
    system: Option<Sql<SystemNote>>,
    pinned: bool,
    deleted: bool,
    edited_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    client_id: Option<Uuid>,
    sender_id: Option<UserId>,
    sender_username: Option<String>,
    sender_name: Option<String>,
    sender_avatar: Option<FileId>,
    sender_bot: Option<bool>,
    reply_id: Option<MessageId>,
    reply_seq: Option<i64>,
    reply_body: Option<String>,
    reply_card: Option<String>,
    reply_deleted: Option<bool>,
    reply_kind: Option<String>,
    reply_sender: Option<String>,
    reply_file: Option<String>,
    files: Sql<Vec<FileInfo>>,
    reactions: Sql<Vec<Reaction>>,
}

impl From<MessageRow> for Message {
    fn from(row: MessageRow) -> Self {
        let sender = match (row.sender_id, row.sender_username, row.sender_name) {
            (Some(id), Some(username), Some(name)) => {
                let bot = row.sender_bot.unwrap_or_default();
                Some(UserBrief { id, username, name, avatar: row.sender_avatar, bot })
            }
            _ => None,
        };
        let reply_to = row.reply_id.zip(row.reply_seq).map(|(id, seq)| ReplyPreview {
            id,
            seq,
            kind: row.reply_kind.as_deref().and_then(MessageKind::parse).unwrap_or(MessageKind::Text),
            sender_name: row.reply_sender,
            text: gist(
                row.reply_body.as_deref().unwrap_or_default(),
                row.reply_card.as_deref(),
                row.reply_file.as_deref(),
            ),
            deleted: row.reply_deleted.unwrap_or_default(),
        });
        Self {
            id: row.id,
            chat_id: row.chat_id,
            seq: row.seq,
            kind: MessageKind::parse(&row.kind).unwrap_or(MessageKind::Text),
            sender,
            body: row.body,
            files: row.files.0,
            reply_to,
            thread_root: row.thread_root,
            thread: (row.replies > 0)
                .then(|| ThreadInfo { replies: row.replies, last_reply_at: row.last_reply_at.map(millis) }),
            forwarded_from: row.forwarded_from,
            via: row.via.map(|v| v.0),
            card: row.card.map(|c| c.0),
            system: row.system.map(|s| s.0),
            reactions: row.reactions.0,
            pinned: row.pinned,
            deleted: row.deleted,
            edited_at: row.edited_at.map(millis),
            created_at: millis(row.created_at),
            client_id: row.client_id,
        }
    }
}

/// One line for a message in chat lists, quotes and Activity, see [`chat::gist`]. `file` looks like `kind:name`, or is
/// `call:` for a call.
pub fn gist(body: &str, card: Option<&str>, file: Option<&str>) -> String {
    if file == Some("call:") {
        return chat::CALLED.to_owned();
    }
    let file = file.and_then(|f| f.split_once(':')).and_then(|(kind, name)| Some((FileKind::parse(kind)?, name)));
    chat::gist(body, card, file)
}

pub async fn load(db: impl PgExecutor<'_>, viewer: Option<UserId>, id: MessageId) -> ApiResult<Message> {
    let row: Option<MessageRow> =
        sqlx::query_as(select_messages!("where m.id = $2")).bind(viewer).bind(id).fetch_optional(db).await?;
    row.map(Message::from).ok_or_else(|| ApiError::not_found(t!("This message was not found")))
}

/// A message, together with the caller's place in its chat.
pub async fn load_with_access(app: &App, auth: Auth, id: MessageId) -> ApiResult<(Message, Access)> {
    let missing = || ApiError::not_found(t!("This message was not found"));
    let message = load(&app.db, Some(auth.user), id).await?;
    if message.deleted {
        return Err(missing());
    }
    let access = Access::load(&app.db, message.chat_id, auth.user).await.map_err(|e| match e.code {
        "not_found" => missing(),
        _ => e,
    })?;
    Ok((message, access))
}

#[derive(Deserialize)]
struct PageQuery {
    before: Option<i64>,
    after: Option<i64>,
    around: Option<i64>,
    #[serde(default = "default_limit")]
    limit: i64,
}

fn default_limit() -> i64 {
    50
}

const OLDER: &str = select_messages!(
    "where m.chat_id = $2 and m.seq < $3 and m.thread_root is null and (m.deleted_at is null or m.replies > 0)
     order by m.seq desc limit $4"
);
const NEWER: &str = select_messages!(
    "where m.chat_id = $2 and m.seq > $3 and m.thread_root is null and (m.deleted_at is null or m.replies > 0)
     order by m.seq limit $4"
);

/// Loads `limit` messages in one direction and tells whether there are more.
async fn slice(
    app: &App,
    sql: &'static str,
    viewer: UserId,
    chat: ChatId,
    from: i64,
    limit: i64,
) -> ApiResult<(Vec<Message>, bool)> {
    let mut rows: Vec<MessageRow> =
        sqlx::query_as(sql).bind(viewer).bind(chat).bind(from).bind(limit + 1).fetch_all(&app.db).await?;
    let more = rows.len() as i64 > limit;
    rows.truncate(limit as usize);
    Ok((rows.into_iter().map(Message::from).collect(), more))
}

async fn page(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
    Query(query): Query<PageQuery>,
) -> ApiResult<Json<MessagePage>> {
    Access::load(&app.db, chat, auth.user).await?;
    let limit = query.limit.clamp(1, 100);
    let page = if let Some(after) = query.after {
        let (messages, has_newer) = slice(&app, NEWER, auth.user, chat, after, limit).await?;
        MessagePage { messages, has_older: after > 0, has_newer }
    } else if let Some(around) = query.around {
        let (mut messages, has_older) =
            slice(&app, OLDER, auth.user, chat, around.saturating_add(1), limit / 2 + 1).await?;
        messages.reverse();
        let (newer, has_newer) = slice(&app, NEWER, auth.user, chat, around, limit / 2).await?;
        messages.extend(newer);
        MessagePage { messages, has_older, has_newer }
    } else {
        let before = query.before.unwrap_or(i64::MAX);
        let (mut messages, has_older) = slice(&app, OLDER, auth.user, chat, before, limit).await?;
        messages.reverse();
        MessagePage { messages, has_older, has_newer: query.before.is_some() }
    };
    Ok(Json(page))
}

async fn thread(State(app): State<App>, auth: Auth, Path(id): Path<MessageId>) -> ApiResult<Json<ThreadPage>> {
    let root = load(&app.db, Some(auth.user), id).await?;
    Access::load(&app.db, root.chat_id, auth.user).await?;
    if root.thread_root.is_some() {
        return Err(ApiError::invalid(t!("This message is already part of a thread")));
    }
    let mut rows: Vec<MessageRow> = sqlx::query_as(select_messages!(
        "where m.thread_root = $2 and m.deleted_at is null order by m.seq desc limit 500"
    ))
    .bind(auth.user)
    .bind(id)
    .fetch_all(&app.db)
    .await?;
    rows.reverse();
    Ok(Json(ThreadPage { root, replies: rows.into_iter().map(Message::from).collect() }))
}

/// Who has seen this message. Only its sender may ask.
async fn readers(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<MessageId>,
) -> ApiResult<Json<Vec<UserBrief>>> {
    let (message, access) = load_with_access(&app, auth, id).await?;
    if message.sender.as_ref().is_none_or(|s| s.id != auth.user) {
        return Err(ApiError::forbidden(t!("Only the sender can see who has read this")));
    }
    if message.thread_root.is_some() || access.kind == ChatKind::Channel || access.member_count > limits::CROWD {
        return Err(ApiError::invalid(t!("Reading is not tracked here")));
    }
    let rows: Vec<(UserId, String, String, Option<FileId>)> = sqlx::query_as(
        "select u.id, u.username, u.display_name, u.avatar_id
         from chat_members m join users u on u.id = m.user_id
         where m.chat_id = $1 and m.user_id <> $2 and m.last_read_seq >= $3 and not m.bot
         order by u.search_text",
    )
    .bind(message.chat_id)
    .bind(auth.user)
    .bind(message.seq)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(id, username, name, avatar)| UserBrief { id, username, name, avatar, bot: false })
            .collect(),
    ))
}

async fn one(State(app): State<App>, auth: Auth, Path(id): Path<MessageId>) -> ApiResult<Json<Message>> {
    load_with_access(&app, auth, id).await.map(|(message, _)| Json(message))
}

async fn pins(State(app): State<App>, auth: Auth, Path(chat): Path<ChatId>) -> ApiResult<Json<Vec<Message>>> {
    Access::load(&app.db, chat, auth.user).await?;
    let rows: Vec<MessageRow> = sqlx::query_as(select_messages!(
        "where m.chat_id = $2 and m.pinned_at is not null and m.deleted_at is null
         order by m.pinned_at desc limit 100"
    ))
    .bind(auth.user)
    .bind(chat)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(rows.into_iter().map(Message::from).collect()))
}

// ---- Writing ----

/// A message about to be written. Every source (people, AI, plugins, the system) goes through here.
#[derive(Default)]
pub struct Draft {
    pub chat: ChatId,
    pub kind: Option<MessageKind>,
    pub sender: Option<UserId>,
    pub client_id: Option<Uuid>,
    pub body: String,
    pub reply_to: Option<MessageId>,
    pub thread_root: Option<MessageId>,
    pub files: Vec<FileId>,
    pub forwarded_from: Option<String>,
    pub via: Option<Via>,
    pub card: Option<Card>,
    pub system: Option<SystemNote>,
    /// Nobody is sitting there right now, so it says nothing about what the sender has read.
    pub unattended: bool,
}

impl Draft {
    pub fn system(chat: ChatId, note: SystemNote) -> Self {
        Self { chat, kind: Some(MessageKind::System), system: Some(note), ..Self::default() }
    }
}

/// Writes the message and announces it, all inside the caller's transaction.
pub async fn insert(conn: &mut PgConnection, draft: Draft) -> ApiResult<Message> {
    let kind = draft.kind.unwrap_or(MessageKind::Text);
    // Keep the chat's row locked until the transaction ends, so numbers have no gaps or duplicates.
    let seq: i64 = sqlx::query_scalar(
        "update chats set last_seq = last_seq + 1, last_message_at = now() where id = $1 returning last_seq",
    )
    .bind(draft.chat)
    .fetch_one(&mut *conn)
    .await?;

    let id = Uuid::now_v7();
    let mut searchable = fold(&richtext::plain(&draft.body));
    if let Some(card) = &draft.card {
        searchable.push(' ');
        searchable.push_str(&fold(&card.summary()));
    }
    sqlx::query(
        "insert into messages (id, chat_id, seq, kind, sender_id, client_id, body, search_text, reply_to,
                               thread_root, forwarded_from, via, card, system)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(id)
    .bind(draft.chat)
    .bind(seq)
    .bind(kind.as_str())
    .bind(draft.sender)
    .bind(draft.client_id)
    .bind(&draft.body)
    .bind(searchable)
    .bind(draft.reply_to)
    .bind(draft.thread_root)
    .bind(draft.forwarded_from)
    .bind(draft.via.map(Sql))
    .bind(draft.card.map(Sql))
    .bind(draft.system.map(Sql))
    .execute(&mut *conn)
    .await?;

    for (position, file) in draft.files.iter().enumerate() {
        sqlx::query("insert into message_files (message_id, file_id, position) values ($1, $2, $3)")
            .bind(id)
            .bind(file)
            .bind(position as i16)
            .execute(&mut *conn)
            .await?;
    }

    let mut thread = None;
    if let Some(root) = draft.thread_root {
        let (replies, last): (i32, Option<DateTime<Utc>>) = sqlx::query_as(
            "update messages set replies = replies + 1, last_reply_at = now() where id = $1
             returning replies, last_reply_at",
        )
        .bind(root)
        .fetch_one(&mut *conn)
        .await?;
        thread = Some(ThreadInfo { replies, last_reply_at: last.map(millis) });
    } else if let Some(sender) = draft.sender.filter(|_| !draft.unattended) {
        // Writing here means having read everything above.
        sqlx::query("update chat_members set last_read_seq = $3 where chat_id = $1 and user_id = $2")
            .bind(draft.chat)
            .bind(sender)
            .bind(seq)
            .execute(&mut *conn)
            .await?;
    }
    if kind != MessageKind::System {
        sqlx::query("update chat_members set archived = false where chat_id = $1 and archived and not muted")
            .bind(draft.chat)
            .execute(&mut *conn)
            .await?;
    }

    let message = load(&mut *conn, draft.sender, id).await?;
    if let Some(sender) = draft.sender {
        notify(conn, &message, sender).await?;
        if kind != MessageKind::System {
            sqlx::query("insert into push_queue (message_id) values ($1)").bind(id).execute(&mut *conn).await?;
            bots::work::hear(conn, &message).await?;
        }
    }
    let event = ChatEvent::MessageNew { message: Box::new(message.clone()), thread };
    bus::append(conn, draft.chat, &event, &[]).await?;
    Ok(message)
}

/// Tells the people who were mentioned and those who follow the thread.
async fn notify(conn: &mut PgConnection, message: &Message, sender: UserId) -> ApiResult<()> {
    // AI and plugins may write a whole list of @names. Only real people's mentions notify anyone.
    let names = if message.via.is_some() { Vec::new() } else { mentions(&message.body) };
    let mentioned: Vec<UserId> = if names.is_empty() {
        Vec::new()
    } else {
        sqlx::query_scalar(
            "select u.id from users u join chat_members m on m.user_id = u.id and m.chat_id = $1
             where u.username = any($2) and u.id <> $3 and not u.is_bot",
        )
        .bind(message.chat_id)
        .bind(&names)
        .bind(sender)
        .fetch_all(&mut *conn)
        .await?
    };
    activity::add(conn, &mentioned, ActivityKind::Mention, sender, message.chat_id, message.id, None).await?;

    if let Some(root) = message.thread_root {
        let followers: Vec<UserId> = sqlx::query_scalar(
            "select distinct x.sender_id from messages x
             join chat_members m on m.user_id = x.sender_id and m.chat_id = x.chat_id
             where (x.id = $1 or x.thread_root = $1) and x.sender_id <> $2 and x.sender_id <> all($3) and not m.bot",
        )
        .bind(root)
        .bind(sender)
        .bind(&mentioned)
        .fetch_all(&mut *conn)
        .await?;
        activity::add(conn, &followers, ActivityKind::ThreadReply, sender, message.chat_id, message.id, None)
            .await?;
    }
    Ok(())
}

/// A thread's root message has to be in the same chat and not inside another thread.
pub async fn check_thread_root(db: impl PgExecutor<'_>, chat: ChatId, root: Option<MessageId>) -> ApiResult<()> {
    let Some(root) = root else { return Ok(()) };
    let ok: bool = sqlx::query_scalar(
        "select exists(select 1 from messages where id = $1 and chat_id = $2 and thread_root is null
                       and kind <> 'system' and (deleted_at is null or replies > 0))",
    )
    .bind(root)
    .bind(chat)
    .fetch_one(db)
    .await?;
    if ok { Ok(()) } else { Err(ApiError::not_found(t!("This thread was not found"))) }
}

pub async fn check_reply(db: impl PgExecutor<'_>, chat: ChatId, reply: Option<MessageId>) -> ApiResult<()> {
    let Some(reply) = reply else { return Ok(()) };
    let here: bool = sqlx::query_scalar(
        "select exists(select 1 from messages where id = $1 and chat_id = $2 and deleted_at is null)",
    )
    .bind(reply)
    .bind(chat)
    .fetch_one(db)
    .await?;
    if here { Ok(()) } else { Err(ApiError::not_found(t!("The message you are replying to is gone"))) }
}

/// Returns the text without the spaces around it.
pub fn check_body(body: &str, has_files: bool) -> ApiResult<String> {
    let body = body.trim();
    if body.is_empty() && !has_files {
        return Err(ApiError::invalid(t!("The message is empty")));
    }
    if body.chars().count() > limits::MESSAGE_MAX {
        let max = limits::MESSAGE_MAX;
        return Err(ApiError::invalid(t!("Messages can have {max} characters at most", max)));
    }
    Ok(body.to_owned())
}

async fn send(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
    Json(req): Json<SendMessage>,
) -> ApiResult<Json<Message>> {
    app.limiter.check(limiter::SEND, auth.user)?;
    let access = Access::load(&app.db, chat, auth.user).await?;
    access.require_post(req.thread_root.is_some())?;
    let body = check_body(&req.body, !req.files.is_empty())?;

    let mut tx = app.db.begin().await?;
    if let Some(sent) = already_sent(&mut tx, auth.user, req.client_id).await? {
        return Ok(Json(sent));
    }
    check_thread_root(&mut *tx, chat, req.thread_root).await?;
    check_reply(&mut *tx, chat, req.reply_to).await?;
    files::check_attachable(&mut *tx, auth.user, &req.files).await?;

    let draft = Draft {
        chat,
        sender: Some(auth.user),
        client_id: Some(req.client_id),
        body,
        reply_to: req.reply_to,
        thread_root: req.thread_root,
        files: req.files,
        ..Draft::default()
    };
    let message = match insert(&mut tx, draft).await {
        Ok(message) => message,
        // Two retries may run side by side: the later one hits the unique key and returns the message already there.
        Err(error) => {
            tx.rollback().await?;
            let mut conn = app.db.acquire().await?;
            return already_sent(&mut conn, auth.user, req.client_id).await?.map(Json).ok_or(error);
        }
    };
    tx.commit().await?;

    if access.kind == ChatKind::Assistant {
        ai::runs::answer_in_assistant_chat(&app, auth.user, chat).await;
    }
    Ok(Json(message))
}

async fn already_sent(conn: &mut PgConnection, sender: UserId, client_id: Uuid) -> ApiResult<Option<Message>> {
    let id: Option<MessageId> =
        sqlx::query_scalar("select id from messages where sender_id = $1 and client_id = $2")
            .bind(sender)
            .bind(client_id)
            .fetch_optional(&mut *conn)
            .await?;
    match id {
        Some(id) => load(conn, Some(sender), id).await.map(Some),
        None => Ok(None),
    }
}

async fn edit(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<MessageId>,
    Json(req): Json<EditMessage>,
) -> ApiResult<Json<Message>> {
    let (message, _) = load_with_access(&app, auth, id).await?;
    let mine = message.sender.as_ref().is_some_and(|s| s.id == auth.user);
    let fixed = message.system.is_some() || message.card.is_some() || message.forwarded_from.is_some();
    if !mine || message.kind != MessageKind::Text || fixed {
        return Err(ApiError::forbidden(t!("You can only edit messages you wrote")));
    }
    let body = check_body(&req.body, !message.files.is_empty())?;
    if body == message.body {
        return Ok(Json(message));
    }
    let mut tx = app.db.begin().await?;
    let edited_at: DateTime<Utc> = sqlx::query_scalar(
        "update messages set body = $2, search_text = $3, edited_at = now() where id = $1 returning edited_at",
    )
    .bind(id)
    .bind(&body)
    .bind(fold(&richtext::plain(&body)))
    .fetch_one(&mut *tx)
    .await?;
    let event = ChatEvent::MessageEdited { message_id: id, body, edited_at: millis(edited_at) };
    bus::append(&mut tx, message.chat_id, &event, &[]).await?;
    tx.commit().await?;
    load(&app.db, Some(auth.user), id).await.map(Json)
}

async fn remove(State(app): State<App>, auth: Auth, Path(id): Path<MessageId>) -> ApiResult<StatusCode> {
    let (message, access) = load_with_access(&app, auth, id).await?;
    let mine = message.sender.as_ref().is_some_and(|s| s.id == auth.user);
    let personal = matches!(access.kind, ChatKind::Saved | ChatKind::Assistant);
    let moderating = access.kind.is_community() && access.role.can_manage();
    if !(mine || personal || moderating) || message.kind == MessageKind::System {
        return Err(ApiError::forbidden(t!("You cannot delete this message")));
    }

    let mut tx = app.db.begin().await?;
    // Deleting really removes the content. Only the shell stays, so the thread below still has something to hang on.
    let done = sqlx::query(
        "update messages set deleted_at = now(), body = '', search_text = '', card = null, via = null,
                system = null, forwarded_from = null, pinned_at = null, reply_to = null
         where id = $1 and deleted_at is null",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(StatusCode::NO_CONTENT);
    }
    for sql in [
        "delete from message_files where message_id = $1",
        "delete from reactions where message_id = $1",
        "delete from activity where message_id = $1",
        "delete from plugin_cards where message_id = $1",
        "delete from widgets where message_id = $1",
    ] {
        sqlx::query(sql).bind(id).execute(&mut *tx).await?;
    }
    let mut thread = None;
    if let Some(root) = message.thread_root {
        let (replies, last): (i32, Option<DateTime<Utc>>) = sqlx::query_as(
            "update messages set replies = replies - 1 where id = $1 returning replies, last_reply_at",
        )
        .bind(root)
        .fetch_one(&mut *tx)
        .await?;
        thread = Some(ThreadInfo { replies, last_reply_at: last.map(millis) });
    }
    let event = ChatEvent::MessageDeleted { message_id: id, thread_root: message.thread_root, thread };
    bus::append(&mut tx, message.chat_id, &event, &[]).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Reactions, pins, forwarding ----

fn check_emoji(emoji: &str) -> ApiResult<()> {
    let ok = !emoji.is_empty()
        && emoji.len() <= 32
        && !emoji.is_ascii()
        && !emoji.chars().any(|c| c.is_alphabetic() || c.is_whitespace() || c.is_control());
    if ok { Ok(()) } else { Err(ApiError::invalid(t!("A reaction is a single emoji"))) }
}

async fn react(
    State(app): State<App>,
    auth: Auth,
    Path((id, emoji)): Path<(MessageId, String)>,
) -> ApiResult<StatusCode> {
    set_reaction(&app, auth, id, emoji, true).await
}

async fn unreact(
    State(app): State<App>,
    auth: Auth,
    Path((id, emoji)): Path<(MessageId, String)>,
) -> ApiResult<StatusCode> {
    set_reaction(&app, auth, id, emoji, false).await
}

async fn set_reaction(app: &App, auth: Auth, id: MessageId, emoji: String, added: bool) -> ApiResult<StatusCode> {
    check_emoji(&emoji)?;
    app.limiter.check(limiter::SEND, auth.user)?;
    let (message, _) = load_with_access(app, auth, id).await?;
    if added && message.reactions.len() >= 20 && !message.reactions.iter().any(|r| r.emoji == emoji) {
        return Err(ApiError::invalid(t!("This message has too many different reactions already")));
    }
    let mut tx = app.db.begin().await?;
    let sql = if added {
        "insert into reactions (message_id, user_id, emoji) values ($1, $2, $3) on conflict do nothing"
    } else {
        "delete from reactions where message_id = $1 and user_id = $2 and emoji = $3"
    };
    let changed = sqlx::query(sql).bind(id).bind(auth.user).bind(&emoji).execute(&mut *tx).await?;
    if changed.rows_affected() == 0 {
        return Ok(StatusCode::NO_CONTENT);
    }
    let count: i64 = sqlx::query_scalar("select count(*) from reactions where message_id = $1 and emoji = $2")
        .bind(id)
        .bind(&emoji)
        .fetch_one(&mut *tx)
        .await?;
    if let Some(author) = message.sender.as_ref().map(|s| s.id).filter(|a| *a != auth.user) {
        if added {
            let kind = ActivityKind::Reaction;
            activity::add(&mut tx, &[author], kind, auth.user, message.chat_id, id, Some(&emoji)).await?;
        } else {
            activity::forget_reaction(&mut tx, author, auth.user, id, &emoji).await?;
        }
    }
    let event = ChatEvent::ReactionChanged { message_id: id, user_id: auth.user, emoji, added, count };
    bus::append(&mut tx, message.chat_id, &event, &[]).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn pin(State(app): State<App>, auth: Auth, Path(id): Path<MessageId>) -> ApiResult<StatusCode> {
    set_pin(&app, auth, id, true).await
}

async fn unpin(State(app): State<App>, auth: Auth, Path(id): Path<MessageId>) -> ApiResult<StatusCode> {
    set_pin(&app, auth, id, false).await
}

async fn set_pin(app: &App, auth: Auth, id: MessageId, pinned: bool) -> ApiResult<StatusCode> {
    let (message, access) = load_with_access(app, auth, id).await?;
    access.require_manager()?;
    if message.kind == MessageKind::System || message.thread_root.is_some() {
        return Err(ApiError::invalid(t!("This message cannot be pinned")));
    }
    if message.pinned == pinned {
        return Ok(StatusCode::NO_CONTENT);
    }
    let mut tx = app.db.begin().await?;
    sqlx::query("update messages set pinned_at = case when $2 then now() end where id = $1")
        .bind(id)
        .bind(pinned)
        .execute(&mut *tx)
        .await?;
    bus::append(&mut tx, message.chat_id, &ChatEvent::PinChanged { message_id: id, pinned }, &[]).await?;
    if pinned && access.kind.is_community() {
        let by: String = sqlx::query_scalar("select display_name from users where id = $1")
            .bind(auth.user)
            .fetch_one(&mut *tx)
            .await?;
        insert(&mut tx, Draft::system(message.chat_id, SystemNote::Pinned { by })).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn forward(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<MessageId>,
    Json(req): Json<Forward>,
) -> ApiResult<StatusCode> {
    app.limiter.check(limiter::SEND, auth.user)?;
    if req.to.is_empty() || req.to.len() > 20 {
        return Err(ApiError::invalid(t!("Pick 1 to 20 chats to forward to")));
    }
    let (message, _) = load_with_access(&app, auth, id).await?;
    let widget = message.card.as_ref().is_some_and(|card| card.page().is_some());
    if message.system.is_some() || (message.card.is_some() && !widget) {
        return Err(ApiError::invalid(t!("This kind of message cannot be forwarded")));
    }
    let origin = message.forwarded_from.clone().unwrap_or_else(|| match (&message.sender, message.kind) {
        (_, MessageKind::Assistant) => "AI".to_owned(),
        (Some(sender), _) => sender.name.clone(),
        (None, _) => String::new(),
    });
    for chat in req.to {
        Access::load(&app.db, chat, auth.user).await?.require_post(false)?;
        let mut tx = app.db.begin().await?;
        let draft = Draft {
            chat,
            sender: Some(auth.user),
            body: message.body.clone(),
            files: message.files.iter().map(|f| f.id).collect(),
            forwarded_from: Some(origin.clone()),
            via: message.via.clone(),
            card: message.card.clone(),
            ..Draft::default()
        };
        let copy = insert(&mut tx, draft).await?;
        if widget {
            widgets::copy(&mut tx, id, copy.id).await?;
        }
        tx.commit().await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_may_contain_colons() {
        assert_eq!(gist("", None, Some("photo:IMG_1.jpg")), "");
        assert_eq!(gist("", None, Some("file:Report: Q4.pdf")), "Report: Q4.pdf");
    }

    #[test]
    fn only_real_emoji_are_reactions() {
        for ok in ["👍", "❤️", "👨‍👩‍👧", "🇻🇳"] {
            assert!(check_emoji(ok).is_ok(), "{ok}");
        }
        for bad in ["", "a", "ok", "1", "café", "<b>", "👍 👍"] {
            assert!(check_emoji(bad).is_err(), "{bad}");
        }
    }
}
