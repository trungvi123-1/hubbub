//! Spaces: groups that hold channels, the way Slack and Discord have them.
//!
//! A channel is an ordinary group or channel that knows its space. Everyone in the space has a row in `chat_members` for
//! every open channel, with the role they have in the space, so whatever works in a chat works in a channel without knowing
//! about any of this. What keeps those rows in step is here.

use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{post, put},
};
use hubbub_protocol::{
    ChatId, UserId, Uuid,
    chat::{ArrangeSpace, Chat, ChatKind, FirstChannel, Role, Section, SystemNote},
    event::{ChatEvent, ServerFrame},
    limits,
};
use sqlx::{PgConnection, types::Json as Sql};

use crate::{
    auth::Auth,
    bus::{self, Note},
    calls,
    chats::{self, Access},
    error::{ApiError, ApiResult, Json},
    limiter,
    messages::{self, Draft},
    state::App,
};

pub fn routes() -> Router<App> {
    Router::new().route("/chats/{id}/layout", put(arrange)).route("/chats/{id}/split", post(split))
}

/// Whatever changes who is in a space, or which channels it has, waits here first.
pub async fn lock(conn: &mut PgConnection, space: ChatId) -> sqlx::Result<()> {
    // Always in the same order. Otherwise two people who join at the same moment could wait for each other for ever.
    // And "no key": whoever writes in a channel makes sure that its space still exists, which "for update" would hold up.
    for sql in [
        "select from chats where id = $1 for no key update",
        "select from chats where space_id = $1 order by id for no key update",
    ] {
        sqlx::query(sql).bind(space).execute(&mut *conn).await?;
    }
    Ok(())
}

// ---- Who is in which channel ----

/// Puts somebody who has just come into the space into its channels.
pub async fn fill(conn: &mut PgConnection, space: ChatId, user: UserId) -> sqlx::Result<()> {
    sqlx::query(
        "with added as (
            insert into chat_members (chat_id, user_id, role, last_read_seq, bot)
            select c.id, m.user_id, m.role, c.last_seq, m.bot
            from chats c join chat_members m on m.chat_id = c.space_id and m.user_id = $2
            where c.space_id = $1 and (not c.private or m.role = 'owner')
            on conflict do nothing returning chat_id)
         update chats c set member_count = c.member_count + 1 from added a where c.id = a.chat_id",
    )
    .bind(space)
    .bind(user)
    .execute(conn)
    .await
    .map(drop)
}

/// Takes somebody who has left the space out of all its channels.
pub async fn clear(conn: &mut PgConnection, space: ChatId, user: UserId) -> ApiResult<()> {
    let left: Vec<(ChatId, bool, i32)> = sqlx::query_as(
        "with gone as (
            delete from chat_members m using chats c
            where c.space_id = $1 and m.chat_id = c.id and m.user_id = $2 returning m.chat_id)
         update chats c set member_count = c.member_count - 1 from gone g where c.id = g.chat_id
         returning c.id, c.private, c.member_count",
    )
    .bind(space)
    .bind(user)
    .fetch_all(&mut *conn)
    .await?;
    for (chat, private, member_count) in left {
        calls::remove_person(conn, chat, user).await?;
        // The others know from the space who is in its open channels.
        if private {
            let event = ChatEvent::MemberLeft { user_id: user, member_count };
            bus::append(conn, chat, &event, &[]).await?;
        }
    }
    Ok(())
}

/// What somebody may do in the space, they may do in all of its channels. The owner is in every one of them, so none is ever
/// left without anybody who looks after it.
pub async fn spread_role(conn: &mut PgConnection, space: ChatId, user: UserId, role: Role) -> ApiResult<()> {
    sqlx::query(
        "update chat_members m set role = $3 from chats c
         where c.space_id = $1 and m.chat_id = c.id and m.user_id = $2",
    )
    .bind(space)
    .bind(user)
    .bind(role.as_str())
    .execute(&mut *conn)
    .await?;
    if role == Role::Owner {
        let hidden: Vec<ChatId> = sqlx::query_scalar(
            "select id from chats c where space_id = $1 and private
             and not exists (select 1 from chat_members m where m.chat_id = c.id and m.user_id = $2) order by id",
        )
        .bind(space)
        .bind(user)
        .fetch_all(&mut *conn)
        .await?;
        for chat in hidden {
            chats::add_member(conn, chat, user).await?;
        }
    }
    Ok(())
}

/// Only people from the space can come into its private channels.
pub async fn check_all_in(conn: &mut PgConnection, space: ChatId, people: &[UserId]) -> ApiResult<()> {
    let missing: bool = sqlx::query_scalar(
        "select exists (select 1 from unnest($2::uuid[]) as p(id)
                        where not exists (select 1 from chat_members where chat_id = $1 and user_id = p.id))",
    )
    .bind(space)
    .bind(people)
    .fetch_one(conn)
    .await?;
    if missing { Err(ApiError::invalid(t!("Add them to the space first"))) } else { Ok(()) }
}

/// Where the space says hello to newcomers: its oldest channel that is open to everyone.
pub async fn front(conn: &mut PgConnection, space: ChatId) -> sqlx::Result<Option<ChatId>> {
    sqlx::query_scalar(
        "select id from chats where space_id = $1 and kind = 'group' and not private order by id limit 1",
    )
    .bind(space)
    .fetch_optional(conn)
    .await
}

// ---- Channels ----

pub struct NewChannel<'a> {
    pub kind: ChatKind,
    pub title: &'a str,
    pub about: &'a str,
    pub section: Option<Uuid>,
    /// Set when only some people are to be in it.
    pub private: Option<&'a Vec<UserId>>,
}

async fn insert_channel(
    conn: &mut PgConnection,
    space: ChatId,
    maker: UserId,
    new: NewChannel<'_>,
) -> ApiResult<ChatId> {
    let id = Uuid::now_v7();
    sqlx::query(
        "insert into chats (id, kind, title, about, created_by, space_id, section, private, ai_allowed, position)
         select $1, $2, $3, $4, $5, s.id, $7, $8, s.ai_allowed,
                (select coalesce(max(position) + 1, 0) from chats where space_id = s.id)
         from chats s where s.id = $6",
    )
    .bind(id)
    .bind(new.kind.as_str())
    .bind(new.title)
    .bind(new.about)
    .bind(maker)
    .bind(space)
    .bind(new.section)
    .bind(new.private.is_some())
    .execute(&mut *conn)
    .await?;
    let people = sqlx::query(
        "insert into chat_members (chat_id, user_id, role, bot)
         select $1, user_id, role, bot from chat_members
         where chat_id = $2 and ($3 or role = 'owner' or user_id = $4 or user_id = any($5))",
    )
    .bind(id)
    .bind(space)
    .bind(new.private.is_none())
    .bind(maker)
    .bind(new.private.map(Vec::as_slice).unwrap_or_default())
    .execute(&mut *conn)
    .await?;
    sqlx::query("update chats set member_count = $2 where id = $1")
        .bind(id)
        .bind(people.rows_affected() as i32)
        .execute(&mut *conn)
        .await?;
    let by = chats::name_of(conn, maker).await?;
    messages::insert(conn, Draft::system(id, SystemNote::Created { by })).await?;
    // That a channel exists is nothing anybody has to read.
    sqlx::query(
        "update chat_members m set last_read_seq = c.last_seq from chats c where c.id = $1 and m.chat_id = c.id",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

/// Gives a new space its first channels.
pub async fn furnish(
    conn: &mut PgConnection,
    space: ChatId,
    owner: UserId,
    channels: &[FirstChannel],
) -> ApiResult<()> {
    if channels.len() > limits::SECTIONS_MAX {
        return Err(ApiError::invalid(t!("A space can start with {max} channels", max = limits::SECTIONS_MAX)));
    }
    let usual = [FirstChannel { kind: ChatKind::Group, title: t!("general").into(), section: String::new() }];
    let mut sections: Vec<Section> = Vec::new();
    for channel in if channels.is_empty() { &usual } else { channels } {
        if !matches!(channel.kind, ChatKind::Group | ChatKind::Channel) {
            return Err(ApiError::invalid(t!("You can create groups and channels")));
        }
        let title = chats::clean_title(&channel.title)?;
        let section = match channel.section.trim() {
            "" => None,
            name => match sections.iter().find(|s| s.title == name) {
                Some(known) => Some(known.id),
                None => {
                    let new = Section { id: Uuid::now_v7(), title: chats::clean_title(name)? };
                    sections.push(new.clone());
                    Some(new.id)
                }
            },
        };
        let new = NewChannel { kind: channel.kind, title: &title, about: "", section, private: None };
        insert_channel(conn, space, owner, new).await?;
    }
    sqlx::query("update chats set sections = $2 where id = $1")
        .bind(space)
        .bind(Sql(sections))
        .execute(conn)
        .await?;
    Ok(())
}

/// Lets AI read in all channels, or in none. Each of them says so.
pub async fn allow_ai(conn: &mut PgConnection, space: ChatId, by: &str, allowed: bool) -> ApiResult<()> {
    lock(conn, space).await?;
    let changed: Vec<ChatId> = sqlx::query_scalar(
        "update chats set ai_allowed = $2 where space_id = $1 and ai_allowed <> $2 returning id",
    )
    .bind(space)
    .bind(allowed)
    .fetch_all(&mut *conn)
    .await?;
    for chat in changed {
        messages::insert(conn, Draft::system(chat, SystemNote::AiAllowed { by: by.to_owned(), allowed })).await?;
        bus::append(conn, chat, &ChatEvent::ChatUpdated, &[]).await?;
    }
    Ok(())
}

/// The caller's place in a space that they look after.
async fn managed(app: &App, space: ChatId, user: UserId) -> ApiResult<Access> {
    let access = Access::load(&app.db, space, user).await?;
    if access.kind != ChatKind::Space {
        return Err(ApiError::invalid(t!("This only works in a space")));
    }
    access.require_manager()?;
    Ok(access)
}

pub async fn add_channel(app: &App, maker: UserId, space: ChatId, new: NewChannel<'_>) -> ApiResult<ChatId> {
    managed(app, space, maker).await?;
    let mut tx = app.db.begin().await?;
    lock(&mut tx, space).await?;
    let (count, Sql(sections)): (i64, Sql<Vec<Section>>) = sqlx::query_as(
        "select (select count(*) from chats where space_id = $1), sections from chats where id = $1",
    )
    .bind(space)
    .fetch_one(&mut *tx)
    .await?;
    if count >= limits::CHANNELS_MAX as i64 {
        return Err(ApiError::invalid(t!("A space can have {max} channels at most", max = limits::CHANNELS_MAX)));
    }
    let section = new.section.filter(|id| sections.iter().any(|s| s.id == *id));
    let chat = insert_channel(&mut tx, space, maker, NewChannel { section, ..new }).await?;
    let frame = ServerFrame::ChatChanged { chat_id: chat };
    bus::publish(&mut tx, &Note::Members { chat, except: None, frame }).await?;
    tx.commit().await?;
    Ok(chat)
}

/// Puts headings and channels in order.
async fn arrange(
    State(app): State<App>,
    auth: Auth,
    Path(space): Path<ChatId>,
    Json(req): Json<ArrangeSpace>,
) -> ApiResult<StatusCode> {
    managed(&app, space, auth.user).await?;
    if req.sections.len() > limits::SECTIONS_MAX || req.channels.len() > limits::CHANNELS_MAX {
        return Err(ApiError::invalid(t!("A space can have {max} headings at most", max = limits::SECTIONS_MAX)));
    }
    let mut sections: Vec<Section> = Vec::new();
    for section in req.sections {
        if sections.iter().all(|s| s.id != section.id) {
            sections.push(Section { id: section.id, title: chats::clean_title(&section.title)? });
        }
    }
    let known: Vec<Uuid> = sections.iter().map(|s| s.id).collect();
    let (ids, under): (Vec<ChatId>, Vec<Option<Uuid>>) = req.channels.iter().map(|c| (c.id, c.section)).unzip();

    let mut tx = app.db.begin().await?;
    lock(&mut tx, space).await?;
    sqlx::query("update chats set sections = $2 where id = $1")
        .bind(space)
        .bind(Sql(&sections))
        .execute(&mut *tx)
        .await?;
    // Private channels that this admin cannot see stay where they are.
    sqlx::query(
        "update chats c set section = x.section, position = x.position
         from unnest($2::uuid[], $3::uuid[]) with ordinality as x(id, section, position)
         where c.id = x.id and c.space_id = $1",
    )
    .bind(space)
    .bind(&ids)
    .bind(&under)
    .execute(&mut *tx)
    .await?;
    sqlx::query("update chats set section = null where space_id = $1 and section <> all($2)")
        .bind(space)
        .bind(&known)
        .execute(&mut *tx)
        .await?;
    bus::append(&mut tx, space, &ChatEvent::ChatUpdated, &[]).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Turns a group into a space. The space takes over its name, picture, link and people, and what was said until now becomes
/// its first channel.
async fn split(State(app): State<App>, auth: Auth, Path(group): Path<ChatId>) -> ApiResult<Json<Chat>> {
    app.limiter.check(limiter::CREATE, auth.user)?;
    let access = Access::load(&app.db, group, auth.user).await?;
    if !matches!(access.kind, ChatKind::Group | ChatKind::Channel) || access.space.is_some() {
        return Err(ApiError::invalid(t!("Only a group of its own can become a space")));
    }
    if access.role != Role::Owner {
        return Err(ApiError::forbidden(t!("Only the owner can turn this into a space")));
    }

    let space = Uuid::now_v7();
    let mut tx = app.db.begin().await?;
    let (title, handle, invite): (String, Option<String>, Option<String>) =
        sqlx::query_as("select title, handle, invite_code from chats where id = $1 for update")
            .bind(group)
            .fetch_one(&mut *tx)
            .await?;
    for sql in [
        "insert into chats (id, kind, title, about, avatar_id, created_by, ai_allowed, member_count, created_at)
         select $1, 'space', title, about, avatar_id, created_by, ai_allowed, member_count, created_at
         from chats where id = $2",
        "insert into chat_members (chat_id, user_id, role, muted, joined_at, bot)
         select $1, user_id, role, muted, joined_at, bot from chat_members where chat_id = $2",
    ] {
        sqlx::query(sql).bind(space).bind(group).execute(&mut *tx).await?;
    }
    // What people have set for the group counts for the space now.
    sqlx::query("update chat_members set muted = false, pinned = false, archived = false where chat_id = $1")
        .bind(group)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "update chats set space_id = $2, title = $3, about = '', avatar_id = null, handle = null, invite_code = null
         where id = $1",
    )
    .bind(group)
    .bind(space)
    .bind(t!("general"))
    .execute(&mut *tx)
    .await?;
    sqlx::query("update chats set handle = $2, invite_code = $3 where id = $1")
        .bind(space)
        .bind(handle)
        .bind(invite)
        .execute(&mut *tx)
        .await?;
    let by = chats::name_of(&mut tx, auth.user).await?;
    messages::insert(&mut tx, Draft::system(group, SystemNote::Moved { by, space: title })).await?;
    bus::append(&mut tx, group, &ChatEvent::ChatUpdated, &[]).await?;
    let frame = ServerFrame::ChatChanged { chat_id: space };
    bus::publish(&mut tx, &Note::Members { chat: space, except: None, frame }).await?;
    tx.commit().await?;
    chats::load_chat(&app.db, auth.user, space).await.map(Json)
}
