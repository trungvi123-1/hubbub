//! The outbox: messages show up at once and are sent one by one. They survive a lost network and a closed page.

use hubbub_protocol::{
    ChatId, MessageId, Millis, Uuid,
    chat::{Message, ReplyPreview, SendMessage},
    file::FileInfo,
};
use leptos::{prelude::*, task::spawn_local};
use serde::{Deserialize, Serialize};

use super::{App, Room};
use crate::{api, dom};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Outgoing {
    pub client_id: Uuid,
    pub body: String,
    pub reply_to: Option<ReplyPreview>,
    pub thread_root: Option<MessageId>,
    pub files: Vec<FileInfo>,
    pub at: Millis,
    pub failed: Option<String>,
}

fn key(chat: ChatId) -> String {
    format!("outbox.{chat}")
}

/// Messages that were not sent last time.
pub(super) fn recall(chat: ChatId) -> Vec<Outgoing> {
    dom::recall(&key(chat)).and_then(|saved| serde_json::from_str(&saved).ok()).unwrap_or_default()
}

impl Room {
    /// Saves the outbox on the device whenever it changes.
    pub(super) fn keep_outbox(self) {
        Effect::new(move |_| {
            self.outbox.with(|list| match serde_json::to_string(list) {
                Ok(saved) if !list.is_empty() => dom::remember(&key(self.id), &saved),
                _ => dom::forget(&key(self.id)),
            });
        });
    }

    pub fn send(
        self,
        app: App,
        body: String,
        reply_to: Option<ReplyPreview>,
        thread_root: Option<MessageId>,
        files: Vec<FileInfo>,
    ) {
        self.outbox.update(|o| {
            o.push(Outgoing {
                client_id: Uuid::new_v4(),
                body,
                reply_to,
                thread_root,
                files,
                at: dom::now(),
                failed: None,
            });
        });
        if thread_root.is_none() {
            self.show_latest();
        }
        self.pump(app);
    }

    pub fn retry(self, app: App, client_id: Uuid) {
        self.outbox.update(|o| {
            if let Some(message) = o.iter_mut().find(|m| m.client_id == client_id) {
                message.failed = None;
            }
        });
        self.pump(app);
    }

    pub fn give_up(self, client_id: Uuid) {
        self.outbox.update(|o| o.retain(|m| m.client_id != client_id));
    }

    /// Sends one message at a time, so their order never changes.
    pub(super) fn pump(self, app: App) {
        if self.sending.get_value() {
            return;
        }
        self.sending.set_value(true);
        spawn_local(async move {
            let mut attempts = 0;
            while let Some(next) = self.outbox.with_untracked(|o| o.iter().find(|m| m.failed.is_none()).cloned()) {
                let request = SendMessage {
                    client_id: next.client_id,
                    body: next.body,
                    reply_to: next.reply_to.map(|r| r.id),
                    thread_root: next.thread_root,
                    files: next.files.iter().map(|f| f.id).collect(),
                };
                match api::post::<Message>(&format!("/chats/{}/messages", self.id), &request).await {
                    Ok(message) => {
                        attempts = 0;
                        self.sent(app, message);
                    }
                    // Without a network, keep trying. The server recognizes a repeated message by its `client_id`, so it
                    // never turns into two.
                    Err(error) if error.code == api::OFFLINE => {
                        attempts = (attempts + 1).min(5);
                        dom::sleep(800 * attempts).await;
                    }
                    Err(error) => {
                        attempts = 0;
                        self.outbox.update(|o| {
                            if let Some(message) = o.iter_mut().find(|m| m.client_id == request.client_id) {
                                message.failed = Some(error.message);
                            }
                        });
                    }
                }
            }
            self.sending.set_value(false);
        });
    }
}
