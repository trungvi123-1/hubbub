//! Every job for the AI is a run: it has an id, its text streams in, and it can be stopped halfway.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    extract::{Path, State},
    http::StatusCode,
};
use hubbub_protocol::{
    ChatId, MessageId, UserId, Uuid,
    ai::{AiFrame, AiStarted, AiStep, AiTask, StartAi, tongue},
    chat::{ChatKind, Message, MessageKind, Via},
    event::ServerFrame,
    file::FileKind,
    limits,
    text::ellipsize,
    user::UserBrief,
    widget::{SOURCE_MAX, page_in},
};
use tokio::{
    sync::{Notify, mpsc},
    time::{Instant, interval},
};

use super::{
    MyAi, prompts,
    prompts::Me,
    provider::{AiError, Ask, Picture, Turn},
    record_usage, unlock,
};
use crate::{
    auth::Auth,
    bots::{
        self,
        work::{Speaker, Spot},
    },
    bus::Note,
    chats::Access,
    error::{ApiError, ApiResult, Json},
    limiter,
    locale::{self, Reader},
    messages::{self, Draft, MessageRow, select_messages},
    state::App,
    users,
};

/// Collect text before sending it: nobody can see the difference, and it saves dozens of frames.
const FLUSH_EVERY: Duration = Duration::from_millis(70);
const FLUSH_BYTES: usize = 3_000;
const MAX_ANSWER: usize = 200_000;
const DEADLINE: Duration = Duration::from_secs(300);
const RUNS_PER_USER: usize = 4;
const RUNS_PER_BOT: usize = 12;

#[derive(Default)]
pub struct Runs(Mutex<HashMap<Uuid, Active>>);

struct Active {
    user: UserId,
    chat: Option<ChatId>,
    stop: Arc<Notify>,
}

impl Runs {
    fn register(&self, run: Uuid, user: &UserBrief, chat: Option<ChatId>) -> ApiResult<Arc<Notify>> {
        let mut runs = self.0.lock().unwrap();
        // Many people talk to a bot.
        let (user, most) = (user.id, if user.bot { RUNS_PER_BOT } else { RUNS_PER_USER });
        if runs.values().filter(|r| r.user == user).count() >= most {
            let message = t!("Your AI is busy with a few things already. Wait for it to finish");
            return Err(ApiError::new(StatusCode::TOO_MANY_REQUESTS, "too_many_requests", message));
        }
        let stop = Arc::new(Notify::new());
        runs.insert(run, Active { user, chat, stop: stop.clone() });
        Ok(stop)
    }

    pub fn stop(&self, run: Uuid, user: UserId) {
        if let Some(active) = self.0.lock().unwrap().get(&run).filter(|r| r.user == user) {
            active.stop.notify_one();
        }
    }

    fn stop_in_chat(&self, chat: ChatId) {
        for active in self.0.lock().unwrap().values().filter(|r| r.chat == Some(chat)) {
            active.stop.notify_one();
        }
    }

    fn finish(&self, run: Uuid) {
        self.0.lock().unwrap().remove(&run);
    }
}

/// Where the result goes.
enum Ending {
    /// Only to the person who asked.
    Private,
    /// Posted as a message, while the whole chat watches it being written.
    Post { kind: MessageKind, reply_to: Option<MessageId> },
}

struct Job {
    run: Uuid,
    user: UserBrief,
    /// Whose AI it is: the same person, or for a bot the one who has made it.
    pays: UserId,
    ai: MyAi,
    ask: Ask,
    chat: Option<ChatId>,
    thread_root: Option<MessageId>,
    ending: Ending,
    tidy: fn(&str) -> String,
}

pub async fn start(State(app): State<App>, auth: Auth, Json(req): Json<StartAi>) -> ApiResult<Json<AiStarted>> {
    app.limiter.check(limiter::AI, auth.user)?;
    let ai = unlock(&app, auth.user, None).await?;
    let user = users::load_user(&app, auth.user).await?;
    let me = load_me(&app, auth.user, &user.display_name).await?;
    let mut job = Job {
        run: Uuid::now_v7(),
        user: (&user).into(),
        pays: auth.user,
        ai,
        ask: Ask::default(),
        chat: req.chat_id,
        thread_root: None,
        ending: Ending::Private,
        tidy: |text| text.trim().to_owned(),
    };

    match req.task {
        AiTask::Ask { question, history, thread_root } => {
            let question = check_prompt(&question)?;
            let access = readable_chat(&app, req.chat_id, auth.user).await?;
            messages::check_thread_root(&app.db, access.chat, thread_root).await?;
            let context = recent(&app, auth.user, access.chat, thread_root, None, 150).await?;
            let history = &history[history.len().saturating_sub(12)..];
            job.ask = prompts::ask(&me, &title_of(&access), &context, history, question);
            job.thread_root = thread_root;
        }
        AiTask::CatchUp { since } => {
            let access = readable_chat(&app, req.chat_id, auth.user).await?;
            let mut context = recent(&app, auth.user, access.chat, None, since, 400).await?;
            if context.iter().filter(|m| m.kind != MessageKind::System).count() < 3 {
                // Hardly anything new: summing up the latest stretch is more useful.
                context = recent(&app, auth.user, access.chat, None, None, 80).await?;
            }
            if context.is_empty() {
                return Err(ApiError::invalid(t!("There is nothing to sum up yet")));
            }
            job.ask = prompts::catch_up(&me, &title_of(&access), &context);
        }
        AiTask::Suggest => {
            let access = readable_chat(&app, req.chat_id, auth.user).await?;
            let context = recent(&app, auth.user, access.chat, None, None, 30).await?;
            if context.is_empty() {
                return Err(ApiError::invalid(t!("There is no message to reply to yet")));
            }
            job.ask = prompts::suggest(&me, &title_of(&access), &context);
            job.tidy = prompts::clean_suggestions;
        }
        AiTask::Rewrite { text, style } => {
            job.ask = prompts::rewrite(&me, check_prompt(&text)?, style);
        }
        AiTask::TranslateDraft { text, to } => {
            job.ask = prompts::translate(check_prompt(&text)?, language(&to)?);
        }
        AiTask::Translate { message_id, to } => {
            let (message, access) = messages::load_with_access(&app, auth, message_id).await?;
            require_ai(&access)?;
            job.chat = Some(access.chat);
            job.ask = prompts::translate(check_prompt(&message.body)?, language(&to)?);
        }
        AiTask::Public { prompt, thread_root } => {
            let prompt = check_prompt(&prompt)?.to_owned();
            let access = readable_chat(&app, req.chat_id, auth.user).await?;
            access.require_post(thread_root.is_some())?;
            messages::check_thread_root(&app.db, access.chat, thread_root).await?;
            let context = recent(&app, auth.user, access.chat, thread_root, None, 60).await?;
            // The question is posted like any message, so everyone understands what the AI is answering.
            let mut tx = app.db.begin().await?;
            let question = Draft {
                chat: access.chat,
                sender: Some(auth.user),
                body: prompt.clone(),
                thread_root,
                ..Draft::default()
            };
            let question = messages::insert(&mut tx, question).await?;
            tx.commit().await?;
            job.ask = prompts::public(&me, &title_of(&access), &context, &prompt);
            job.thread_root = thread_root;
            job.ending = Ending::Post { kind: MessageKind::Text, reply_to: Some(question.id) };
        }
        AiTask::WritePlugin { request, source, error } => {
            let request = check_prompt(&request)?;
            if source.as_ref().is_some_and(|s| s.len() > limits::PLUGIN_SOURCE_MAX) {
                return Err(ApiError::invalid(t!("The plugin is too long already")));
            }
            job.ask = prompts::write_plugin(&me, request, source.as_deref(), error.as_deref());
            job.chat = None;
            job.tidy = prompts::clean_code;
        }
        AiTask::WriteWidget { request, source, error, message } => {
            let request = check_prompt(&request)?;
            if source.as_ref().is_some_and(|s| s.len() > SOURCE_MAX) {
                return Err(ApiError::invalid(t!("The widget is too long already")));
            }
            if message.is_some() {
                readable_chat(&app, req.chat_id, auth.user).await?;
            }
            let message = message.map(|m| ellipsize(&m, limits::MESSAGE_MAX));
            job.ask = prompts::write_widget(&me, request, source.as_deref(), error.as_deref(), message.as_deref());
            job.chat = None;
            job.tidy = |text| page_in(text).to_owned();
        }
        AiTask::Answer { prompt } => {
            job.ask = prompts::answer(&me, check_prompt(&prompt)?);
            job.chat = None;
        }
    }

    let started = AiStarted { run_id: job.run, model: job.ai.model.clone() };
    launch(&app, job)?;
    Ok(Json(started))
}

pub async fn cancel(State(app): State<App>, auth: Auth, Path(run): Path<Uuid>) -> StatusCode {
    // The run may live on another server, so tell all of them.
    app.tell(Note::StopAi { run, user: auth.user }).await;
    StatusCode::NO_CONTENT
}

/// Someone wrote to their assistant: the AI answers right there.
pub async fn answer_in_assistant_chat(app: &App, user_id: UserId, chat: ChatId) {
    // They added something while the AI was still answering: stop, and answer again knowing everything.
    app.ai.stop_in_chat(chat);
    let run = Uuid::now_v7();
    let job = async {
        app.limiter.check(limiter::AI, user_id)?;
        let ai = unlock(app, user_id, None).await?;
        let user = users::load_user(app, user_id).await?;
        let me = load_me(app, user_id, &user.display_name).await?;
        let turns = assistant_turns(app, user_id, chat).await?;
        launch(
            app,
            Job {
                run,
                user: (&user).into(),
                pays: user_id,
                ai,
                ask: prompts::assistant(&me, turns),
                chat: Some(chat),
                thread_root: None,
                ending: Ending::Post { kind: MessageKind::Assistant, reply_to: None },
                tidy: |text| text.trim().to_owned(),
            },
        )
    };
    if let Err(error) = job.await {
        let step = AiStep::Failed { message: error.message.into_owned() };
        let frame = AiFrame { run_id: run, chat_id: Some(chat), thread_root: None, public_by: None, step };
        app.tell_people(vec![user_id], ServerFrame::Ai(frame)).await;
    }
}

/// A bot thinks about a message, with the AI of its owner. The chat watches it write.
pub async fn answer_as_bot(
    app: &App,
    bot: &Speaker,
    access: &Access,
    spot: Spot,
    message: &Message,
    instructions: &str,
) -> ApiResult<()> {
    let ai = unlock(app, bot.owner, None).await?;
    // What people say to each other is only for it when the chat lets AI read along.
    let context = match access.ai_allowed {
        true => recent(app, bot.me.id, spot.chat, spot.thread_root, None, 40).await?,
        false => vec![message.clone()],
    };
    let Reader { lang, utc_offset } = bot.reader;
    let me =
        Me { id: Uuid::nil(), name: bot.me.name.clone(), instructions: instructions.to_owned(), lang, utc_offset };
    launch(
        app,
        Job {
            run: Uuid::now_v7(),
            user: bot.me.clone(),
            pays: bot.owner,
            ai,
            ask: prompts::bot(&me, &title_of(access), &bot.habits, &context, message),
            chat: Some(spot.chat),
            thread_root: spot.thread_root,
            ending: Ending::Post { kind: MessageKind::Text, reply_to: spot.reply_to },
            tidy: |text| text.trim().to_owned(),
        },
    )
}

// ---- Gathering what the AI needs ----

async fn load_me(app: &App, id: UserId, name: &str) -> ApiResult<Me> {
    let instructions =
        sqlx::query_scalar("select ai_instructions from users where id = $1").bind(id).fetch_one(&app.db).await?;
    let Reader { lang, utc_offset } = locale::current();
    Ok(Me { id, name: name.to_owned(), instructions, lang, utc_offset })
}

fn check_prompt(text: &str) -> ApiResult<&str> {
    let text = text.trim();
    if text.is_empty() {
        return Err(ApiError::invalid(t!("There is no text for the AI to work on")));
    }
    if text.chars().count() > limits::MESSAGE_MAX {
        return Err(ApiError::invalid(t!(
            "The text can have {max} characters at most",
            max = limits::MESSAGE_MAX
        )));
    }
    Ok(text)
}

fn language(code: &str) -> ApiResult<&'static str> {
    tongue(code).ok_or_else(|| ApiError::invalid(t!("This language is not on the list")))
}

pub fn require_ai(access: &Access) -> ApiResult<()> {
    if access.ai_allowed {
        return Ok(());
    }
    let message = t!("This chat does not let AI, plugins and widgets read its messages");
    Err(ApiError::new(StatusCode::FORBIDDEN, "ai_blocked", message))
}

async fn readable_chat(app: &App, chat: Option<ChatId>, user: UserId) -> ApiResult<Access> {
    let chat = chat.ok_or_else(|| ApiError::invalid(t!("The chat is missing")))?;
    let access = Access::load(&app.db, chat, user).await?;
    require_ai(&access)?;
    Ok(access)
}

fn title_of(access: &Access) -> String {
    match access.kind {
        ChatKind::Direct => "a direct chat".to_owned(),
        ChatKind::Saved => "Saved messages".to_owned(),
        ChatKind::Assistant => "My assistant".to_owned(),
        ChatKind::Group | ChatKind::Channel | ChatKind::Space => ellipsize(&access.title, 60),
    }
}

/// The latest messages, oldest first: of a thread when `thread` is set, after message `since` when that is set.
pub async fn recent(
    app: &App,
    user: UserId,
    chat: ChatId,
    thread: Option<MessageId>,
    since: Option<i64>,
    limit: i64,
) -> ApiResult<Vec<Message>> {
    let mut rows: Vec<MessageRow> = sqlx::query_as(select_messages!(
        "where m.chat_id = $2 and m.deleted_at is null
           and case when $3::uuid is null then m.thread_root is null else m.id = $3 or m.thread_root = $3 end
           and m.seq > coalesce($4, 0)
         order by m.seq desc limit $5"
    ))
    .bind(user)
    .bind(chat)
    .bind(thread)
    .bind(since)
    .bind(limit)
    .fetch_all(&app.db)
    .await?;
    rows.reverse();
    Ok(rows.into_iter().map(Message::from).collect())
}

/// Rebuilds the conversation with the assistant, with the latest few photos so the AI can see them.
async fn assistant_turns(app: &App, user: UserId, chat: ChatId) -> ApiResult<Vec<Turn>> {
    const MAX_PICTURES: usize = 4;
    const MAX_CHARS: usize = 80_000;
    let history = recent(app, user, chat, None, None, 60).await?;
    let mut turns = Vec::new();
    let (mut pictures, mut total) = (0, 0);
    for message in history.iter().rev().filter(|m| m.kind != MessageKind::System) {
        total += message.body.chars().count();
        if total > MAX_CHARS && !turns.is_empty() {
            break;
        }
        if message.kind == MessageKind::Assistant {
            turns.push(Turn::assistant(&message.body));
            continue;
        }
        let mut turn = Turn::user(&message.body);
        for file in message.files.iter().filter(|f| f.kind == FileKind::Photo && f.size < 5_000_000) {
            if pictures == MAX_PICTURES {
                break;
            }
            let key: String = sqlx::query_scalar("select storage_key from files where id = $1")
                .bind(file.id)
                .fetch_one(&app.db)
                .await?;
            turn.images.push(Picture { mime: file.mime.clone(), bytes: app.storage.read(&key).await? });
            pictures += 1;
        }
        if turn.images.len() < message.files.len() {
            turn.text.push_str(&prompts::attachments(message));
        }
        turns.push(turn);
    }
    turns.reverse();
    let first_mine = turns.iter().position(|t| t.from_user).unwrap_or(turns.len());
    Ok(turns.split_off(first_mine))
}

// ---- Running ----

fn launch(app: &App, job: Job) -> ApiResult<()> {
    let stop = app.ai.register(job.run, &job.user, job.chat)?;
    let app = app.clone();
    tokio::spawn(locale::keep(async move {
        let run = job.run;
        drive(&app, job, &stop).await;
        app.ai.finish(run);
    }));
    Ok(())
}

impl Job {
    async fn tell(&self, app: &App, step: AiStep) {
        let public = matches!(self.ending, Ending::Post { kind: MessageKind::Text, .. });
        let frame = |step| {
            ServerFrame::Ai(AiFrame {
                run_id: self.run,
                chat_id: self.chat,
                thread_root: self.thread_root,
                public_by: public.then(|| self.user.clone()),
                step,
            })
        };
        if self.user.bot {
            // Its owner can read on its page what went wrong.
            let noted = match &step {
                AiStep::Failed { message } => {
                    bots::work::trouble(app, self.user.id, &ApiError::invalid(message.clone())).await
                }
                AiStep::Done { .. } => bots::work::relief(app, self.user.id).await,
                _ => Ok(()),
            };
            if let Err(error) = noted {
                tracing::warn!(?error, "cannot leave a note about a bot");
            }
        }
        let me = self.user.id;
        match (self.chat.filter(|_| public), step) {
            // Why it failed ("out of credit", "wrong key") is nobody else's business.
            (Some(chat), AiStep::Failed { message }) => {
                let quiet = frame(AiStep::Failed { message: String::new() });
                app.tell(Note::Members { chat, except: Some(me), frame: quiet }).await;
                app.tell_people(vec![me], frame(AiStep::Failed { message })).await;
            }
            (Some(chat), step) => app.tell(Note::Members { chat, except: None, frame: frame(step) }).await,
            (None, step) => app.tell_people(vec![me], frame(step)).await,
        }
    }
}

async fn drive(app: &App, job: Job, stop: &Notify) {
    job.tell(app, AiStep::Started { model: job.ai.model.clone() }).await;

    let (tx, mut rx) = mpsc::channel::<String>(64);
    let work = job.ai.provider.answer(&job.ai.model, &job.ask, tx);
    tokio::pin!(work);
    let mut timer = interval(FLUSH_EVERY);
    let deadline = tokio::time::sleep_until(Instant::now() + DEADLINE);
    tokio::pin!(deadline);

    let (mut full, mut pending) = (String::new(), String::new());
    let outcome = loop {
        tokio::select! {
            // Take all waiting text before looking at whether it is done.
            biased;
            () = stop.notified() => break Ok(None),
            () = &mut deadline => break Err(AiError::Timeout),
            Some(piece) = rx.recv() => {
                full.push_str(&piece);
                pending.push_str(&piece);
                if pending.len() > FLUSH_BYTES {
                    job.tell(app, AiStep::Delta { text: std::mem::take(&mut pending) }).await;
                }
                if full.len() > MAX_ANSWER {
                    break Ok(None);
                }
            }
            result = &mut work => break result.map(Some),
            _ = timer.tick(), if !pending.is_empty() => {
                job.tell(app, AiStep::Delta { text: std::mem::take(&mut pending) }).await;
            }
        }
    };
    while let Ok(piece) = rx.try_recv() {
        full.push_str(&piece);
    }

    let answer = match outcome {
        Ok(answer) => answer.unwrap_or_default(),
        Err(error) => {
            tracing::info!(run = %job.run, ?error, "the AI could not answer");
            // Keep what was written before it broke off, unless the AI itself declined.
            if full.trim().is_empty() || error == AiError::Refused {
                job.tell(app, AiStep::Failed { message: error.explain() }).await;
                return;
            }
            full.push_str(&format!("\n\n*({})*", t!("The answer broke off here")));
            Default::default()
        }
    };
    if answer.cut_off {
        full.push_str(&format!("\n\n*({})*", t!("The answer was too long and was cut here")));
    }
    record_usage(app, job.pays, &job.ai, answer.usage).await;

    let text = (job.tidy)(&full);
    let step = match (&job.ending, text.is_empty()) {
        (_, true) => AiStep::Failed { message: t!("The AI wrote nothing. Try again").into() },
        (Ending::Private, false) => AiStep::Done { text },
        (Ending::Post { kind, reply_to }, false) => match post(app, &job, *kind, *reply_to, &text).await {
            // The real message has reached the devices, so the live bubble goes away by itself.
            Ok(()) => AiStep::Done { text: String::new() },
            Err(error) => AiStep::Failed { message: error.message.into_owned() },
        },
    };
    job.tell(app, step).await;
}

async fn post(app: &App, job: &Job, kind: MessageKind, reply_to: Option<MessageId>, text: &str) -> ApiResult<()> {
    let chat = job.chat.ok_or_else(|| anyhow::anyhow!("the run has no chat"))?;
    // This person may have left the group while the AI was writing.
    Access::load(&app.db, chat, job.user.id).await?;
    let max = if kind == MessageKind::Assistant { limits::ASSISTANT_MESSAGE_MAX } else { limits::MESSAGE_MAX };
    let mut body: String = text.chars().take(max).collect();
    if body.len() < text.len() {
        body.pop();
        body.push('…');
    }
    let mut tx = app.db.begin().await?;
    messages::insert(
        &mut tx,
        Draft {
            chat,
            kind: Some(kind),
            sender: (kind == MessageKind::Text).then_some(job.user.id),
            client_id: Some(job.run),
            body,
            reply_to,
            thread_root: job.thread_root,
            via: Some(Via::Ai { model: job.ai.model.clone() }),
            ..Draft::default()
        },
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
