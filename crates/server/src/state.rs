use std::{ops::Deref, sync::Arc};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use hubbub_protocol::{Millis, UserId};
use sqlx::postgres::{PgPool, PgPoolOptions};
use tokio::sync::broadcast;

use crate::{
    ai::Runs, config::Config, hub::Hub, limiter::Limiter, outbound::Outbound, plugins::host::PluginHost,
    push::Signer, relay::Relay, storage::Storage, vault::Vault,
};

/// Everything the server's parts share. Cloning is cheap: it is one pointer.
#[derive(Clone)]
pub struct App(Arc<Inner>);

pub struct Inner {
    pub config: Config,
    pub db: PgPool,
    pub hub: Hub,
    pub relay: Relay,
    pub vault: Vault,
    pub limiter: Limiter,
    pub storage: Storage,
    pub outbound: Outbound,
    pub ai: Runs,
    pub plugins: PluginHost,
    pub push: Signer,
    /// Bots whose programs have something to fetch.
    pub bot_news: broadcast::Sender<UserId>,
}

impl Deref for App {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl App {
    pub async fn new(config: Config) -> Result<Self> {
        let db = PgPoolOptions::new()
            .max_connections(32)
            .connect(&config.database_url)
            .await
            .context("cannot connect to PostgreSQL, check DATABASE_URL")?;
        sqlx::migrate!().run(&db).await.context("cannot update the database schema")?;

        let vault = Vault::open(config.master_key, &config.data_dir)?;
        Ok(Self(Arc::new(Inner {
            hub: Hub::default(),
            relay: Relay::default(),
            push: Signer::new(&vault)?,
            vault,
            limiter: Limiter::new(config.unlimited),
            storage: Storage::open(&config)?,
            outbound: Outbound::new(config.allow_private_network)?,
            ai: Runs::default(),
            plugins: PluginHost::new()?,
            bot_news: broadcast::Sender::new(256),
            db,
            config,
        })))
    }
}

pub fn millis(time: DateTime<Utc>) -> Millis {
    time.timestamp_millis()
}
