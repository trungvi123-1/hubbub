//! The devices connected to this server by WebSocket.

use std::{
    collections::HashMap,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use axum::extract::ws::Utf8Bytes;
use hubbub_protocol::{SessionId, UserId, event::ServerFrame};
use tokio::sync::mpsc;

/// How many frames may wait for one device. A device slower than that is cut off; it reconnects and catches up
/// instead of making the server's memory grow.
const QUEUE: usize = 512;

pub enum Outgoing {
    Frame(Utf8Bytes),
    Close,
}

struct Device {
    id: u64,
    session: SessionId,
    queue: mpsc::Sender<Outgoing>,
    /// The queue was full at some point, so frames were dropped.
    lagged: Arc<AtomicBool>,
}

#[derive(Default)]
struct Inner {
    users: RwLock<HashMap<UserId, Vec<Device>>>,
    next_id: AtomicU64,
}

#[derive(Clone, Default)]
pub struct Hub(Arc<Inner>);

/// The device stays listed as long as this is held; dropping it removes the device.
pub struct Connection {
    hub: Hub,
    user: UserId,
    id: u64,
    queue: mpsc::Receiver<Outgoing>,
    lagged: Arc<AtomicBool>,
}

impl Hub {
    /// Also tells whether this is the person's first device on this server.
    pub fn connect(&self, user: UserId, session: SessionId) -> (Connection, bool) {
        let (tx, rx) = mpsc::channel(QUEUE);
        let lagged = Arc::new(AtomicBool::new(false));
        let id = self.0.next_id.fetch_add(1, Ordering::Relaxed);
        let mut users = self.0.users.write().unwrap();
        let devices = users.entry(user).or_default();
        let first = devices.is_empty();
        devices.push(Device { id, session, queue: tx, lagged: lagged.clone() });
        (Connection { hub: self.clone(), user, id, queue: rx, lagged }, first)
    }

    pub fn is_connected(&self, user: UserId) -> bool {
        self.0.users.read().unwrap().contains_key(&user)
    }

    /// How many people are connected here.
    pub fn size(&self) -> usize {
        self.0.users.read().unwrap().len()
    }

    pub fn connected_users(&self) -> Vec<UserId> {
        self.0.users.read().unwrap().keys().copied().collect()
    }

    pub fn send(&self, to: impl IntoIterator<Item = UserId>, frame: &ServerFrame) {
        let users = self.0.users.read().unwrap();
        // Turn it into JSON only once, and only when someone here will get it.
        let mut text: Option<Utf8Bytes> = None;
        for user in to {
            let Some(devices) = users.get(&user) else { continue };
            let text = text.get_or_insert_with(|| encode(frame));
            for device in devices {
                device.push(Outgoing::Frame(text.clone()));
            }
        }
    }

    pub fn send_to_everyone(&self, frame: impl Fn(UserId) -> ServerFrame) {
        for (user, devices) in self.0.users.read().unwrap().iter() {
            let text = encode(&frame(*user));
            for device in devices {
                device.push(Outgoing::Frame(text.clone()));
            }
        }
    }

    /// Cuts every connection of a session that was just signed out.
    pub fn kick(&self, session: SessionId) {
        let text = encode(&ServerFrame::SignedOut);
        for device in self.0.users.read().unwrap().values().flatten().filter(|d| d.session == session) {
            device.push(Outgoing::Frame(text.clone()));
            device.push(Outgoing::Close);
        }
    }
}

impl Device {
    fn push(&self, outgoing: Outgoing) {
        if self.queue.try_send(outgoing).is_err() {
            self.lagged.store(true, Ordering::Relaxed);
        }
    }
}

fn encode(frame: &ServerFrame) -> Utf8Bytes {
    serde_json::to_string(frame).expect("frames always turn into JSON").into()
}

impl Connection {
    /// The next frame to send, or `Close` when the device missed some: cut it off so it reconnects and catches up.
    pub async fn next(&mut self) -> Outgoing {
        match self.queue.recv().await {
            Some(outgoing) if !self.lagged.load(Ordering::Relaxed) => outgoing,
            _ => Outgoing::Close,
        }
    }

    /// What is waiting already.
    pub fn more(&mut self) -> Option<Outgoing> {
        self.queue.try_recv().ok()
    }

    /// Removes the device; returns `true` when this person has no other device here.
    pub fn disconnect(self) -> bool {
        let (hub, user) = (self.hub.clone(), self.user);
        drop(self);
        !hub.is_connected(user)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let mut users = self.hub.0.users.write().unwrap();
        if let Some(devices) = users.get_mut(&self.user) {
            devices.retain(|d| d.id != self.id);
            if devices.is_empty() {
                users.remove(&self.user);
            }
        }
    }
}
