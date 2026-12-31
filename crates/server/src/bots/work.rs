//! What bots do when somebody writes or comes.
//!
//! A message goes into the inbox of every bot in the chat, in the same transaction, and all servers are told. Whichever
//! of them takes a line off the inbox does the work, so nothing is answered twice.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use futures_util::{StreamExt, stream};
use hubbub_protocol::{
    ChatId, MessageId, UserId,
    bot::{BotPlace, Habits, News, command_in, fill},
    chat::{ChatKind, Message},
    event::ServerFrame,
    lang::Lang,
    limits,
    text::{ellipsize, mentions},
    user::{User, UserBrief},
};
use rand::seq::IndexedRandom;
use sqlx::{FromRow, PgConnection, types::Json as Sql};
use tokio::sync::Semaphore;

use super::program;
use crate::{
    ai,
    bus::{self, Note},
    chats::Access,
    error::{ApiError, ApiResult},
    limiter,
    locale::{self, Reader},
    messages::{self, Draft},
    plugins::run,
    state::App,
    users::{UserRow, user_columns},
};

/// How many lines a server takes at once, and how many it works on at the same time.
const BATCH: i64 = 16;
const AT_ONCE: usize = 8;
/// More servers' worth of work than this has to wait, so that a flood of messages leaves room for everything else.
static TURNS: Semaphore = Semaphore::const_new(4);

// ---- The inbox ----

/// Every bot in the chat hears a new message. They do not listen to each other, or they would never stop talking.
pub async fn hear(conn: &mut PgConnection, message: &Message) -> sqlx::Result<()> {
    let person = message.sender.as_ref().is_some_and(|sender| !sender.bot);
    if !person || message.via.is_some() || message.system.is_some() {
        return Ok(());
    }
    let heard = sqlx::query(
        "insert into bot_inbox (bot_id, chat_id, message_id)
         select user_id, chat_id, $2 from chat_members where chat_id = $1 and bot",
    )
    .bind(message.chat_id)
    .bind(message.id)
    .execute(&mut *conn)
    .await?;
    if heard.rows_affected() > 0 { bus::publish(conn, &Note::Bots).await } else { Ok(()) }
}

/// Every bot in the chat notices that somebody has come.
pub async fn greet(conn: &mut PgConnection, chat: ChatId, newcomers: &[UserId]) -> sqlx::Result<()> {
    let noticed = sqlx::query(
        "insert into bot_inbox (bot_id, chat_id, newcomer)
         select m.user_id, m.chat_id, n.id from chat_members m cross join unnest($2::uuid[]) as n(id)
         where m.chat_id = $1 and m.bot",
    )
    .bind(chat)
    .bind(newcomers)
    .execute(&mut *conn)
    .await?;
    if noticed.rows_affected() > 0 { bus::publish(conn, &Note::Bots).await } else { Ok(()) }
}

#[derive(FromRow)]
struct Job {
    bot_id: UserId,
    chat_id: ChatId,
    message_id: Option<MessageId>,
    newcomer: Option<UserId>,
    created_at: DateTime<Utc>,
}

/// There may be something in the inbox.
pub fn wake(app: &App) {
    let app = app.clone();
    tokio::spawn(async move {
        let Ok(_turn) = TURNS.acquire().await else { return };
        if let Err(error) = work(&app).await {
            tracing::warn!(?error, "bots cannot get at their messages");
        }
    });
}

async fn work(app: &App) -> ApiResult<()> {
    loop {
        let mut jobs: Vec<Job> = sqlx::query_as(
            "delete from bot_inbox where id in
                (select id from bot_inbox order by created_at limit $1 for update skip locked)
             returning bot_id, chat_id, message_id, newcomer, created_at",
        )
        .bind(BATCH)
        .fetch_all(&app.db)
        .await?;
        if jobs.is_empty() {
            return Ok(());
        }
        // In one chat, a bot answers one thing after the other.
        jobs.sort_by_key(|job| job.created_at);
        let mut talks: BTreeMap<(UserId, ChatId), Vec<Job>> = BTreeMap::new();
        for job in jobs {
            talks.entry((job.bot_id, job.chat_id)).or_default().push(job);
        }
        stream::iter(talks.into_values())
            .for_each_concurrent(AT_ONCE, |jobs| async move {
                for job in jobs {
                    let (bot, chat) = (job.bot_id, job.chat_id);
                    if let Err(error) = handle(app, job).await {
                        tracing::warn!(%bot, %chat, ?error, "a bot could not answer");
                    }
                }
            })
            .await;
    }
}

// ---- Answering ----

/// A bot at work.
pub struct Speaker {
    pub me: UserBrief,
    pub about: String,
    pub owner: UserId,
    pub habits: Habits,
    pub reader: Reader,
    pub token_hash: Option<Vec<u8>>,
    pub webhook: Option<String>,
}

impl Speaker {
    pub async fn load(app: &App, id: UserId) -> ApiResult<Option<Self>> {
        #[derive(FromRow)]
        struct Row {
            #[sqlx(flatten)]
            user: UserRow,
            owner_id: UserId,
            habits: Sql<Habits>,
            lang: String,
            utc_offset: i32,
            token_hash: Option<Vec<u8>>,
            webhook: Option<String>,
        }
        let row: Option<Row> = sqlx::query_as(concat!(
            "select ",
            user_columns!(),
            ", b.owner_id, b.habits, b.lang, b.utc_offset, b.token_hash, b.webhook
             from bots b join users u on u.id = b.user_id where b.user_id = $1"
        ))
        .bind(id)
        .fetch_optional(&app.db)
        .await?;
        Ok(row.map(|row| {
            let user = User::from(row.user);
            Self {
                me: (&user).into(),
                about: user.bio,
                owner: row.owner_id,
                habits: row.habits.0,
                reader: Reader {
                    lang: Lang::from_code(&row.lang).unwrap_or_default(),
                    utc_offset: row.utc_offset,
                },
                token_hash: row.token_hash,
                webhook: row.webhook,
            }
        }))
    }
}

/// Where an answer goes: next to the message it is for.
#[derive(Clone, Copy)]
pub struct Spot {
    pub chat: ChatId,
    pub thread_root: Option<MessageId>,
    pub reply_to: Option<MessageId>,
}

impl Spot {
    fn beside(message: &Message, access: &Access) -> Self {
        // Between two it is clear who is meant.
        let reply_to = (access.kind != ChatKind::Direct).then_some(message.id);
        Self { chat: message.chat_id, thread_root: message.thread_root, reply_to }
    }
}

pub fn place_of(access: &Access) -> BotPlace {
    BotPlace { id: access.chat, title: access.title.clone(), kind: access.kind }
}

async fn handle(app: &App, job: Job) -> ApiResult<()> {
    let Some(bot) = Speaker::load(app, job.bot_id).await? else { return Ok(()) };
    // It may have been removed from the chat meanwhile.
    let Ok(access) = Access::load(&app.db, job.chat_id, bot.me.id).await else { return Ok(()) };
    let reader = bot.reader;
    locale::with(reader, async {
        match (job.message_id, job.newcomer) {
            (Some(message), _) => match messages::load(&app.db, Some(bot.me.id), message).await {
                Ok(message) => answer(app, &bot, &access, message).await,
                Err(_) => Ok(()),
            },
            (None, Some(person)) => welcome(app, &bot, &access, person).await,
            (None, None) => Ok(()),
        }
    })
    .await
}

async fn answer(app: &App, bot: &Speaker, access: &Access, message: Message) -> ApiResult<()> {
    let text = message.body.trim();
    let called = command_in(text);
    // `/roll@dicebot` is for one of them only.
    if called.is_some_and(|(_, name, _)| name.is_some_and(|name| !name.eq_ignore_ascii_case(&bot.me.username))) {
        return Ok(());
    }
    let command = called.map(|(name, ..)| name);
    let plugin = match command {
        Some(name) => run::carried(app, bot.me.id, name).await?,
        None => None,
    };
    let direct = access.kind == ChatKind::Direct;
    let addressed = direct
        || plugin.is_some()
        || bot.habits.replies.iter().any(|reply| reply.commands().any(|c| Some(c) == command))
        || mentions(text).contains(&bot.me.username)
        || is_answer_to(app, bot.me.id, &message).await?;
    // What people say to each other is nothing for it, unless the chat lets AI, plugins and widgets read along.
    if !addressed && !access.ai_allowed {
        return Ok(());
    }
    if direct {
        seen(app, access, bot.me.id, message.seq).await?;
    }
    let news = News::Message { chat: place_of(access), message: Box::new(message.clone()) };
    let spot = Spot::beside(&message, access);
    program::tell(app, bot, spot, news).await?;

    if access.require_post(message.thread_root.is_some()).is_err() {
        return Ok(());
    }
    let person = message.sender.as_ref().map(|s| s.name.clone()).unwrap_or_default();
    if let Some(reply) = bot.habits.reply_to(command, text) {
        let say = reply.say.choose(&mut rand::rng()).map(|say| fill(say, &person, &access.title));
        return speak(app, bot, spot, say.unwrap_or_default()).await;
    }
    if let (Some(plugin), Some((name, _, args)), Some(sender)) = (plugin, called, &message.sender) {
        let call = run::BotCall { bot: bot.me.id, pays: bot.owner, actor: sender.id, plugin, name, args, spot };
        return match run::command_as_bot(app, access, call).await {
            Ok(Some(hint)) => speak(app, bot, spot, hint).await,
            Ok(None) => Ok(()),
            // Usually they have written something the plugin does not understand, and it says so.
            Err(error) => speak(app, bot, spot, error.message.into_owned()).await,
        };
    }
    if direct && command == Some("start") {
        return introduce(app, bot, spot, &person).await;
    }
    match &bot.habits.mind {
        Some(mind) if addressed && !text.is_empty() => {
            match count_answer(app, bot.me.id).await? {
                ..=0 => {}
                // Said once. After that it is quiet until midnight.
                1 => {
                    let enough = t!("That was all I can answer today. Ask me again tomorrow");
                    return speak(app, bot, spot, enough.into()).await;
                }
                _ => return Ok(()),
            }
            let thought = ai::runs::answer_as_bot(app, bot, access, spot, &message, &mind.instructions).await;
            if let Err(error) = thought {
                trouble(app, bot.me.id, &error).await?;
                return speak(app, bot, spot, t!("I cannot think right now. Please try again later").into()).await;
            }
            Ok(())
        }
        // Somebody writes to it, and there is nobody else who could answer.
        None if direct && bot.token_hash.is_none() => introduce(app, bot, spot, &person).await,
        _ => Ok(()),
    }
}

/// Whether somebody replies to the bot, or writes in a thread about one of its messages.
async fn is_answer_to(app: &App, bot: UserId, message: &Message) -> ApiResult<bool> {
    let before: Vec<MessageId> =
        message.reply_to.as_ref().map(|r| r.id).into_iter().chain(message.thread_root).collect();
    if before.is_empty() {
        return Ok(false);
    }
    Ok(sqlx::query_scalar("select exists (select 1 from messages where id = any($1) and sender_id = $2)")
        .bind(before)
        .bind(bot)
        .fetch_one(&app.db)
        .await?)
}

async fn welcome(app: &App, bot: &Speaker, access: &Access, person: UserId) -> ApiResult<()> {
    let row: Option<UserRow> =
        sqlx::query_as(concat!("select ", user_columns!(), " from users u where u.id = $1"))
            .bind(person)
            .fetch_optional(&app.db)
            .await?;
    let Some(person) = row.map(User::from) else { return Ok(()) };
    let spot = Spot { chat: access.chat, thread_root: None, reply_to: None };
    if access.kind == ChatKind::Direct {
        return introduce(app, bot, spot, &person.display_name).await;
    }
    program::tell(app, bot, spot, News::Joined { chat: place_of(access), person: (&person).into() }).await?;
    if person.bot || bot.habits.welcome.is_empty() || !access.can_post() {
        return Ok(());
    }
    speak(app, bot, spot, fill(&bot.habits.welcome, &person.display_name, &access.title)).await
}

/// Says hello to somebody who has opened a chat with it, and what it can do.
async fn introduce(app: &App, bot: &Speaker, spot: Spot, person: &str) -> ApiResult<()> {
    let welcome = &bot.habits.welcome;
    // A welcome to a group makes no sense between two.
    let mut text = if welcome.is_empty() || fill(welcome, "", "") != fill(welcome, "", "-") {
        t!("Hi {name}!", name = person)
    } else {
        fill(welcome, person, "")
    };
    if !bot.about.is_empty() {
        text.push_str("\n\n");
        text.push_str(&bot.about);
    }
    let commands = super::known_commands(app, "u.id = any($1)", &[bot.me.id]).await?;
    if !commands.is_empty() {
        text.push_str("\n\n");
        text.push_str(t!("You can write:"));
        for command in commands.iter().take(20) {
            text.push_str(&format!("\n- **/{}** {}", command.name, ellipsize(&command.about, 60)));
        }
    }
    speak(app, bot, spot, text).await
}

/// Writes something in the name of the bot.
pub async fn speak(app: &App, bot: &Speaker, spot: Spot, text: String) -> ApiResult<()> {
    let text = text.trim();
    if text.is_empty() || app.limiter.check(limiter::BOT, format!("{}:{}", bot.me.id, spot.chat)).is_err() {
        return Ok(());
    }
    let mut tx = app.db.begin().await?;
    let draft = Draft {
        chat: spot.chat,
        sender: Some(bot.me.id),
        body: text.chars().take(limits::MESSAGE_MAX).collect(),
        reply_to: spot.reply_to,
        thread_root: spot.thread_root,
        ..Draft::default()
    };
    messages::insert(&mut tx, draft).await?;
    tx.commit().await?;
    Ok(())
}

/// Counts one use of the AI. Returns how much over its limit for today the bot is.
pub async fn count_answer(app: &App, bot: UserId) -> ApiResult<i32> {
    Ok(sqlx::query_scalar(
        "insert into bot_usage (bot_id, answers) values ($1, 1)
         on conflict (bot_id, day) do update set answers = bot_usage.answers + 1
         returning answers - (select (habits ->> 'daily')::integer from bots where user_id = $1)",
    )
    .bind(bot)
    .fetch_one(&app.db)
    .await?)
}

/// Leaves a note for the owner of a bot.
pub async fn trouble(app: &App, bot: UserId, error: &ApiError) -> ApiResult<()> {
    sqlx::query("update bots set trouble = $2 where user_id = $1")
        .bind(bot)
        .bind(error.message.as_ref())
        .execute(&app.db)
        .await?;
    Ok(())
}

/// It works again.
pub async fn relief(app: &App, bot: UserId) -> ApiResult<()> {
    sqlx::query("update bots set trouble = null where user_id = $1 and trouble is not null")
        .bind(bot)
        .execute(&app.db)
        .await?;
    Ok(())
}

/// The other one sees that the bot has read the message.
async fn seen(app: &App, access: &Access, bot: UserId, seq: i64) -> ApiResult<()> {
    sqlx::query(
        "update chat_members set last_read_seq = greatest(last_read_seq, $3) where chat_id = $1 and user_id = $2",
    )
    .bind(access.chat)
    .bind(bot)
    .bind(seq)
    .execute(&app.db)
    .await?;
    let frame = ServerFrame::Read { chat_id: access.chat, user_id: bot, seq };
    app.tell(Note::Members { chat: access.chat, except: None, frame }).await;
    Ok(())
}
