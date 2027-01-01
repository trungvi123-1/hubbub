//! The Hubbub server.

/// `t!` and `tn!` turn texts into the reader's language, see [`hubbub_protocol::lang`].
#[macro_use(t, tn)]
extern crate hubbub_protocol;

mod activity;
mod ai;
mod auth;
mod bots;
mod bus;
mod calls;
mod chats;
pub mod config;
mod error;
mod files;
mod google;
mod hub;
mod jobs;
mod later;
mod limiter;
mod locale;
mod media;
mod messages;
mod outbound;
mod plugins;
mod presence;
mod push;
mod relay;
mod search;
mod secret;
mod spaces;
mod state;
mod storage;
mod users;
mod vault;
mod web;
mod widgets;
mod ws;

use std::{future::Future, net::SocketAddr};

use anyhow::{Context, Result};
use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
    middleware,
    routing::get,
    serve::ListenerExt,
};
use tokio::{net::TcpListener, sync::oneshot};
use tower_http::{catch_panic::CatchPanicLayer, trace::TraceLayer};

use crate::{config::Config, error::ApiError, state::App};

/// Runs the server until `shutdown` completes.
pub async fn serve(
    config: Config,
    listener: TcpListener,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<()> {
    locale::install();
    let app = App::new(config).await?;
    plugins::builtin::seed(&app).await.context("cannot load the built-in plugins")?;

    // Listen for events before letting anyone in, or the first messages would reach nobody.
    let (ready, listening) = oneshot::channel();
    tokio::spawn(bus::listen(app.clone(), ready));
    listening.await.context("the event channel did not start")?;
    jobs::spawn(&app);
    if let Some(google) = &app.config.google {
        let address = google::callback_url(&app);
        if google.returns.is_empty() || google.returns.contains(&address) {
            tracing::info!(redirect_uri = %address, "people can sign in with Google");
        } else {
            tracing::warn!(
                redirect_uri = %address,
                "Google does not know this address yet. Add it to the client under “Authorized redirect URIs”, \
                 otherwise nobody can sign in with Google"
            );
        }
    }

    tracing::info!(
        address = %listener.local_addr()?,
        open = %app.config.public_url,
        storage = %app.storage.describe,
        "Hubbub is ready"
    );
    // Small things have to leave at once: words that are typed, and above all the sound of a call.
    let listener = listener.tap_io(|connection| {
        if let Err(error) = connection.set_nodelay(true) {
            tracing::debug!(%error, "a connection waits before it sends");
        }
    });
    axum::serve(listener, router(app).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

fn router(app: App) -> Router {
    let api = Router::new()
        .merge(auth::routes())
        .merge(google::routes())
        .merge(users::routes())
        .merge(chats::routes())
        .merge(spaces::routes())
        .merge(calls::routes())
        .merge(relay::routes())
        .merge(messages::routes())
        .merge(activity::routes())
        .merge(files::routes())
        .merge(push::routes())
        .merge(search::routes())
        .merge(secret::routes())
        .merge(later::routes())
        .merge(ai::routes())
        .merge(plugins::routes())
        .merge(bots::routes())
        .merge(widgets::routes())
        .fallback(|| async { ApiError::not_found(t!("There is nothing at this address")) })
        .layer(DefaultBodyLimit::max(256 * 1024));

    Router::new()
        .nest("/api", api)
        .route("/ws", get(ws::upgrade))
        .route("/healthz", get(|| async { "ok" }))
        .route("/readyz", get(ready))
        .route("/frame", get(web::frame))
        .fallback(web::serve)
        .layer(middleware::from_fn_with_state(app.clone(), auth::same_origin_only))
        .layer(middleware::from_fn_with_state(app.clone(), web::security_headers))
        .layer(middleware::from_fn(locale::from_request))
        .layer(CatchPanicLayer::new())
        .layer(TraceLayer::new_for_http())
        .with_state(app)
}

/// Load balancers ask: can this server reach the database?
async fn ready(State(app): State<App>) -> StatusCode {
    match sqlx::query("select 1").execute(&app.db).await {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}
