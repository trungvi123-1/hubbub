//! The plugin shop: browse, create, change, install, switch on and off, uninstall.

pub mod builtin;
pub mod host;
pub mod run;

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::StatusCode,
    routing::{get, patch, post, put},
};
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    FileId, UserId, Uuid,
    event::ServerFrame,
    lang, limits,
    plugin::{
        Install, InstallPlugin, Manifest, Permission, PluginInfo, PluginSource, Runtime, SavePlugin, SharePlugin,
        TogglePlugin,
    },
    text::fold,
    user::UserBrief,
};
use serde::Deserialize;
use sqlx::{FromRow, types::Json as Sql};

use crate::{
    auth::Auth,
    bots,
    error::{ApiError, ApiResult, Json},
    limiter,
    state::{App, millis},
};

const MAX_OWN: i64 = 50;

fn not_yours() -> ApiError {
    ApiError::not_found(t!("You are not the author of this plugin"))
}

fn not_installed() -> ApiError {
    ApiError::not_found(t!("You have not installed this plugin"))
}

/// What a plugin can be found by: its name and description in every language it has.
fn search_text(manifest: &Manifest) -> String {
    let own = [Some(&manifest.name), Some(&manifest.about)];
    let translated = manifest.translations.values().flat_map(|t| [t.name.as_ref(), t.about.as_ref()]);
    fold(&own.into_iter().chain(translated).flatten().map(String::as_str).collect::<Vec<_>>().join(" "))
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/plugins", get(list).post(create))
        .route("/plugins/preview", post(run::preview))
        .route("/plugins/{id}", put(revise).patch(share).delete(destroy))
        .route("/plugins/{id}/source", get(source))
        .route("/plugins/{id}/install", patch(toggle).post(install).delete(uninstall))
        .route("/plugins/wasm", post(create_wasm).layer(DefaultBodyLimit::max(limits::PLUGIN_WASM_MAX)))
        .route("/plugins/{id}/wasm", put(revise_wasm).layer(DefaultBodyLimit::max(limits::PLUGIN_WASM_MAX)))
        .route("/chats/{id}/commands", post(run::command).get(bots::commands))
        .route("/chats/{id}/cards", post(run::send_card))
        .route("/messages/{id}/card", get(run::card_source).post(run::card_action))
        .route("/messages/{id}/plugin", post(run::message_action))
}

#[derive(FromRow)]
struct PluginRow {
    id: Uuid,
    manifest: Sql<Manifest>,
    version: i32,
    runtime: String,
    public: bool,
    installs: i32,
    updated_at: DateTime<Utc>,
    author_id: Option<UserId>,
    author_username: Option<String>,
    author_name: Option<String>,
    author_avatar: Option<FileId>,
    installed_version: Option<i32>,
    installed_manifest: Option<Sql<Manifest>>,
    enabled: Option<bool>,
    granted: Option<Sql<Vec<Permission>>>,
}

impl PluginRow {
    fn into_info(self, viewer: UserId) -> PluginInfo {
        let lang = lang::current();
        PluginInfo {
            id: self.id,
            manifest: self.manifest.0.localized(lang),
            version: self.version,
            runtime: Runtime::parse(&self.runtime).unwrap_or(Runtime::Script),
            mine: self.author_id == Some(viewer),
            author: match (self.author_id, self.author_username, self.author_name) {
                (Some(id), Some(username), Some(name)) => {
                    Some(UserBrief { id, username, name, avatar: self.author_avatar, bot: false })
                }
                _ => None,
            },
            public: self.public,
            installs: self.installs,
            updated_at: millis(self.updated_at),
            install: match (self.installed_version, self.installed_manifest, self.enabled, self.granted) {
                (Some(version), Some(Sql(manifest)), Some(enabled), Some(Sql(granted))) => {
                    Some(Install { version, manifest: manifest.localized(lang), enabled, granted })
                }
                _ => None,
            },
        }
    }
}

/// The plugins `viewer` can see: built in, public, their own or already installed.
async fn load(app: &App, viewer: UserId, only: Option<Uuid>, search: &str) -> ApiResult<Vec<PluginInfo>> {
    let rows: Vec<PluginRow> = sqlx::query_as(
        "select p.id, v.manifest, v.version, v.runtime, p.public, p.installs, p.updated_at,
                a.id as author_id, a.username as author_username, a.display_name as author_name,
                a.avatar_id as author_avatar,
                i.version as installed_version, iv.manifest as installed_manifest, i.enabled, i.granted
         from plugins p
         join plugin_versions v on v.plugin_id = p.id and v.version = p.latest_version
         left join users a on a.id = p.author_id
         left join plugin_installs i on i.plugin_id = p.id and i.user_id = $1
         left join plugin_versions iv on iv.plugin_id = i.plugin_id and iv.version = i.version
         where (p.public or p.author_id = $1 or i.id is not null)
           and ($2::uuid is null or p.id = $2)
           and ($3 = '' or v.search_text like '%' || $3 || '%')
         order by i.installed_at desc nulls last, p.author_id is null desc, p.installs desc, p.created_at
         limit 200",
    )
    .bind(viewer)
    .bind(only)
    .bind(crate::users::like_escape(&fold(search.trim())))
    .fetch_all(&app.db)
    .await?;
    Ok(rows.into_iter().map(|row| row.into_info(viewer)).collect())
}

pub async fn load_one(app: &App, viewer: UserId, id: Uuid) -> ApiResult<PluginInfo> {
    load(app, viewer, Some(id), "")
        .await?
        .pop()
        .ok_or_else(|| ApiError::not_found(t!("This plugin was not found")))
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    q: String,
}

async fn list(
    State(app): State<App>,
    auth: Auth,
    Query(query): Query<ListQuery>,
) -> ApiResult<Json<Vec<PluginInfo>>> {
    load(&app, auth.user, None, &query.q).await.map(Json)
}

async fn source(State(app): State<App>, auth: Auth, Path(id): Path<Uuid>) -> ApiResult<Json<PluginSource>> {
    let plugin = load_one(&app, auth.user, id).await?;
    if plugin.runtime != Runtime::Script {
        return Err(ApiError::invalid(t!("This plugin is a WebAssembly file, so there is no source to show")));
    }
    let code: Vec<u8> =
        sqlx::query_scalar("select code from plugin_versions where plugin_id = $1 and version = $2")
            .bind(id)
            .bind(plugin.version)
            .fetch_one(&app.db)
            .await?;
    Ok(Json(PluginSource { source: String::from_utf8(code).map_err(anyhow::Error::from)? }))
}

// ---- Creating and changing ----

struct NewCode<'a> {
    runtime: Runtime,
    manifest: Manifest,
    code: &'a [u8],
    public: bool,
}

fn check_script(source: &str) -> ApiResult<Manifest> {
    if source.len() > limits::PLUGIN_SOURCE_MAX {
        return Err(ApiError::invalid(t!("Scripts can be 32 KB at most")));
    }
    Manifest::parse(source).map_err(ApiError::invalid)
}

async fn publish(app: &App, author: UserId, plugin: Option<Uuid>, new: NewCode<'_>) -> ApiResult<Uuid> {
    app.limiter.check(limiter::CREATE, author)?;
    let mut tx = app.db.begin().await?;
    let (id, version) = match plugin {
        None => {
            let count: i64 = sqlx::query_scalar("select count(*) from plugins where author_id = $1")
                .bind(author)
                .fetch_one(&mut *tx)
                .await?;
            if count >= MAX_OWN {
                return Err(ApiError::invalid(t!("You can create {max} plugins at most", max = MAX_OWN)));
            }
            let id = Uuid::now_v7();
            sqlx::query("insert into plugins (id, author_id, public) values ($1, $2, $3)")
                .bind(id)
                .bind(author)
                .bind(new.public)
                .execute(&mut *tx)
                .await?;
            (id, 1)
        }
        Some(id) => {
            let version: Option<i32> = sqlx::query_scalar(
                "update plugins set latest_version = latest_version + 1, public = $3, updated_at = now()
                 where id = $1 and author_id = $2 returning latest_version",
            )
            .bind(id)
            .bind(author)
            .bind(new.public)
            .fetch_optional(&mut *tx)
            .await?;
            (id, version.ok_or_else(not_yours)?)
        }
    };
    sqlx::query(
        "insert into plugin_versions (plugin_id, version, runtime, manifest, code, search_text)
         values ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(version)
    .bind(new.runtime.as_str())
    .bind(Sql(&new.manifest))
    .bind(new.code)
    .bind(search_text(&new.manifest))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(id)
}

async fn create(State(app): State<App>, auth: Auth, Json(req): Json<SavePlugin>) -> ApiResult<Json<PluginInfo>> {
    let manifest = check_script(&req.source)?;
    let new = NewCode { runtime: Runtime::Script, manifest, code: req.source.as_bytes(), public: req.public };
    let id = publish(&app, auth.user, None, new).await?;
    load_one(&app, auth.user, id).await.map(Json)
}

async fn revise(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<Uuid>,
    Json(req): Json<SavePlugin>,
) -> ApiResult<Json<PluginInfo>> {
    let manifest = check_script(&req.source)?;
    let new = NewCode { runtime: Runtime::Script, manifest, code: req.source.as_bytes(), public: req.public };
    publish(&app, auth.user, Some(id), new).await?;
    load_one(&app, auth.user, id).await.map(Json)
}

#[derive(Deserialize)]
struct WasmQuery {
    #[serde(default)]
    public: bool,
}

async fn create_wasm(
    State(app): State<App>,
    auth: Auth,
    Query(query): Query<WasmQuery>,
    body: Bytes,
) -> ApiResult<Json<PluginInfo>> {
    let manifest = app.plugins.inspect(&body).map_err(ApiError::invalid)?;
    let new = NewCode { runtime: Runtime::Wasm, manifest, code: &body, public: query.public };
    let id = publish(&app, auth.user, None, new).await?;
    load_one(&app, auth.user, id).await.map(Json)
}

async fn revise_wasm(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<Uuid>,
    Query(query): Query<WasmQuery>,
    body: Bytes,
) -> ApiResult<Json<PluginInfo>> {
    let manifest = app.plugins.inspect(&body).map_err(ApiError::invalid)?;
    let new = NewCode { runtime: Runtime::Wasm, manifest, code: &body, public: query.public };
    publish(&app, auth.user, Some(id), new).await?;
    load_one(&app, auth.user, id).await.map(Json)
}

/// Whoever has installed the plugin keeps it, even when it is private again.
async fn share(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<Uuid>,
    Json(req): Json<SharePlugin>,
) -> ApiResult<Json<PluginInfo>> {
    let done = sqlx::query("update plugins set public = $3 where id = $1 and author_id = $2")
        .bind(id)
        .bind(auth.user)
        .bind(req.public)
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(not_yours());
    }
    announce(&app, auth.user).await;
    load_one(&app, auth.user, id).await.map(Json)
}

async fn destroy(State(app): State<App>, auth: Auth, Path(id): Path<Uuid>) -> ApiResult<StatusCode> {
    let gone = sqlx::query("delete from plugins where id = $1 and author_id = $2")
        .bind(id)
        .bind(auth.user)
        .execute(&app.db)
        .await?;
    if gone.rows_affected() == 0 {
        return Err(not_yours());
    }
    announce(&app, auth.user).await;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Installing ----

async fn announce(app: &App, user: UserId) {
    app.tell_people(vec![user], ServerFrame::PluginsChanged).await;
}

/// Installs the newest version, or updates to it.
async fn install(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<Uuid>,
    Json(req): Json<InstallPlugin>,
) -> ApiResult<Json<PluginInfo>> {
    let plugin = load_one(&app, auth.user, id).await?;
    install_for(&app, auth.user, &plugin, &req.grant).await?;
    announce(&app, auth.user).await;
    load_one(&app, auth.user, id).await.map(Json)
}

/// Installs a plugin for a person, or for a bot.
pub async fn install_for(app: &App, user: UserId, plugin: &PluginInfo, grant: &[Permission]) -> ApiResult<()> {
    // Only what the plugin actually asks for can be granted.
    let granted: Vec<Permission> =
        plugin.manifest.permissions.iter().filter(|p| grant.contains(p)).cloned().collect();
    let mut tx = app.db.begin().await?;
    let is_new: bool = sqlx::query_scalar(
        "insert into plugin_installs (id, user_id, plugin_id, version, granted) values ($1, $2, $3, $4, $5)
         on conflict (user_id, plugin_id) do update
            set version = excluded.version, granted = excluded.granted, enabled = true
         returning xmax = 0",
    )
    .bind(Uuid::now_v7())
    .bind(user)
    .bind(plugin.id)
    .bind(plugin.version)
    .bind(Sql(granted))
    .fetch_one(&mut *tx)
    .await?;
    if is_new {
        sqlx::query("update plugins set installs = installs + 1 where id = $1")
            .bind(plugin.id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn toggle(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<Uuid>,
    Json(req): Json<TogglePlugin>,
) -> ApiResult<Json<PluginInfo>> {
    let done = sqlx::query("update plugin_installs set enabled = $3 where user_id = $1 and plugin_id = $2")
        .bind(auth.user)
        .bind(id)
        .bind(req.enabled)
        .execute(&app.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(not_installed());
    }
    announce(&app, auth.user).await;
    load_one(&app, auth.user, id).await.map(Json)
}

async fn uninstall(State(app): State<App>, auth: Auth, Path(id): Path<Uuid>) -> ApiResult<StatusCode> {
    uninstall_for(&app, auth.user, id).await?;
    announce(&app, auth.user).await;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn uninstall_for(app: &App, user: UserId, plugin: Uuid) -> ApiResult<()> {
    let mut tx = app.db.begin().await?;
    let done = sqlx::query("delete from plugin_installs where user_id = $1 and plugin_id = $2")
        .bind(user)
        .bind(plugin)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(not_installed());
    }
    sqlx::query("update plugins set installs = greatest(installs - 1, 0) where id = $1")
        .bind(plugin)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}
