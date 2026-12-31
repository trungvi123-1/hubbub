//! Connects plugins with chats: runs commands, handles cards, and does what plugins are allowed to ask for.

use std::{collections::HashMap, time::Duration};

use axum::{
    extract::{Path, State},
    http::StatusCode,
};
use hubbub_protocol::{
    ChatId, MessageId, UserId, Uuid,
    chat::{ChatKind, MessageKind, Via},
    event::ChatEvent,
    lang::{self, Lang},
    limits,
    plugin::{
        ABI_VERSION, CardAction, HistoryItem, HostCall, Invocation, Manifest, Permission, Person, Place,
        PluginEvent, PluginOutput, PluginSource, PreviewPlugin, PreviewReport, RunCommand, RunMessageAction,
        RunReply, Runtime, SendCard,
    },
    richtext,
};
use serde_json::{Value, json};
use sqlx::{FromRow, types::Json as Sql};
use tokio::{runtime::Handle, time::timeout};

use super::host::{Code, Services};
use crate::{
    ai::{
        self,
        provider::{Ask, Effort, Turn},
    },
    auth::Auth,
    bots::{self, work::Spot},
    bus,
    chats::Access,
    error::{ApiError, ApiResult, Json},
    limiter,
    locale::{self, Reader},
    messages::{self, Draft},
    state::App,
    users,
};

const MAX_AI_CALLS: u32 = 3;
const MAX_KEY: usize = 64;
const MAX_VALUE: usize = 64 * 1024;
const MAX_STORED: i64 = 256 * 1024;
const MAX_KEYS: i64 = 200;
const MAX_FETCH: usize = 256 * 1024;

/// What runs a command or a card: an installed plugin in exactly the version its owner agreed to, or the script
/// that a widget brings along.
struct Installed {
    /// Nothing for a widget.
    install: Option<Uuid>,
    owner: UserId,
    manifest: Manifest,
    granted: Vec<Permission>,
    code: Code,
}

type InstalledRow = (Uuid, UserId, Uuid, i32, bool, Sql<Vec<Permission>>, String, Sql<Manifest>, Vec<u8>);

const SELECT_INSTALLED: &str = "select i.id, i.user_id, i.plugin_id, i.version, i.enabled, i.granted,
            v.runtime, v.manifest, v.code
     from plugin_installs i
     join plugin_versions v on v.plugin_id = i.plugin_id and v.version = i.version
     where case when $1::uuid is null then i.user_id = $2 and i.plugin_id = $3 else i.id = $1 end";

impl Installed {
    fn from_row(row: InstalledRow) -> ApiResult<Self> {
        let (install, owner, plugin, version, enabled, Sql(granted), runtime, Sql(manifest), code) = row;
        if !enabled {
            let name = manifest.localized(lang::current()).name;
            return Err(ApiError::invalid(t!("The plugin “{name}” is switched off", name)));
        }
        let code = match Runtime::parse(&runtime) {
            Some(Runtime::Wasm) => Code::Wasm { plugin, version, bytes: code },
            _ => Code::Script(String::from_utf8(code).map_err(anyhow::Error::from)?),
        };
        Ok(Self { install: Some(install), owner, manifest, granted, code })
    }

    async fn mine(app: &App, user: UserId, plugin: Uuid) -> ApiResult<Self> {
        let row: Option<InstalledRow> = sqlx::query_as(SELECT_INSTALLED)
            .bind(None::<Uuid>)
            .bind(user)
            .bind(plugin)
            .fetch_optional(&app.db)
            .await?;
        Self::from_row(row.ok_or_else(super::not_installed)?)
    }

    async fn by_install(app: &App, install: Uuid) -> ApiResult<Self> {
        let row: Option<InstalledRow> = sqlx::query_as(SELECT_INSTALLED)
            .bind(install)
            .bind(None::<UserId>)
            .bind(None::<Uuid>)
            .fetch_optional(&app.db)
            .await?;
        Self::from_row(row.ok_or_else(gone)?)
    }

    /// Nobody was asked for permissions, so a widget has none.
    fn widget(source: String, owner: UserId) -> ApiResult<Self> {
        let manifest = Manifest::parse(&source).map_err(ApiError::invalid)?;
        Ok(Self { install: None, owner, manifest, granted: Vec::new(), code: Code::Script(source) })
    }

    fn via(&self, reader: Reader) -> Via {
        let (name, icon) = (self.manifest.localized(reader.lang).name, self.manifest.icon.clone());
        if self.install.is_some() { Via::Plugin { name, icon } } else { Via::Widget { name, icon } }
    }

    fn shelf(&self) -> Shelf {
        self.install.map_or_else(|| Shelf::Memory(HashMap::new()), Shelf::Install)
    }
}

fn gone() -> ApiError {
    ApiError::not_found(t!("The sender uninstalled this plugin, so the card no longer works"))
}

async fn person(app: &App, id: UserId) -> ApiResult<Person> {
    let user = users::load_user(app, id).await?;
    Ok(Person { id: id.to_string(), name: user.display_name })
}

async fn invocation(
    app: &App,
    (actor, owner): (UserId, UserId),
    chat_kind: ChatKind,
    reader: Reader,
    event: PluginEvent,
    state: Value,
) -> ApiResult<Invocation> {
    Ok(Invocation {
        abi: ABI_VERSION,
        event,
        actor: person(app, actor).await?,
        owner: person(app, owner).await?,
        chat_kind,
        lang: reader.lang,
        utc_offset: reader.utc_offset,
        state,
        now: chrono::Utc::now().timestamp_millis(),
        seed: rand::random(),
        script: None,
    })
}

fn failed(manifest: &Manifest, error: String) -> ApiError {
    let message = format!("{} {}: {error}", manifest.icon, manifest.localized(lang::current()).name);
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "plugin_failed", message)
}

// ---- Calling plugins ----

pub async fn command(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
    Json(req): Json<RunCommand>,
) -> ApiResult<Json<RunReply>> {
    app.limiter.check(limiter::PLUGIN, auth.user)?;
    let access = Access::load(&app.db, chat, auth.user).await?;
    access.require_post(req.thread_root.is_some())?;
    messages::check_thread_root(&app.db, chat, req.thread_root).await?;
    if req.args.chars().count() > limits::MESSAGE_MAX {
        return Err(ApiError::invalid(t!("The command is too long")));
    }
    let plugin = Installed::mine(&app, auth.user, req.plugin_id).await?;
    if !plugin.manifest.commands.iter().any(|c| c.name == req.name) {
        return Err(ApiError::not_found(t!("This plugin has no command /{name}", name = req.name)));
    }
    let event = PluginEvent::Command { name: req.name, args: req.args };
    let place = Place { chat_id: chat, thread_root: req.thread_root };
    run_and_post(&app, auth, &access, plugin, event, place).await.map(Json)
}

/// Someone filled in a ready-made widget. Everyone in the chat can use it, and nobody has to install anything.
pub async fn send_card(
    State(app): State<App>,
    auth: Auth,
    Path(chat): Path<ChatId>,
    Json(req): Json<SendCard>,
) -> ApiResult<Json<RunReply>> {
    app.limiter.check(limiter::PLUGIN, auth.user)?;
    let access = Access::load(&app.db, chat, auth.user).await?;
    access.require_post(req.thread_root.is_some())?;
    messages::check_thread_root(&app.db, chat, req.thread_root).await?;
    messages::check_reply(&app.db, chat, req.reply_to).await?;
    if req.source.len() > limits::PLUGIN_SOURCE_MAX {
        return Err(ApiError::invalid(t!("Scripts can be 32 KB at most")));
    }
    let widget = Installed::widget(req.source.clone(), auth.user)?;
    if !widget.manifest.permissions.is_empty() {
        return Err(ApiError::invalid(t!("A widget cannot ask for permissions. Save it as a plugin instead")));
    }
    let nothing = || ApiError::invalid(t!("This widget has nothing to show"));
    let command = widget.manifest.commands.first().ok_or_else(nothing)?;
    let event = PluginEvent::Command { name: command.name.clone(), args: String::new() };

    let (reader, via) = (locale::current(), widget.via(locale::current()));
    let input = invocation(&app, (auth.user, auth.user), access.kind, reader, event, Value::Null).await?;
    let services = Desk {
        app: app.clone(),
        actor: auth.user,
        owner: auth.user,
        pays: auth.user,
        granted: Vec::new(),
        store: widget.shelf(),
        place: None,
        ai_calls: 0,
    };
    let report = app.plugins.run(widget.code, input, services.open()).await;
    let output = report.result.map_err(|e| failed(&widget.manifest, e))?;
    if output.card.is_none() {
        return Err(nothing());
    }
    let place = Place { chat_id: chat, thread_root: req.thread_root };
    let origin = Origin::Widget { source: req.source, reply_to: req.reply_to };
    let posted = post(&app, auth.user, place, via, origin, reader, &output).await?;
    Ok(Json(RunReply { posted, ..RunReply::default() }))
}

/// The script of a widget, to use it again. Only for whoever sent it: it may hold the answers of a quiz.
pub async fn card_source(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<MessageId>,
) -> ApiResult<Json<PluginSource>> {
    let (message, _) = messages::load_with_access(&app, auth, id).await?;
    let source: Option<String> = sqlx::query_scalar("select source from plugin_cards where message_id = $1")
        .bind(id)
        .fetch_optional(&app.db)
        .await?
        .flatten();
    let mine = message.sender.is_some_and(|sender| sender.id == auth.user) && message.card.is_some();
    match source.filter(|_| mine) {
        Some(source) => Ok(Json(PluginSource { source })),
        None => Err(ApiError::not_found(t!("Only whoever sent a widget can use it again"))),
    }
}

/// Someone picked a plugin from a message's menu.
pub async fn message_action(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<MessageId>,
    Json(req): Json<RunMessageAction>,
) -> ApiResult<Json<RunReply>> {
    app.limiter.check(limiter::PLUGIN, auth.user)?;
    let (message, access) = messages::load_with_access(&app, auth, id).await?;
    access.require_post(message.thread_root.is_some())?;
    ai::runs::require_ai(&access)?;
    let plugin = Installed::mine(&app, auth.user, req.plugin_id).await?;
    if !plugin.manifest.actions.iter().any(|a| a.id == req.action) || message.kind == MessageKind::System {
        return Err(ApiError::not_found(t!("This plugin does not work with that message")));
    }
    let event = PluginEvent::Message { id: req.action, author: message.who().to_owned(), text: message.body };
    let place = Place { chat_id: access.chat, thread_root: message.thread_root };
    run_and_post(&app, auth, &access, plugin, event, place).await.map(Json)
}

async fn run_and_post(
    app: &App,
    auth: Auth,
    access: &Access,
    plugin: Installed,
    event: PluginEvent,
    place: Place,
) -> ApiResult<RunReply> {
    let (reader, install) = (locale::current(), plugin.install);
    let via = plugin.via(reader);
    let input = invocation(app, (auth.user, auth.user), access.kind, reader, event, Value::Null).await?;
    let services = Desk {
        app: app.clone(),
        actor: auth.user,
        owner: auth.user,
        pays: auth.user,
        store: plugin.shelf(),
        granted: plugin.granted,
        place: access.ai_allowed.then_some(place),
        ai_calls: 0,
    };
    let report = app.plugins.run(plugin.code, input, services.open()).await;
    let output = report.result.map_err(|e| failed(&plugin.manifest, e))?;
    let posted = post(app, auth.user, place, via, Origin::Plugin(install), reader, &output).await?;
    Ok(RunReply { posted, whisper: output.whisper, draft: output.draft, toast: output.toast })
}

/// Where a card finds its code at the next press.
enum Origin {
    Plugin(Option<Uuid>),
    Widget { source: String, reply_to: Option<MessageId> },
    Bot { install: Option<Uuid>, reply_to: Option<MessageId> },
}

// ---- Through a bot ----

/// Somebody uses a plugin that a bot carries. They do not have to install anything.
pub struct BotCall<'a> {
    pub bot: UserId,
    /// Whose AI the plugin uses, if it does.
    pub pays: UserId,
    pub actor: UserId,
    pub plugin: Uuid,
    pub name: &'a str,
    pub args: &'a str,
    pub spot: Spot,
}

/// The plugin of a bot that has this command.
pub async fn carried(app: &App, bot: UserId, command: &str) -> ApiResult<Option<Uuid>> {
    let rows: Vec<(Uuid, Sql<Manifest>)> = sqlx::query_as(
        "select i.plugin_id, v.manifest from plugin_installs i
         join plugin_versions v on v.plugin_id = i.plugin_id and v.version = i.version
         where i.user_id = $1 and i.enabled order by i.installed_at",
    )
    .bind(bot)
    .fetch_all(&app.db)
    .await?;
    let has_it = |manifest: &Manifest| manifest.commands.iter().any(|c| c.name == command);
    Ok(rows.into_iter().find(|(_, manifest)| has_it(manifest)).map(|(id, _)| id))
}

/// Posts what the plugin makes of it in the name of the bot. Returns what it only says to whoever has called it.
pub async fn command_as_bot(app: &App, access: &Access, call: BotCall<'_>) -> ApiResult<Option<String>> {
    app.limiter.check(limiter::PLUGIN, call.actor)?;
    let plugin = Installed::mine(app, call.bot, call.plugin).await?;
    let (reader, install) = (locale::current(), plugin.install);
    let via = plugin.via(reader);
    let event = PluginEvent::Command { name: call.name.to_owned(), args: call.args.to_owned() };
    let input = invocation(app, (call.actor, call.bot), access.kind, reader, event, Value::Null).await?;
    let place = Place { chat_id: call.spot.chat, thread_root: call.spot.thread_root };
    let services = Desk {
        app: app.clone(),
        // The owner of the bot has agreed to what the plugin may do, for everybody in its chats.
        actor: call.bot,
        owner: call.bot,
        pays: call.pays,
        store: plugin.shelf(),
        granted: plugin.granted,
        place: access.ai_allowed.then_some(place),
        ai_calls: 0,
    };
    let report = app.plugins.run(plugin.code, input, services.open()).await;
    let output = report.result.map_err(|e| failed(&plugin.manifest, e))?;
    let origin = Origin::Bot { install, reply_to: call.spot.reply_to };
    let posted = post(app, call.bot, place, via, origin, reader, &output).await?;
    // A bot has no box to put a draft into, so it says it.
    Ok(output.whisper.or(output.draft).or(output.toast).filter(|_| posted.is_none()))
}

async fn post(
    app: &App,
    user: UserId,
    place: Place,
    via: Via,
    origin: Origin,
    reader: Reader,
    output: &PluginOutput,
) -> ApiResult<Option<MessageId>> {
    let body = output.text.as_deref().unwrap_or_default().trim();
    if body.is_empty() && output.card.is_none() {
        return Ok(None);
    }
    let (install, source, reply_to) = match origin {
        Origin::Plugin(install) => (install, None, None),
        Origin::Widget { source, reply_to } => (None, Some(source), reply_to),
        Origin::Bot { install, reply_to } => (install, None, reply_to),
    };
    let mut tx = app.db.begin().await?;
    let draft = Draft {
        chat: place.chat_id,
        sender: Some(user),
        body: body.to_owned(),
        reply_to,
        thread_root: place.thread_root,
        via: Some(via),
        card: output.card.clone(),
        ..Draft::default()
    };
    let message = messages::insert(&mut tx, draft).await?;
    if output.card.is_some() {
        sqlx::query(
            "insert into plugin_cards (message_id, install_id, source, lang, utc_offset, state)
             values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(message.id)
        .bind(install)
        .bind(source)
        .bind(reader.lang.code())
        .bind(reader.utc_offset)
        .bind(Sql(output.state.clone().unwrap_or_default()))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Some(message.id))
}

#[derive(FromRow)]
struct CardRow {
    install_id: Option<Uuid>,
    source: Option<String>,
    lang: String,
    utc_offset: i32,
    state: Sql<Value>,
    revision: i64,
}

/// Someone pressed something on a card. Several people may do so at once: every write checks the revision, and whoever
/// comes second runs again on the newest state, so no vote is ever lost.
pub async fn card_action(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<MessageId>,
    Json(req): Json<CardAction>,
) -> ApiResult<Json<RunReply>> {
    app.limiter.check(limiter::PLUGIN, auth.user)?;
    if req.value.as_ref().is_some_and(|v| v.chars().count() > 1_000) {
        return Err(ApiError::invalid(t!("That is too long")));
    }
    let event = PluginEvent::Action { id: req.action, value: req.value.unwrap_or_default() };

    for _ in 0..12 {
        let (message, access) = messages::load_with_access(&app, auth, id).await?;
        let card = message.card.ok_or_else(|| ApiError::invalid(t!("This message has no card")))?;
        let PluginEvent::Action { id: action, .. } = &event else { unreachable!() };
        let row: Option<CardRow> = sqlx::query_as(
            "select install_id, source, lang, utc_offset, state, revision from plugin_cards where message_id = $1",
        )
        .bind(id)
        .fetch_optional(&app.db)
        .await?;
        let CardRow { install_id, source, lang, utc_offset, state: Sql(state), revision } =
            row.ok_or_else(gone)?;
        // The card stays in the language and time zone it was made in, whoever presses a button.
        let made_in = Reader { lang: Lang::from_code(&lang).unwrap_or_default(), utc_offset };
        if !card.accepts(action) {
            return Err(ApiError::conflict("card_changed", t!("The card just changed. Try again")));
        }
        let plugin = match source {
            Some(source) => Installed::widget(source, message.sender.as_ref().map_or(auth.user, |s| s.id))?,
            None => Installed::by_install(&app, install_id.ok_or_else(gone)?).await?,
        };
        let input =
            invocation(&app, (auth.user, plugin.owner), access.kind, made_in, event.clone(), state).await?;
        let place = Place { chat_id: access.chat, thread_root: message.thread_root };
        let services = Desk {
            app: app.clone(),
            actor: auth.user,
            owner: plugin.owner,
            pays: plugin.owner,
            granted: plugin.granted.clone(),
            store: plugin.shelf(),
            place: access.ai_allowed.then_some(place),
            ai_calls: 0,
        };
        let (via, install, owner) = (plugin.via(made_in), plugin.install, plugin.owner);
        let report = app.plugins.run(plugin.code, input, services.open()).await;
        let mut output = report.result.map_err(|e| failed(&plugin.manifest, e))?;

        if let Some(card) = output.card.take() {
            let mut tx = app.db.begin().await?;
            let saved = sqlx::query(
                "update plugin_cards set state = coalesce($3, state), revision = revision + 1
                 where message_id = $1 and revision = $2",
            )
            .bind(id)
            .bind(revision)
            .bind(output.state.take().map(Sql))
            .execute(&mut *tx)
            .await?;
            if saved.rows_affected() == 0 {
                continue;
            }
            sqlx::query("update messages set card = $2 where id = $1")
                .bind(id)
                .bind(Sql(&card))
                .execute(&mut *tx)
                .await?;
            bus::append(&mut tx, access.chat, &ChatEvent::CardUpdated { message_id: id, card }, &[]).await?;
            tx.commit().await?;
        }
        // Pressing something on another person's card must not make anyone say anything.
        let posted = match auth.user == owner {
            true => post(&app, owner, place, via, Origin::Plugin(install), made_in, &output).await?,
            false => None,
        };
        return Ok(Json(RunReply { posted, whisper: output.whisper, draft: output.draft, toast: output.toast }));
    }
    Err(ApiError::conflict("card_busy", t!("Many people are using this card right now. Try again")))
}

/// A trial run in the studio. Nothing is posted to any chat and nothing is kept.
pub async fn preview(
    State(app): State<App>,
    auth: Auth,
    Json(req): Json<PreviewPlugin>,
) -> ApiResult<Json<PreviewReport>> {
    app.limiter.check(limiter::PLUGIN, auth.user)?;
    if req.source.len() > limits::PLUGIN_SOURCE_MAX {
        return Err(ApiError::invalid(t!("Scripts can be 32 KB at most")));
    }
    let manifest = match Manifest::parse(&req.source) {
        Ok(manifest) => manifest,
        Err(error) => return Ok(Json(PreviewReport { error: Some(error), ..Default::default() })),
    };
    let people = (auth.user, auth.user);
    let input = invocation(&app, people, ChatKind::Group, locale::current(), req.event, req.state).await?;
    let desk = Desk {
        app: app.clone(),
        actor: auth.user,
        owner: auth.user,
        pays: auth.user,
        granted: manifest.permissions,
        store: Shelf::Memory(HashMap::new()),
        place: None,
        ai_calls: 0,
    };
    let report = app.plugins.run(Code::Script(req.source), input, desk.open()).await;
    let (output, error) = match report.result {
        Ok(output) => (Some(output), None),
        Err(error) => (None, Some(error)),
    };
    Ok(Json(PreviewReport {
        output,
        error,
        logs: report.logs,
        fuel_percent: report.fuel_percent,
        millis: report.elapsed.as_millis() as u32,
    }))
}

// ---- What plugins can ask for ----

enum Shelf {
    Install(Uuid),
    /// For trial runs: forgotten afterwards.
    Memory(HashMap<String, Value>),
}

/// The desk that takes the requests of one plugin run.
struct Desk {
    app: App,
    actor: UserId,
    owner: UserId,
    /// Whose AI it is. For a bot, that is the person who has made it.
    pays: UserId,
    granted: Vec<Permission>,
    store: Shelf,
    /// Where messages may be read. Empty in trial runs and where the chat does not allow it.
    place: Option<Place>,
    ai_calls: u32,
}

impl Desk {
    fn open(mut self) -> Services {
        let handle = Handle::current();
        Box::new(move |call| handle.block_on(self.serve(call)).map_err(|error| error.message.into_owned()))
    }

    fn require(&self, permission: &Permission) -> ApiResult<()> {
        if !self.granted.contains(permission) {
            let name = permission.title();
            return Err(ApiError::forbidden(t!("The plugin was not given the permission “{name}”", name)));
        }
        // This permission belongs to whoever installed the plugin and uses their money and data. Other people who
        // press something on the card must not get to use it.
        if permission.is_sensitive() && self.actor != self.owner {
            return Err(ApiError::forbidden(t!("Only the person who installed the plugin can use this part")));
        }
        Ok(())
    }

    async fn serve(&mut self, call: HostCall) -> ApiResult<Value> {
        match call {
            HostCall::Ai { prompt } => self.ai(prompt).await.map(Value::String),
            HostCall::History { limit } => self.history(limit).await,
            HostCall::Load { key } => self.load(&key).await,
            HostCall::Save { key, value } => self.save(key, value).await.map(|()| Value::Null),
            HostCall::Fetch { url } => self.fetch(&url).await,
            HostCall::Log { .. } => Ok(Value::Null),
        }
    }

    async fn ai(&mut self, prompt: String) -> ApiResult<String> {
        self.require(&Permission::Ai)?;
        self.ai_calls += 1;
        if self.ai_calls > MAX_AI_CALLS {
            return Err(ApiError::invalid(t!(
                "A plugin can ask the AI {max} times in one run",
                max = MAX_AI_CALLS
            )));
        }
        if prompt.trim().is_empty() || prompt.chars().count() > limits::MESSAGE_MAX * 2 {
            return Err(ApiError::invalid(t!("The question for the AI is empty or too long")));
        }
        self.app.limiter.check(limiter::AI, self.owner)?;
        if self.pays != self.owner && bots::work::count_answer(&self.app, self.owner).await? > 0 {
            return Err(ApiError::invalid(t!("That was all I can answer today. Ask me again tomorrow")));
        }
        let my = ai::unlock(&self.app, self.pays, None).await?;
        let ask = Ask {
            system:
                "You are answering a plugin in a chat app. Answer in exactly the format it asks for, without any \
                     introduction."
                    .into(),
            turns: vec![Turn::user(prompt)],
            effort: Effort::Low,
            max_tokens: 8_000,
            ongoing: false,
        };
        let (text, answer) = timeout(Duration::from_secs(90), my.provider.answer_whole(&my.model, &ask))
            .await
            .map_err(|_| ai::provider::AiError::Timeout)??;
        ai::record_usage(&self.app, self.pays, &my, answer.usage).await;
        Ok(text.trim().to_owned())
    }

    async fn history(&self, limit: u32) -> ApiResult<Value> {
        self.require(&Permission::History)?;
        let Some(place) = self.place else {
            if matches!(self.store, Shelf::Memory(_)) {
                return Ok(sample_history());
            }
            return Err(ApiError::forbidden(t!(
                "This chat does not let AI, plugins and widgets read its messages"
            )));
        };
        let limit = i64::from(limit.clamp(1, 50));
        let messages =
            ai::runs::recent(&self.app, self.owner, place.chat_id, place.thread_root, None, limit).await?;
        let items: Vec<HistoryItem> = messages
            .into_iter()
            .filter(|m| m.kind != MessageKind::System)
            .map(|m| HistoryItem { author: m.who().to_owned(), text: richtext::plain(&m.body), at: m.created_at })
            .collect();
        Ok(serde_json::to_value(items)?)
    }

    async fn load(&self, key: &str) -> ApiResult<Value> {
        self.require(&Permission::Storage)?;
        match &self.store {
            Shelf::Memory(map) => Ok(map.get(key).cloned().unwrap_or_default()),
            Shelf::Install(install) => {
                let value: Option<Sql<Value>> =
                    sqlx::query_scalar("select value from plugin_data where install_id = $1 and key = $2")
                        .bind(install)
                        .bind(key)
                        .fetch_optional(&self.app.db)
                        .await?;
                Ok(value.map(|v| v.0).unwrap_or_default())
            }
        }
    }

    async fn save(&mut self, key: String, value: Value) -> ApiResult<()> {
        self.require(&Permission::Storage)?;
        if key.is_empty() || key.len() > MAX_KEY {
            return Err(ApiError::invalid(t!("A storage key needs 1 to {max} characters", max = MAX_KEY)));
        }
        if value.to_string().len() > MAX_VALUE {
            return Err(ApiError::invalid(t!("One storage key can hold 64 KB at most")));
        }
        let install = match &mut self.store {
            Shelf::Memory(map) => {
                map.insert(key, value);
                return Ok(());
            }
            Shelf::Install(install) => *install,
        };
        let mut tx = self.app.db.begin().await?;
        sqlx::query(
            "insert into plugin_data (install_id, key, value) values ($1, $2, $3)
             on conflict (install_id, key) do update set value = excluded.value, updated_at = now()",
        )
        .bind(install)
        .bind(&key)
        .bind(Sql(&value))
        .execute(&mut *tx)
        .await?;
        let (keys, bytes): (i64, i64) = sqlx::query_as(
            "select count(*), coalesce(sum(length(value::text)), 0)::bigint from plugin_data where install_id = $1",
        )
        .bind(install)
        .fetch_one(&mut *tx)
        .await?;
        if keys > MAX_KEYS || bytes > MAX_STORED {
            return Err(ApiError::invalid(t!("The plugin has used up its 256 KB of storage")));
        }
        tx.commit().await?;
        Ok(())
    }

    async fn fetch(&self, url: &str) -> ApiResult<Value> {
        let url = self.app.outbound.check(url)?;
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        self.require(&Permission::Net(host))?;
        let work = async {
            let unreachable = |_| ApiError::invalid(t!("Nothing could be loaded from this address"));
            let mut response = self.app.outbound.client().get(url).send().await.map_err(unreachable)?;
            if !response.status().is_success() {
                let code = response.status().as_u16();
                return Err(ApiError::invalid(t!("This address answered with error code {code}", code)));
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
                body.extend_from_slice(&chunk);
                if body.len() > MAX_FETCH {
                    return Err(ApiError::invalid(t!("The downloaded data is larger than 256 KB")));
                }
            }
            Ok(body)
        };
        let body = timeout(Duration::from_secs(15), work)
            .await
            .map_err(|_| ApiError::invalid(t!("This address took too long to answer")))??;
        Ok(serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into_owned())))
    }
}

/// Sample messages for trial runs.
fn sample_history() -> Value {
    json!([
        { "author": "Lan", "text": t!("Anyone up for a trip this weekend?"), "at": 1_767_000_000_000_i64 },
        { "author": "Minh", "text": t!("The beach! Let’s leave Saturday at 6 am"), "at": 1_767_000_060_000_i64 },
        { "author": "Lan", "text": t!("Great, I’ll book the car"), "at": 1_767_000_120_000_i64 },
    ])
}
