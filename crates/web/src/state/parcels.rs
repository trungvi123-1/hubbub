//! Messages whose files are still on their way up. They show up at once and are sent when everything has arrived, so
//! nobody has to wait next to a large file.

use hubbub_protocol::{MessageId, Millis, Uuid, chat::ReplyPreview};
use leptos::{prelude::*, task::spawn_local};

use super::{App, Room};
use crate::{dom, upload::Upload};

#[derive(Clone)]
pub struct Parcel {
    pub id: Uuid,
    pub body: String,
    pub reply_to: Option<ReplyPreview>,
    pub thread_root: Option<MessageId>,
    pub uploads: Vec<Upload>,
    pub at: Millis,
}

impl Parcel {
    /// Why it cannot be sent.
    pub fn error(&self) -> Option<String> {
        self.uploads.iter().find_map(Upload::error)
    }
}

impl Room {
    pub fn send_parcel(
        self,
        app: App,
        body: String,
        reply_to: Option<ReplyPreview>,
        thread_root: Option<MessageId>,
        uploads: Vec<Upload>,
    ) {
        let parcel = Parcel { id: Uuid::new_v4(), body, reply_to, thread_root, uploads, at: dom::now() };
        self.parcels.update(|p| p.push(parcel.clone()));
        if thread_root.is_none() {
            self.show_latest();
        }
        self.see_off(app, parcel);
    }

    fn see_off(self, app: App, parcel: Parcel) {
        spawn_local(async move {
            let mut files = Vec::new();
            for upload in &parcel.uploads {
                // When one fails, its row offers to try again.
                let Ok(file) = upload.settle().await else { return };
                files.push(file);
            }
            if self.take_parcel(parcel.id).is_some() {
                parcel.uploads.iter().for_each(Upload::close);
                self.send(app, parcel.body, parcel.reply_to, parcel.thread_root, files);
            }
        });
    }

    pub fn retry_parcel(self, app: App, parcel: Parcel) {
        parcel.uploads.iter().filter(|u| u.error().is_some()).for_each(Upload::run);
        self.see_off(app, parcel);
    }

    pub fn drop_parcel(self, id: Uuid) {
        if let Some(parcel) = self.take_parcel(id) {
            parcel.uploads.iter().for_each(Upload::cancel);
        }
    }

    fn take_parcel(self, id: Uuid) -> Option<Parcel> {
        self.parcels.try_update(|all| {
            let at = all.iter().position(|p| p.id == id)?;
            Some(all.remove(at))
        })?
    }
}
