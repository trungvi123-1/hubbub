//! The frame a widget runs in, and the questions the app asks on its behalf.

use std::collections::HashMap;

use hubbub_protocol::{
    ApiErrorBody, Uuid,
    chat::Message,
    lang,
    widget::{ChangeWidget, HEIGHT_MAX, Part},
};
use leptos::{html, prelude::*, task::spawn_local};
use serde_json::{Value, json};
use wasm_bindgen::JsValue;
use web_sys::{HtmlIFrameElement, MouseEvent, MouseEventInit, ScrollLogicalPosition};

use super::{
    calls::{Call, Detail, Host, Question, describe},
    line, loops,
};
use crate::{
    api::{Reply, fail},
    dom,
    state::Kept,
    ui::Rich,
};

/// The page every widget runs in. The server serves it with rules that cut it off from everything, see `web.rs` there.
const PAGE: &[u8] = include_bytes!("../../../../server/src/frame.html");

/// How many requests a widget can make in ten seconds.
const REQUESTS_MAX: usize = 200;
/// How many changes a widget can make in a minute without a press.
const OWN_CHANGES_MAX: usize = 40;

/// How long a question stands still before a yes counts.
const AWAKE_AFTER: u64 = 600;

/// Changes whenever the page does, so that browsers can keep it forever.
const fn fingerprint(bytes: &[u8]) -> u64 {
    let (mut hash, mut i) = (0xcbf2_9ce4_8422_2325_u64, 0);
    while i < bytes.len() {
        hash = (hash ^ bytes[i] as u64).wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    hash
}

const VERSION: u64 = fingerprint(PAGE);

#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    /// The AI is still writing. This is what there is so far, without its scripts running.
    Halfway(String),
    Page(String),
}

/// The colors and fonts of the app, under the names widgets know them by.
fn look() -> Value {
    // A widget lies on the second sheet, so what stands out from it is the third.
    const COLORS: [(&str, &str); 15] = [
        ("bg", "paper-2"),
        ("surface", "paper-3"),
        ("surface-2", "paper-4"),
        ("text", "ink"),
        ("muted", "muted"),
        ("border", "rule"),
        ("edge", "edge"),
        ("accent", "accent"),
        ("accent-soft", "accent-soft"),
        ("primary", "primary"),
        ("on-primary", "accent-ink"),
        ("focus", "focus"),
        ("good", "success"),
        ("warn", "warn"),
        ("bad", "error"),
    ];
    const FONTS: [(&str, &str); 3] = [("font", "body"), ("font-display", "display"), ("font-mono", "mono")];
    let style = document().document_element().and_then(|root| window().get_computed_style(&root).ok().flatten());
    let read = |name: &str| {
        let value = style.as_ref().and_then(|style| style.get_property_value(name).ok());
        value.unwrap_or_default().trim().to_owned()
    };
    let list = |names: &[(&str, &str)], kind: &str| {
        names.iter().map(|(name, ours)| ((*name).to_owned(), read(&format!("--{kind}-{ours}")).into())).collect()
    };
    let (colors, fonts): (serde_json::Map<_, _>, serde_json::Map<_, _>) =
        (list(&COLORS, "color"), list(&FONTS, "font"));
    json!({ "event": "look", "dark": read("color-scheme") == "dark", "colors": colors, "fonts": fonts })
}

/// Presses the frame from the outside as it was pressed inside, so that the menu of the message opens there.
fn open_menu(frame: &HtmlIFrameElement, x: f64, y: f64) {
    let area = frame.get_bounding_client_rect();
    let how = MouseEventInit::new();
    how.set_bubbles(true);
    how.set_cancelable(true);
    how.set_client_x((area.left() + x.clamp(0.0, area.width())) as i32);
    how.set_client_y((area.top() + y.clamp(0.0, area.height())) as i32);
    if let Ok(event) = MouseEvent::new_with_mouse_event_init_dict("contextmenu", &how) {
        let _ = frame.dispatch_event(&event);
    }
}

/// Notes that something happened now, and tells whether that was too often.
fn is_too_often(times: StoredValue<Vec<i64>>, span: i64, max: usize) -> bool {
    let now = dom::now();
    let many = times.try_update_value(|times| {
        times.retain(|at| now - at < span);
        times.push(now);
        times.len() > max
    });
    many.unwrap_or(true)
}

fn answer(id: u64, result: Reply<Value>) -> Value {
    match result {
        Ok(value) => json!({ "id": id, "value": value }),
        Err(error) => json!({ "id": id, "error": error }),
    }
}

/// Runs a page, and passes on what it asks for.
#[component]
pub fn Frame(
    host: Host,
    /// Nothing while it loads.
    #[prop(into)]
    shown: Signal<Option<Shown>>,
    #[prop(into)] kept: Signal<Kept>,
    /// Who sent it: `{ id, name }`.
    owner: Value,
    /// The message it answers: `{ id, author, text }`.
    #[prop(into)]
    about: Signal<Value>,
    height: RwSignal<u16>,
    /// Hears about mistakes in the code.
    #[prop(into)]
    on_trouble: Callback<String>,
) -> impl IntoView {
    let app = host.app;
    let node = host.frame;
    let key = host.key();
    let loads = StoredValue::new(0_u32);
    let hello = RwSignal::new(false);
    let ready = RwSignal::new(false);
    let started = StoredValue::new(false);
    // Changes on their way to the server, with the number of the request that made them.
    let flying = StoredValue::new(HashMap::<Uuid, u64>::new());
    let requests = StoredValue::new(Vec::<i64>::new());
    // Changes nobody pressed anything for.
    let own_changes = StoredValue::new(Vec::<i64>::new());

    // Why it is not running.
    let stopped = RwSignal::new(
        line::is_stuck(key)
            .then(|| t!("This widget did not finish starting last time. It may slow down the app.")),
    );
    let stop = move |why: &'static str| {
        line::leave(key, false);
        host.questions.set(Vec::new());
        stopped.set(Some(why));
    };

    let post = move |message: Value| {
        // An answer may come after the widget has left the screen.
        let frame = node.try_get_untracked().flatten();
        if let Some(frame) = frame.and_then(|frame| frame.content_window()) {
            // The frame has no origin that could be named here. Only it gets the message.
            let _ = frame.post_message(&JsValue::from_str(&message.to_string()), "*");
        }
    };
    let people = move |kept: &Kept| -> Value {
        let me = app.my_id();
        let part = |part: &Part| json!({ "id": part.user_id, "name": part.name, "me": part.user_id == me, "data": part.data });
        kept.widget.parts.iter().map(part).collect()
    };

    // ---- What the frame says ----

    // The widget hears about it as well, but few of them say anything. What one tried by itself is not worth a notice.
    let tell = move |error: &ApiErrorBody, pressed: bool| match error.code.as_str() {
        // That was their own decision.
        "refused" => {}
        "press" | "mistake" => {
            on_trouble.try_run(error.message.clone());
        }
        _ if pressed || host.pressed() => app.complain(error),
        _ => {}
    };
    let request = move |id: u64, letter: Value| {
        if is_too_often(requests, 10_000, REQUESTS_MAX) {
            on_trouble.run(t!("This widget asks for too much at once").into());
            return stop(t!("This widget asks for too much at once, so Hubbub stopped it."));
        }
        let pressed = host.pressed();
        match serde_json::from_value::<Call>(letter.clone()) {
            // For example because it saves whenever something changes. Everyone who looks at it would do that.
            Ok(Call::Change { .. }) if !pressed && is_too_often(own_changes, 60_000, OWN_CHANGES_MAX) => {
                on_trouble.run(t!("This widget keeps saving without anyone pressing anything").into());
                stop(t!("This widget keeps saving by itself, so Hubbub stopped it."));
            }
            Ok(Call::Change { data, mine }) => {
                let change = ChangeWidget { id: Uuid::new_v4(), data, mine };
                flying.update_value(|f| {
                    f.insert(change.id, id);
                });
                let key = change.id;
                spawn_local(async move {
                    let done = host.change(change).await;
                    if let Err(error) = &done {
                        flying.try_update_value(|f| f.remove(&key));
                        tell(error, pressed);
                    }
                    post(answer(id, done.map(|()| Value::Null)));
                });
            }
            Ok(call) => spawn_local(async move {
                let done = host.serve(call).await;
                if let Err(error) = &done {
                    tell(error, pressed);
                }
                post(answer(id, done));
            }),
            Err(error) => {
                let name = letter["call"].as_str().unwrap_or_default();
                let message = t!("hubbub.{name}() was used in the wrong way: {error}", name, error);
                on_trouble.run(message.clone());
                post(answer(id, Err(fail("mistake", message))));
            }
        }
    };
    let listener = window_event_listener(leptos::ev::message, move |event| {
        let ours = node.get_untracked().and_then(|frame| frame.content_window());
        let from_it = event.source().zip(ours).is_some_and(|(a, b)| JsValue::from(a) == JsValue::from(b));
        let Some(letter) = event.data().as_string().filter(|_| from_it) else { return };
        let Ok(letter) = serde_json::from_str::<Value>(&letter) else { return };
        match letter["event"].as_str() {
            Some("hello") => hello.set(true),
            Some("ready") => {
                line::leave(key, true);
                ready.set(true);
            }
            Some("size") => {
                let tall = letter["height"].as_u64().unwrap_or_default();
                height.set(tall.clamp(24, u64::from(HEIGHT_MAX)) as u16);
            }
            Some("menu") => {
                let place = |name: &str| letter[name].as_f64().unwrap_or_default();
                if let Some(frame) = node.get_untracked() {
                    open_menu(&frame, place("x"), place("y"));
                }
            }
            Some("error") => on_trouble.run(letter["message"].as_str().unwrap_or_default().to_owned()),
            Some(_) => {}
            None => request(letter["id"].as_u64().unwrap_or_default(), letter),
        }
    });

    // The page is written into the frame, so a second load means that it went somewhere else.
    let loaded = move |_| {
        loads.update_value(|n| *n += 1);
        if loads.get_value() > 1 {
            on_trouble.run(t!("The widget tried to open another page in its place").into());
            stop(t!("This widget tried to leave for another page, so Hubbub stopped it."));
        }
    };
    let start = move |_| {
        line::forgive(key);
        loads.set_value(0);
        started.set_value(false);
        flying.update_value(HashMap::clear);
        requests.update_value(Vec::clear);
        own_changes.update_value(Vec::clear);
        hello.set(false);
        ready.set(false);
        stopped.set(None);
    };

    // ---- What the frame hears ----

    Effect::new(move |_| {
        app.look.track();
        if hello.get() {
            // The app itself changes at the same moment, so wait until it has.
            dom::after_paint(move || post(look()));
        }
    });
    Effect::new(move |_| {
        if !hello.get() || started.get_value() {
            return;
        }
        match shown.get() {
            Some(Shown::Halfway(page)) => {
                ready.set(true);
                post(json!({ "event": "halfway", "page": page }));
            }
            Some(Shown::Page(page)) => {
                started.set_value(true);
                line::join(key, move || {
                    on_trouble.run(t!("The page never finishes starting").into());
                    stop(t!(
                        "This widget does not finish starting, so Hubbub stopped it. If others do not react now, close Hubbub and open it again."
                    ));
                });
                let me = app.me.with_untracked(|m| {
                    m.as_ref().map(|m| json!({ "id": m.user.id, "name": m.user.display_name }))
                });
                let chat = host
                    .place
                    .room
                    .chat
                    .with_untracked(|c| json!({ "id": c.id, "title": c.title, "kind": c.kind }));
                let kept = kept.get_untracked();
                let answers = if host.may_read(host.place.room.id) { about.get_untracked() } else { Value::Null };
                post(look());
                post(json!({
                    "event": "start",
                    "page": loops::guard(&page),
                    "about": {
                        "me": me, "owner": owner, "isOwner": me.as_ref().is_some_and(|me| me["id"] == owner["id"]),
                        "chat": chat, "message": answers, "lang": lang::current().code(),
                    },
                    "data": kept.widget.data,
                    "people": people(&kept),
                }));
            }
            None => {}
        }
    });
    Effect::new(move |_| {
        let kept = kept.get();
        if !started.get_value() {
            return;
        }
        let mut done = Vec::new();
        flying.update_value(|flying| {
            flying.retain(|id, request| {
                let arrived = kept.recent.contains(id);
                if arrived {
                    done.push(*request);
                }
                !arrived
            });
        });
        post(json!({ "event": "kept", "data": kept.widget.data, "people": people(&kept), "done": done }));
    });

    let room = host.place.room;
    let follower = Uuid::new_v4();
    Effect::new(move |_| {
        if host.following.get() {
            let me = app.my_id();
            room.follow(
                follower,
                Callback::new(move |message: Message| {
                    if message.thread_root == host.place.thread_root && host.may_read(room.id) {
                        post(json!({ "event": "message", "message": describe(&message, me) }));
                    }
                }),
            );
        }
    });
    on_cleanup(move || {
        listener.remove();
        room.unfollow(follower);
        line::leave(key, false);
    });

    view! {
        {move || match stopped.get() {
            Some(why) => view! {
                <div class="trouble">
                    <p>{why}</p>
                    <button type="button" class="btn small" on:click=start>{t!("Start it again")}</button>
                </div>
            }.into_any(),
            None => view! {
                <div class="widget-frame" class:ready=ready style=move || format!("height:{}px", height.get())>
                    <iframe node_ref=node src=format!("/frame?{VERSION:x}") sandbox="allow-scripts allow-forms" prop:loading="lazy"
                        on:load=loaded title=move || host.heading.with(|h| h.title.clone())></iframe>
                </div>
            }.into_any(),
        }}
        <Asking host height/>
    }
}

/// Asks the person before a widget gets to do something. One question at a time.
#[component]
fn Asking(host: Host, height: RwSignal<u16>) -> impl IntoView {
    move || host.questions.with(|list| list.first().cloned()).map(|question| view! { <Ask host question height/> })
}

#[component]
fn Ask(host: Host, question: Question, height: RwSignal<u16>) -> impl IntoView {
    let Question { id, title, quote, detail, note, yes, can_keep, .. } = question;
    let (keep, label) = (RwSignal::new(false), title.clone());
    // Someone may be pressing here quickly at this very moment, for example in a game, and a widget can move this button
    // under their finger by changing its height. Neither is a yes.
    let awake = RwSignal::new(false);
    let naps = StoredValue::new(0_u32);
    Effect::new(move |_| {
        height.track();
        awake.set(false);
        naps.update_value(|n| *n += 1);
        let nap = naps.get_value();
        dom::later(AWAKE_AFTER, move || {
            if naps.try_get_value() == Some(nap) {
                awake.set(true);
            }
        });
    });
    let node = NodeRef::<html::Div>::new();
    let pressed = host.pressed();
    Effect::new(move |_| {
        if let Some(node) = node.get().filter(|_| pressed) {
            dom::after_paint(move || dom::scroll_to(&node, ScrollLogicalPosition::Nearest, true));
        }
    });
    view! {
        <div class="widget-ask" role="group" aria-label=label node_ref=node>
            <p role="alert">{title}</p>
            {quote.map(|(who, words)| view! { <blockquote class="to"><b>{who}</b><span>{words}</span></blockquote> })}
            {match detail {
                Detail::Nothing => ().into_any(),
                Detail::Message(text) => view! { <blockquote><Rich text/></blockquote> }.into_any(),
                Detail::Text(text) => view! { <blockquote>{text}</blockquote> }.into_any(),
                Detail::Picture(picture, text) => {
                    view! {
                        <img src=picture alt=t!("The picture the widget wants to send")/>
                        {(!text.trim().is_empty()).then(|| view! { <blockquote><Rich text/></blockquote> })}
                    }.into_any()
                }
            }}
            {note.map(|note| view! { <small>{note}</small> })}
            <div class="actions">
                <button type="button" class="btn small primary" disabled=move || !awake.get()
                    on:click=move |_| host.answer(id, true, keep.get_untracked())>{yes}</button>
                <button type="button" class="btn small" on:click=move |_| host.answer(id, false, false)>{t!("No")}</button>
                {can_keep.then(|| view! {
                    <label><input type="checkbox" on:change=move |e| keep.set(event_target_checked(&e))/>
                        {t!("Do not ask again here")}</label>
                })}
            </div>
        </div>
    }
}
