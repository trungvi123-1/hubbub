//! Voice messages: recording one, and playing it.

use std::rc::Rc;

use hubbub_protocol::file::{Voice, clock};
use leptos::{html, prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use web_sys::{File, HtmlAudioElement, PointerEvent};

use crate::{
    dom,
    recorder::{self, Recorder, SHOWN},
    state::{App, use_app},
    ui::{Glyph, Icon, IconButton},
    upload::decimal,
};

type Deliver = Rc<dyn Fn(File, Voice)>;

/// Whoever keeps the button pressed for longer than this wants to send when they let go.
const HELD: i64 = 500;

#[derive(Debug, Clone, PartialEq)]
enum Stage {
    Idle,
    /// The browser may be asking the person right now.
    Starting,
    Recording,
    /// Putting the last pieces together.
    Finishing,
}

/// The microphone of one message box.
#[derive(Clone, Copy)]
pub struct Dictaphone {
    app: App,
    /// The field to go back to.
    field: &'static str,
    /// Where a finished recording goes.
    deliver: StoredValue<Deliver, LocalStorage>,
    recorder: StoredValue<Option<Recorder>, LocalStorage>,
    stage: RwSignal<Stage>,
    millis: RwSignal<i32>,
    levels: RwSignal<Vec<u8>>,
    pressed_at: StoredValue<i64>,
}

impl Dictaphone {
    /// Has to be called inside a component: when that goes away, the microphone is turned off.
    pub fn new(field: &'static str, deliver: impl Fn(File, Voice) + 'static) -> Self {
        let this = Self {
            app: use_app(),
            field,
            deliver: StoredValue::new_local(Rc::new(deliver)),
            recorder: StoredValue::new_local(None),
            stage: RwSignal::new(Stage::Idle),
            millis: RwSignal::new(0),
            levels: RwSignal::new(Vec::new()),
            pressed_at: StoredValue::new(0),
        };
        // The button is gone by the time the finger leaves it, so listen everywhere.
        let released = window_event_listener(leptos::ev::pointerup, move |event| this.release(&event));
        on_cleanup(move || released.remove());
        this
    }

    pub fn is_idle(self) -> bool {
        self.stage.with(|s| *s == Stage::Idle)
    }

    fn start(self, held: bool) {
        if self.stage.get_untracked() != Stage::Idle {
            return;
        }
        self.pressed_at.set_value(if held { dom::now() } else { 0 });
        self.stage.set(Stage::Starting);
        self.millis.set(0);
        self.levels.set(Vec::new());
        spawn_local(async move {
            let started = Recorder::start(move |millis, levels| {
                self.millis.set(millis);
                self.levels.set(levels);
            })
            .await;
            // They may have left the chat while the browser was asking.
            let Some(stage) = self.stage.try_get_untracked() else { return };
            match started {
                Ok(recorder) if stage == Stage::Starting => {
                    self.recorder.set_value(Some(recorder));
                    self.stage.set(Stage::Recording);
                }
                Ok(_) => {}
                Err(refused) => {
                    self.stage.set(Stage::Idle);
                    self.app.toast(refused.why().into(), true, None);
                }
            }
        });
    }

    fn release(self, event: &PointerEvent) {
        let pressed_at = self.pressed_at.get_value();
        self.pressed_at.set_value(0);
        // A question from the browser takes the finger off the button, which does not mean anything.
        if pressed_at == 0 || self.stage.get_untracked() != Stage::Recording {
            return;
        }
        let (x, y) = (event.client_x() as f32, event.client_y() as f32);
        let over = document().element_from_point(x, y);
        if over.is_some_and(|e| e.closest(".record-bar .discard").ok().flatten().is_some()) {
            self.discard();
        } else if dom::now() - pressed_at > HELD {
            self.send();
        }
    }

    fn discard(self) {
        self.recorder.set_value(None);
        self.stage.set(Stage::Idle);
        dom::focus(self.field);
    }

    fn send(self) {
        let Some(recorder) = self.recorder.try_update_value(Option::take).flatten() else { return };
        let (app, deliver) = (self.app, self.deliver.get_value());
        self.stage.set(Stage::Finishing);
        spawn_local(async move {
            match recorder.finish().await {
                Some((file, voice)) => deliver(file, voice),
                None => app.toast(t!("That was too short. Keep recording while you speak").into(), true, None),
            }
            self.stage.try_set(Stage::Idle);
        });
    }
}

/// Starts a voice message. It takes the place of the button that sends.
#[component]
pub fn Microphone(dictaphone: Dictaphone) -> impl IntoView {
    view! {
        <button type="button" class="icon-btn mic" aria-label=t!("Record a voice message") title=t!("Record a voice message")
            on:pointerdown=move |e| if e.button() == 0 { dictaphone.start(true) }
            // With the keyboard there is no press before the click.
            on:click=move |e| if e.detail() == 0 { dictaphone.start(false) }
            on:contextmenu=move |e| e.prevent_default()>
            <Glyph icon=Icon::Mic/>
        </button>
    }
}

/// What is on the screen while recording.
#[component]
pub fn RecordBar(dictaphone: Dictaphone) -> impl IntoView {
    let recording = move || dictaphone.stage.with(|s| *s == Stage::Recording);
    view! {
        <Show when=move || !dictaphone.is_idle()>
            <div class="record-bar" role="group" aria-label=t!("Voice message")>
                <span class="discard">
                    <IconButton icon=Icon::Trash label=t!("Discard") on_click=move |_| dictaphone.discard()/>
                </span>
                <span class="live" class:on=recording aria-hidden="true"></span>
                <time role="timer">{move || clock(dictaphone.millis.get().into())}</time>
                {move || match dictaphone.stage.get() {
                    Stage::Starting => view! { <small>{t!("Waiting for the microphone…")}</small> }.into_any(),
                    _ => view! {
                        <Wave peaks=Signal::derive(move || {
                            let mut shown = vec![0; SHOWN - dictaphone.levels.with(Vec::len).min(SHOWN)];
                            dictaphone.levels.with(|l| shown.extend(l));
                            shown
                        })/>
                    }.into_any(),
                }}
                <button type="button" class="icon-btn send" aria-label=t!("Send") title=t!("Send")
                    disabled=move || !recording() on:click=move |_| dictaphone.send()>
                    <Glyph icon=Icon::Send/>
                </button>
            </div>
        </Show>
    }
}

/// How loud it is over time, one bar for each value.
#[component]
fn Wave(#[prop(into)] peaks: Signal<Vec<u8>>) -> impl IntoView {
    let path = move || {
        peaks.with(|peaks| {
            peaks
                .iter()
                .enumerate()
                .map(|(i, peak)| {
                    let height = 2.0 + 20.0 * f32::from(*peak) / f32::from(Voice::LOUDEST);
                    format!("M{} {:.1}v{height:.1}", i * 5 + 2, 13.0 - height / 2.0)
                })
                .collect::<String>()
        })
    };
    let area = move || format!("0 0 {} 26", peaks.with(Vec::len).max(1) * 5 - 1);
    view! { <svg class="wave" viewBox=area preserveAspectRatio="none" aria-hidden="true"><path d=path/></svg> }
}

const SPEEDS: [(&str, f64); 3] = [("1", 1.0), ("1.5", 1.5), ("2", 2.0)];

fn speed() -> usize {
    let last = dom::recall("speed").unwrap_or_default();
    SPEEDS.iter().position(|(name, _)| *name == last).unwrap_or(0)
}

/// A voice message in a chat.
#[component]
pub fn VoiceNote(#[prop(into)] src: String, voice: Voice) -> impl IntoView {
    let app = use_app();
    let audio = NodeRef::<html::Audio>::new();
    let playing = RwSignal::new(false);
    // How much has been played, in milliseconds.
    let at = RwSignal::new(0i32);
    let faster = RwSignal::new(speed());
    let (total, length) = (voice.millis, voice.length());
    let peaks = StoredValue::new(voice.peaks);
    let read_time = move || {
        if let Some(audio) = audio.get_untracked() {
            at.set(((audio.current_time() * 1000.0) as i32).min(total));
        }
    };
    let toggle = move |_| {
        let Some(audio) = audio.get_untracked() else { return };
        if !audio.paused() {
            let _ = audio.pause();
            return;
        }
        hush(&audio);
        faster.set(speed());
        audio.set_playback_rate(SPEEDS[faster.get_untracked()].1);
        let _ = audio.play();
    };
    let seek = move |event: web_sys::Event| {
        let Some(audio) = audio.get_untracked() else { return };
        let to: i32 = event_target_value(&event).parse().unwrap_or(0);
        at.set(to);
        audio.set_current_time(f64::from(to) / 1000.0);
    };
    let next_speed = move |_| {
        let next = (faster.get_untracked() + 1) % SPEEDS.len();
        faster.set(next);
        dom::remember("speed", SPEEDS[next].0);
        if let Some(audio) = audio.get_untracked() {
            audio.set_playback_rate(SPEEDS[next].1);
        }
    };
    view! {
        <div class="voice" class:playing=playing style=move || format!("--heard:{:.4}", f64::from(at.get()) / f64::from(total))>
            <button type="button" class="icon-btn play" on:click=toggle
                aria-label=move || if playing.get() { t!("Pause") } else { t!("Play the voice message") }>
                {move || view! { <Glyph icon=if playing.get() { Icon::Pause } else { Icon::Play }/> }}
            </button>
            <span class="waves">
                <Wave peaks=peaks.get_value()/><Wave peaks=peaks.get_value()/>
                <input type="range" min="0" max=total step="100" aria-label=t!("Position") prop:value=at
                    aria-valuetext=move || clock(at.get().into()) on:input=seek/>
            </span>
            <time>{move || if at.get() > 0 { clock(at.get().into()) } else { length.clone() }}</time>
            <button type="button" class="speed" on:click=next_speed
                aria-label=move || t!("Speed: {times}", times = SPEEDS[faster.get()].0)>
                {move || format!("{}×", decimal(SPEEDS[faster.get()].0))}
            </button>
            <audio node_ref=audio preload="none" src=src
                on:play=move |_| playing.set(true) on:pause=move |_| playing.set(false)
                on:timeupdate=move |_| read_time()
                on:ended=move |_| { playing.set(false); at.set(0) }
                on:error=move |_| {
                    playing.set(false);
                    app.toast(t!("This recording cannot be played here").into(), true, None);
                }></audio>
        </div>
    }
}

/// Only one of them talks at a time.
fn hush(except: &HtmlAudioElement) {
    let Ok(all) = document().query_selector_all("audio") else { return };
    for i in 0..all.length() {
        if let Some(audio) = all.get(i).and_then(|n| n.dyn_into::<HtmlAudioElement>().ok())
            && audio != *except
        {
            let _ = audio.pause();
        }
    }
}

/// Whether the button for it should be there.
pub fn can_record() -> bool {
    recorder::can_record()
}
