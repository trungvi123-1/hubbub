//! Personal AI: connecting a key, picking a model, giving instructions, seeing usage.

pub mod claude;
pub mod compat;
pub mod prompts;
pub mod provider;
pub mod runs;

use axum::{
    Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get, patch, post},
};
use chrono::{DateTime, Utc};
use hubbub_protocol::{
    UserId, Uuid,
    ai::{AiConnection, AiModel, AiPrefs, AiProvider, AiUsage, ProbeAi, SaveAiConnection, UpdateAiConnection},
    limits,
};
use sqlx::FromRow;

use crate::{
    auth::Auth,
    error::{ApiError, ApiResult, Json},
    limiter,
    state::{App, millis},
};
use provider::{AiError, Provider, Usage};
pub use runs::Runs;

const MAX_CONNECTIONS: i64 = 10;

pub fn routes() -> Router<App> {
    Router::new()
        .route("/ai/probe", post(probe))
        .route("/ai/connections", get(list).post(save))
        .route("/ai/connections/{id}", patch(update).delete(remove))
        .route("/ai/connections/{id}/models", get(models))
        .route("/ai/prefs", get(prefs).put(save_prefs))
        .route("/ai/usage", get(usage))
        .route("/ai/runs", post(runs::start))
        .route("/ai/runs/{id}", delete(runs::cancel))
}

impl From<AiError> for ApiError {
    fn from(error: AiError) -> Self {
        Self::new(StatusCode::BAD_GATEWAY, "ai_failed", error.explain())
    }
}

#[derive(FromRow)]
struct ConnectionRow {
    id: Uuid,
    provider: String,
    label: String,
    base_url: Option<String>,
    key_hint: String,
    model: String,
    is_default: bool,
    created_at: DateTime<Utc>,
    last_used_at: Option<DateTime<Utc>>,
}

impl ConnectionRow {
    fn into_connection(self) -> ApiResult<AiConnection> {
        Ok(AiConnection {
            id: self.id,
            provider: parse_provider(&self.provider)?,
            label: self.label,
            base_url: self.base_url,
            key_hint: self.key_hint,
            model: self.model,
            is_default: self.is_default,
            created_at: millis(self.created_at),
            last_used_at: self.last_used_at.map(millis),
        })
    }
}

fn parse_provider(text: &str) -> ApiResult<AiProvider> {
    AiProvider::parse(text).ok_or_else(|| anyhow::anyhow!("unknown AI provider: {text}").into())
}

/// What a sealed key is tied to, so it cannot be opened from another row or for another person.
fn seal_context(user: UserId, connection: Uuid) -> String {
    format!("ai-key:{user}:{connection}")
}

// ---- Using someone's AI ----

/// An unlocked AI, ready to answer.
pub struct MyAi {
    pub connection: Uuid,
    pub model: String,
    pub provider: Provider,
}

/// Unlocks this person's default AI, or the one connection in `only`.
pub async fn unlock(app: &App, user: UserId, only: Option<Uuid>) -> ApiResult<MyAi> {
    #[derive(FromRow)]
    struct Sealed {
        id: Uuid,
        provider: String,
        base_url: Option<String>,
        key_sealed: Vec<u8>,
        model: String,
    }

    let row: Option<Sealed> = sqlx::query_as(
        "select id, provider, base_url, key_sealed, model from ai_connections
         where user_id = $1 and case when $2::uuid is null then is_default else id = $2 end",
    )
    .bind(user)
    .bind(only)
    .fetch_optional(&app.db)
    .await?;
    let row = row.ok_or_else(|| {
        let message = t!("You have not connected an AI. Add your API key in Settings › AI");
        ApiError::new(StatusCode::CONFLICT, "no_ai", message)
    })?;
    let key = app.vault.unseal(&row.key_sealed, &seal_context(user, row.id)).map_err(|error| {
        tracing::error!(%error, %user, "cannot open an AI key");
        let message = t!("The saved AI key can no longer be read. Enter it again in Settings › AI");
        ApiError::new(StatusCode::CONFLICT, "no_ai", message)
    })?;
    let provider = Provider::new(app, parse_provider(&row.provider)?, row.base_url.as_deref(), &key)?;
    Ok(MyAi { connection: row.id, model: row.model, provider })
}

pub async fn record_usage(app: &App, user: UserId, ai: &MyAi, usage: Usage) {
    let result = async {
        sqlx::query(
            "insert into ai_usage (user_id, model, runs, input_tokens, output_tokens) values ($1, $2, 1, $3, $4)
             on conflict (user_id, day, model) do update set runs = ai_usage.runs + 1,
                input_tokens = ai_usage.input_tokens + excluded.input_tokens,
                output_tokens = ai_usage.output_tokens + excluded.output_tokens",
        )
        .bind(user)
        .bind(&ai.model)
        .bind(usage.input)
        .bind(usage.output)
        .execute(&app.db)
        .await?;
        sqlx::query("update ai_connections set last_used_at = now() where id = $1")
            .bind(ai.connection)
            .execute(&app.db)
            .await
    };
    if let Err(error) = result.await {
        tracing::warn!(%error, "cannot record AI usage");
    }
}

// ---- Managing connections ----

fn clean_key(provider: AiProvider, key: &str) -> ApiResult<String> {
    let key = key.trim();
    if key.is_empty() && provider == AiProvider::Anthropic {
        return Err(ApiError::invalid(t!("Paste your API key first")));
    }
    if key.len() > 500 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ApiError::invalid(t!("The API key has characters that do not belong. Copy it again")));
    }
    Ok(key.to_owned())
}

/// The last few characters: enough to tell keys apart, not enough to use one.
fn hint(key: &str) -> String {
    if key.len() < 12 { "…".to_owned() } else { format!("…{}", &key[key.len() - 4..]) }
}

async fn probe(State(app): State<App>, auth: Auth, Json(req): Json<ProbeAi>) -> ApiResult<Json<Vec<AiModel>>> {
    app.limiter.check(limiter::AI, auth.user)?;
    let key = clean_key(req.provider, &req.api_key)?;
    let provider = Provider::new(&app, req.provider, req.base_url.as_deref(), &key)?;
    Ok(Json(provider.models().await?))
}

async fn list(State(app): State<App>, auth: Auth) -> ApiResult<Json<Vec<AiConnection>>> {
    let rows: Vec<ConnectionRow> = sqlx::query_as(
        "select id, provider, label, base_url, key_hint, model, is_default, created_at, last_used_at
         from ai_connections where user_id = $1 order by is_default desc, created_at",
    )
    .bind(auth.user)
    .fetch_all(&app.db)
    .await?;
    rows.into_iter().map(ConnectionRow::into_connection).collect::<ApiResult<_>>().map(Json)
}

async fn save(
    State(app): State<App>,
    auth: Auth,
    Json(req): Json<SaveAiConnection>,
) -> ApiResult<Json<Vec<AiConnection>>> {
    let key = clean_key(req.provider, &req.api_key)?;
    let label = clean_label(&req.label)?;
    let model = clean_model(&req.model)?;
    let base_url = match req.provider {
        AiProvider::Anthropic => None,
        AiProvider::OpenAiCompatible => {
            Some(app.outbound.check(req.base_url.as_deref().unwrap_or_default())?.to_string())
        }
    };

    let id = Uuid::now_v7();
    let mut tx = app.db.begin().await?;
    // Lock the person's row, so saving twice at the same moment cannot make two default AIs.
    sqlx::query("select id from users where id = $1 for update").bind(auth.user).execute(&mut *tx).await?;
    let count: i64 = sqlx::query_scalar("select count(*) from ai_connections where user_id = $1")
        .bind(auth.user)
        .fetch_one(&mut *tx)
        .await?;
    if count >= MAX_CONNECTIONS {
        return Err(ApiError::invalid(t!("You can connect {max} AIs at most", max = MAX_CONNECTIONS)));
    }
    sqlx::query("update ai_connections set is_default = false where user_id = $1")
        .bind(auth.user)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "insert into ai_connections (id, user_id, provider, label, base_url, key_sealed, key_hint, model, is_default)
         values ($1, $2, $3, $4, $5, $6, $7, $8, true)",
    )
    .bind(id)
    .bind(auth.user)
    .bind(req.provider.as_str())
    .bind(label)
    .bind(base_url)
    .bind(app.vault.seal(&key, &seal_context(auth.user, id))?)
    .bind(hint(&key))
    .bind(model)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    list(State(app), auth).await
}

fn clean_label(label: &str) -> ApiResult<String> {
    let label = label.trim();
    if label.is_empty() || label.chars().count() > 40 {
        return Err(ApiError::invalid(t!("The AI’s name needs 1 to 40 characters")));
    }
    Ok(label.to_owned())
}

fn clean_model(model: &str) -> ApiResult<String> {
    let model = model.trim();
    if model.is_empty() || model.len() > 200 || !model.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(ApiError::invalid(t!("Pick a model first")));
    }
    Ok(model.to_owned())
}

async fn update(
    State(app): State<App>,
    auth: Auth,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateAiConnection>,
) -> ApiResult<Json<Vec<AiConnection>>> {
    let label = req.label.as_deref().map(clean_label).transpose()?;
    let model = req.model.as_deref().map(clean_model).transpose()?;
    let mut tx = app.db.begin().await?;
    let found = sqlx::query(
        "update ai_connections set label = coalesce($3, label), model = coalesce($4, model)
         where id = $1 and user_id = $2",
    )
    .bind(id)
    .bind(auth.user)
    .bind(label)
    .bind(model)
    .execute(&mut *tx)
    .await?;
    if found.rows_affected() == 0 {
        return Err(ApiError::not_found(t!("This AI was not found")));
    }
    if req.make_default {
        for sql in [
            "update ai_connections set is_default = false where user_id = $2 and id <> $1 and is_default",
            "update ai_connections set is_default = true where user_id = $2 and id = $1",
        ] {
            sqlx::query(sql).bind(id).bind(auth.user).execute(&mut *tx).await?;
        }
    }
    tx.commit().await?;
    list(State(app), auth).await
}

async fn remove(State(app): State<App>, auth: Auth, Path(id): Path<Uuid>) -> ApiResult<Json<Vec<AiConnection>>> {
    let mut tx = app.db.begin().await?;
    let was_default: Option<bool> =
        sqlx::query_scalar("delete from ai_connections where id = $1 and user_id = $2 returning is_default")
            .bind(id)
            .bind(auth.user)
            .fetch_optional(&mut *tx)
            .await?;
    match was_default {
        None => return Err(ApiError::not_found(t!("This AI was not found"))),
        Some(true) => {
            sqlx::query(
                "update ai_connections set is_default = true
                 where id = (select id from ai_connections where user_id = $1 order by created_at desc limit 1)",
            )
            .bind(auth.user)
            .execute(&mut *tx)
            .await?;
        }
        Some(false) => {}
    }
    tx.commit().await?;
    list(State(app), auth).await
}

async fn models(State(app): State<App>, auth: Auth, Path(id): Path<Uuid>) -> ApiResult<Json<Vec<AiModel>>> {
    app.limiter.check(limiter::AI, auth.user)?;
    let ai = unlock(&app, auth.user, Some(id)).await?;
    Ok(Json(ai.provider.models().await?))
}

// ---- Instructions and usage ----

async fn prefs(State(app): State<App>, auth: Auth) -> ApiResult<Json<AiPrefs>> {
    let instructions = sqlx::query_scalar("select ai_instructions from users where id = $1")
        .bind(auth.user)
        .fetch_one(&app.db)
        .await?;
    Ok(Json(AiPrefs { instructions }))
}

async fn save_prefs(State(app): State<App>, auth: Auth, Json(req): Json<AiPrefs>) -> ApiResult<Json<AiPrefs>> {
    let instructions = req.instructions.trim().to_owned();
    if instructions.chars().count() > limits::AI_INSTRUCTIONS_MAX {
        return Err(ApiError::invalid(t!(
            "Instructions can have {max} characters at most",
            max = limits::AI_INSTRUCTIONS_MAX
        )));
    }
    sqlx::query("update users set ai_instructions = $2 where id = $1")
        .bind(auth.user)
        .bind(&instructions)
        .execute(&app.db)
        .await?;
    Ok(Json(AiPrefs { instructions }))
}

async fn usage(State(app): State<App>, auth: Auth) -> ApiResult<Json<Vec<AiUsage>>> {
    let rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "select model, sum(runs)::bigint, sum(input_tokens)::bigint, sum(output_tokens)::bigint from ai_usage
         where user_id = $1 and day > current_date - 30 group by model order by 2 desc",
    )
    .bind(auth.user)
    .fetch_all(&app.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|(model, runs, input_tokens, output_tokens)| AiUsage { model, runs, input_tokens, output_tokens })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_never_reveal_a_short_key() {
        assert_eq!(hint("sk-ant-api03-abcdefWXYZ"), "…WXYZ");
        assert_eq!(hint("ngan"), "…");
        assert_eq!(hint(""), "…");
    }

    #[test]
    fn keys_with_stray_characters_are_caught_early() {
        assert!(clean_key(AiProvider::Anthropic, "  ").is_err());
        assert!(clean_key(AiProvider::Anthropic, "sk-ant\nabc").is_err());
        assert_eq!(clean_key(AiProvider::Anthropic, " sk-ant-abc \n").unwrap(), "sk-ant-abc");
        assert!(clean_key(AiProvider::OpenAiCompatible, "").is_ok(), "Ollama needs no key");
    }
}
