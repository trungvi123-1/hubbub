//! The direct line to one other device in a call. Sound and pictures on it are encrypted between the two.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use futures_channel::mpsc;
use futures_util::StreamExt;
use hubbub_protocol::call::{CallId, Candidate, SeatId, SendSignal, Signal};
use js_sys::{Array, Reflect};
use leptos::{prelude::*, task::spawn_local};
use send_wrapper::SendWrapper;
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    MediaStream, MediaStreamTrack, MessageEvent, RtcConfiguration, RtcDataChannel, RtcDataChannelInit,
    RtcIceCandidateInit, RtcOfferOptions, RtcPeerConnection, RtcPeerConnectionIceEvent, RtcPeerConnectionState,
    RtcRtpTransceiver, RtcRtpTransceiverDirection, RtcRtpTransceiverInit, RtcSdpType, RtcSessionDescriptionInit,
};

use super::{
    check::{Check, Pictures, fingerprint},
    detour::Around,
};
use crate::{api, dom};

/// After so many failures in a row, the network does not allow it.
const TRIES: u32 = 4;

/// Every line has the same four places from the start. Turning a camera on only puts something into its place, so nothing
/// has to be agreed on again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Voice,
    Camera,
    Screen,
    /// What the shared screen plays.
    ScreenSound,
}

impl Slot {
    pub const ALL: [Self; 4] = [Self::Voice, Self::Camera, Self::Screen, Self::ScreenSound];

    fn kind(self) -> &'static str {
        match self {
            Self::Voice | Self::ScreenSound => "audio",
            Self::Camera | Self::Screen => "video",
        }
    }
}

/// What I send, one place for each [`Slot`].
pub type Tracks = [Option<MediaStreamTrack>; 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineState {
    Connecting,
    Open,
    /// It broke, and a new way is being looked for.
    Broken,
}

/// What comes in, one stream for each [`Slot`].
#[derive(Clone)]
pub struct Incoming(SendWrapper<Rc<[MediaStream; 4]>>);

impl Incoming {
    pub fn get(&self, slot: Slot) -> MediaStream {
        self.0[slot as usize].clone()
    }
}

#[derive(Clone)]
pub struct Line {
    pub seat: SeatId,
    pub state: ArcRwSignal<LineState>,
    pub incoming: ArcRwSignal<Option<Incoming>>,
    /// Somebody is speaking at the other end.
    pub loud: ArcRwSignal<bool>,
    /// What both ends see when nobody sits in between.
    pub pictures: ArcRwSignal<Option<Pictures>>,
    /// What comes through the server, while there is no direct line.
    pub around: ArcRwSignal<Option<Around>>,
    inner: SendWrapper<Rc<Inner>>,
}

struct Inner {
    connection: RtcPeerConnection,
    /// Whoever came later makes the offers. The other end only answers.
    offers: bool,
    slots: RefCell<Vec<RtcRtpTransceiver>>,
    mine: RefCell<Tracks>,
    state: ArcRwSignal<LineState>,
    /// Since when it is like that.
    since: Cell<i64>,
    /// How often in a row a new way was looked for in vain.
    tries: Cell<u32>,
    incoming: ArcRwSignal<Option<Incoming>>,
    /// What the other device says, one thing after the other.
    inbox: mpsc::UnboundedSender<Signal>,
    outbox: mpsc::UnboundedSender<Signal>,
    /// Ways to reach this device that the other one does not know yet.
    ways: RefCell<Vec<Candidate>>,
    /// Ways to reach the other device that came too early.
    early: RefCell<Vec<Candidate>>,
    asked_at: Cell<i64>,
    /// Goes up with every new limit, so that an old one does not come back.
    limits: Cell<u32>,
    /// Only for comparing the pictures.
    channel: RtcDataChannel,
    check: RefCell<Check>,
    compared: Cell<Option<Pictures>>,
    pictures: ArcRwSignal<Option<Pictures>>,
    _on_open: Closure<dyn FnMut()>,
    _on_message: Closure<dyn FnMut(MessageEvent)>,
    _on_way: Closure<dyn FnMut(RtcPeerConnectionIceEvent)>,
    _on_state: Closure<dyn FnMut()>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.close();
    }
}

impl Line {
    pub fn new(
        call: CallId,
        (from, to): (SeatId, SeatId),
        offers: bool,
        way: &RtcConfiguration,
        mine: Tracks,
    ) -> Result<Self, JsValue> {
        let connection = RtcPeerConnection::new_with_configuration(way)?;
        // Both ends make it themselves, so it is there from the start.
        let options = RtcDataChannelInit::new();
        options.set_negotiated(true);
        options.set_id(0);
        let channel = connection.create_data_channel_with_data_channel_dict("check", &options);
        let (inbox, mut heard) = mpsc::unbounded();
        let (outbox, mut said) = mpsc::unbounded();
        let inner = Rc::new_cyclic(|this: &Weak<Inner>| {
            let on_way = Closure::<dyn FnMut(RtcPeerConnectionIceEvent)>::new({
                let this = this.clone();
                move |event: RtcPeerConnectionIceEvent| {
                    if let (Some(this), Some(way)) = (this.upgrade(), event.candidate()) {
                        this.found(Candidate {
                            candidate: way.candidate(),
                            mid: way.sdp_mid(),
                            line: way.sdp_m_line_index(),
                        });
                    }
                }
            });
            let on_state = Closure::<dyn FnMut()>::new({
                let this = this.clone();
                move || {
                    if let Some(this) = this.upgrade() {
                        this.changed();
                    }
                }
            });
            let on_open = Closure::<dyn FnMut()>::new({
                let this = this.clone();
                move || {
                    if let Some(this) = this.upgrade()
                        && let Some(first) = this.check.borrow().begin()
                    {
                        let _ = this.channel.send_with_str(&first);
                    }
                }
            });
            let on_message = Closure::<dyn FnMut(MessageEvent)>::new({
                let this = this.clone();
                move |event: MessageEvent| {
                    if let (Some(this), Some(text)) = (this.upgrade(), event.data().as_string()) {
                        this.compare(&text);
                    }
                }
            });
            channel.set_onopen(Some(on_open.as_ref().unchecked_ref()));
            channel.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
            connection.set_onicecandidate(Some(on_way.as_ref().unchecked_ref()));
            connection.set_onconnectionstatechange(Some(on_state.as_ref().unchecked_ref()));
            Inner {
                connection,
                offers,
                slots: RefCell::default(),
                mine: RefCell::new(mine),
                state: ArcRwSignal::new(LineState::Connecting),
                since: Cell::new(dom::now()),
                tries: Cell::new(0),
                incoming: ArcRwSignal::new(None),
                inbox,
                outbox,
                ways: RefCell::default(),
                early: RefCell::default(),
                asked_at: Cell::new(0),
                limits: Cell::new(0),
                channel,
                check: RefCell::new(Check::new(offers)),
                compared: Cell::new(None),
                pictures: ArcRwSignal::new(None),
                _on_open: on_open,
                _on_message: on_message,
                _on_way: on_way,
                _on_state: on_state,
            }
        });

        spawn_local(async move {
            while let Some(signal) = said.next().await {
                if !post(call, &SendSignal { from, to, signal }).await {
                    break;
                }
            }
        });
        let this = Rc::downgrade(&inner);
        spawn_local(async move {
            while let Some(signal) = heard.next().await {
                let Some(this) = this.upgrade() else { break };
                if let Err(error) = this.take(signal).await {
                    leptos::logging::warn!("a call could not go on: {error:?}");
                }
            }
        });
        if offers {
            inner.furnish()?;
            spawn_local(inner.clone().offer(false));
        }
        Ok(Self {
            seat: to,
            state: inner.state.clone(),
            incoming: inner.incoming.clone(),
            loud: ArcRwSignal::new(false),
            pictures: inner.pictures.clone(),
            around: ArcRwSignal::new(None),
            inner: SendWrapper::new(inner),
        })
    }

    /// Whether this end came later and makes the offers.
    pub fn offers(&self) -> bool {
        self.inner.offers
    }

    /// It should have come about by now, or it broke. High time for another way.
    pub fn is_late(&self) -> bool {
        let patience = match self.state.get_untracked() {
            LineState::Open => return false,
            LineState::Connecting => 1_500,
            LineState::Broken => 700,
        };
        dom::now() - self.inner.since.get() > patience
    }

    /// Networks change. So every now and then it is worth another try, even after many failures.
    pub fn tend(&self) {
        const EVERY: i64 = 45_000;
        let inner = &self.inner;
        if self.state.get_untracked() != LineState::Open && dom::now() - inner.asked_at.get() > EVERY {
            inner.tries.set(0);
            inner.mend();
        }
    }

    /// Shows the pictures that belong to the direct line, and not the ones from the way around.
    pub fn trust_direct(&self) {
        self.pictures.set(self.inner.compared.get());
    }

    pub fn hear(&self, signal: Signal) {
        let _ = self.inner.inbox.unbounded_send(signal);
    }

    /// Puts something else into one of the places.
    pub fn give(&self, slot: Slot, track: Option<MediaStreamTrack>) {
        self.inner.mine.borrow_mut()[slot as usize] = track.clone();
        if let Some(place) = self.inner.slots.borrow().get(slot as usize) {
            let _ = place.sender().replace_track(track.as_ref());
        }
    }

    /// With many people, every one of them gets a smaller picture. Otherwise phones and networks cannot keep up.
    pub fn limit(&self, people: usize) {
        self.inner.limits.set(self.inner.limits.get() + 1);
        let (bits, smaller) = match people {
            0..=1 => (1_800_000, 1.0),
            2..=3 => (700_000, 1.5),
            _ => (300_000, 3.0),
        };
        self.set_limit(Slot::Camera, bits, smaller);
        self.set_limit(Slot::Screen, if people < 4 { 2_500_000 } else { 1_200_000 }, 1.0);
    }

    fn set_limit(&self, slot: Slot, bits: u32, smaller: f64) {
        let Some(sender) = self.inner.slots.borrow().get(slot as usize).map(RtcRtpTransceiver::sender) else {
            return;
        };
        let (inner, turn) = (self.inner.clone(), self.inner.limits.get());
        spawn_local(async move {
            // The browser refuses while it is still busy with the last change.
            for wait in [0, 300, 1_500] {
                if wait > 0 {
                    dom::sleep(wait).await;
                }
                if inner.limits.get() != turn {
                    return;
                }
                let parameters = sender.get_parameters();
                let Some(encodings) = parameters.get_encodings() else { return };
                let Some(first) = Array::from(&encodings).iter().next().filter(|e| e.is_object()) else { return };
                let _ = Reflect::set(&first, &"maxBitrate".into(), &bits.into());
                let _ = Reflect::set(&first, &"scaleResolutionDownBy".into(), &smaller.into());
                if JsFuture::from(sender.set_parameters_with_parameters(&parameters)).await.is_ok() {
                    return;
                }
            }
        });
    }

    /// Looks whether somebody speaks at the other end.
    pub fn listen(&self) {
        let slots = self.inner.slots.borrow();
        let level = slots.first().and_then(|voice| {
            let source = Array::from(&voice.receiver().get_synchronization_sources()).get(0);
            Reflect::get(&source, &"audioLevel".into()).ok()?.as_f64()
        });
        let loud = level.is_some_and(|level| level > 0.015);
        if self.loud.get_untracked() != loud {
            self.loud.set(loud);
        }
    }

    pub fn close(&self) {
        self.inner.close();
    }
}

/// Tells the other device something. Returns `false` when the call is over.
async fn post(call: CallId, signal: &SendSignal) -> bool {
    for wait in [500, 1_000, 2_000, 4_000, 8_000, 0] {
        match api::post::<()>(&format!("/calls/{call}/signal"), signal).await {
            Ok(()) => return true,
            Err(error) if error.code == api::OFFLINE && wait > 0 => dom::sleep(wait).await,
            Err(_) => return false,
        }
    }
    false
}

impl Inner {
    /// Makes the four places, before the first offer.
    fn furnish(&self) -> Result<(), JsValue> {
        let both = RtcRtpTransceiverInit::new();
        both.set_direction(RtcRtpTransceiverDirection::Sendrecv);
        for slot in Slot::ALL {
            self.connection.add_transceiver_with_str_and_init(slot.kind(), &both);
        }
        self.move_in()
    }

    /// Takes the places that are there now, for what I send and what comes in.
    fn move_in(&self) -> Result<(), JsValue> {
        let slots: Vec<RtcRtpTransceiver> =
            self.connection.get_transceivers().iter().map(JsCast::unchecked_into).collect();
        if slots.len() < Slot::ALL.len() {
            return Err("the other device speaks another language".into());
        }
        let mut streams = Vec::new();
        for (place, track) in slots.iter().zip(self.mine.borrow().iter()) {
            place.set_direction(RtcRtpTransceiverDirection::Sendrecv);
            let _ = place.sender().replace_track(track.as_ref());
            let stream = MediaStream::new()?;
            stream.add_track(&place.receiver().track());
            streams.push(stream);
        }
        self.slots.replace(slots);
        if let Ok(streams) = <[MediaStream; 4]>::try_from(streams) {
            self.incoming.set(Some(Incoming(SendWrapper::new(Rc::new(streams)))));
        }
        Ok(())
    }

    async fn offer(self: Rc<Self>, again: bool) {
        self.asked_at.set(dom::now());
        let options = RtcOfferOptions::new();
        options.set_ice_restart(again);
        let made = JsFuture::from(self.connection.create_offer_with_rtc_offer_options(&options)).await;
        let Ok(made) = made else { return };
        match self.keep(RtcSdpType::Offer, &made).await {
            Ok(sdp) => self.say(Signal::Offer { sdp }),
            Err(error) => leptos::logging::warn!("no offer for a call: {error:?}"),
        }
    }

    /// Settles on my own half of the agreement and returns it as text.
    async fn keep(&self, kind: RtcSdpType, made: &JsValue) -> Result<String, JsValue> {
        let sdp = Reflect::get(made, &"sdp".into())?.as_string().unwrap_or_default();
        let half = RtcSessionDescriptionInit::new(kind);
        half.set_sdp(&sdp);
        JsFuture::from(self.connection.set_local_description(&half)).await?;
        Ok(sdp)
    }

    async fn accept(&self, kind: RtcSdpType, sdp: &str) -> Result<(), JsValue> {
        let half = RtcSessionDescriptionInit::new(kind);
        half.set_sdp(sdp);
        JsFuture::from(self.connection.set_remote_description(&half)).await?;
        for way in self.early.take() {
            self.try_way(way).await;
        }
        Ok(())
    }

    async fn try_way(&self, way: Candidate) {
        let init = RtcIceCandidateInit::new(&way.candidate);
        init.set_sdp_mid(way.mid.as_deref());
        init.set_sdp_m_line_index(way.line);
        // Some ways lead nowhere. One that works is enough.
        let _ =
            JsFuture::from(self.connection.add_ice_candidate_with_opt_rtc_ice_candidate_init(Some(&init))).await;
    }

    async fn take(&self, signal: Signal) -> Result<(), JsValue> {
        match signal {
            Signal::Offer { sdp } => {
                self.accept(RtcSdpType::Offer, &sdp).await?;
                if self.slots.borrow().is_empty() {
                    self.move_in()?;
                }
                let made = JsFuture::from(self.connection.create_answer()).await?;
                let sdp = self.keep(RtcSdpType::Answer, &made).await?;
                self.say(Signal::Answer { sdp });
            }
            Signal::Answer { sdp } => self.accept(RtcSdpType::Answer, &sdp).await?,
            Signal::Candidates { list } if self.connection.remote_description().is_none() => {
                self.early.borrow_mut().extend(list);
            }
            Signal::Candidates { list } => {
                for way in list {
                    self.try_way(way).await;
                }
            }
        }
        Ok(())
    }

    /// The other end says something about the pictures.
    fn compare(&self, text: &str) {
        let sdp = |half: Option<web_sys::RtcSessionDescription>| half.map(|half| half.sdp()).unwrap_or_default();
        let (mine, theirs) = (sdp(self.connection.local_description()), sdp(self.connection.remote_description()));
        let (Some(mine), Some(theirs)) = (fingerprint(&mine), fingerprint(&theirs)) else { return };
        let prints = if self.offers { (mine, theirs) } else { (theirs, mine) };
        let Some(step) = self.check.borrow_mut().hear(text, prints) else {
            self.compared.set(None);
            return self.pictures.set(None);
        };
        if let Some(reply) = step.say {
            let _ = self.channel.send_with_str(&reply);
        }
        if step.pictures.is_some() {
            self.compared.set(step.pictures);
            self.pictures.set(step.pictures);
        }
    }

    fn say(&self, signal: Signal) {
        let _ = self.outbox.unbounded_send(signal);
    }

    /// Several ways turn up at once, so they are sent together.
    fn found(self: &Rc<Self>, way: Candidate) {
        let first = self.ways.borrow().is_empty();
        self.ways.borrow_mut().push(way);
        if first {
            let this = Rc::downgrade(self);
            dom::later(80, move || {
                if let Some(this) = this.upgrade() {
                    let list = this.ways.take();
                    this.say(Signal::Candidates { list });
                }
            });
        }
    }

    fn turn(&self, state: LineState) {
        if self.state.get_untracked() != state {
            self.since.set(dom::now());
            self.state.set(state);
        }
    }

    fn changed(self: &Rc<Self>) {
        match self.connection.connection_state() {
            RtcPeerConnectionState::Connected => {
                self.tries.set(0);
                self.turn(LineState::Open);
            }
            RtcPeerConnectionState::Failed => {
                self.turn(LineState::Broken);
                self.mend();
            }
            // Often it comes back by itself.
            RtcPeerConnectionState::Disconnected => {
                self.turn(LineState::Broken);
                let this = Rc::downgrade(self);
                dom::later(3_000, move || {
                    if let Some(this) = this.upgrade()
                        && this.connection.connection_state() == RtcPeerConnectionState::Disconnected
                    {
                        this.mend();
                    }
                });
            }
            _ => {}
        }
    }

    /// Looks for a new way, for example after moving from Wi-Fi to the mobile network.
    fn mend(self: &Rc<Self>) {
        if !self.offers || dom::now() - self.asked_at.get() < 4_000 || self.tries.get() >= TRIES {
            return;
        }
        self.tries.set(self.tries.get() + 1);
        spawn_local(self.clone().offer(true));
        // Still nothing after a while: try once more.
        let this = Rc::downgrade(self);
        dom::later(9_000, move || {
            if let Some(this) = this.upgrade()
                && matches!(
                    this.connection.connection_state(),
                    RtcPeerConnectionState::Failed | RtcPeerConnectionState::Disconnected
                )
            {
                this.mend();
            }
        });
    }

    fn close(&self) {
        self.channel.set_onopen(None);
        self.channel.set_onmessage(None);
        self.connection.set_onicecandidate(None);
        self.connection.set_onconnectionstatechange(None);
        self.connection.close();
    }
}
