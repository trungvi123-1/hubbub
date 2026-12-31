//! The WebSocket connection of one device.

use std::time::Duration;

use axum::{
    extract::{
        State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    response::Response,
};
use chrono::Utc;
use futures_util::SinkExt;
use hubbub_protocol::{
    event::{ClientFrame, ServerFrame},
    limits,
};
use tokio::time::{Instant, interval_at};

use crate::{
    auth::Auth,
    bus::Note,
    calls,
    chats::Access,
    hub::{Connection, Outgoing},
    limiter, presence,
    state::{App, millis},
    users, web,
};

const PING_EVERY: Duration = Duration::from_secs(25);
/// A device that stays silent for this long has lost its network.
const SILENT_FOR: Duration = Duration::from_secs(70);

pub async fn upgrade(State(app): State<App>, auth: Auth, upgrade: WebSocketUpgrade) -> Response {
    upgrade
        // The buffers stay there for as long as the connection does. With thousands of devices that adds up.
        .read_buffer_size(4 * 1024)
        .write_buffer_size(4 * 1024)
        .max_message_size(16 * 1024)
        .max_frame_size(16 * 1024)
        .on_upgrade(move |socket| serve(app, auth, socket))
}

async fn serve(app: App, auth: Auth, mut socket: WebSocket) {
    let (mut connection, first) = app.hub.connect(auth.user, auth.session);
    if first {
        presence::online(&app, auth.user).await;
    }

    let ready = ServerFrame::Ready { user_id: auth.user, server_time: millis(Utc::now()), app: web::version() };
    if send(&mut socket, &ready).await {
        let mut ping = interval_at(Instant::now() + PING_EVERY, PING_EVERY);
        let mut heard = Instant::now();
        loop {
            tokio::select! {
                outgoing = connection.next() => {
                    if !pass_on(&mut connection, &mut socket, outgoing).await { break }
                }
                incoming = socket.recv() => {
                    let Some(Ok(message)) = incoming else { break };
                    heard = Instant::now();
                    match message {
                        Message::Text(text) => {
                            if let Ok(frame) = serde_json::from_str(&text)
                                && !handle(&app, auth, &mut socket, frame).await
                            {
                                break;
                            }
                        }
                        Message::Close(_) => break,
                        Message::Binary(_) | Message::Ping(_) | Message::Pong(_) => {}
                    }
                },
                _ = ping.tick() => {
                    if heard.elapsed() > SILENT_FOR || socket.send(Message::Ping(Default::default())).await.is_err() {
                        break;
                    }
                }
            }
        }
    }

    if connection.disconnect() {
        presence::offline_soon(app, auth.user);
    }
}

/// Sends a frame, together with everything else that has piled up meanwhile. Returns `false` when it is over.
async fn pass_on(connection: &mut Connection, socket: &mut WebSocket, first: Outgoing) -> bool {
    let mut next = Some(first);
    let mut sent = 0;
    while let Some(outgoing) = next {
        let Outgoing::Frame(text) = outgoing else {
            let _ = socket.send(Message::Close(None)).await;
            return false;
        };
        if socket.feed(Message::Text(text)).await.is_err() {
            return false;
        }
        sent += 1;
        // Not for ever: the device wants to be heard as well.
        next = if sent < 64 { connection.more() } else { None };
    }
    socket.flush().await.is_ok()
}

async fn send(socket: &mut WebSocket, frame: &ServerFrame) -> bool {
    let text = serde_json::to_string(frame).expect("frames always turn into JSON");
    socket.send(Message::Text(text.into())).await.is_ok()
}

/// Returns `false` when the connection is broken.
async fn handle(app: &App, auth: Auth, socket: &mut WebSocket, frame: ClientFrame) -> bool {
    match frame {
        ClientFrame::Ping => return send(socket, &ServerFrame::Pong).await,
        ClientFrame::InCall { seat } => {
            if let Err(error) = calls::beat(app, auth.user, seat).await {
                tracing::warn!(%error, "cannot keep a seat in a call");
            }
        }
        ClientFrame::Typing { chat_id, thread_root } => {
            if app.limiter.check(limiter::TYPING, auth.user).is_err() {
                return true;
            }
            let Ok(access) = Access::load(&app.db, chat_id, auth.user).await else { return true };
            if access.member_count > limits::CROWD || !access.can_post() && thread_root.is_none() {
                return true;
            }
            if let Ok(user) = users::load_user(app, auth.user).await {
                let frame = ServerFrame::Typing { chat_id, thread_root, user: (&user).into() };
                app.tell(Note::Members { chat: chat_id, except: Some(auth.user), frame }).await;
            }
        }
    }
    true
}
