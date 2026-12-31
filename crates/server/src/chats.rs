//! Chats, members, invites and catching up.

use std::collections::HashMap;

use axum::{
    Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, patch, post},
};
use base64::prelude::*;
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    ChatId, FileId, MessageId, UserId, Uuid,
    chat::{
        AddMembers, Chat, ChatCard, ChatKind, CreateChat, InSpace, Invite, MarkRead, Member, MessagePreview, Role,
        Section, SetRole, SystemNote, UpdateChat, UpdateMembership,
    },
    event::{ChatEvent, MissedEvent, ServerFrame, SyncRequest, SyncResponse},
    limits,
    text::{fold, valid_username},
    user::{User, UserBrief},
};
use serde::Deserialize;
use sqlx::{FromRow, PgConnection, PgExecutor, types::Json as Sql};

use crate::{
    auth::Auth,
    bots,
    bus::{self, Note},
    calls,
    error::{ApiError, ApiResult, Json},
    files, limiter,
    messages::{self, Draft},
    spaces,
    state::{App, millis},
    users::{self, UserRow, like_escape, user_columns},
};

/// Further behind than this, loading the chat from scratch is quicker than sending every event.
const MAX_MISSED: i64 = 300;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/chats", get(list).post(create))
        .route("/chats/direct/{user}", post(open_direct))
        .route("/chats/{id}", get(one).patch(update).delete(destroy))
        .route("/chats/{id}/me", patch(update_membership))
        .route("/chats/{id}/read", post(mark_read))
        .route("/chats/{id}/join", post(join_public))
        .route("/chats/{id}/members", get(members).post(add_members))
        .route("/chats/{id}/members/{user}", patch(set_role).delete(remove_member))
        .route("/chats/{id}/invite", post(new_invite).delete(drop_invite))
        .route("/invites/{code}", get(peek_invite).post(join_by_invite))
        .route("/discover", get(discover))
        .route("/sync", post(sync))
}

// ---- Access ----

/// Someone's place in a chat. Holding this value means they are a member.
#[derive(Debug, Clone)]
pub struct Access {
    pub chat: ChatId,
    pub kind: ChatKind,
    pub role: Role,
    pub title: String,
    pub ai_allowed: bool,
    pub member_count: i32,
    /// The space it belongs to.
    pub space: Option<ChatId>,
    /// Not everyone in the space is in it.
    pub private: bool,
}

impl Access {
    pub async fn load(db: impl PgExecutor<'_>, chat: ChatId, user: UserId) -> ApiResult<Self> {
        #[derive(FromRow)]
        struct Row {
            kind: String,
            role: String,
            title: String,
            ai_allowed: bool,
            member_count: i32,
            space_id: Option<ChatId>,
            private: bool,
        }
        let row: Option<Row> = sqlx::query_as(
            "select c.kind, m.role, c.title, c.ai_allowed, c.member_count, c.space_id, c.private
             from chat_members m join chats c on c.id = m.chat_id
             where m.chat_id = $1 and m.user_id = $2",
        )
        .bind(chat)
        .bind(user)
        .fetch_optional(db)
        .await?;
        // Outsiders get "not found", so they cannot tell that the chat exists.
        let row = row.ok_or_else(|| ApiError::not_found(t!("This chat was not found")))?;
        Ok(Self {
            chat,
            kind: parse_kind(&row.kind)?,
            role: parse_role(&row.role)?,
            title: row.title,
            ai_allowed: row.ai_allowed,
            member_count: row.member_count,
            space: row.space_id,
            private: row.private,
        })
    }

    pub fn can_post(&self) -> bool {
        may_post(self.kind, self.role)
    }

    pub fn require_post(&self, in_thread: bool) -> ApiResult<()> {
        if self.kind == ChatKind::Space {
            return Err(ApiError::invalid(t!("Write in one of the channels of this space")));
        }
        if self.can_post() || in_thread {
            return Ok(());
        }
        Err(ApiError::forbidden(t!("Only admins can post in this channel. You can still reply in threads")))
    }

    pub fn require_manager(&self) -> ApiResult<()> {
        if self.kind.is_community() && !self.role.can_manage() {
            return Err(ApiError::forbidden(t!("Only admins can do this")));
        }
        Ok(())
    }

    fn require_community(&self) -> ApiResult<()> {
        if !self.kind.is_community() {
            return Err(ApiError::invalid(t!("This only works in groups and channels")));
        }
        Ok(())
    }
}

fn may_post(kind: ChatKind, role: Role) -> bool {
    match kind {
        ChatKind::Space => false,
        ChatKind::Channel => role.can_manage(),
        _ => true,
    }
}

fn parse_kind(s: &str) -> ApiResult<ChatKind> {
    ChatKind::parse(s).ok_or_else(|| anyhow::anyhow!("unknown kind of chat: {s}").into())
}

fn parse_role(s: &str) -> ApiResult<Role> {
    Role::parse(s).ok_or_else(|| anyhow::anyhow!("unknown role: {s}").into())
}

pub async fn name_of(conn: &mut PgConnection, user: UserId) -> ApiResult<String> {
    Ok(sqlx::query_scalar("select display_name from users where id = $1").bind(user).fetch_one(conn).await?)
}

// ---- Reading ----

#[derive(FromRow)]
struct ChatRow {
    id: ChatId,
    kind: String,
    title: String,
    about: String,
    handle: Option<String>,
    avatar_id: Option<FileId>,
    ai_allowed: bool,
    member_count: i32,
    last_seq: i64,
    last_event: i64,
    created_at: DateTime<Utc>,
    space_id: Option<ChatId>,
    private: bool,
    section: Option<Uuid>,
    position: i32,
    sections: Sql<Vec<Section>>,
    role: String,
    last_read_seq: i64,
    muted: bool,
    pinned: bool,
    archived: bool,
    unread: i64,
    mentions: i64,
    peers_read_seq: i64,
    bots: bool,
    peer_id: Option<UserId>,
    peer_username: Option<String>,
    peer_name: Option<String>,
    peer_bio: Option<String>,
    peer_avatar: Option<FileId>,
    peer_seen: Option<DateTime<Utc>>,
    peer_online: Option<bool>,
    peer_bot: Option<bool>,
    last_id: Option<MessageId>,
    last_message_seq: Option<i64>,
    last_body: Option<String>,
    last_card: Option<String>,
    last_system: Option<Sql<SystemNote>>,
    last_file: Option<String>,
    last_at: Option<DateTime<Utc>>,
    last_sender_id: Option<UserId>,
    last_sender_username: Option<String>,
    last_sender_name: Option<String>,
    last_sender_avatar: Option<FileId>,
    last_sender_bot: Option<bool>,
}

impl ChatRow {
    fn into_chat(self) -> ApiResult<Chat> {
        let kind = parse_kind(&self.kind)?;
        let role = parse_role(&self.role)?;
        let peer = match (self.peer_id, self.peer_username, self.peer_name) {
            (Some(id), Some(username), Some(display_name)) => Some(User {
                id,
                username,
                display_name,
                bio: self.peer_bio.unwrap_or_default(),
                avatar: self.peer_avatar,
                online: self.peer_online.unwrap_or_default(),
                last_seen: self.peer_seen.map(millis),
                bot: self.peer_bot.unwrap_or_default(),
            }),
            _ => None,
        };
        let title = match kind {
            ChatKind::Saved => t!("Saved messages").to_owned(),
            ChatKind::Assistant => t!("My assistant").to_owned(),
            ChatKind::Direct => {
                peer.as_ref().map_or_else(|| t!("Deleted account").to_owned(), |p| p.display_name.clone())
            }
            ChatKind::Group | ChatKind::Channel | ChatKind::Space => self.title,
        };
        let last_message = match (self.last_id, self.last_message_seq, self.last_at) {
            (Some(id), Some(seq), Some(at)) => Some(MessagePreview {
                id,
                seq,
                sender: match (self.last_sender_id, self.last_sender_username, self.last_sender_name) {
                    (Some(id), Some(username), Some(name)) => {
                        let bot = self.last_sender_bot.unwrap_or_default();
                        Some(UserBrief { id, username, name, avatar: self.last_sender_avatar, bot })
                    }
                    _ => None,
                },
                text: messages::gist(
                    self.last_body.as_deref().unwrap_or_default(),
                    self.last_card.as_deref(),
                    self.last_file.as_deref(),
                ),
                system: self.last_system.map(|note| note.0),
                created_at: millis(at),
            }),
            _ => None,
        };
        Ok(Chat {
            id: self.id,
            kind,
            title,
            about: self.about,
            handle: self.handle,
            avatar: if kind == ChatKind::Direct { peer.as_ref().and_then(|p| p.avatar) } else { self.avatar_id },
            peer,
            role,
            member_count: self.member_count,
            last_seq: self.last_seq,
            last_event: self.last_event,
            bots: self.bots,
            last_message,
            read_seq: self.last_read_seq,
            peers_read_seq: self.peers_read_seq,
            unread: self.unread,
            mentions: self.mentions,
            muted: self.muted,
            pinned: self.pinned,
            archived: self.archived,
            ai_allowed: self.ai_allowed,
            can_post: may_post(kind, role),
            space: self.space_id.map(|id| InSpace {
                id,
                section: self.section,
                position: self.position,
                private: self.private,
            }),
            sections: self.sections.0,
            created_at: millis(self.created_at),
        })
    }
}

/// Which of my chats to load.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Which {
    All,
    One(ChatId),
    /// A space and its channels.
    In(ChatId),
}

pub async fn load_chats(db: impl PgExecutor<'_>, user: UserId, which: Which) -> ApiResult<Vec<Chat>> {
    let (only, space) = match which {
        Which::All => (None, None),
        Which::One(chat) => (Some(chat), None),
        Which::In(space) => (None, Some(space)),
    };
    let rows: Vec<ChatRow> = sqlx::query_as(
        "select c.id, c.kind, c.title, c.about, c.handle, c.avatar_id, c.ai_allowed, c.member_count,
                c.last_seq, c.last_event, c.created_at, c.space_id, c.private, c.section, c.position, c.sections,
                m.role, m.last_read_seq, m.muted, m.pinned, m.archived,
                (select count(*) from (
                    select 1 from messages x
                    where x.chat_id = c.id and x.seq > m.last_read_seq and x.thread_root is null
                      and x.deleted_at is null and x.kind <> 'system' and x.sender_id is distinct from $1
                    limit 1000) t) as unread,
                (select count(*) from activity a
                 where a.user_id = $1 and a.chat_id = c.id and a.read_at is null and a.kind = 'mention') as mentions,
                case when c.member_count > $3 then 0
                     else coalesce((select max(o.last_read_seq) from chat_members o
                                    where o.chat_id = c.id and o.user_id <> $1
                                      and (not o.bot or c.kind = 'direct')), 0) end as peers_read_seq,
                exists (select 1 from chat_members b where b.chat_id = c.id and b.bot) as bots,
                p.id as peer_id, p.username as peer_username, p.display_name as peer_name, p.bio as peer_bio,
                p.avatar_id as peer_avatar, p.last_seen_at as peer_seen, p.online_until > now() as peer_online,
                p.is_bot as peer_bot,
                l.id as last_id, l.seq as last_message_seq, l.body as last_body,
                case when l.card is not null then coalesce(l.card ->> 'title', l.via ->> 'name') end as last_card,
                l.system as last_system, l.created_at as last_at,
                (select f.kind || ':' || f.name from message_files mf join files f on f.id = mf.file_id
                 where mf.message_id = l.id order by mf.position limit 1) as last_file,
                s.id as last_sender_id, s.username as last_sender_username, s.display_name as last_sender_name,
                s.avatar_id as last_sender_avatar, s.is_bot as last_sender_bot
         from chat_members m
         join chats c on c.id = m.chat_id
         left join lateral (
            select u.* from chat_members pm join users u on u.id = pm.user_id
            where c.kind = 'direct' and pm.chat_id = c.id and pm.user_id <> $1 limit 1) p on true
         left join lateral (
            select x.* from messages x
            where x.chat_id = c.id and x.thread_root is null and x.deleted_at is null
            order by x.seq desc limit 1) l on true
         left join users s on s.id = l.sender_id
         where m.user_id = $1 and ($2::uuid is null or c.id = $2)
           and ($4::uuid is null or c.space_id = $4 or c.id = $4)
           -- Someone opened a chat with me but has not written yet: do not show it.
           and ($2::uuid is not null or c.kind <> 'direct' or c.last_seq > 0 or c.created_by = $1)
         order by m.pinned desc, c.last_message_at desc",
    )
    .bind(user)
    .bind(only)
    .bind(limits::CROWD)
    .bind(space)
    .fetch_all(db)
    .await?;
    rows.into_iter().map(ChatRow::into_chat).collect()
}

pub async fn load_chat(db: impl PgExecutor<'_>, user: UserId, chat: ChatId) -> ApiResult<Chat> {
    load_chats(db, user, Which::One(chat))
        .await?
        .pop()
        .ok_or_else(|| ApiError::not_found(t!("This chat was not found")))
}

#[derive(Deserialize)]
struct ListQuery {
    space: Option<ChatId>,
    /// Spaces are only listed for those who ask. Nobody can write in them, and older apps do not know what they are.
    #[serde(default)]
    spaces: bool,
}

async fn list(State(app): State<App>, auth: Auth, Query(query): Query<ListQuery>) -> ApiResult<Json<Vec<Chat>>> {
    let which = query.space.map_or(Which::All, Which::In);
    let mut chats = load_chats(&app.db, auth.user, which).await?;
    if !query.spaces && query.space.is_none() {
        chats.retain(|chat| chat.kind != ChatKind::Space);
    }
    Ok(Json(chats.into_iter().map(|chat| as_seen_by(&auth, chat)).collect()))
}

async fn one(State(app): State<App>, auth: Auth, Path(id): Path<ChatId>) -> ApiResult<Json<Chat>> {
    let chat = load_chat(&app.db, auth.user, id).await?;
    Ok(Json(as_seen_by(&auth, chat)))
}

/// Programs do not get to read the last message where nothing but people may read along.
fn as_seen_by(auth: &Auth, chat: Chat) -> Chat {
    let last_message = chat.last_message.filter(|_| chat.ai_allowed || !auth.is_program());
    Chat { last_message, ..chat }
}

// ---- Creating ----

/// The two chats everyone starts with: Saved messages and My assistant.
pub async fn create_personal(conn: &mut PgConnection, user: UserId) -> ApiResult<()> {
    for kind in [ChatKind::Saved, ChatKind::Assistant] {
        insert_chat(conn, kind, "", "", None, user).await?;
    }
    Ok(())
}

async fn insert_chat(
    conn: &mut PgConnection,
    kind: ChatKind,
    title: &str,
    about: &str,
    handle: Option<&str>,
    owner: UserId,
) -> ApiResult<ChatId> {
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into chats (id, kind, title, about, handle, created_by, member_count)
         values ($1, $2, $3, $4, $5, $6, 1)",
    )
    .bind(id)
    .bind(kind.as_str())
    .bind(title)
    .bind(about)
    .bind(handle)
    .bind(owner)
    .execute(&mut *conn)
    .await
    .map_err(handle_taken)?;
    sqlx::query("insert into chat_members (chat_id, user_id, role) values ($1, $2, 'owner')")
        .bind(id)
        .bind(owner)
        .execute(conn)
        .await?;
    Ok(id)
}

fn handle_taken(error: sqlx::Error) -> ApiError {
    if error.as_database_error().is_some_and(|e| e.is_unique_violation()) {
        return ApiError::conflict("handle_taken", t!("This public name is already in use"));
    }
    error.into()
}

pub fn clean_title(title: &str) -> ApiResult<String> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() || title.chars().count() > limits::TITLE_MAX {
        return Err(ApiError::invalid(t!("The name needs 1 to {max} characters", max = limits::TITLE_MAX)));
    }
    Ok(title)
}

fn clean_about(about: &str) -> ApiResult<String> {
    if about.chars().count() > limits::ABOUT_MAX {
        return Err(ApiError::invalid(t!(
            "The description can have {max} characters at most",
            max = limits::ABOUT_MAX
        )));
    }
    Ok(about.trim().to_owned())
}

fn clean_handle(handle: &str) -> ApiResult<Option<String>> {
    let handle = handle.trim().trim_start_matches('@').to_lowercase();
    if handle.is_empty() {
        return Ok(None);
    }
    if !valid_username(&handle) {
        return Err(ApiError::invalid(t!(
            "Public names have {min} to {max} characters: letters a to z, digits and _, starting with a letter",
            min = limits::USERNAME_MIN,
            max = limits::USERNAME_MAX
        )));
    }
    Ok(Some(handle))
}

async fn create(State(app): State<App>, auth: Auth, Json(req): Json<CreateChat>) -> ApiResult<Json<Chat>> {
    if !req.kind.is_community() || (req.kind == ChatKind::Space && req.space.is_some()) {
        return Err(ApiError::invalid(t!("You can create groups and channels")));
    }
    app.limiter.check(limiter::CREATE, auth.user)?;
    if req.members.len() > limits::GROUP_MAX_INVITE {
        return Err(ApiError::invalid(t!("Invite up to {max} people at a time", max = limits::GROUP_MAX_INVITE)));
    }
    let title = clean_title(&req.title)?;
    let about = clean_about(&req.about)?;
    let handle = req.handle.as_deref().map(clean_handle).transpose()?.flatten();

    if let Some(space) = req.space {
        let new = spaces::NewChannel {
            kind: req.kind,
            title: &title,
            about: &about,
            section: req.section,
            private: req.private.then_some(&req.members),
        };
        let chat = spaces::add_channel(&app, auth.user, space, new).await?;
        return load_chat(&app.db, auth.user, chat).await.map(Json);
    }

    let mut tx = app.db.begin().await?;
    bots::check_guests(&mut tx, auth.user, &req.members).await?;
    let chat = insert_chat(&mut tx, req.kind, &title, &about, handle.as_deref(), auth.user).await?;
    if req.kind == ChatKind::Space {
        spaces::furnish(&mut tx, chat, auth.user, &req.channels).await?;
    } else {
        let by = name_of(&mut tx, auth.user).await?;
        messages::insert(&mut tx, Draft::system(chat, SystemNote::Created { by })).await?;
    }
    add_people(&mut tx, chat, req.kind, &req.members).await?;
    tx.commit().await?;
    load_chat(&app.db, auth.user, chat).await.map(Json)
}

async fn open_direct(State(app): State<App>, auth: Auth, Path(peer): Path<UserId>) -> ApiResult<Json<Chat>> {
    if peer == auth.user {
        let saved: ChatId = sqlx::query_scalar(
            "select c.id from chats c join chat_members m on m.chat_id = c.id
             where m.user_id = $1 and c.kind = 'saved'",
        )
        .bind(auth.user)
        .fetch_one(&app.db)
        .await?;
        return load_chat(&app.db, auth.user, saved).await.map(Json);
    }
    app.limiter.check(limiter::CREATE, auth.user)?;
    let other = users::load_user(&app, peer).await?;
    if other.bot && !bots::may_talk(&app, auth.user, peer).await? {
        return Err(ApiError::forbidden(t!("Only the owner of this bot can write to it")));
    }

    let (low, high) = (auth.user.min(peer), auth.user.max(peer));
    let key = format!("{low}:{high}");
    let mut tx = app.db.begin().await?;
    // Two people may open the chat at the same moment: one creates it, the other waits and gets the same one.
    let created: Option<ChatId> = sqlx::query_scalar(
        "insert into chats (id, kind, created_by, direct_key, member_count) values ($1, 'direct', $2, $3, 2)
         on conflict (direct_key) do nothing returning id",
    )
    .bind(Uuid::now_v7())
    .bind(auth.user)
    .bind(&key)
    .fetch_optional(&mut *tx)
    .await?;
    let chat = match created {
        Some(chat) => {
            sqlx::query("insert into chat_members (chat_id, user_id, bot) values ($1, $2, false), ($1, $3, $4)")
                .bind(chat)
                .bind(auth.user)
                .bind(peer)
                .bind(other.bot)
                .execute(&mut *tx)
                .await?;
            // A bot says hello first.
            if other.bot {
                bots::work::greet(&mut tx, chat, &[auth.user]).await?;
            }
            chat
        }
        None => {
            sqlx::query_scalar("select id from chats where direct_key = $1").bind(&key).fetch_one(&mut *tx).await?
        }
    };
    tx.commit().await?;
    load_chat(&app.db, auth.user, chat).await.map(Json)
}

// ---- Changing ----

async fn update(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<ChatId>,
    Json(req): Json<UpdateChat>,
) -> ApiResult<Json<Chat>> {
    let access = Access::load(&app.db, id, auth.user).await?;
    let only_ai = req.title.is_none() && req.about.is_none() && req.handle.is_none() && req.avatar.is_none();
    if !(only_ai && access.kind == ChatKind::Direct) {
        access.require_community()?;
        access.require_manager()?;
    }
    let title = req.title.as_deref().map(clean_title).transpose()?;
    let about = req.about.as_deref().map(clean_about).transpose()?;
    let handle = req.handle.as_deref().map(clean_handle).transpose()?;
    if access.space.is_some() && handle.as_ref().is_some_and(Option::is_some) {
        return Err(ApiError::invalid(t!("The space can have a public name, its channels cannot")));
    }
    if let Some(avatar) = req.avatar {
        files::own_avatar(&app, auth.user, avatar).await?;
    }

    let mut tx = app.db.begin().await?;
    sqlx::query(
        "update chats set title = coalesce($2, title), about = coalesce($3, about),
                handle = case when $4 then $5 else handle end,
                avatar_id = coalesce($6, avatar_id), ai_allowed = coalesce($7, ai_allowed)
         where id = $1",
    )
    .bind(id)
    .bind(&title)
    .bind(&about)
    .bind(handle.is_some())
    .bind(handle.flatten())
    .bind(req.avatar)
    .bind(req.ai_allowed)
    .execute(&mut *tx)
    .await
    .map_err(handle_taken)?;

    let by = name_of(&mut tx, auth.user).await?;
    if let Some(title) = title.filter(|t| *t != access.title && access.kind != ChatKind::Space) {
        messages::insert(&mut tx, Draft::system(id, SystemNote::Renamed { by: by.clone(), title })).await?;
    }
    match req.ai_allowed {
        Some(allowed) if access.kind == ChatKind::Space => spaces::allow_ai(&mut tx, id, &by, allowed).await?,
        Some(allowed) if allowed != access.ai_allowed => {
            messages::insert(&mut tx, Draft::system(id, SystemNote::AiAllowed { by, allowed })).await?;
        }
        _ => {}
    }
    bus::append(&mut tx, id, &ChatEvent::ChatUpdated, &[]).await?;
    tx.commit().await?;
    load_chat(&app.db, auth.user, id).await.map(Json)
}

async fn destroy(State(app): State<App>, auth: Auth, Path(id): Path<ChatId>) -> ApiResult<StatusCode> {
    let access = Access::load(&app.db, id, auth.user).await?;
    access.require_community()?;
    if access.space.is_some() {
        access.require_manager()?;
    } else if access.role != Role::Owner {
        return Err(ApiError::forbidden(t!("Only the owner can delete the chat")));
    }
    let mut tx = app.db.begin().await?;
    let members: Vec<UserId> = sqlx::query_scalar("select user_id from chat_members where chat_id = $1")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    sqlx::query("delete from chats where id = $1").bind(id).execute(&mut *tx).await?;
    bus::publish(&mut tx, &Note::People { to: members, frame: ServerFrame::ChatGone { chat_id: id } }).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn update_membership(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<ChatId>,
    Json(req): Json<UpdateMembership>,
) -> ApiResult<Json<Chat>> {
    sqlx::query(
        "update chat_members set muted = coalesce($3, muted), pinned = coalesce($4, pinned),
                archived = coalesce($5, archived)
         where chat_id = $1 and user_id = $2",
    )
    .bind(id)
    .bind(auth.user)
    .bind(req.muted)
    .bind(req.pinned)
    .bind(req.archived)
    .execute(&app.db)
    .await?;
    let chat = load_chat(&app.db, auth.user, id).await?;
    app.tell_people(vec![auth.user], ServerFrame::ChatChanged { chat_id: id }).await;
    Ok(Json(chat))
}

async fn mark_read(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<ChatId>,
    Json(req): Json<MarkRead>,
) -> ApiResult<StatusCode> {
    let access = Access::load(&app.db, id, auth.user).await?;
    let moved: Option<i64> = sqlx::query_scalar(
        "update chat_members m set last_read_seq = least($3, c.last_seq) from chats c
         where m.chat_id = $1 and m.user_id = $2 and c.id = m.chat_id and m.last_read_seq < least($3, c.last_seq)
         returning m.last_read_seq",
    )
    .bind(id)
    .bind(auth.user)
    .bind(req.seq)
    .fetch_optional(&app.db)
    .await?;
    let Some(seq) = moved else { return Ok(StatusCode::NO_CONTENT) };

    let cleared = sqlx::query(
        "update activity a set read_at = now() from messages m
         where a.user_id = $1 and a.chat_id = $2 and a.read_at is null
           and m.id = a.message_id and m.seq <= $3 and m.thread_root is null",
    )
    .bind(auth.user)
    .bind(id)
    .bind(seq)
    .execute(&app.db)
    .await?;
    if cleared.rows_affected() > 0 {
        crate::activity::announce(&app, auth.user).await?;
    }

    let frame = ServerFrame::Read { chat_id: id, user_id: auth.user, seq };
    let everyone = access.kind != ChatKind::Channel && access.member_count <= limits::CROWD;
    if everyone {
        app.tell(Note::Members { chat: id, except: None, frame }).await;
    } else {
        app.tell_people(vec![auth.user], frame).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---- Members ----

/// Adds one person. Returns how many there are now, or nothing when they are already in.
pub async fn add_member(conn: &mut PgConnection, chat: ChatId, user: UserId) -> ApiResult<Option<i32>> {
    // Newcomers do not start with a thousand unread messages. In a channel they have the role they have in its space.
    let joined: Option<(String, DateTime<Utc>)> = sqlx::query_as(
        "insert into chat_members (chat_id, user_id, last_read_seq, bot, role)
         select $1, u.id, c.last_seq, u.is_bot,
                coalesce((select s.role from chat_members s where s.chat_id = c.space_id and s.user_id = u.id),
                         'member')
         from users u, chats c where u.id = $2 and c.id = $1
         on conflict do nothing returning role, joined_at",
    )
    .bind(chat)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((role, joined_at)) = joined else { return Ok(None) };
    let member_count: i32 = sqlx::query_scalar(
        "update chats set member_count = member_count + 1 where id = $1 returning member_count",
    )
    .bind(chat)
    .fetch_one(&mut *conn)
    .await?;
    let row: UserRow = sqlx::query_as(concat!("select ", user_columns!(), " from users u where u.id = $1"))
        .bind(user)
        .fetch_one(&mut *conn)
        .await?;
    let member = Member { user: row.into(), role: parse_role(&role)?, joined_at: millis(joined_at) };
    bus::append(conn, chat, &ChatEvent::MemberJoined { member: Box::new(member), member_count }, &[]).await?;
    Ok(Some(member_count))
}

async fn add_people(
    conn: &mut PgConnection,
    chat: ChatId,
    kind: ChatKind,
    people: &[UserId],
) -> ApiResult<Vec<UserId>> {
    if kind == ChatKind::Space && !people.is_empty() {
        spaces::lock(conn, chat).await?;
    }
    let mut added = Vec::new();
    for &user in people {
        if add_member(conn, chat, user).await?.is_some() {
            if kind == ChatKind::Space {
                spaces::fill(conn, chat, user).await?;
            }
            added.push(user);
        }
    }
    Ok(added)
}

/// Where to write down who comes and goes. In a crowd it would bury what people say.
async fn guest_book(conn: &mut PgConnection, access: &Access) -> ApiResult<Option<ChatId>> {
    if access.member_count > limits::CROWD {
        return Ok(None);
    }
    Ok(match access.kind {
        ChatKind::Group => Some(access.chat),
        ChatKind::Space => spaces::front(conn, access.chat).await?,
        _ => None,
    })
}

#[derive(Deserialize)]
struct WhichMembers {
    /// Part of a name.
    #[serde(default)]
    q: String,
    /// How many are known already.
    #[serde(default)]
    offset: i64,
}

async fn members(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<ChatId>,
    Query(which): Query<WhichMembers>,
) -> ApiResult<Json<Vec<Member>>> {
    Access::load(&app.db, id, auth.user).await?;
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        user: UserRow,
        role: String,
        joined_at: DateTime<Utc>,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "select ",
        user_columns!(),
        ", m.role, m.joined_at from chat_members m join users u on u.id = m.user_id
           where m.chat_id = $1 and ($2 = '' or u.search_text like '%' || $2 || '%')
           order by array_position(array['owner', 'admin', 'member'], m.role), u.search_text, u.id
           limit $3 offset $4"
    ))
    .bind(id)
    .bind(like_escape(&fold(&which.q)))
    .bind(limits::MEMBERS_PAGE as i64)
    .bind(which.offset.max(0))
    .fetch_all(&app.db)
    .await?;
    rows.into_iter()
        .map(|row| {
            Ok(Member { user: row.user.into(), role: parse_role(&row.role)?, joined_at: millis(row.joined_at) })
        })
        .collect::<ApiResult<_>>()
        .map(Json)
}

async fn add_members(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<ChatId>,
    Json(req): Json<AddMembers>,
) -> ApiResult<StatusCode> {
    let access = Access::load(&app.db, id, auth.user).await?;
    access.require_community()?;
    if access.kind == ChatKind::Channel || access.space.is_some() {
        access.require_manager()?;
    }
    if access.space.is_some() && !access.private {
        return Err(ApiError::invalid(t!("Everyone in the space is in this channel. Add people to the space")));
    }
    if req.user_ids.is_empty() || req.user_ids.len() > limits::GROUP_MAX_INVITE {
        return Err(ApiError::invalid(t!("Pick 1 to {max} people", max = limits::GROUP_MAX_INVITE)));
    }
    let mut tx = app.db.begin().await?;
    bots::check_guests(&mut tx, auth.user, &req.user_ids).await?;
    if let Some(space) = access.space {
        spaces::check_all_in(&mut tx, space, &req.user_ids).await?;
    }
    let added = add_people(&mut tx, id, access.kind, &req.user_ids).await?;
    if !added.is_empty()
        && let Some(book) = guest_book(&mut tx, &access).await?
    {
        let by = name_of(&mut tx, auth.user).await?;
        let names: Vec<String> = sqlx::query_scalar("select display_name from users where id = any($1)")
            .bind(&added)
            .fetch_all(&mut *tx)
            .await?;
        messages::insert(&mut tx, Draft::system(book, SystemNote::Added { by, names })).await?;
        bots::work::greet(&mut tx, book, &added).await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn remove_member(
    State(app): State<App>,
    auth: Auth,
    Path((id, target)): Path<(ChatId, UserId)>,
) -> ApiResult<StatusCode> {
    let access = Access::load(&app.db, id, auth.user).await?;
    access.require_community()?;
    let leaving = target == auth.user;
    if access.space.is_some() && !access.private {
        return Err(ApiError::invalid(t!(
            "Everyone in the space is in this channel. Only leaving the space changes that"
        )));
    }
    if access.space.is_some() && leaving && access.role == Role::Owner {
        return Err(ApiError::invalid(t!("The owner of a space is in all of its channels")));
    }
    let mut tx = app.db.begin().await?;
    if access.kind == ChatKind::Space {
        spaces::lock(&mut tx, id).await?;
    }
    let missing = |_| ApiError::not_found(t!("This person was not found"));
    let name = name_of(&mut tx, target).await.map_err(missing)?;
    if !leaving {
        let other = Access::load(&mut *tx, id, target).await?;
        if !access.role.can_manage() || other.role >= access.role {
            return Err(ApiError::forbidden(t!("You cannot remove this person")));
        }
    }

    sqlx::query("delete from chat_members where chat_id = $1 and user_id = $2")
        .bind(id)
        .bind(target)
        .execute(&mut *tx)
        .await?;
    let member_count: i32 = sqlx::query_scalar(
        "update chats set member_count = member_count - 1 where id = $1 returning member_count",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    calls::remove_person(&mut tx, id, target).await?;
    if access.kind == ChatKind::Space {
        spaces::clear(&mut tx, id, target).await?;
    }
    let gone = Note::People { to: vec![target], frame: ServerFrame::ChatGone { chat_id: id } };
    // Bots do not keep a place alive.
    let anybody: bool =
        sqlx::query_scalar("select exists (select 1 from chat_members where chat_id = $1 and not bot)")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if !anybody {
        sqlx::query("delete from chats where id = $1").bind(id).execute(&mut *tx).await?;
        bus::publish(&mut tx, &gone).await?;
        tx.commit().await?;
        return Ok(StatusCode::NO_CONTENT);
    }
    if leaving && access.role == Role::Owner {
        // A group cannot be left without an owner: hand it to the longest-serving admin, or member.
        let heir: UserId = sqlx::query_scalar(
            "update chat_members set role = 'owner' where (chat_id, user_id) = (
                select chat_id, user_id from chat_members where chat_id = $1 and not bot
                order by role = 'admin' desc, joined_at limit 1)
             returning user_id",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        bus::append(&mut tx, id, &ChatEvent::RoleChanged { user_id: heir, role: Role::Owner }, &[]).await?;
        if access.kind == ChatKind::Space {
            spaces::spread_role(&mut tx, id, heir, Role::Owner).await?;
        }
    }
    if let Some(book) = guest_book(&mut tx, &access).await? {
        let note = if leaving {
            SystemNote::Left { name }
        } else {
            SystemNote::Removed { by: name_of(&mut tx, auth.user).await?, name }
        };
        messages::insert(&mut tx, Draft::system(book, note)).await?;
    }
    bus::append(&mut tx, id, &ChatEvent::MemberLeft { user_id: target, member_count }, &[]).await?;
    bus::publish(&mut tx, &gone).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn set_role(
    State(app): State<App>,
    auth: Auth,
    Path((id, target)): Path<(ChatId, UserId)>,
    Json(req): Json<SetRole>,
) -> ApiResult<StatusCode> {
    let access = Access::load(&app.db, id, auth.user).await?;
    access.require_community()?;
    if access.space.is_some() {
        return Err(ApiError::invalid(t!("Roles belong to the space and count in all of its channels")));
    }
    if access.role != Role::Owner || target == auth.user {
        return Err(ApiError::forbidden(t!("Only the owner can change roles")));
    }
    let mut tx = app.db.begin().await?;
    if access.kind == ChatKind::Space {
        spaces::lock(&mut tx, id).await?;
    }
    Access::load(&mut *tx, id, target).await?;
    let is_bot: bool = sqlx::query_scalar("select bot from chat_members where chat_id = $1 and user_id = $2")
        .bind(id)
        .bind(target)
        .fetch_one(&mut *tx)
        .await?;
    if is_bot && req.role == Role::Owner {
        return Err(ApiError::invalid(t!("A bot can be an admin, but not the owner")));
    }
    let mut changes = vec![(target, req.role)];
    if req.role == Role::Owner {
        changes.push((auth.user, Role::Admin));
    }
    for (user_id, role) in changes {
        sqlx::query("update chat_members set role = $3 where chat_id = $1 and user_id = $2")
            .bind(id)
            .bind(user_id)
            .bind(role.as_str())
            .execute(&mut *tx)
            .await?;
        bus::append(&mut tx, id, &ChatEvent::RoleChanged { user_id, role }, &[]).await?;
        if access.kind == ChatKind::Space {
            spaces::spread_role(&mut tx, id, user_id, role).await?;
        }
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Invites and discovery ----

async fn new_invite(State(app): State<App>, auth: Auth, Path(id): Path<ChatId>) -> ApiResult<Json<Invite>> {
    let access = Access::load(&app.db, id, auth.user).await?;
    access.require_community()?;
    access.require_manager()?;
    if access.space.is_some() {
        return Err(ApiError::invalid(t!("Invite people to the space. They see its channels then")));
    }
    let code = BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 12]>());
    sqlx::query("update chats set invite_code = $2 where id = $1").bind(id).bind(&code).execute(&app.db).await?;
    Ok(Json(Invite { code }))
}

async fn drop_invite(State(app): State<App>, auth: Auth, Path(id): Path<ChatId>) -> ApiResult<StatusCode> {
    Access::load(&app.db, id, auth.user).await?.require_manager()?;
    sqlx::query("update chats set invite_code = null where id = $1").bind(id).execute(&app.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(FromRow)]
struct CardRow {
    id: ChatId,
    kind: String,
    title: String,
    about: String,
    handle: Option<String>,
    avatar_id: Option<FileId>,
    member_count: i32,
    joined: bool,
}

impl CardRow {
    fn into_card(self) -> ApiResult<ChatCard> {
        Ok(ChatCard {
            id: self.id,
            kind: parse_kind(&self.kind)?,
            title: self.title,
            about: self.about,
            handle: self.handle,
            avatar: self.avatar_id,
            member_count: self.member_count,
            joined: self.joined,
        })
    }
}

async fn invited(app: &App, user: UserId, code: &str) -> ApiResult<ChatCard> {
    app.limiter.check(limiter::SEARCH, user)?;
    let row: Option<CardRow> = sqlx::query_as(
        "select c.id, c.kind, c.title, c.about, c.handle, c.avatar_id, c.member_count,
                exists(select 1 from chat_members m where m.chat_id = c.id and m.user_id = $1) as joined
         from chats c where c.invite_code = $2",
    )
    .bind(user)
    .bind(code)
    .fetch_optional(&app.db)
    .await?;
    row.ok_or_else(|| ApiError::not_found(t!("This invite no longer works")))?.into_card()
}

async fn peek_invite(State(app): State<App>, auth: Auth, Path(code): Path<String>) -> ApiResult<Json<ChatCard>> {
    invited(&app, auth.user, &code).await.map(Json)
}

async fn join_by_invite(State(app): State<App>, auth: Auth, Path(code): Path<String>) -> ApiResult<Json<Chat>> {
    let card = invited(&app, auth.user, &code).await?;
    join(&app, auth.user, card.id, card.kind).await.map(Json)
}

async fn join_public(State(app): State<App>, auth: Auth, Path(id): Path<ChatId>) -> ApiResult<Json<Chat>> {
    let kind: Option<String> = sqlx::query_scalar("select kind from chats where id = $1 and handle is not null")
        .bind(id)
        .fetch_optional(&app.db)
        .await?;
    let missing = || ApiError::not_found(t!("This chat was not found, or it is not public"));
    let kind = kind.ok_or_else(missing)?;
    join(&app, auth.user, id, parse_kind(&kind)?).await.map(Json)
}

async fn join(app: &App, user: UserId, chat: ChatId, kind: ChatKind) -> ApiResult<Chat> {
    app.limiter.check(limiter::CREATE, user)?;
    let mut tx = app.db.begin().await?;
    if !add_people(&mut tx, chat, kind, &[user]).await?.is_empty() {
        let access = Access::load(&mut *tx, chat, user).await?;
        if let Some(book) = guest_book(&mut tx, &access).await? {
            let name = name_of(&mut tx, user).await?;
            messages::insert(&mut tx, Draft::system(book, SystemNote::Joined { name })).await?;
            bots::work::greet(&mut tx, book, &[user]).await?;
        }
    }
    tx.commit().await?;
    load_chat(&app.db, user, chat).await
}

#[derive(Deserialize)]
struct Discover {
    #[serde(default)]
    q: String,
}

async fn discover(
    State(app): State<App>,
    auth: Auth,
    Query(query): Query<Discover>,
) -> ApiResult<Json<Vec<ChatCard>>> {
    app.limiter.check(limiter::SEARCH, auth.user)?;
    let needle = query.q.trim().trim_start_matches('@').to_lowercase();
    let rows: Vec<CardRow> = sqlx::query_as(
        "select c.id, c.kind, c.title, c.about, c.handle, c.avatar_id, c.member_count,
                exists(select 1 from chat_members m where m.chat_id = c.id and m.user_id = $1) as joined
         from chats c
         where c.handle is not null
           and ($2 = '' or c.handle like $2 || '%' or lower(c.title) like '%' || $2 || '%')
         order by c.member_count desc, c.last_message_at desc limit 40",
    )
    .bind(auth.user)
    .bind(like_escape(&needle))
    .fetch_all(&app.db)
    .await?;
    rows.into_iter().map(CardRow::into_card).collect::<ApiResult<_>>().map(Json)
}

// ---- Catching up ----

async fn sync(State(app): State<App>, auth: Auth, Json(req): Json<SyncRequest>) -> ApiResult<Json<SyncResponse>> {
    if req.have.len() > 1_000 {
        return Err(ApiError::invalid(t!("That is too many chats at once")));
    }
    let ids: Vec<ChatId> = req.have.keys().copied().collect();
    let latest: HashMap<ChatId, i64> = sqlx::query_as(
        "select c.id, c.last_event from chats c join chat_members m on m.chat_id = c.id
         where m.user_id = $1 and c.id = any($2)",
    )
    .bind(auth.user)
    .bind(&ids)
    .fetch_all(&app.db)
    .await?
    .into_iter()
    .collect();

    let mut response = SyncResponse::default();
    let (mut chats, mut since) = (Vec::new(), Vec::new());
    for (chat, have) in req.have {
        // Missing here means the person left; the new chat list will show it.
        let Some(&last) = latest.get(&chat) else { continue };
        if last - have > MAX_MISSED || have > last {
            response.reload.push(chat);
        } else if last > have {
            chats.push(chat);
            since.push(have);
        }
    }
    let rows: Vec<(ChatId, i64, i64, Sql<ChatEvent>)> = sqlx::query_as(
        "select e.chat_id, h.event, e.event, e.data
         from unnest($1::uuid[], $2::bigint[]) as h(chat_id, event)
         join chat_events e on e.chat_id = h.chat_id and e.event > h.event
         order by e.chat_id, e.event",
    )
    .bind(&chats)
    .bind(&since)
    .fetch_all(&app.db)
    .await?;
    let mut expected: HashMap<ChatId, i64> = HashMap::new();
    for (chat, have, event, Sql(data)) in rows {
        if response.reload.contains(&chat) {
            continue;
        }
        // Old events were cleaned up, so there is a gap: load from scratch to be safe.
        let next = expected.entry(chat).or_insert(have + 1);
        if event != *next {
            response.missed.retain(|m| m.chat_id != chat);
            response.reload.push(chat);
            continue;
        }
        *next += 1;
        response.missed.push(MissedEvent { chat_id: chat, event, data });
    }
    response.reload.extend(chats.into_iter().filter(|c| !expected.contains_key(c)));
    Ok(Json(response))
}
