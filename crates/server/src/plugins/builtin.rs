//! Puts the built-in plugins (the `plugins/` folder) into the shop whenever the server starts.

use anyhow::{Context, Result, anyhow};
use hubbub_protocol::{Uuid, plugin::Manifest};
use rust_embed::Embed;
use sqlx::types::Json;

use crate::state::App;

#[derive(Embed)]
#[folder = "../../plugins"]
struct Builtin;

pub async fn seed(app: &App) -> Result<()> {
    let mut tx = app.db.begin().await?;
    // When several servers start together, only one of them may write.
    sqlx::query("select pg_advisory_xact_lock(7210631)").execute(&mut *tx).await?;

    for file in Builtin::iter() {
        let Some(slug) = file.strip_suffix(".rhai") else { continue };
        let content = Builtin::get(&file).context("a plugin file disappeared")?.data;
        let source = std::str::from_utf8(&content)?;
        let manifest = Manifest::parse(source).map_err(|e| anyhow!("plugin {file}: {e}"))?;

        let plugin: Uuid = sqlx::query_scalar(
            "insert into plugins (id, builtin, public, latest_version) values ($1, $2, true, 0)
             on conflict (builtin) do update set public = true returning id",
        )
        .bind(Uuid::now_v7())
        .bind(slug)
        .fetch_one(&mut *tx)
        .await?;
        let current: Option<(Vec<u8>, Json<Manifest>)> = sqlx::query_as(
            "select v.code, v.manifest from plugins p
             join plugin_versions v on v.plugin_id = p.id and v.version = p.latest_version where p.id = $1",
        )
        .bind(plugin)
        .fetch_optional(&mut *tx)
        .await?;
        if current.as_ref().is_some_and(|(code, _)| code == source.as_bytes()) {
            continue;
        }

        let version: i32 = sqlx::query_scalar(
            "update plugins set latest_version = latest_version + 1, updated_at = now() where id = $1
             returning latest_version",
        )
        .bind(plugin)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "insert into plugin_versions (plugin_id, version, runtime, manifest, code, search_text)
             values ($1, $2, 'script', $3, $4, $5)",
        )
        .bind(plugin)
        .bind(version)
        .bind(Json(&manifest))
        .bind(source.as_bytes())
        .bind(super::search_text(&manifest))
        .execute(&mut *tx)
        .await?;
        // Built-in plugins come with the server itself, so they update on their own unless they want more permissions.
        if current.is_some_and(|(_, Json(old))| old.permissions == manifest.permissions) {
            sqlx::query("update plugin_installs set version = $2 where plugin_id = $1")
                .bind(plugin)
                .bind(version)
                .execute(&mut *tx)
                .await?;
        }
        tracing::info!(plugin = %manifest.name, version, "updated a built-in plugin");
    }
    tx.commit().await?;
    Ok(())
}
