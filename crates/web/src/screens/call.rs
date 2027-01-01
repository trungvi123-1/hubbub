//! Calls on the screen: what rings, the call itself, and what a chat shows of it.

use hubbub_protocol::{
    ChatId,
    call::{Call, Seat},
    chat::{ChatKind, Message, SystemNote},
    file::clock,
};
use leptos::{html, prelude::*, task::spawn_local};
use wasm_bindgen::JsValue;
use wasm_bindgen_futures::JsFuture;
use web_sys::{HtmlCanvasElement, HtmlMediaElement, MediaStream};

use super::conversation::is_mine;
use crate::{
    calls::{self, Device, Line, LineState, Slot, Talk},
    dom,
    motion::{self, Change},
    route::Route,
    state::{Room, use_app},
    ui::{Avatar, Face, Glyph, Icon, IconButton, MenuItem, Popover, Size, Spot},
};

/// Lies on top of everything else.
#[component]
pub fn Calls() -> impl IntoView {
    let app = use_app();
    app.ring_out_loud();
    let _ = window_event_listener(leptos::ev::pagehide, move |_| {
        if let Some(talk) = app.talk.get_untracked() {
            talk.vanish();
        }
    });
    let ringing = Memo::new(move |_| app.ringing());
    view! {
        {move || app.talk.get().map(|talk| view! { <CallWindow talk/> })}
        {move || ringing.get().map(|call| view! { <Ringing call/> })}
    }
}

/// Somebody calls me.
#[component]
fn Ringing(call: Call) -> impl IntoView {
    let app = use_app();
    let (chat, video) = (call.chat_id, call.video);
    let caller = call.seats.first().map(|seat| seat.user.clone());
    let what = if video { t!("Incoming video call") } else { t!("Incoming call") };
    let id = call.id;
    let answer = move |video| {
        app.hush_call(id);
        app.start_call(chat, video);
        app.go(Route::chat(chat));
    };
    dom::after_paint(|| dom::focus("answer"));
    caller.map(|caller| {
        view! {
            <section class="ringing" role="alertdialog" aria-label=format!("{}, {what}", caller.name)>
                <Avatar face=Face::from(&caller) size=Size::Large/>
                <span class="ringing-who"><b>{caller.name.clone()}</b><small>{what}</small></span>
                {move || app.talk.with(Option::is_some).then(|| view! {
                    <small class="ringing-note">{t!("Answering ends the call you are in.")}</small>
                })}
                <div class="ringing-keys">
                    <button type="button" class="btn danger" on:click=move |_| app.decline_call(&call)>
                        <Glyph icon=Icon::HangUp/>{t!("Decline")}
                    </button>
                    {video.then(|| view! {
                        <button type="button" class="btn" on:click=move |_| answer(false)>{t!("Without video")}</button>
                    })}
                    <button type="button" class="btn primary" id="answer" on:click=move |_| answer(video)>
                        <Glyph icon=if video { Icon::Video } else { Icon::Phone }/>{t!("Answer")}
                    </button>
                </div>
            </section>
        }
    })
}

/// The call I am in. It covers everything, or waits in a corner.
#[component]
fn CallWindow(talk: Talk) -> impl IntoView {
    let app = use_app();
    let direct = talk.is_direct();
    let title = app.room_now(talk.chat).map(|r| r.chat.with_untracked(|c| c.title.clone())).unwrap_or_default();
    let facts = Memo::new(move |_| talk.facts());
    let now = RwSignal::new(dom::now());
    if let Ok(ticks) = set_interval_with_handle(move || now.set(dom::now()), std::time::Duration::from_secs(1)) {
        on_cleanup(move || ticks.clear());
    }
    // A phone that falls asleep takes the microphone along.
    let lock = StoredValue::new_local(None::<JsValue>);
    Effect::new(move |_| {
        if app.awake.get() {
            spawn_local(async move {
                let Some(new) = dom::keep_awake().await else { return };
                // The one before, or this one if the call is over by now.
                let old = lock.try_update_value(|lock| lock.replace(new.clone())).unwrap_or(Some(new));
                if let Some(old) = old {
                    dom::let_sleep(&old);
                }
            });
        }
    });
    on_cleanup(move || {
        if let Some(lock) = lock.try_update_value(Option::take).flatten() {
            dom::let_sleep(&lock);
        }
    });

    let alone = move || talk.lines.with(Vec::is_empty);
    let status = move || match facts.with(|f| f.as_ref().map(|c| c.answered_at)) {
        None => t!("Connecting…").to_owned(),
        Some(None) if direct => t!("Ringing…").to_owned(),
        Some(_) if alone() => t!("Waiting for the others…").to_owned(),
        Some(since) => clock(now.get() - since.unwrap_or_else(|| now.get())),
    };
    // Two people who only talk need no picture of me.
    let show_me = move || !direct || talk.on.with(|on| on.camera);
    let screens = Memo::new(move |_| {
        facts.with(|f| {
            f.iter()
                .flat_map(|c| &c.seats)
                .filter(|s| s.on.screen && s.id != talk.seat)
                .map(|s| s.id)
                .collect::<Vec<_>>()
        })
    });
    let resize = move |small| motion::blend(Change::Call, move || talk.small.set(small));
    let on_key = move |event: web_sys::KeyboardEvent| {
        if event.key() == "Escape" && !talk.small.get_untracked() {
            event.stop_propagation();
            resize(true);
        }
    };
    let label = t!("Call with {name}", name = title);
    view! {
        <section class="call" class:small=talk.small class:pair=direct class:sharing=move || screens.with(|s| !s.is_empty())
            role="region" aria-label=label tabindex="-1" on:keydown=on_key>
            <header class="call-head">
                <button type="button" class="call-title" on:click=move |_| if talk.small.get_untracked() { resize(false) }>
                    <b>{title}</b><small role="status">{status}</small>
                </button>
                {direct.then(|| view! { <Compare talk/> })}
                {move || if talk.small.get() {
                    view! { <IconButton icon=Icon::Grow label=t!("Show the call") on_click=move |_| resize(false)/> }.into_any()
                } else {
                    view! { <IconButton icon=Icon::Shrink label=t!("Go on chatting") on_click=move |_| resize(true)/> }.into_any()
                }}
            </header>
            <div class="tiles" data-count=move || (talk.lines.with(Vec::len) + usize::from(show_me())).to_string()>
                <For each=move || talk.lines.get() key=|l| l.seat let:line>
                    {
                        let seat = line.seat;
                        let shared = line.clone();
                        view! {
                            <Show when=move || screens.with(|s| s.contains(&seat))><SharedScreen talk line=shared.clone()/></Show>
                            <Tile talk line/>
                        }
                    }
                </For>
                <Show when=show_me><Me talk/></Show>
                <Show when=move || direct && alone()><Waiting talk/></Show>
            </div>
            <Show when=move || talk.on.with(|on| on.screen)>
                <p class="call-note"><Glyph icon=Icon::Screen/>{t!("You are sharing your screen")}</p>
            </Show>
            <Keys talk/>
        </section>
    }
}

/// Four pictures that prove to two people that nobody listens in.
#[component]
fn Compare(talk: Talk) -> impl IntoView {
    let open = RwSignal::new(None::<Spot>);
    let pictures = Memo::new(move |_| {
        talk.lines.with(|lines| lines.first().map(|l| l.pictures.clone())).and_then(|p| p.get())
    });
    move || {
        pictures.get().map(|four| {
            view! {
                <button type="button" class="call-pictures big-only" title=t!("Compare these four")
                    aria-label=format!("{}: {}", t!("Compare these four"), four.join(" "))
                    on:click=move |e| open.set(Spot::of(&e))>{four.join(" ")}</button>
                <Popover open label=t!("Compare these four") panel=true>
                    <div class="call-explain">
                        <p class="big-emoji">{four.join(" ")}</p>
                        <p>{t!("Ask the other person which four pictures they see. If they are the same, nobody can listen in, not even this server.")}</p>
                    </div>
                </Popover>
            }
        })
    }
}

#[component]
fn Keys(talk: Talk) -> impl IntoView {
    let menu = RwSignal::new(None::<Spot>);
    let devices = RwSignal::new(Vec::<Device>::new());
    let key = move |icon: Icon, off: Icon, label: (&'static str, &'static str), on: Signal<bool>| {
        let name = move || if on.get() { label.0 } else { label.1 };
        (name, move || view! { <Glyph icon=if on.get() { icon } else { off }/> })
    };
    let sound = Signal::derive(move || talk.on.with(|on| on.sound));
    let camera = Signal::derive(move || talk.on.with(|on| on.camera));
    let screen = Signal::derive(move || talk.on.with(|on| on.screen));
    let (sound_name, sound_icon) = key(Icon::Mic, Icon::MicOff, (t!("Mute"), t!("Unmute")), sound);
    let (camera_name, camera_icon) =
        key(Icon::Video, Icon::VideoOff, (t!("Turn the camera off"), t!("Turn the camera on")), camera);
    let (screen_name, screen_icon) =
        key(Icon::Screen, Icon::Screen, (t!("Stop sharing the screen"), t!("Share your screen")), screen);
    let choose = move |event: web_sys::MouseEvent| {
        menu.set(Spot::of(&event));
        spawn_local(async move { devices.set(talk.devices().await) });
    };
    let list = move |camera: bool| {
        let chosen = dom::recall(if camera { "camera" } else { "mic" });
        let found: Vec<Device> = devices.get().into_iter().filter(|d| d.camera == camera).collect();
        found
            .into_iter()
            .enumerate()
            .map(|(i, device)| {
                let on = chosen.as_ref().map_or(i == 0, |id| *id == device.id);
                let name = match (device.name.is_empty(), camera) {
                    (false, _) => device.name.clone(),
                    (true, true) => t!("Camera {n}", n = i + 1),
                    (true, false) => t!("Microphone {n}", n = i + 1),
                };
                let icon = if camera { Icon::Video } else { Icon::Mic };
                view! { <MenuItem icon label=name checked=Signal::stored(on) on_pick=move || talk.choose(&device)/> }
            })
            .collect_view()
    };
    view! {
        <div class="call-keys" role="group" aria-label=t!("Call")>
            <button type="button" class="call-key" class:off=move || !sound.get() title=sound_name aria-label=sound_name
                on:click=move |_| talk.toggle_sound()>{sound_icon}</button>
            <button type="button" class="call-key" class:off=move || !camera.get() title=camera_name aria-label=camera_name
                on:click=move |_| talk.toggle_camera()>{camera_icon}</button>
            <Show when=move || dom::is_touch() && camera.get()>
                <button type="button" class="call-key" aria-label=t!("Use the other camera") on:click=move |_| talk.flip_camera()>
                    <Glyph icon=Icon::Flip/>
                </button>
            </Show>
            {calls::can_share_screen().then(|| view! {
                <button type="button" class="call-key big-only" class:on=screen title=screen_name aria-label=screen_name
                    on:click=move |_| talk.toggle_screen()>{screen_icon}</button>
            })}
            <button type="button" class="call-key big-only" title=t!("Microphone and camera") aria-label=t!("Microphone and camera")
                on:click=choose><Glyph icon=Icon::Sliders/></button>
            <button type="button" class="call-key end" title=t!("Hang up") aria-label=t!("Hang up")
                on:click=move |_| talk.hang_up()><Glyph icon=Icon::HangUp/></button>
            <Popover open=menu label=t!("Microphone and camera")>
                {move || list(false)}
                {move || list(true)}
            </Popover>
        </div>
    }
}

/// Moving pictures. They make no sound; [`Sound`] does.
#[component]
fn Picture(stream: MediaStream, #[prop(optional)] mirrored: bool) -> impl IntoView {
    let node = NodeRef::<html::Video>::new();
    let stream = StoredValue::new_local(stream);
    Effect::new(move |_| {
        if let Some(video) = node.get() {
            start(&video, &stream.get_value());
        }
    });
    view! { <video node_ref=node class:mirrored=mirrored autoplay playsinline prop:muted=true></video> }
}

/// What came through the server. The app has painted it itself.
#[component]
fn Painted(canvas: HtmlCanvasElement) -> impl IntoView {
    let node = NodeRef::<html::Div>::new();
    let canvas = StoredValue::new_local(canvas);
    Effect::new(move |_| {
        if let Some(place) = node.get() {
            let canvas = canvas.get_value();
            // Setting its size wipes it, or the last picture from before the camera was off would turn up again.
            canvas.set_width(canvas.width());
            let _ = place.append_child(&canvas);
        }
    });
    view! { <div class="painted" node_ref=node></div> }
}

#[component]
fn Sound(stream: MediaStream) -> impl IntoView {
    let node = NodeRef::<html::Audio>::new();
    let stream = StoredValue::new_local(stream);
    Effect::new(move |_| {
        if let Some(audio) = node.get() {
            start(&audio, &stream.get_value());
        }
    });
    view! { <audio node_ref=node class="call-sound" autoplay></audio> }
}

fn start(player: &HtmlMediaElement, stream: &MediaStream) {
    player.set_src_object(Some(stream));
    if let Ok(playing) = player.play() {
        // It fails when the stream is taken away again before it began, which is fine.
        spawn_local(async move {
            let _ = JsFuture::from(playing).await;
        });
    }
}

/// Another person in the call.
#[component]
fn Tile(talk: Talk, line: Line) -> impl IntoView {
    let id = line.seat;
    let seat = Memo::new(move |_| talk.facts().and_then(|c| c.seats.into_iter().find(|s| s.id == id)));
    let camera = Memo::new(move |_| seat.with(|s| s.as_ref().is_some_and(|s| s.on.camera)));
    let (incoming, heard) = (line.incoming.clone(), line.incoming.clone());
    let (loud, state) = (line.loud.clone(), line.state.clone());
    let (around, detour) = (line.around.clone(), line.around.clone());
    view! {
        <article class="tile" class:loud=loud>
            {move || heard.get().map(|media| view! {
                <Sound stream=media.get(Slot::Voice)/>
                <Sound stream=media.get(Slot::ScreenSound)/>
            })}
            {move || {
                let face = move || seat.get().map(|s| view! { <Avatar face=Face::from(&s.user) size=Size::Large/> });
                match (around.get(), incoming.get()) {
                    _ if !camera.get() => face().into_any(),
                    (Some(around), _) => match around.canvas(Slot::Camera) {
                        Some(canvas) => view! { <Painted canvas/> }.into_any(),
                        None => face().into_any(),
                    },
                    (None, Some(media)) => view! { <Picture stream=media.get(Slot::Camera)/> }.into_any(),
                    (None, None) => face().into_any(),
                }
            }}
            <footer>
                {move || seat.get().map(|s| view! { <Who seat=s/> })}
                {move || match state.get() {
                    _ if detour.with(Option::is_some) => None,
                    LineState::Open => None,
                    LineState::Connecting => Some(t!("Connecting…")),
                    LineState::Broken => Some(t!("Connection lost, trying again…")),
                }.map(|text| view! { <small>{text}</small> })}
            </footer>
        </article>
    }
}

#[component]
fn Who(seat: Seat) -> impl IntoView {
    view! {
        <b>{seat.user.name}</b>
        {(!seat.on.sound).then(|| view! { <span title=t!("Muted")><Glyph icon=Icon::MicOff/></span> })}
    }
}

#[component]
fn SharedScreen(talk: Talk, line: Line) -> impl IntoView {
    let id = line.seat;
    let name = Memo::new(move |_| {
        talk.facts()
            .and_then(|c| c.seats.into_iter().find(|s| s.id == id))
            .map(|s| s.user.name)
            .unwrap_or_default()
    });
    let (incoming, around) = (line.incoming.clone(), line.around.clone());
    view! {
        <article class="tile screen">
            {move || match (around.get(), incoming.get()) {
                (Some(around), _) => around.canvas(Slot::Screen).map(|canvas| view! { <Painted canvas/> }).into_any(),
                (None, media) => media.map(|media| view! { <Picture stream=media.get(Slot::Screen)/> }).into_any(),
            }}
            <footer><Glyph icon=Icon::Screen/><b>{name}</b></footer>
        </article>
    }
}

/// What the others see of me.
#[component]
fn Me(talk: Talk) -> impl IntoView {
    let app = use_app();
    let me = app.me.with_untracked(|m| m.as_ref().map(|m| Face::from(&m.user)));
    view! {
        <article class="tile me" class:loud=talk.loud>
            {move || match talk.camera.get() {
                Some(stream) => view! { <Picture stream mirrored=talk.is_selfie()/> }.into_any(),
                None => me.clone().map(|face| view! { <Avatar face size=Size::Large/> }).into_any(),
            }}
            <footer>
                <b>{t!("You")}</b>
                {move || talk.on.with(|on| !on.sound).then(|| view! { <span title=t!("Muted")><Glyph icon=Icon::MicOff/></span> })}
            </footer>
        </article>
    }
}

/// Whom I am calling, until they answer.
#[component]
fn Waiting(talk: Talk) -> impl IntoView {
    let app = use_app();
    let face = app.room_now(talk.chat).map(|r| r.chat.with_untracked(|c| Face::from(c)));
    view! { <article class="tile waiting">{face.map(|face| view! { <Avatar face size=Size::Large/> })}</article> }
}

// ---- In a chat ----

fn is_callable(room: Room) -> bool {
    calls::can_call()
        && room.chat.with_untracked(|c| match c.kind {
            ChatKind::Direct => c.peer.as_ref().is_some_and(|p| !p.bot),
            ChatKind::Group => true,
            _ => false,
        })
}

/// The buttons at the top of a chat.
#[component]
pub fn CallButtons(room: Room) -> impl IntoView {
    let app = use_app();
    is_callable(room).then(|| {
        view! {
            <IconButton icon=Icon::Phone label=t!("Voice call") on_click=move |_| app.start_call(room.id, false)/>
            <span class="wide-only">
                <IconButton icon=Icon::Video label=t!("Video call") on_click=move |_| app.start_call(room.id, true)/>
            </span>
        }
    })
}

/// The same in the menu, for phones.
#[component]
pub fn CallItems(room: Room) -> impl IntoView {
    let app = use_app();
    is_callable(room).then(|| {
        view! {
            <MenuItem icon=Icon::Phone label=t!("Voice call") on_pick=move || app.start_call(room.id, false)/>
            <MenuItem icon=Icon::Video label=t!("Video call") on_pick=move || app.start_call(room.id, true)/>
        }
    })
}

/// Shows a call that is going on without me.
#[component]
pub fn CallStrip(room: Room) -> impl IntoView {
    let app = use_app();
    let call = Memo::new(move |_| {
        let mine = app.talk.with(|t| t.is_some_and(|t| t.chat == room.id));
        app.calls.with(|calls| calls.get(&room.id).filter(|_| !mine).cloned())
    });
    move || {
        call.get().map(|call| {
            let mut names: Vec<String> = call.seats.iter().map(|s| s.user.name.clone()).collect();
            names.dedup();
            view! {
                <div class="call-strip">
                    <Glyph icon=if call.video { Icon::Video } else { Icon::Phone }/>
                    <span><b>{t!("A call is going on")}</b><small>{names.join(", ")}</small></span>
                    {calls::can_call().then(|| view! {
                        <button type="button" class="btn primary small" on:click=move |_| app.start_call(room.id, false)>
                            {t!("Join")}
                        </button>
                    })}
                </div>
            }
        })
    }
}

/// The message that a call leaves behind.
#[component]
pub fn CallNote(chat: ChatId, message: RwSignal<Message>) -> impl IntoView {
    let app = use_app();
    message.with_untracked(|m| {
        let Some(SystemNote::Call { video, millis }) = m.system else { return None };
        let mine = is_mine(m, app.my_id());
        let group = app.room_now(chat).is_some_and(|r| r.chat.with_untracked(|c| c.kind.is_community()));
        let what = match (group, mine, millis.is_some(), video) {
            (true, .., false) | (_, true, _, false) if group => t!("Group call"),
            (true, .., true) => t!("Video call"),
            (_, true, _, true) => t!("Outgoing video call"),
            (_, true, _, false) => t!("Outgoing call"),
            (_, false, true, true) => t!("Incoming video call"),
            (_, false, true, false) => t!("Incoming call"),
            (_, false, false, true) => t!("Missed video call"),
            (_, false, false, false) => t!("Missed call"),
        };
        let length = match millis {
            Some(millis) => clock(millis.max(1_000)),
            None if mine => t!("Nobody answered").to_owned(),
            None => String::new(),
        };
        Some(view! {
            <div class="called" class:missed=millis.is_none() && !mine>
                <Glyph icon=if video { Icon::Video } else { Icon::Phone }/>
                <span><b>{what}</b><small>{length}</small></span>
                {(calls::can_call() && !group).then(|| view! {
                    <button type="button" class="btn small" on:click=move |_| app.start_call(chat, video)>
                        {if mine { t!("Call again") } else { t!("Call back") }}
                    </button>
                })}
            </div>
        })
    })
}
