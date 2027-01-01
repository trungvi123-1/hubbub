//! Carries the sound and pictures of a call for devices that cannot reach each other directly, for example because one of
//! them is in a network that lets nothing through but web pages.
//!
//! Everything comes in encrypted between the devices. The server sees who talks to whom and how much, and passes on what
//! it cannot open.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    extract::{
        Path, State, WebSocketUpgrade,
        ws::{Message, Utf8Bytes, WebSocket},
    },
    response::Response,
    routing::get,
};
use bytes::{BufMut, Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt, stream::SplitSink};
use hubbub_protocol::{
    UserId,
    call::{CallId, RelayAsk, RelayNews, SEATS_MAX, SeatId, is_sound},
};
use tokio::{
    sync::mpsc,
    time::{Instant, interval_at},
};

use crate::{
    auth::Auth,
    calls,
    error::{ApiError, ApiResult},
    state::App,
};

/// How much may wait for a device that is slow. What is older than about a second is worth nothing in a call, so whatever
/// does not fit any more is dropped. The devices notice that and send less.
const SOUNDS: usize = 64;
/// Pictures come in pieces of 2 kB.
const PICTURES: usize = 128;
const WORDS: usize = 256;
/// The largest packet, and the longest thing two devices tell each other.
const PACKET_MAX: usize = 64 * 1024;
const WORD_MAX: usize = 4 * 1024;
/// What one device may send, in bytes per second, and how much of that at once.
const PACE: f64 = 750_000.0;
const BURST: f64 = 3_000_000.0;
/// How often to look whether the device still has its seat. It also keeps the connection open.
const LOOK_EVERY: Duration = Duration::from_secs(15);
/// A device that takes nothing for so long is gone.
const PATIENCE: Duration = Duration::from_secs(20);

pub fn routes() -> Router<App> {
    Router::new().route("/calls/{id}/relay/{seat}", get(upgrade))
}

/// The devices whose calls go through this server.
#[derive(Clone, Default)]
pub struct Relay(Arc<Inner>);

#[derive(Default)]
struct Inner {
    calls: Mutex<HashMap<CallId, Vec<Place>>>,
    next: AtomicU64,
}

struct Place {
    /// A device that comes back takes its old place. This tells the two apart.
    number: u64,
    seat: SeatId,
    words: mpsc::Sender<Utf8Bytes>,
    sounds: mpsc::Sender<Bytes>,
    pictures: mpsc::Sender<Bytes>,
}

/// What waits for one device.
struct Inbox {
    words: mpsc::Receiver<Utf8Bytes>,
    sounds: mpsc::Receiver<Bytes>,
    pictures: mpsc::Receiver<Bytes>,
}

impl Relay {
    fn enter(&self, call: CallId, seat: SeatId) -> (u64, Inbox) {
        let number = self.0.next.fetch_add(1, Ordering::Relaxed);
        let (words, heard) = mpsc::channel(WORDS);
        let (sounds, sound) = mpsc::channel(SOUNDS);
        let (pictures, picture) = mpsc::channel(PICTURES);
        let mut calls = self.0.calls.lock().unwrap();
        let places = calls.entry(call).or_default();
        places.retain(|p| p.seat != seat);
        places.push(Place { number, seat, words, sounds, pictures });
        announce(places);
        (number, Inbox { words: heard, sounds: sound, pictures: picture })
    }

    fn leave(&self, call: CallId, number: u64) {
        self.clear(call, |place| place.number == number);
    }

    /// It has left the call. Without its place, nothing more comes in for the device, and that ends the connection.
    pub fn put_out(&self, call: CallId, seat: SeatId) {
        self.clear(call, |place| place.seat == seat);
    }

    fn clear(&self, call: CallId, goes: impl Fn(&Place) -> bool) {
        let mut calls = self.0.calls.lock().unwrap();
        let Some(places) = calls.get_mut(&call) else { return };
        let before = places.len();
        places.retain(|place| !goes(place));
        if places.is_empty() {
            calls.remove(&call);
        } else if places.len() < before {
            announce(places);
        }
    }

    /// One device tells another one something.
    fn say(&self, call: CallId, from: SeatId, to: SeatId, text: String) {
        let calls = self.0.calls.lock().unwrap();
        if let Some(place) = calls.get(&call).into_iter().flatten().find(|p| p.seat == to) {
            let _ = place.words.try_send(news(&RelayNews::Said { from, text }));
        }
    }

    /// The same packet for everybody who needs it, with the seat it comes from in front.
    fn pass_on(&self, call: CallId, from: SeatId, to: &[SeatId], packet: &Bytes) {
        let Some(kind) = packet.first() else { return };
        let mut whole = BytesMut::with_capacity(16 + packet.len());
        whole.put_slice(from.as_bytes());
        whole.put_slice(packet);
        let whole = whole.freeze();
        let calls = self.0.calls.lock().unwrap();
        for place in calls.get(&call).into_iter().flatten().filter(|p| to.contains(&p.seat)) {
            let lane = if is_sound(*kind) { &place.sounds } else { &place.pictures };
            let _ = lane.try_send(whole.clone());
        }
    }
}

/// Everybody hears who else can be reached this way.
fn announce(places: &[Place]) {
    for place in places {
        let seats = places.iter().map(|p| p.seat).filter(|seat| *seat != place.seat).collect();
        let _ = place.words.try_send(news(&RelayNews::Here { seats }));
    }
}

fn news(news: &RelayNews) -> Utf8Bytes {
    serde_json::to_string(news).expect("news always turn into JSON").into()
}

async fn upgrade(
    State(app): State<App>,
    auth: Auth,
    Path((call, seat)): Path<(CallId, SeatId)>,
    upgrade: WebSocketUpgrade,
) -> ApiResult<Response> {
    if !app.config.calls.through_server {
        return Err(ApiError::not_found(t!("There is nothing at this address")));
    }
    if !calls::is_seated(&app, call, seat, auth.user).await? {
        return Err(ApiError::not_found(t!("This call is over")));
    }
    Ok(upgrade
        .max_message_size(PACKET_MAX)
        .max_frame_size(PACKET_MAX)
        .on_upgrade(move |socket| serve(app, call, seat, auth.user, socket)))
}

async fn serve(app: App, call: CallId, seat: SeatId, user: UserId, socket: WebSocket) {
    let (number, mut inbox) = app.relay.enter(call, seat);
    let (mut out, mut incoming) = socket.split();
    let mut look = interval_at(Instant::now() + LOOK_EVERY, LOOK_EVERY);
    let mut receivers: Vec<SeatId> = Vec::new();
    let (mut budget, mut at) = (BURST, Instant::now());

    let reads = async {
        while let Some(Ok(message)) = incoming.next().await {
            let size = match &message {
                Message::Binary(packet) => packet.len(),
                Message::Text(text) => text.len(),
                Message::Close(_) => break,
                _ => continue,
            };
            let now = Instant::now();
            budget = (budget + PACE * (now - at).as_secs_f64()).min(BURST);
            at = now;
            if budget < size as f64 {
                continue;
            }
            budget -= size as f64;
            match message {
                Message::Binary(packet) => app.relay.pass_on(call, seat, &receivers, &packet),
                Message::Text(text) if size <= 2 * WORD_MAX => match serde_json::from_str(&text) {
                    Ok(RelayAsk::To { seats }) if seats.len() <= SEATS_MAX => receivers = seats,
                    Ok(RelayAsk::Say { to, text }) if text.len() <= WORD_MAX => {
                        app.relay.say(call, seat, to, text);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    };
    let writes = async {
        loop {
            tokio::select! {
                sent = pass(&mut inbox, &mut out) => if !sent { break },
                _ = look.tick() => {
                    let seated = calls::is_seated(&app, call, seat, user).await.unwrap_or(true);
                    if !seated || !send(&mut out, Message::Ping(Bytes::new())).await {
                        break;
                    }
                }
            }
        }
    };
    tokio::select! {
        () = reads => {}
        () = writes => {}
    }
    app.relay.leave(call, number);
}

/// Sends the next thing that waits. Words go first, because everything else depends on them, and sound goes before
/// pictures: people forgive a picture that stands still, but not words with holes in them.
async fn pass(inbox: &mut Inbox, out: &mut SplitSink<WebSocket, Message>) -> bool {
    let next = tokio::select! {
        biased;
        text = inbox.words.recv() => text.map(Message::Text),
        packet = inbox.sounds.recv() => packet.map(Message::Binary),
        packet = inbox.pictures.recv() => packet.map(Message::Binary),
    };
    match next {
        Some(message) => send(out, message).await,
        // Somebody else sits in this place now.
        None => false,
    }
}

async fn send(out: &mut SplitSink<WebSocket, Message>, message: Message) -> bool {
    matches!(tokio::time::timeout(PATIENCE, out.send(message)).await, Ok(Ok(())))
}

#[cfg(test)]
mod tests {
    use hubbub_protocol::Uuid;

    use super::*;

    #[test]
    fn a_slow_device_misses_pictures_rather_than_words() {
        let (relay, call) = (Relay::default(), Uuid::from_u128(1));
        let (ann, ben) = (Uuid::from_u128(2), Uuid::from_u128(3));
        relay.enter(call, ann);
        let (_, mut inbox) = relay.enter(call, ben);
        for i in 0..200u8 {
            relay.pass_on(call, ann, &[ben], &Bytes::from(vec![1, i]));
        }
        relay.pass_on(call, ann, &[ben], &Bytes::from_static(&[0, 7]));
        relay.say(call, ann, ben, "hello".into());
        assert_eq!((inbox.pictures.len(), inbox.sounds.len(), inbox.words.len()), (PICTURES, 1, 2));
        let first = inbox.sounds.try_recv().unwrap();
        assert_eq!((&first[..16], &first[16..]), (ann.as_bytes().as_slice(), [0, 7].as_slice()));
    }

    #[test]
    fn nothing_is_left_when_everybody_has_gone() {
        let (relay, call) = (Relay::default(), Uuid::from_u128(1));
        let (ann, ben) = (Uuid::from_u128(2), Uuid::from_u128(3));
        let ((first, _inbox), (second, _)) = (relay.enter(call, ann), relay.enter(call, ben));
        let (again, _) = relay.enter(call, ann);
        relay.leave(call, first);
        assert_eq!(
            relay.0.calls.lock().unwrap()[&call].len(),
            2,
            "the old connection does not take the new one along"
        );
        relay.leave(call, again);
        relay.leave(call, second);
        assert!(relay.0.calls.lock().unwrap().is_empty());
    }
}
