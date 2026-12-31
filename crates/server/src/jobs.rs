//! Work that runs in the background at regular intervals.

use std::time::Duration;

use crate::{bots, calls, files, later, presence, push, state::App};

pub fn spawn(app: &App) {
    let beat = app.clone();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(presence::HEARTBEAT);
        loop {
            timer.tick().await;
            if let Err(error) = presence::heartbeat(&beat).await {
                tracing::warn!(%error, "cannot extend online status");
            }
            if let Err(error) = push::catch_up(&beat).await {
                tracing::warn!(?error, "cannot send late notifications");
            }
            // Usually there is nothing left. But a server may have stopped at the wrong moment.
            bots::work::wake(&beat);
        }
    });

    let later = app.clone();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(1));
        loop {
            timer.tick().await;
            if let Err(error) = later::send_due(&later).await {
                tracing::warn!(?error, "cannot send scheduled messages");
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            if let Err(error) = bots::alarms::ring(&later).await {
                tracing::warn!(?error, "bots cannot speak at their fixed times");
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        }
    });

    let calls = app.clone();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(10));
        loop {
            timer.tick().await;
            if let Err(error) = calls::sweep(&calls).await {
                tracing::warn!(?error, "cannot tidy up calls");
            }
        }
    });

    let app = app.clone();
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(600));
        loop {
            timer.tick().await;
            sweep(&app).await;
        }
    });
}

async fn sweep(app: &App) {
    app.limiter.sweep();
    for (what, sql) in [
        ("expired sessions", "delete from sessions where expires_at < now()"),
        ("old parcels", "delete from bus_parcels where created_at < now() - interval '10 minutes'"),
        ("old events", "delete from chat_events where created_at < now() - interval '30 days'"),
        ("old activity", "delete from activity where created_at < now() - interval '90 days'"),
        ("old calls", "delete from calls where ended_at < now() - interval '1 day'"),
        ("news no program fetched", "delete from bot_updates where created_at < now() - interval '1 day'"),
        ("what bots have used", "delete from bot_usage where day < current_date - 90"),
    ] {
        match sqlx::query(sql).execute(&app.db).await {
            Ok(done) if done.rows_affected() > 0 => {
                tracing::info!(what, rows = done.rows_affected(), "cleaned up")
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(what, %error, "cleaning up failed"),
        }
    }
    match files::sweep(app).await {
        Ok(0) => {}
        Ok(count) => tracing::info!(count, "deleted files nobody uses"),
        Err(error) => tracing::warn!(?error, "cannot clean up stored files"),
    }
}
