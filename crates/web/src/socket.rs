//! Keeps the realtime connection to the server and reconnects when the network drops.

use std::pin::pin;

use futures_channel::mpsc;
use futures_util::{FutureExt, StreamExt, select};
use hubbub_protocol::{
    event::{ClientFrame, ServerFrame},
    user::Me,
};
use leptos::prelude::{Set, document, window};
use wasm_bindgen::{JsCast, closure::Closure};
use web_sys::{CloseEvent, MessageEvent, WebSocket};

use crate::{
    api, dom,
    state::{App, Link},
};

const PING_EVERY: i32 = 20_000;
/// When the server stays silent for longer than this, the line is dead.
const SILENT_FOR: i64 = 50_000;

/// Runs until signing out.
pub async fn run(app: App, ticket: u32) {
    // Back online, or back on the page: try right away instead of waiting for the timer.
    let (nudge, mut nudges) = mpsc::unbounded::<()>();
    for (target, name) in
        [(window().unchecked_into::<web_sys::EventTarget>(), "online"), (document().into(), "visibilitychange")]
    {
        let nudge = nudge.clone();
        dom::listen::<web_sys::Event>(&target, name, move |_| {
            let _ = nudge.unbounded_send(());
        });
    }

    let mut failures = 0u32;
    while app.is_current(ticket) {
        app.link.set(Link::Connecting);
        let opened = session(app, ticket).await;
        app.set_sender(None);
        if !app.is_current(ticket) {
            return;
        }
        app.link.set(Link::Offline);
        if opened {
            failures = 0;
        } else {
            failures += 1;
            // Browsers do not say why they were refused. Ask, to find out whether the session ended.
            let _ = api::get::<Me>("/me").await;
        }
        let wait = 500 * 2_i32.pow(failures.min(5)) + (js_sys::Math::random() * 500.0) as i32;
        while nudges.try_recv().is_ok() {}
        select! {
            _ = pin!(dom::sleep(wait).fuse()) => {}
            _ = nudges.next() => {}
        }
    }
}

enum Signal {
    Text(String),
    Closed,
}

/// One connection. Returns `true` when it was open at some point.
async fn session(app: App, ticket: u32) -> bool {
    let url = format!("{}/ws", dom::origin().replacen("http", "ws", 1));
    let Ok(socket) = WebSocket::new(&url) else { return false };

    let (signal, mut signals) = mpsc::unbounded();
    let on_message = Closure::<dyn Fn(MessageEvent)>::new({
        let signal = signal.clone();
        move |event: MessageEvent| {
            if let Some(text) = event.data().as_string() {
                let _ = signal.unbounded_send(Signal::Text(text));
            }
        }
    });
    let on_close = Closure::<dyn Fn(CloseEvent)>::new(move |_| {
        let _ = signal.unbounded_send(Signal::Closed);
    });
    socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
    socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));

    let (sender, mut outgoing) = mpsc::unbounded::<ClientFrame>();
    let mut opened = false;
    let mut heard = dom::now();
    let mut tick = pin!(dom::sleep(PING_EVERY).fuse());
    loop {
        select! {
            signal = signals.next() => match signal {
                Some(Signal::Text(text)) => {
                    heard = dom::now();
                    match serde_json::from_str::<ServerFrame>(&text) {
                        Ok(frame) => {
                            if matches!(frame, ServerFrame::Ready { .. }) {
                                opened = true;
                                app.set_sender(Some(sender.clone()));
                            }
                            app.receive(frame);
                        }
                        Err(error) => leptos::logging::warn!("skipping an unknown frame: {error}"),
                    }
                }
                _ => break,
            },
            frame = outgoing.next() => {
                if let Some(frame) = frame && !say(&socket, &frame) {
                    break;
                }
            }
            () = tick => {
                if dom::now() - heard > SILENT_FOR || !app.is_current(ticket) {
                    break;
                }
                say(&socket, &ClientFrame::Ping);
                tick.set(dom::sleep(PING_EVERY).fuse());
            }
        }
        if !app.is_current(ticket) {
            break;
        }
    }
    socket.set_onmessage(None);
    socket.set_onclose(None);
    let _ = socket.close();
    opened
}

fn say(socket: &WebSocket, frame: &ClientFrame) -> bool {
    socket.ready_state() == WebSocket::OPEN
        && serde_json::to_string(frame).is_ok_and(|text| socket.send_with_str(&text).is_ok())
}
