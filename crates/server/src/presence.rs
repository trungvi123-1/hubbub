//! Who is online.
//!
//! Every server keeps extending `online_until` for the people connected to it. Someone is online as long as that
//! time has not passed, whichever server they are on.

use std::time::Duration;

use chrono::Utc;
use hubbub_protocol::{Millis, UserId, event::ServerFrame};

use crate::state::{App, millis};

pub const HEARTBEAT: Duration = Duration::from_secs(30);
/// Reloading the page or a short network hiccup does not count as leaving.
const GRACE: Duration = Duration::from_secs(4);

pub async fn online(app: &App, user: UserId) {
    let was_offline: Result<Option<bool>, _> = sqlx::query_scalar(
        "update users u set online_until = now() + interval '75 seconds'
         from (select id, coalesce(online_until < now(), true) as offline from users where id = $1 for update) old
         where u.id = old.id returning old.offline",
    )
    .bind(user)
    .fetch_optional(&app.db)
    .await;
    if matches!(was_offline, Ok(Some(true))) {
        announce(app, user, true, None).await;
    }
}

pub fn offline_soon(app: App, user: UserId) {
    tokio::spawn(async move {
        tokio::time::sleep(GRACE).await;
        if app.hub.is_connected(user) {
            return;
        }
        let now = Utc::now();
        let updated = sqlx::query("update users set last_seen_at = $2, online_until = $2 where id = $1")
            .bind(user)
            .bind(now)
            .execute(&app.db)
            .await;
        if updated.is_ok() {
            announce(&app, user, false, Some(millis(now))).await;
        }
    });
}

/// Tells the people who have a direct chat with this person.
async fn announce(app: &App, user_id: UserId, online: bool, last_seen: Option<Millis>) {
    let friends: Result<Vec<UserId>, _> = sqlx::query_scalar(
        "select other.user_id from chat_members me
         join chats c on c.id = me.chat_id and c.kind = 'direct'
         join chat_members other on other.chat_id = c.id and other.user_id <> me.user_id
         where me.user_id = $1",
    )
    .bind(user_id)
    .fetch_all(&app.db)
    .await;
    if let Ok(friends) = friends {
        app.tell_people(friends, ServerFrame::Presence { user_id, online, last_seen }).await;
    }
}

pub async fn heartbeat(app: &App) -> sqlx::Result<()> {
    let users = app.hub.connected_users();
    if !users.is_empty() {
        sqlx::query("update users set online_until = now() + interval '75 seconds' where id = any($1)")
            .bind(users)
            .execute(&app.db)
            .await?;
    }
    Ok(())
}
