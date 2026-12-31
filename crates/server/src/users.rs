//! Profiles and finding people.

use axum::{
    Router,
    extract::{Path, Query, State},
    routing::get,
};
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    FileId, UserId, limits,
    text::fold,
    user::{Me, UpdateProfile, User},
};
use serde::Deserialize;
use sqlx::FromRow;

use crate::{
    auth::Auth,
    bus::Note,
    error::{ApiError, ApiResult, Json},
    files, limiter,
    state::{App, millis},
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/me", get(me).patch(update_me))
        .route("/users", get(search))
        .route("/users/{id}", get(profile))
}

/// The columns that make a [`User`], with the `users` table called `u`.
macro_rules! user_columns {
    () => {
        "u.id, u.username, u.display_name, u.bio, u.avatar_id, u.last_seen_at, u.is_bot,
         coalesce(u.online_until > now(), false) as online"
    };
}
pub(crate) use user_columns;

#[derive(FromRow)]
pub struct UserRow {
    pub id: UserId,
    pub username: String,
    pub display_name: String,
    pub bio: String,
    pub avatar_id: Option<FileId>,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub is_bot: bool,
    pub online: bool,
}

impl From<UserRow> for User {
    fn from(row: UserRow) -> Self {
        Self {
            id: row.id,
            username: row.username,
            display_name: row.display_name,
            bio: row.bio,
            avatar: row.avatar_id,
            online: row.online,
            last_seen: row.last_seen_at.map(millis),
            bot: row.is_bot,
        }
    }
}

pub fn clean_name(name: &str) -> ApiResult<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let length = name.chars().count();
    if length == 0 || length > limits::DISPLAY_NAME_MAX || name.chars().any(char::is_control) {
        return Err(ApiError::invalid(t!(
            "Your name needs 1 to {max} characters",
            max = limits::DISPLAY_NAME_MAX
        )));
    }
    Ok(name)
}

pub async fn load_user(app: &App, id: UserId) -> ApiResult<User> {
    let row: Option<UserRow> =
        sqlx::query_as(concat!("select ", user_columns!(), " from users u where u.id = $1"))
            .bind(id)
            .fetch_optional(&app.db)
            .await?;
    row.map(User::from).ok_or_else(|| ApiError::not_found(t!("This person was not found")))
}

pub async fn load_me(app: &App, id: UserId) -> ApiResult<Me> {
    let user = load_user(app, id).await?;
    let (has_ai, unread): (bool, i64) = sqlx::query_as(
        "select exists(select 1 from ai_connections where user_id = $1),
                (select count(*) from activity where user_id = $1 and read_at is null)",
    )
    .bind(id)
    .fetch_one(&app.db)
    .await?;
    Ok(Me { user, has_ai, unread_activity: unread as u32 })
}

async fn me(State(app): State<App>, auth: Auth) -> ApiResult<Json<Me>> {
    load_me(&app, auth.user).await.map(Json)
}

async fn update_me(State(app): State<App>, auth: Auth, Json(req): Json<UpdateProfile>) -> ApiResult<Json<Me>> {
    let name = req.display_name.as_deref().map(clean_name).transpose()?;
    if req.bio.as_deref().is_some_and(|b| b.chars().count() > limits::BIO_MAX) {
        return Err(ApiError::invalid(t!("The bio can have {max} characters at most", max = limits::BIO_MAX)));
    }
    if let Some(avatar) = req.avatar {
        files::own_avatar(&app, auth.user, avatar).await?;
    }
    sqlx::query(
        "update users set
            display_name = coalesce($2, display_name),
            search_text = coalesce($3, search_text),
            bio = coalesce($4, bio),
            avatar_id = case when $6 then null else coalesce($5, avatar_id) end
         where id = $1",
    )
    .bind(auth.user)
    .bind(&name)
    .bind(name.as_deref().map(fold))
    .bind(req.bio.as_deref().map(str::trim))
    .bind(req.avatar)
    .bind(req.remove_avatar)
    .execute(&app.db)
    .await?;

    show_change(&app, auth.user).await?;
    load_me(&app, auth.user).await.map(Json)
}

/// Whoever has a direct chat with this account sees its new name and picture right away.
pub async fn show_change(app: &App, user: UserId) -> ApiResult<()> {
    let chats: Vec<hubbub_protocol::ChatId> = sqlx::query_scalar(
        "select c.id from chats c join chat_members m on m.chat_id = c.id
         where m.user_id = $1 and c.kind = 'direct'",
    )
    .bind(user)
    .fetch_all(&app.db)
    .await?;
    for chat in chats {
        let frame = hubbub_protocol::event::ServerFrame::ChatChanged { chat_id: chat };
        app.tell(Note::Members { chat, except: None, frame }).await;
    }
    Ok(())
}

/// People I share a direct chat or a group with, most recent first. Channels and crowds do not make people acquainted.
async fn acquaintances(app: &App, me: UserId) -> ApiResult<Vec<User>> {
    let rows: Vec<UserRow> = sqlx::query_as(concat!(
        "select ",
        user_columns!(),
        " from users u
          join (select other.user_id, max(c.last_message_at) as at
                  from chat_members mine
                  join chats c on c.id = mine.chat_id and c.kind in ('direct', 'group') and c.member_count <= $2
                  join chat_members other on other.chat_id = c.id and other.user_id <> $1
                 where mine.user_id = $1
                 group by other.user_id) known on known.user_id = u.id
          where not u.is_bot or exists (select 1 from bots b where b.user_id = u.id and b.owner_id = $1)
          order by known.at desc, u.display_name limit 20"
    ))
    .bind(me)
    .bind(limits::CROWD)
    .fetch_all(&app.db)
    .await?;
    Ok(rows.into_iter().map(User::from).collect())
}

#[derive(Deserialize)]
struct SearchUsers {
    #[serde(default)]
    q: String,
}

async fn search(
    State(app): State<App>,
    auth: Auth,
    Query(query): Query<SearchUsers>,
) -> ApiResult<Json<Vec<User>>> {
    app.limiter.check(limiter::SEARCH, auth.user)?;
    let needle = fold(query.q.trim().trim_start_matches('@'));
    if needle.is_empty() {
        return acquaintances(&app, auth.user).await.map(Json);
    }
    let pattern = like_escape(&needle);
    let rows: Vec<UserRow> = sqlx::query_as(concat!(
        "select ",
        user_columns!(),
        " from users u
          where u.id <> $1 and (u.username like $2 || '%' or u.search_text like $2 || '%'
                                or u.search_text like '% ' || $2 || '%')
            and (not u.is_bot
                 or exists (select 1 from bots b where b.user_id = u.id and (b.public or b.owner_id = $1)))
          order by (u.username = $3) desc, length(u.search_text) limit 20"
    ))
    .bind(auth.user)
    .bind(pattern)
    .bind(needle)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(rows.into_iter().map(User::from).collect()))
}

async fn profile(State(app): State<App>, _: Auth, Path(id): Path<UserId>) -> ApiResult<Json<User>> {
    load_user(&app, id).await.map(Json)
}

/// Makes `%` and `_` that people type ordinary characters in a LIKE clause.
pub fn like_escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}
