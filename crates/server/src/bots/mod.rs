//! Bots: accounts that answer by themselves.
//!
//! A bot is a row in `users` that nobody can sign in to, so it has a name, a picture and a place in chats like everybody
//! else. This file is about making and changing them. [`work`] answers messages, [`alarms`] speaks at fixed times, and
//! [`program`] is for bots with a program of their own.

pub mod alarms;
pub mod program;
pub mod work;

use axum::{
    Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post, put},
};
use hubbub_protocol::{
    ChatId, FileId, UserId, Uuid,
    bot::{Alarm, Bot, BotCard, BotCommand, BotPlace, CarryPlugin, CreateBot, Habits, Mind, Reply, UpdateBot},
    event::{ChatEvent, ServerFrame},
    lang, limits,
    plugin::Manifest,
    richtext::plain,
    text::{ellipsize, fold},
    user::{User, UserBrief},
};
use serde::Deserialize;
use sqlx::{AssertSqlSafe, FromRow, PgConnection, types::Json as Sql};

use crate::{
    auth::{self, Auth},
    bus::{self, Note},
    chats::Access,
    error::{ApiError, ApiResult, Json},
    files, limiter, locale,
    plugins::{self},
    state::App,
    users::{self, UserRow, like_escape, user_columns},
};

pub fn routes() -> Router<App> {
    Router::new()
        .route("/bots", get(list).post(create))
        .route("/bots/public", get(public))
        .route("/bots/{id}", get(one).patch(update).delete(destroy))
        .route("/bots/{id}/card", get(card))
        .route("/bots/{id}/key", post(program::make_key).delete(program::drop_key))
        .route("/bots/{id}/plugins/{plugin}", put(carry).delete(put_down))
        .route("/bots/{id}/alarms", post(alarms::create))
        .route("/bots/{id}/alarms/{alarm}", put(alarms::change).delete(alarms::remove))
        .route("/bot/updates", get(program::updates))
}

fn not_yours() -> ApiError {
    ApiError::not_found(t!("This bot was not found among yours"))
}

// ---- Reading ----

#[derive(FromRow)]
struct BotRow {
    #[sqlx(flatten)]
    user: UserRow,
    public: bool,
    habits: Sql<Habits>,
    has_key: bool,
    webhook: Option<String>,
    trouble: Option<String>,
    answers_today: i32,
    plugins: Vec<Uuid>,
    alarms: Sql<Vec<Alarm>>,
    chats: Sql<Vec<BotPlace>>,
}

impl From<BotRow> for Bot {
    fn from(row: BotRow) -> Self {
        Self {
            user: row.user.into(),
            public: row.public,
            habits: row.habits.0,
            has_key: row.has_key,
            webhook: row.webhook,
            plugins: row.plugins,
            alarms: row.alarms.0,
            chats: row.chats.0,
            answers_today: row.answers_today,
            trouble: row.trouble,
        }
    }
}

async fn load(app: &App, owner: UserId, only: Option<UserId>) -> ApiResult<Vec<Bot>> {
    let rows: Vec<BotRow> = sqlx::query_as(concat!(
        "select ",
        user_columns!(),
        ", b.public, b.habits, b.token_hash is not null as has_key, b.webhook, b.trouble,
           coalesce((select answers from bot_usage where bot_id = b.user_id and day = current_date), 0)
               as answers_today,
           array(select plugin_id from plugin_installs where user_id = b.user_id order by installed_at) as plugins,
           (select coalesce(jsonb_agg(jsonb_build_object(
                       'id', a.id, 'chat_id', a.chat_id, 'body', a.body, 'minute', a.minute, 'days', a.days,
                       'zone', a.zone, 'next_at', (extract(epoch from a.next_at) * 1000)::bigint)
                   order by a.minute, a.id), '[]')
            from bot_alarms a where a.bot_id = b.user_id) as alarms,
           (select coalesce(jsonb_agg(jsonb_build_object('id', c.id, 'title', full_title(c), 'kind', c.kind)
                   order by c.last_message_at desc nulls last), '[]')
            from chat_members m join chats c on c.id = m.chat_id and c.kind in ('group', 'channel')
            where m.user_id = b.user_id
              and exists (select 1 from chat_members o where o.chat_id = c.id and o.user_id = b.owner_id)) as chats
         from bots b join users u on u.id = b.user_id
         where b.owner_id = $1 and ($2::uuid is null or b.user_id = $2) order by b.created_at"
    ))
    .bind(owner)
    .bind(only)
    .fetch_all(&app.db)
    .await?;
    Ok(rows.into_iter().map(Bot::from).collect())
}

async fn load_one(app: &App, owner: UserId, bot: UserId) -> ApiResult<Bot> {
    load(app, owner, Some(bot)).await?.pop().ok_or_else(not_yours)
}

async fn list(State(app): State<App>, auth: Auth) -> ApiResult<Json<Vec<Bot>>> {
    load(&app, auth.user, None).await.map(Json)
}

async fn one(State(app): State<App>, auth: Auth, Path(id): Path<UserId>) -> ApiResult<Json<Bot>> {
    load_one(&app, auth.user, id).await.map(Json)
}

pub async fn require_owner(app: &App, person: UserId, bot: UserId) -> ApiResult<()> {
    let mine: bool = sqlx::query_scalar("select exists (select 1 from bots where user_id = $1 and owner_id = $2)")
        .bind(bot)
        .bind(person)
        .fetch_one(&app.db)
        .await?;
    if mine { Ok(()) } else { Err(not_yours()) }
}

/// What everyone can see of a bot.
async fn card(State(app): State<App>, auth: Auth, Path(id): Path<UserId>) -> ApiResult<Json<BotCard>> {
    let card = cards(&app, vec![id]).await?.pop();
    let mut card = card.ok_or_else(|| ApiError::not_found(t!("This is not a bot")))?;
    if !may_talk(&app, auth.user, id).await? {
        card.commands.clear();
    }
    Ok(Json(card))
}

async fn cards(app: &App, bots: Vec<UserId>) -> ApiResult<Vec<BotCard>> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        user: UserRow,
        public: bool,
        owner_id: UserId,
        owner_username: String,
        owner_name: String,
        owner_avatar: Option<FileId>,
    }
    let rows: Vec<Row> = sqlx::query_as(concat!(
        "select ",
        user_columns!(),
        ", b.public, o.id as owner_id, o.username as owner_username, o.display_name as owner_name,
           o.avatar_id as owner_avatar
         from bots b join users u on u.id = b.user_id join users o on o.id = b.owner_id
         where b.user_id = any($1) order by array_position($1, b.user_id)"
    ))
    .bind(&bots)
    .fetch_all(&app.db)
    .await?;
    let mut commands = known_commands(app, "u.id = any($1)", &bots).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let user = User::from(row.user);
            let owner = UserBrief {
                id: row.owner_id,
                username: row.owner_username,
                name: row.owner_name,
                avatar: row.owner_avatar,
                bot: false,
            };
            let commands = commands.extract_if(.., |c| c.bot.id == user.id).collect();
            BotCard { user, owner, public: row.public, commands }
        })
        .collect())
}

#[derive(Deserialize)]
struct Wanted {
    #[serde(default)]
    q: String,
}

/// Bots that others have made for everybody. The ones that are in many chats come first.
async fn public(
    State(app): State<App>,
    auth: Auth,
    Query(wanted): Query<Wanted>,
) -> ApiResult<Json<Vec<BotCard>>> {
    let bots: Vec<UserId> = sqlx::query_scalar(
        "select b.user_id from bots b join users u on u.id = b.user_id
         where b.public and b.owner_id <> $1 and ($2 = '' or u.search_text like '%' || $2 || '%')
         order by (select count(*) from chat_members m where m.user_id = b.user_id) desc, b.created_at limit 60",
    )
    .bind(auth.user)
    .bind(like_escape(&fold(wanted.q.trim())))
    .fetch_all(&app.db)
    .await?;
    cards(&app, bots).await.map(Json)
}

/// What can be written after `/` in a chat, thanks to the bots there.
pub async fn commands(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
) -> ApiResult<Json<Vec<BotCommand>>> {
    Access::load(&app.db, chat, auth.user).await?;
    let here = "u.id in (select user_id from chat_members where chat_id = any($1) and bot)";
    known_commands(&app, here, &[chat]).await.map(Json)
}

async fn known_commands(app: &App, which: &'static str, ids: &[Uuid]) -> ApiResult<Vec<BotCommand>> {
    #[derive(FromRow)]
    struct Row {
        #[sqlx(flatten)]
        user: UserRow,
        habits: Sql<Habits>,
        plugins: Sql<Vec<Manifest>>,
    }
    let sql = format!(
        "select {}, b.habits,
                (select coalesce(jsonb_agg(v.manifest order by i.installed_at), '[]')
                 from plugin_installs i join plugin_versions v on v.plugin_id = i.plugin_id and v.version = i.version
                 where i.user_id = u.id and i.enabled) as plugins
         from bots b join users u on u.id = b.user_id where {which} order by b.created_at",
        user_columns!()
    );
    let rows: Vec<Row> = sqlx::query_as(AssertSqlSafe(sql)).bind(ids).fetch_all(&app.db).await?;
    let mut all: Vec<BotCommand> = Vec::new();
    for row in rows {
        let bot = UserBrief::from(&User::from(row.user));
        let written = row.habits.0.replies.iter().flat_map(|reply| {
            let about = reply.say.first().map(|say| ellipsize(&plain(say), 60)).unwrap_or_default();
            reply.commands().map(move |name| (name.to_owned(), String::new(), about.clone())).collect::<Vec<_>>()
        });
        let carried = row.plugins.0.iter().flat_map(|manifest| {
            manifest.localized(lang::current()).commands.into_iter().map(|c| (c.name, c.usage, c.about))
        });
        for (name, usage, about) in written.chain(carried) {
            if !all.iter().any(|c| c.name == name && c.bot.id == bot.id) {
                all.push(BotCommand { bot: bot.clone(), name, usage, about });
            }
        }
    }
    Ok(all)
}

// ---- Who may use a bot ----

/// Private bots only come along with their owner.
pub async fn check_guests(conn: &mut PgConnection, person: UserId, people: &[UserId]) -> ApiResult<()> {
    let strange: Option<String> = sqlx::query_scalar(
        "select u.display_name from bots b join users u on u.id = b.user_id
         where b.user_id = any($1) and not b.public and b.owner_id <> $2 limit 1",
    )
    .bind(people)
    .bind(person)
    .fetch_optional(conn)
    .await?;
    match strange {
        Some(name) => Err(ApiError::forbidden(t!("Only its owner can add the bot “{name}” to a chat", name))),
        None => Ok(()),
    }
}

/// Everyone can write to a public bot, and to one they know from a chat. Tells nothing about people.
pub async fn may_talk(app: &App, person: UserId, bot: UserId) -> ApiResult<bool> {
    Ok(sqlx::query_scalar(
        "select exists (select 1 from bots b where b.user_id = $1 and (b.public or b.owner_id = $2
                or exists (select 1 from chat_members x join chat_members y on y.chat_id = x.chat_id
                           where x.user_id = $1 and y.user_id = $2)))",
    )
    .bind(bot)
    .bind(person)
    .fetch_one(&app.db)
    .await?)
}

// ---- Making and changing ----

fn clean_about(about: &str) -> ApiResult<String> {
    let about = about.trim();
    if about.chars().count() > limits::BIO_MAX {
        return Err(ApiError::invalid(t!("The bio can have {max} characters at most", max = limits::BIO_MAX)));
    }
    Ok(about.to_owned())
}

/// Tidies up what somebody has filled in, and says what is still missing.
fn clean_habits(habits: Habits) -> ApiResult<Habits> {
    let replies: Vec<Reply> = habits.replies.iter().map(Reply::tidy).filter(|r| !r.is_blank()).collect();
    if let Some(problem) = replies.iter().find_map(Reply::problem) {
        return Err(ApiError::invalid(problem));
    }
    if replies.len() > limits::BOT_REPLIES_MAX {
        let max = limits::BOT_REPLIES_MAX;
        return Err(ApiError::invalid(t!("A bot can have {max} answers at most", max)));
    }
    let mind = habits.mind.map(|mind| Mind { instructions: mind.instructions.trim().to_owned() });
    if let Some(mind) = &mind
        && mind.instructions.chars().count() > limits::BOT_INSTRUCTIONS_MAX
    {
        let max = limits::BOT_INSTRUCTIONS_MAX;
        return Err(ApiError::invalid(t!("The instructions can have {max} characters at most", max)));
    }
    let welcome = habits.welcome.trim();
    if welcome.chars().count() > limits::BOT_TEXT_MAX {
        let max = limits::BOT_TEXT_MAX;
        return Err(ApiError::invalid(t!("An answer can have {max} characters at most", max)));
    }
    Ok(Habits { welcome: welcome.to_owned(), replies, mind, daily: habits.daily.clamp(1, limits::BOT_DAILY_MAX) })
}

async fn create(State(app): State<App>, auth: Auth, Json(req): Json<CreateBot>) -> ApiResult<Json<Bot>> {
    app.limiter.check(limiter::CREATE, auth.user)?;
    let name = users::clean_name(&req.name)?;
    let username = match req.username.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        Some(username) => auth::clean_username(username)?,
        // Everybody should see from it that this is a bot.
        None if fold(&name).contains("bot") => auth::free_username(&app, &[&name], "bot").await?,
        None => auth::free_username(&app, &[&format!("{name} bot")], "bot").await?,
    };
    let (about, habits) = (clean_about(&req.about)?, clean_habits(req.habits)?);
    let reader = locale::current();

    let mut tx = app.db.begin().await?;
    let count: i64 = sqlx::query_scalar("select count(*) from bots where owner_id = $1")
        .bind(auth.user)
        .fetch_one(&mut *tx)
        .await?;
    if count >= limits::BOTS_MAX as i64 {
        return Err(ApiError::invalid(t!("You can have {max} bots at most", max = limits::BOTS_MAX)));
    }
    let id = Uuid::now_v7();
    let made = sqlx::query(
        "insert into users (id, username, display_name, bio, search_text, is_bot) values ($1, $2, $3, $4, $5, true)
         on conflict (username) do nothing",
    )
    .bind(id)
    .bind(&username)
    .bind(&name)
    .bind(about)
    .bind(fold(&name))
    .execute(&mut *tx)
    .await?;
    if made.rows_affected() == 0 {
        return Err(auth::username_taken());
    }
    sqlx::query("insert into bots (user_id, owner_id, habits, lang, utc_offset) values ($1, $2, $3, $4, $5)")
        .bind(id)
        .bind(auth.user)
        .bind(Sql(habits))
        .bind(reader.lang.code())
        .bind(reader.utc_offset)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    load_one(&app, auth.user, id).await.map(Json)
}

async fn update(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<UserId>,
    Json(req): Json<UpdateBot>,
) -> ApiResult<Json<Bot>> {
    require_owner(&app, auth.user, id).await?;
    let username = req.username.as_deref().map(auth::clean_username).transpose()?;
    let name = req.name.as_deref().map(users::clean_name).transpose()?;
    let about = req.about.as_deref().map(clean_about).transpose()?;
    let habits = req.habits.map(clean_habits).transpose()?;
    if let Some(avatar) = req.avatar {
        files::own_avatar(&app, auth.user, avatar).await?;
    }
    let webhook = match req.webhook.as_deref().map(str::trim) {
        Some("") => Some(None),
        Some(address) => Some(Some(program::check_webhook(&app, id, address).await?)),
        None => None,
    };
    let reader = locale::current();
    let looks_new = username.is_some() || name.is_some() || req.avatar.is_some();

    let mut tx = app.db.begin().await?;
    sqlx::query(
        "update users set username = coalesce($2, username), display_name = coalesce($3, display_name),
                search_text = coalesce($4, search_text), bio = coalesce($5, bio), avatar_id = coalesce($6, avatar_id)
         where id = $1",
    )
    .bind(id)
    .bind(username)
    .bind(&name)
    .bind(name.as_deref().map(fold))
    .bind(about)
    .bind(req.avatar)
    .execute(&mut *tx)
    .await
    .map_err(|error| match error.as_database_error() {
        Some(e) if e.is_unique_violation() => auth::username_taken(),
        _ => error.into(),
    })?;
    // Whatever went wrong before, this may have been the cure.
    sqlx::query(
        "update bots set public = coalesce($2, public), habits = coalesce($3, habits),
                webhook = case when $4 then $5 else webhook end, lang = $6, utc_offset = $7, trouble = null
         where user_id = $1",
    )
    .bind(id)
    .bind(req.public)
    .bind(habits.map(Sql))
    .bind(webhook.is_some())
    .bind(webhook.flatten())
    .bind(reader.lang.code())
    .bind(reader.utc_offset)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if looks_new {
        users::show_change(&app, id).await?;
    }
    load_one(&app, auth.user, id).await.map(Json)
}

/// What it wrote stays, without its name.
async fn destroy(State(app): State<App>, auth: Auth, Path(id): Path<UserId>) -> ApiResult<StatusCode> {
    require_owner(&app, auth.user, id).await?;
    let mut tx = app.db.begin().await?;
    // Where its owner tried it out, nobody is left to talk to.
    let trial: Option<ChatId> = sqlx::query_scalar(
        "delete from chats where kind = 'direct' and id in (
            select it.chat_id from chat_members it join chat_members me on me.chat_id = it.chat_id
            where it.user_id = $1 and me.user_id = $2) returning id",
    )
    .bind(id)
    .bind(auth.user)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(chat_id) = trial {
        let gone = Note::People { to: vec![auth.user], frame: ServerFrame::ChatGone { chat_id } };
        bus::publish(&mut tx, &gone).await?;
    }
    let chats: Vec<(ChatId, i32)> = sqlx::query_as(
        "with gone as (delete from chat_members where user_id = $1 returning chat_id),
              held as (select id from chats where id in (select chat_id from gone) order by id for no key update)
         update chats c set member_count = c.member_count - 1 from held h where c.id = h.id
         returning c.id, c.member_count",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    for (chat, member_count) in chats {
        bus::append(&mut tx, chat, &ChatEvent::MemberLeft { user_id: id, member_count }, &[]).await?;
    }
    sqlx::query("delete from users where id = $1 and is_bot").bind(id).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Plugins it carries ----

async fn carry(
    State(app): State<App>,
    auth: Auth,
    Path((id, plugin)): Path<(UserId, Uuid)>,
    Json(req): Json<CarryPlugin>,
) -> ApiResult<Json<Bot>> {
    require_owner(&app, auth.user, id).await?;
    let info = plugins::load_one(&app, auth.user, plugin).await?;
    if info.manifest.commands.is_empty() {
        return Err(ApiError::invalid(t!("This plugin has no commands, so a bot cannot do anything with it")));
    }
    let count: i64 =
        sqlx::query_scalar("select count(*) from plugin_installs where user_id = $1 and plugin_id <> $2")
            .bind(id)
            .bind(plugin)
            .fetch_one(&app.db)
            .await?;
    if count >= limits::BOT_PLUGINS_MAX as i64 {
        return Err(ApiError::invalid(t!("A bot can carry {max} plugins at most", max = limits::BOT_PLUGINS_MAX)));
    }
    plugins::install_for(&app, id, &info, &req.grant).await?;
    load_one(&app, auth.user, id).await.map(Json)
}

async fn put_down(
    State(app): State<App>,
    auth: Auth,
    Path((id, plugin)): Path<(UserId, Uuid)>,
) -> ApiResult<Json<Bot>> {
    require_owner(&app, auth.user, id).await?;
    plugins::uninstall_for(&app, id, plugin).await?;
    load_one(&app, auth.user, id).await.map(Json)
}
