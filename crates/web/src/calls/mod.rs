//! Calls, seen from this device. It has a direct line to every other device in the call, and where that is impossible, the
//! two talk through the server.

mod check;
mod detour;
mod line;
mod pace;
mod plain;
mod seal;
mod tones;

use std::time::Duration;

use hubbub_protocol::{
    ChatId, Uuid,
    call::{BEAT_SECONDS, Call, CallId, JoinCall, JoinedCall, LeaveCall, RING_SECONDS, SeatId, Sending, Signal},
    chat::ChatKind,
    event::ClientFrame,
};
use js_sys::Reflect;
use leptos::{prelude::*, task::spawn_local};
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    AudioContext, AudioContextOptions, Blob, BlobPropertyBag, DisplayMediaStreamConstraints, MediaDeviceInfo,
    MediaStream, MediaStreamConstraints, MediaStreamTrack, RtcConfiguration,
};

pub use self::line::{Line, LineState, Slot};
use self::{
    detour::Detour,
    line::Tracks,
    tones::{Tone, Tune},
};
use crate::{
    api, dom, outside,
    recorder::{Ear, Refused, media, silence},
    route::Route,
    state::App,
};

/// The call this device is in. There is one at most.
#[derive(Clone, Copy)]
pub struct Talk {
    app: App,
    pub chat: ChatId,
    /// This device in the call.
    pub seat: SeatId,
    /// What I send right now.
    pub on: RwSignal<Sending>,
    pub loud: RwSignal<bool>,
    /// In a corner, so that I can go on chatting.
    pub small: RwSignal<bool>,
    pub lines: RwSignal<Vec<Line>>,
    pub camera: RwSignal<Option<MediaStream>, LocalStorage>,
    pub screen: RwSignal<Option<MediaStream>, LocalStorage>,
    mic: StoredValue<Option<MediaStream>, LocalStorage>,
    ear: StoredValue<Option<Ear>, LocalStorage>,
    /// Known once the server has let me in.
    call: StoredValue<Option<CallId>>,
    way: StoredValue<Option<RtcConfiguration>, LocalStorage>,
    /// The server passes on what cannot go directly.
    through_server: StoredValue<bool>,
    detour: StoredValue<Option<Detour>, LocalStorage>,
    /// Plays what comes that way. Made right at the click, because phones let nothing make a sound that nobody asked for.
    speaker: StoredValue<Option<AudioContext>, LocalStorage>,
    /// What others said before that.
    early: StoredValue<Vec<(SeatId, Signal)>>,
    /// The server has counted me in.
    seated: StoredValue<bool>,
    selfie: StoredValue<bool>,
    tone: StoredValue<Option<Tone>, LocalStorage>,
    clock: StoredValue<Option<IntervalHandle>, LocalStorage>,
}

impl PartialEq for Talk {
    fn eq(&self, other: &Self) -> bool {
        self.seat == other.seat
    }
}

/// A camera or microphone to choose from.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub camera: bool,
}

impl App {
    /// Calls everybody in a chat, or joins the call that is going on there.
    pub fn start_call(self, chat: ChatId, video: bool) {
        if let Some(talk) = self.talk.get_untracked() {
            if talk.chat == chat {
                return talk.small.set(false);
            }
            talk.hang_up();
        }
        let talk = self.rooted(|| Talk::new(self, chat));
        talk.speaker.set_value(loudspeaker());
        self.talk.set(Some(talk));
        spawn_local(talk.begin(video));
    }

    /// Does not want to talk now.
    pub fn decline_call(self, call: &Call) {
        let id = call.id;
        self.hush_call(id);
        spawn_local(async move {
            let _ = api::act("POST", &format!("/calls/{id}/decline")).await;
        });
    }

    /// This call does not ring here any more.
    pub fn hush_call(self, id: CallId) {
        self.hushed.update(|h| {
            h.insert(id);
        });
    }

    /// A call that rings right now, on this device.
    pub fn ringing(self) -> Option<Call> {
        let me = self.my_id();
        self.calls.with(|calls| {
            calls
                .values()
                .filter(|c| c.answered_at.is_none() && c.started_by != me)
                .filter(|c| c.seats.iter().all(|s| s.user.id != me))
                .filter(|c| self.hushed.with(|h| !h.contains(&c.id)))
                .find(|c| {
                    let room = self.room(c.chat_id);
                    room.is_some_and(|r| r.chat.with(|c| c.kind == ChatKind::Direct && !c.muted))
                })
                .cloned()
        })
    }

    /// Asks which calls are going on, after connecting.
    pub async fn load_calls(self) {
        let Ok(calls) = api::get::<Vec<Call>>("/calls").await else { return };
        let gone: Vec<ChatId> = self.calls.with_untracked(|old| {
            old.keys().filter(|id| calls.iter().all(|c| c.chat_id != **id)).copied().collect()
        });
        for chat in gone {
            self.on_call(chat, None);
        }
        for call in calls {
            self.on_call(call.chat_id, Some(call));
        }
    }

    pub fn on_call(self, chat: ChatId, call: Option<Call>) {
        let before = self.calls.with_untracked(|calls| calls.get(&chat).cloned());
        if let Some(call) = &call
            && before.as_ref().is_none_or(|b| b.id != call.id)
        {
            self.expect_ringing(call.clone());
        }
        if call.as_ref().is_none_or(|c| c.answered_at.is_some())
            && before.as_ref().is_some_and(|b| b.answered_at.is_none())
        {
            outside::clear(format!("call-{chat}"));
        }
        self.calls.update(|calls| {
            match &call {
                Some(call) => calls.insert(chat, call.clone()),
                None => calls.remove(&chat),
            };
        });
        if let Some(talk) = self.talk.get_untracked().filter(|t| t.chat == chat) {
            talk.on_call(call, before);
        }
    }

    /// It rings for a while. Later calls to this device begin with silence.
    fn expect_ringing(self, call: Call) {
        let left = RING_SECONDS * 1_000 - (dom::now() - call.started_at);
        if left <= 0 {
            return self.hush_call(call.id);
        }
        let id = call.id;
        dom::later(left as u64, move || self.hush_call(id));
        let rings = untrack(|| self.ringing()).is_some_and(|c| c.id == id);
        if rings && document().hidden() && !outside::hears() && crate::prefs::alerts() {
            let name = call.seats.first().map(|s| s.user.name.clone()).unwrap_or_default();
            let what = if call.video { t!("Incoming video call") } else { t!("Incoming call") };
            outside::show(self, &name, what, &format!("call-{}", call.chat_id), Route::chat(call.chat_id).href());
        }
    }

    pub fn on_signal(self, call: CallId, from: SeatId, to: SeatId, signal: Signal) {
        if let Some(talk) = self.talk.get_untracked().filter(|t| t.seat == to) {
            talk.hear(call, from, signal);
        }
    }

    /// Plays while it rings here. Has to be called once.
    pub fn ring_out_loud(self) {
        let tone = StoredValue::new_local(None::<Tone>);
        let rings = Memo::new(move |_| self.ringing().map(|c| c.id));
        Effect::new(move |_| {
            let busy = self.talk.with(Option::is_some);
            tone.set_value(rings.get().filter(|_| !busy).and_then(|_| Tone::play(Tune::Incoming)));
        });
    }
}

impl Talk {
    fn new(app: App, chat: ChatId) -> Self {
        Self {
            app,
            chat,
            seat: Uuid::new_v4(),
            on: RwSignal::new(Sending::default()),
            loud: RwSignal::new(false),
            small: RwSignal::new(false),
            lines: RwSignal::new(Vec::new()),
            camera: RwSignal::new_local(None),
            screen: RwSignal::new_local(None),
            mic: StoredValue::new_local(None),
            ear: StoredValue::new_local(None),
            call: StoredValue::new(None),
            way: StoredValue::new_local(None),
            through_server: StoredValue::new(false),
            detour: StoredValue::new_local(None),
            speaker: StoredValue::new_local(None),
            early: StoredValue::new(Vec::new()),
            seated: StoredValue::new(false),
            selfie: StoredValue::new(true),
            tone: StoredValue::new_local(None),
            clock: StoredValue::new_local(None),
        }
    }

    fn is_current(self) -> bool {
        self.app.talk.get_untracked() == Some(self)
    }

    /// The call as the server describes it.
    pub fn facts(self) -> Option<Call> {
        self.app.calls.with(|calls| calls.get(&self.chat).cloned())
    }

    async fn begin(self, video: bool) {
        // The microphone comes first, so that nobody is called in vain.
        match media(&microphone()).await {
            Ok(stream) => {
                if !self.is_current() {
                    return silence(&stream);
                }
                self.set_mic(stream);
            }
            Err(Refused::NoMicrophone) => {
                self.app.toast(t!("No microphone was found, so nobody can hear you").into(), true, None);
            }
            Err(refused) => {
                self.app.toast(no_sound(refused).into(), true, None);
                return self.close();
            }
        }
        if video {
            self.camera_on().await;
        }
        if self.is_current() {
            self.join().await;
        }
    }

    async fn join(self) {
        let on = self.on.get_untracked();
        let request = JoinCall { seat: self.seat, video: on.camera, on };
        let joined = api::post::<JoinedCall>(&format!("/chats/{}/call", self.chat), &request).await;
        let joined = match joined {
            Ok(joined) => joined,
            Err(error) => {
                self.app.complain(&error);
                return self.close();
            }
        };
        let id = joined.call.id;
        if !self.is_current() {
            return self.tell_server(id);
        }
        self.call.set_value(Some(id));
        self.way.set_value(way(&joined));
        self.through_server.set_value(joined.through_server);
        if let Some(detour) = self.way_around() {
            detour.prepare();
        }
        self.app.hush_call(id);
        let others: Vec<SeatId> = joined.call.seats.iter().map(|s| s.id).filter(|s| *s != self.seat).collect();
        let rings = joined.call.answered_at.is_none();
        self.app.on_call(self.chat, Some(joined.call));
        for seat in others {
            self.connect(seat, true);
        }
        for (from, signal) in self.early.try_update_value(std::mem::take).unwrap_or_default() {
            self.hear(id, from, signal);
        }
        if rings && self.is_direct() {
            self.tone.set_value(Tone::play(Tune::Outgoing));
        }
        self.start_clock();
    }

    pub fn is_direct(self) -> bool {
        self.app.room_now(self.chat).is_some_and(|r| r.chat.with_untracked(|c| c.kind == ChatKind::Direct))
    }

    fn start_clock(self) {
        if self.clock.with_value(Option::is_some) {
            return;
        }
        const TICKS: u32 = 5;
        let ticks = StoredValue::new(0u32);
        let clock = set_interval_with_handle(
            move || {
                let now = ticks.get_value();
                ticks.set_value(now + 1);
                if now.is_multiple_of(BEAT_SECONDS * TICKS) {
                    self.app.send_frame(ClientFrame::InCall { seat: self.seat });
                }
                self.look_after_lines();
                let level = self.ear.with_value(|ear| ear.as_ref().map_or(0.0, Ear::level));
                let loud = level > 0.18 && self.on.with_untracked(|on| on.sound);
                if self.loud.get_untracked() != loud {
                    self.loud.set(loud);
                }
            },
            Duration::from_millis(1_000 / u64::from(TICKS)),
        );
        self.clock.set_value(clock.ok());

        let id = self.call.get_value();
        dom::later(RING_SECONDS as u64 * 1_000, move || {
            let alone = self.app.calls.with_untracked(|calls| {
                calls.get(&self.chat).is_some_and(|c| Some(c.id) == id && c.answered_at.is_none())
            });
            if alone && self.is_direct() && self.is_current() {
                self.hang_up();
                self.app.say(t!("Nobody answered"));
            }
        });
    }

    // ---- Lines ----

    /// Has to be called five times per second.
    fn look_after_lines(self) {
        for line in self.lines.get_untracked() {
            let around = self.detour.with_value(|d| d.as_ref().is_some_and(|d| d.is_on(line.seat)));
            match line.state.get_untracked() {
                LineState::Open if around => self.detour.with_value(|d| {
                    if let Some(detour) = d {
                        detour.release(line.seat);
                    }
                }),
                LineState::Open => line.listen(),
                _ => {
                    line.tend();
                    if !around
                        && line.is_late()
                        && let Some(detour) = self.way_around()
                    {
                        detour.invite(&line);
                    }
                }
            }
        }
        self.detour.with_value(|detour| {
            if let Some(detour) = detour {
                detour.tick();
            }
        });
    }

    /// The way through the server, if it offers one. Whoever finds no direct line takes it, until there is one.
    fn way_around(self) -> Option<Detour> {
        let call = self.call.get_value().filter(|_| self.through_server.get_value())?;
        if self.detour.with_value(Option::is_none) {
            let speaker = self.speaker.get_value().or_else(loudspeaker)?;
            let find = move |seat| self.lines.with_untracked(|l| l.iter().find(|l| l.seat == seat).cloned());
            self.detour.set_value(Some(Detour::new(call, self.seat, speaker, self.tracks(), find)));
        }
        self.detour.get_value()
    }

    fn connect(self, to: SeatId, offers: bool) -> Option<Line> {
        let call = self.call.get_value()?;
        let made = self.way.with_value(|way| {
            way.as_ref().map(|way| Line::new(call, (self.seat, to), offers, way, self.tracks()))
        })?;
        match made {
            Ok(line) => {
                self.lines.update(|lines| {
                    lines.retain(|l| l.seat != to);
                    lines.push(line.clone());
                });
                self.tune();
                Some(line)
            }
            Err(error) => {
                leptos::logging::warn!("no line in a call: {error:?}");
                None
            }
        }
    }

    fn tracks(self) -> Tracks {
        let audio = |s: &MediaStream| s.get_audio_tracks().get(0).dyn_into().ok();
        let video = |s: &MediaStream| s.get_video_tracks().get(0).dyn_into().ok();
        [
            self.mic.with_value(|s| s.as_ref().and_then(audio)),
            self.camera.with_untracked(|s| s.as_ref().and_then(video)),
            self.screen.with_untracked(|s| s.as_ref().and_then(video)),
            self.screen.with_untracked(|s| s.as_ref().and_then(audio)),
        ]
    }

    fn tune(self) {
        self.lines.with_untracked(|lines| lines.iter().for_each(|line| line.limit(lines.len())));
    }

    fn hear(self, call: CallId, from: SeatId, signal: Signal) {
        if self.call.get_value() != Some(call) {
            // The server lets the others know about me a moment before it tells me about them.
            return self.early.update_value(|early| early.push((from, signal)));
        }
        let known = self.lines.with_untracked(|lines| lines.iter().find(|l| l.seat == from).cloned());
        let line = match (known, &signal) {
            (Some(line), _) => Some(line),
            (None, Signal::Offer { .. }) => self.connect(from, false),
            (None, _) => None,
        };
        if let Some(line) = line {
            line.hear(signal);
        }
    }

    fn on_call(self, call: Option<Call>, before: Option<Call>) {
        let Some(call) = call else {
            if self.call.get_value().is_none() {
                return;
            }
            let unanswered = before.is_some_and(|b| b.answered_at.is_none());
            Tone::once(Tune::Over);
            self.close();
            if unanswered {
                self.app.say(t!("They cannot talk right now"));
            }
            return;
        };
        if call.answered_at.is_some() {
            self.tone.set_value(None);
        }
        let gone: Vec<Line> = self.lines.with_untracked(|lines| {
            lines.iter().filter(|l| call.seats.iter().all(|s| s.id != l.seat)).cloned().collect()
        });
        if !gone.is_empty() {
            gone.iter().for_each(|line| self.part_with(line));
            self.lines.update(|lines| lines.retain(|l| gone.iter().all(|g| g.seat != l.seat)));
            self.tune();
        }
        if call.seats.iter().any(|s| s.id == self.seat) {
            self.seated.set_value(true);
        } else if self.seated.get_value() {
            // The network was gone for so long that the server gave up on this device. Begin again.
            self.seated.set_value(false);
            self.end_lines();
            spawn_local(self.join());
        }
    }

    fn part_with(self, line: &Line) {
        line.close();
        self.detour.with_value(|detour| {
            if let Some(detour) = detour.as_ref().filter(|detour| detour.is_on(line.seat)) {
                detour.release(line.seat);
            }
        });
    }

    fn end_lines(self) {
        self.lines.with_untracked(|lines| lines.iter().for_each(Line::close));
        self.lines.set(Vec::new());
        if let Some(detour) = self.detour.try_update_value(Option::take).flatten() {
            detour.close();
        }
    }

    // ---- What I send ----

    fn give(self, slot: Slot, track: Option<MediaStreamTrack>) {
        self.lines.with_untracked(|lines| lines.iter().for_each(|line| line.give(slot, track.clone())));
        self.detour.with_value(|detour| {
            if let Some(detour) = detour {
                detour.give(slot, track);
            }
        });
        self.tune();
    }

    /// Tells the others what to expect from me.
    fn changed(self, change: impl FnOnce(&mut Sending)) {
        self.on.update(change);
        let Some(call) = self.call.get_value() else { return };
        let on = self.on.get_untracked();
        spawn_local(async move {
            let _ = api::patch::<()>(&format!("/calls/{call}/seats/{}", self.seat), &on).await;
        });
    }

    fn set_mic(self, stream: MediaStream) {
        self.ear.set_value(Ear::new(&stream).ok());
        let old = self.mic.try_update_value(|mic| mic.replace(stream)).flatten();
        if let Some(old) = old {
            silence(&old);
        }
        self.give(Slot::Voice, self.tracks()[Slot::Voice as usize].clone());
        if !self.on.with_untracked(|on| on.sound) {
            self.changed(|on| on.sound = true);
        }
    }

    pub fn toggle_sound(self) {
        let Some(track) = self.tracks()[Slot::Voice as usize].clone() else {
            // There was no microphone at first. Maybe there is one now.
            return spawn_local(self.new_mic());
        };
        let on = !track.enabled();
        track.set_enabled(on);
        self.changed(|sending| sending.sound = on);
    }

    async fn new_mic(self) {
        match media(&microphone()).await {
            Ok(stream) if self.is_current() => self.set_mic(stream),
            Ok(stream) => silence(&stream),
            Err(refused) => self.app.toast(no_sound(refused).into(), true, None),
        }
    }

    pub fn toggle_camera(self) {
        if self.on.with_untracked(|on| on.camera) {
            if let Some(stream) = self.camera.get_untracked() {
                silence(&stream);
            }
            self.camera.set(None);
            self.give(Slot::Camera, None);
            self.changed(|on| on.camera = false);
        } else {
            spawn_local(self.camera_on());
        }
    }

    async fn camera_on(self) {
        let facing = if self.selfie.get_value() { "user" } else { "environment" };
        let mut wanted = json!({
            "width": { "ideal": 1280 }, "height": { "ideal": 720 }, "frameRate": { "ideal": 30 }, "facingMode": facing,
        });
        if let Some(id) = dom::recall("camera") {
            wanted["deviceId"] = json!({ "ideal": id });
        }
        let stream = match media(&constraints(json!({ "video": wanted }))).await {
            Ok(stream) => stream,
            Err(refused) => {
                let why = match refused {
                    Refused::NoMicrophone => t!("No camera was found"),
                    Refused::NotAllowed => {
                        t!("Hubbub may not use the camera. You can allow it next to the address of this page")
                    }
                    Refused::Broken => t!("The camera did not start. Maybe another app is using it"),
                    other => other.why(),
                };
                return self.app.toast(why.into(), true, None);
            }
        };
        if !self.is_current() {
            return silence(&stream);
        }
        if let Some(old) = self.camera.get_untracked() {
            silence(&old);
        }
        self.camera.set(Some(stream));
        self.give(Slot::Camera, self.tracks()[Slot::Camera as usize].clone());
        self.changed(|on| on.camera = true);
    }

    /// From the front camera of a phone to the one on its back.
    pub fn flip_camera(self) {
        self.selfie.update_value(|selfie| *selfie = !*selfie);
        dom::forget("camera");
        spawn_local(self.camera_on());
    }

    pub fn is_selfie(self) -> bool {
        self.selfie.get_value()
    }

    pub fn toggle_screen(self) {
        if self.on.with_untracked(|on| on.screen) {
            self.screen_off();
        } else {
            spawn_local(self.screen_on());
        }
    }

    async fn screen_on(self) {
        let Ok(devices) = window().navigator().media_devices() else { return };
        let wanted = DisplayMediaStreamConstraints::new();
        wanted.set_video_bool(true);
        wanted.set_audio_bool(true);
        let Ok(asked) = devices.get_display_media_with_constraints(&wanted) else { return };
        // They closed the window where the browser asks what to share.
        let Ok(stream) = JsFuture::from(asked).await.map(JsCast::unchecked_into::<MediaStream>) else { return };
        if !self.is_current() {
            return silence(&stream);
        }
        self.screen.set(Some(stream));
        let tracks = self.tracks();
        if let Some(track) = &tracks[Slot::Screen as usize] {
            // The browser has a button of its own to stop.
            let ended = Closure::once_into_js(move || {
                if self.is_current() {
                    self.screen_off();
                }
            });
            track.set_onended(Some(ended.unchecked_ref()));
        }
        self.give(Slot::Screen, tracks[Slot::Screen as usize].clone());
        self.give(Slot::ScreenSound, tracks[Slot::ScreenSound as usize].clone());
        self.changed(|on| on.screen = true);
    }

    fn screen_off(self) {
        if let Some(stream) = self.screen.get_untracked() {
            silence(&stream);
        }
        self.screen.set(None);
        self.give(Slot::Screen, None);
        self.give(Slot::ScreenSound, None);
        self.changed(|on| on.screen = false);
    }

    /// The cameras and microphones of this device.
    pub async fn devices(self) -> Vec<Device> {
        let Ok(devices) = window().navigator().media_devices() else { return Vec::new() };
        let Ok(asked) = devices.enumerate_devices() else { return Vec::new() };
        let Ok(found) = JsFuture::from(asked).await else { return Vec::new() };
        js_sys::Array::from(&found)
            .iter()
            .map(JsCast::unchecked_into::<MediaDeviceInfo>)
            .filter_map(|d| {
                let kind = Reflect::get(&d, &"kind".into()).ok()?.as_string()?;
                let camera = match kind.as_str() {
                    "videoinput" => true,
                    "audioinput" => false,
                    _ => return None,
                };
                Some(Device { id: d.device_id(), name: d.label(), camera })
            })
            .filter(|d| !d.id.is_empty() && d.id != "communications")
            .collect()
    }

    pub fn choose(self, device: &Device) {
        dom::remember(if device.camera { "camera" } else { "mic" }, &device.id);
        if !device.camera {
            spawn_local(self.new_mic());
        } else if self.on.with_untracked(|on| on.camera) {
            spawn_local(self.camera_on());
        }
    }

    // ---- The end ----

    pub fn hang_up(self) {
        let call = self.call.get_value();
        Tone::once(Tune::Over);
        self.close();
        if let Some(call) = call {
            self.tell_server(call);
        }
    }

    fn tell_server(self, call: CallId) {
        let request = LeaveCall { seat: self.seat };
        spawn_local(async move {
            let _ = api::post::<()>(&format!("/calls/{call}/leave"), &request).await;
        });
    }

    /// The page is about to go away, so there is no time for an ordinary request.
    pub fn vanish(self) {
        let Some(call) = self.call.get_value() else { return };
        let options = BlobPropertyBag::new();
        options.set_type("application/json");
        let body = serde_json::to_string(&LeaveCall { seat: self.seat }).unwrap_or_default();
        if let Ok(body) = Blob::new_with_str_sequence_and_options(&js_sys::Array::of1(&body.into()), &options) {
            let _ =
                window().navigator().send_beacon_with_opt_blob(&format!("/api/calls/{call}/leave"), Some(&body));
        }
    }

    /// Turns everything off on this device.
    fn close(self) {
        if let Some(clock) = self.clock.try_update_value(Option::take).flatten() {
            clock.clear();
        }
        self.tone.set_value(None);
        self.ear.set_value(None);
        self.end_lines();
        if let Some(speaker) = self.speaker.try_update_value(Option::take).flatten() {
            let _ = speaker.close();
        }
        let mic = self.mic.try_update_value(Option::take).flatten();
        for stream in [mic, self.camera.get_untracked(), self.screen.get_untracked()].into_iter().flatten() {
            silence(&stream);
        }
        self.camera.set(None);
        self.screen.set(None);
        if self.is_current() {
            self.app.talk.set(None);
        }
    }
}

/// Why there is no sound from here.
fn no_sound(refused: Refused) -> &'static str {
    match refused {
        Refused::Broken => t!("The microphone did not start. Maybe another app is using it"),
        other => other.why(),
    }
}

fn constraints(wanted: Value) -> MediaStreamConstraints {
    js_sys::JSON::parse(&wanted.to_string()).unwrap_or(JsValue::NULL).unchecked_into()
}

fn microphone() -> MediaStreamConstraints {
    // Everything that this device plays has to be taken out again, not only what came over a direct line. Browsers that do
    // not know the difference take it for a yes.
    let echo = if outside::is_android() { json!({ "ideal": "all" }) } else { json!(true) };
    let mut wanted = json!({ "echoCancellation": echo, "noiseSuppression": true, "autoGainControl": true });
    if let Some(id) = dom::recall("mic") {
        wanted["deviceId"] = json!({ "ideal": id });
    }
    constraints(json!({ "audio": wanted }))
}

/// Has to be called right from a click.
fn loudspeaker() -> Option<AudioContext> {
    let options = AudioContextOptions::new();
    options.set_latency_hint(&"interactive".into());
    // Firefox refuses a microphone that runs at another rate. Then `sound.js` converts.
    if !window().navigator().user_agent().unwrap_or_default().contains("Firefox") {
        options.set_sample_rate(48_000.0);
    }
    let speaker = AudioContext::new_with_context_options(&options).or_else(|_| AudioContext::new()).ok()?;
    let _ = speaker.resume();
    Some(speaker)
}

/// How to look for a way to the others.
fn way(joined: &JoinedCall) -> Option<RtcConfiguration> {
    let text = json!({
        "iceServers": joined.ice,
        "iceTransportPolicy": if joined.relay_only { "relay" } else { "all" },
        "bundlePolicy": "max-bundle",
    });
    js_sys::JSON::parse(&text.to_string()).ok().map(JsCast::unchecked_into)
}

/// Whether this browser can make calls at all.
pub fn can_call() -> bool {
    Reflect::has(&window(), &"RTCPeerConnection".into()).unwrap_or(false)
}

/// Phones cannot share their screen.
pub fn can_share_screen() -> bool {
    window().navigator().media_devices().is_ok_and(|devices| {
        !devices.is_undefined() && Reflect::has(&devices, &"getDisplayMedia".into()).unwrap_or(false)
    })
}
