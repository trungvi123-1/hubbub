//! The way around: when two devices find no direct line to each other, their call goes through the server.
//!
//! That is common. Many mobile networks and some routers let nothing through but what a web page needs. So everything goes
//! over a WebSocket, which works wherever Hubbub itself does. The server cannot listen in, see [`super::seal`].

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    rc::{Rc, Weak},
};

use hubbub_protocol::{
    Uuid,
    call::{CallId, RelayAsk, RelayNews, SeatId, is_sound},
};
use js_sys::{Float32Array, Function, Object, Promise, Reflect, Uint8Array};
use leptos::{prelude::*, task::spawn_local};
use send_wrapper::SendWrapper;
use serde::{Deserialize, Serialize};
use wasm_bindgen::{JsCast, JsValue, closure::Closure, prelude::wasm_bindgen};
use wasm_bindgen_futures::JsFuture;
use web_sys::{AudioContext, BinaryType, HtmlCanvasElement, MediaStreamTrack, MessageEvent, WebSocket};

use super::{
    check::Check,
    line::{Line, Slot, Tracks},
    pace::{Aim, Gate, PICTURE, Pace, Report, SOUND},
    plain::{self, Packer},
    seal::{Identity, Label, Opened, Opener, Pair, Sealer},
};
use crate::dom;

/// Pictures are sent in pieces of this size, so that sound can go in between.
const PIECE: usize = 2_000;
/// The browser gets no more than this ahead of time. Nothing can overtake it there.
const AHEAD: u32 = 12_000;
/// Sound that would have to wait behind more than this comes too late anyway.
const STUCK: u32 = 24_000;
/// Pictures are only taken while the ones before have left within this time, in milliseconds like everything below.
const ROOM: f64 = 200.0;
/// How often to tell the others what has arrived, and how often when nothing has.
const TELL_EVERY: f64 = 300.0;
const TELL_AT_LEAST: f64 = 1_000.0;
/// How often somebody may be asked for a picture that stands on its own.
const AGAIN_EVERY: f64 = 700.0;
/// After they said that the direct line works, it takes a moment until this end knows it too.
const TRUST: f64 = 4_000.0;
/// When nothing comes in for so long, the connection is dead, even if the browser has not noticed.
const DEAD_AFTER: f64 = 6_000.0;

/// `static/studio.js`: what only the browser can do.
#[wasm_bindgen]
extern "C" {
    type Module;
    #[wasm_bindgen(method, catch)]
    fn skills(this: &Module) -> Result<Promise, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn open(this: &Module, context: &AudioContext, worklet: &str, told: &Object) -> Result<Promise, JsValue>;

    #[derive(Clone)]
    type Studio;
    #[wasm_bindgen(method, catch)]
    fn hear(this: &Studio, slot: u8, track: Option<&MediaStreamTrack>, packs: bool) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch)]
    fn show(this: &Studio, slot: u8, track: Option<&MediaStreamTrack>) -> Result<(), JsValue>;
    #[wasm_bindgen(method)]
    fn aim(this: &Studio, slot: u8, kind: u8, bits: u32, edge: u32, rate: u32);
    #[wasm_bindgen(method)]
    fn again(this: &Studio, slot: u8);
    #[wasm_bindgen(method, catch)]
    fn guest(this: &Studio) -> Result<Player, JsValue>;
    #[wasm_bindgen(method)]
    fn close(this: &Studio);

    #[derive(Clone)]
    type Player;
    #[wasm_bindgen(method, catch)]
    fn play(this: &Player, slot: u8, samples: &Float32Array, rate: u32) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch)]
    fn sound(this: &Player, slot: u8, at: f64, bytes: &Uint8Array) -> Result<(), JsValue>;
    #[wasm_bindgen(method, catch)]
    fn picture(
        this: &Player,
        slot: u8,
        alone: bool,
        kind: u8,
        at: f64,
        bytes: &Uint8Array,
    ) -> Result<bool, JsValue>;
    #[wasm_bindgen(method, catch)]
    fn canvas(this: &Player, slot: u8) -> Result<HtmlCanvasElement, JsValue>;
    #[wasm_bindgen(method)]
    fn level(this: &Player) -> f64;
    #[wasm_bindgen(method)]
    fn close(this: &Player);
}

/// What a browser can pack and unpack. Pictures come in several kinds, which `studio.js` numbers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Skills {
    #[serde(default)]
    speaks: bool,
    #[serde(default)]
    hears: bool,
    #[serde(default)]
    shows: Vec<u8>,
    #[serde(default)]
    sees: Vec<u8>,
}

/// What two devices tell each other on this way.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "w", rename_all = "snake_case")]
enum Word {
    /// My half of the key we share, and what I can unpack.
    Hello { key: String, hears: bool, sees: Vec<u8> },
    /// What opens my packets from now on.
    Key { epoch: u8, wrapped: String },
    /// What I have got, see [`Report`].
    Got { sound: f64, picture: f64, bytes: f64, clock: f64 },
    /// I lost the thread. The next picture has to stand on its own.
    Again { slot: u8 },
    /// Comparing the four pictures, see [`Check`].
    Check { text: String },
    /// The direct line works, so I need nothing on this way any more.
    Bye,
}

/// What comes in on this way, for the screen. Browsers that cannot unpack pictures have none.
#[derive(Clone)]
pub struct Around(SendWrapper<Option<[HtmlCanvasElement; 2]>>);

impl Around {
    pub fn canvas(&self, slot: Slot) -> Option<HtmlCanvasElement> {
        self.0.as_ref().map(|both| both[usize::from(slot == Slot::Screen)].clone())
    }
}

/// Somebody at the other end.
struct Guest {
    line: Line,
    /// Connected to the server right now.
    here: bool,
    greeted: bool,
    pair: Option<Pair>,
    /// Their half of the key.
    public: String,
    skills: Skills,
    opener: Opener,
    player: Option<Player>,
    check: Check,
    got: Report,
    told_at: f64,
    /// Their camera and their screen.
    films: [Film; 2],
}

impl Guest {
    /// Can open what I send.
    fn is_ready(&self) -> bool {
        self.here && self.pair.is_some()
    }

    fn news(&mut self, now: f64) -> Word {
        self.told_at = now;
        let Report { got, bytes, .. } = self.got;
        Word::Got { sound: got[SOUND], picture: got[PICTURE], bytes, clock: now }
    }
}

/// Pictures that come in piece by piece.
#[derive(Default)]
struct Film {
    pieces: Vec<u8>,
    /// The first piece of a picture is here, and the last one is not.
    halfway: bool,
    /// Something is missing. Every picture only says what has changed since the one before, so it takes one that stands on
    /// its own to go on.
    torn: bool,
    asked_at: f64,
}

impl Film {
    /// The whole picture, once the last piece is there and it can be shown.
    fn add(&mut self, opened: &Opened) -> Option<Vec<u8>> {
        let Label { alone, first, last, .. } = opened.label;
        if opened.gap {
            (self.halfway, self.torn) = (false, true);
        }
        if first {
            self.halfway = true;
            self.pieces.clear();
        }
        if !self.halfway {
            return None;
        }
        self.pieces.extend_from_slice(&opened.content);
        if !last {
            return None;
        }
        self.halfway = false;
        self.torn &= !alone;
        (!self.torn).then(|| std::mem::take(&mut self.pieces))
    }

    /// Whether to ask for a picture that stands on its own.
    fn needs_help(&mut self, coming: Label, now: f64) -> bool {
        let on_its_way = self.halfway && coming.alone;
        let ask = self.torn && !on_its_way && now - self.asked_at > AGAIN_EVERY;
        if ask {
            self.asked_at = now;
        }
        ask
    }
}

/// A part of a picture that waits for its turn.
struct Piece {
    packet: Vec<u8>,
    /// With this, the whole picture has left. It was recorded at that time.
    ends: Option<f64>,
}

#[derive(Clone)]
pub struct Detour(Rc<Inner>);

struct Inner {
    call: CallId,
    seat: SeatId,
    me: Identity,
    context: AudioContext,
    socket: RefCell<Option<Socket>>,
    /// When the last word came from the server.
    heard_at: Cell<f64>,
    studio: RefCell<Option<Studio>>,
    skills: RefCell<Skills>,
    /// Who could be reached on this way.
    present: RefCell<HashSet<SeatId>>,
    /// Who is.
    guests: RefCell<HashMap<SeatId, Guest>>,
    /// Until when not to ask somebody on this way again.
    trusted: RefCell<HashMap<SeatId, f64>>,
    sealer: RefCell<Sealer>,
    packers: RefCell<[Packer; 2]>,
    queue: RefCell<VecDeque<Piece>>,
    gate: RefCell<Gate>,
    /// It will go on with the queue in a moment.
    flushing: Cell<bool>,
    pace: RefCell<Pace>,
    aims: Cell<[Option<(u8, Aim)>; 2]>,
    /// Whether the browser packs my sound.
    packs: Cell<bool>,
    mine: RefCell<Tracks>,
    /// Which of them the studio has, and whether the browser packs it.
    loaded: RefCell<[Option<(String, bool)>; 4]>,
    begun: Cell<bool>,
    closed: Cell<bool>,
    /// Lines that this end has not given up yet, although the other one has.
    find: Box<dyn Fn(SeatId) -> Option<Line>>,
    told: RefCell<Vec<JsValue>>,
}

struct Socket {
    socket: WebSocket,
    _heard: Closure<dyn FnMut(MessageEvent)>,
    _changed: [Closure<dyn FnMut()>; 2],
}

/// Milliseconds on a clock that never jumps.
fn clock() -> f64 {
    window().performance().map_or(0.0, |p| p.now())
}

impl Detour {
    pub fn new(
        call: CallId,
        seat: SeatId,
        context: AudioContext,
        mine: Tracks,
        find: impl Fn(SeatId) -> Option<Line> + 'static,
    ) -> Self {
        let now = clock();
        Self(Rc::new(Inner {
            call,
            seat,
            me: Identity::new(call, seat),
            context,
            socket: RefCell::default(),
            heard_at: Cell::new(now),
            studio: RefCell::default(),
            skills: RefCell::default(),
            present: RefCell::default(),
            guests: RefCell::default(),
            trusted: RefCell::default(),
            sealer: RefCell::new(Sealer::new()),
            packers: RefCell::default(),
            queue: RefCell::default(),
            gate: RefCell::new(Gate::new(now)),
            flushing: Cell::new(false),
            pace: RefCell::new(Pace::new(now)),
            aims: Cell::default(),
            packs: Cell::new(false),
            mine: RefCell::new(mine),
            loaded: RefCell::default(),
            begun: Cell::new(false),
            closed: Cell::new(false),
            find: Box::new(find),
            told: RefCell::default(),
        }))
    }

    pub fn is_on(&self, seat: SeatId) -> bool {
        self.0.guests.borrow().contains_key(&seat)
    }

    /// Goes to the server before anybody needs it, so that nobody has to wait for that later.
    pub fn prepare(&self) {
        if self.0.begun.replace(true) {
            return;
        }
        let this = Rc::downgrade(&self.0);
        spawn_local(async move {
            for wait in [0, 1_000, 3_000, 8_000] {
                dom::sleep(wait).await;
                match begin(&this).await {
                    Ok(()) => return,
                    Err(error) => leptos::logging::warn!("no way around: {error:?}"),
                }
            }
        });
    }

    /// From now on, this device and I talk through the server. Returns `false` when it is too early for that.
    pub fn invite(&self, line: &Line) -> bool {
        let inner = &self.0;
        if inner.trusted.borrow().get(&line.seat).is_some_and(|until| clock() < *until) {
            return false;
        }
        let here = inner.present.borrow().contains(&line.seat);
        inner.guests.borrow_mut().entry(line.seat).or_insert_with(|| Guest {
            line: line.clone(),
            here,
            greeted: false,
            pair: None,
            public: String::new(),
            skills: Skills::default(),
            opener: Opener::default(),
            player: None,
            check: Check::new(line.offers()),
            got: Report::default(),
            told_at: 0.0,
            films: Default::default(),
        });
        self.prepare();
        if here {
            inner.greet(line.seat);
        }
        true
    }

    /// The direct line works, or they have left.
    pub fn release(&self, seat: SeatId) {
        self.0.say(seat, &Word::Bye);
        self.0.drop_guest(seat);
    }

    /// Puts something else into one of the places.
    pub fn give(&self, slot: Slot, track: Option<MediaStreamTrack>) {
        self.0.mine.borrow_mut()[slot as usize] = track;
        self.0.load(slot);
    }

    /// Has to be called a few times per second.
    pub fn tick(&self) {
        self.0.tick();
    }

    pub fn close(&self) {
        let inner = &self.0;
        inner.closed.set(true);
        inner.disconnect();
        for guest in inner.guests.take().into_values() {
            guest.leave();
        }
        if let Some(studio) = inner.studio.take() {
            studio.close();
        }
    }
}

impl Guest {
    fn leave(self) {
        self.line.around.set(None);
        self.line.trust_direct();
        if let Some(player) = self.player {
            player.close();
        }
    }
}

/// Gets the studio ready and goes to the server.
async fn begin(this: &Weak<Inner>) -> Result<(), JsValue> {
    let address = |part| dom::part(part).ok_or_else(|| JsValue::from_str("a part of the app is missing"));
    let (studio, sound) = (address("studio")?, address("sound")?);
    let load: Function = Reflect::get(&window(), &"hubbubLoad".into())?.dyn_into()?;
    let loading: Promise = load.call1(&JsValue::NULL, &studio.into())?.dyn_into()?;
    let module: Module = JsFuture::from(loading).await?.unchecked_into();
    let skills = JsFuture::from(module.skills()?).await?;
    let skills = js_sys::JSON::stringify(&skills)?.as_string().unwrap_or_default();

    let Some(inner) = this.upgrade().filter(|inner| !inner.closed.get()) else { return Ok(()) };
    let told = inner.listener()?;
    let opening = module.open(&inner.context, &sound, &told)?;
    let studio: Studio = JsFuture::from(opening).await?.unchecked_into();
    if inner.closed.get() {
        studio.close();
        return Ok(());
    }
    inner.skills.replace(serde_json::from_str(&skills).unwrap_or_default());
    inner.studio.replace(Some(studio));
    inner.connect();
    Ok(())
}

impl Inner {
    // ---- The connection ----

    fn connect(self: &Rc<Self>) {
        if self.closed.get() || self.socket.borrow().is_some() {
            return;
        }
        let origin = dom::origin().replacen("http", "ws", 1);
        let address = format!("{origin}/api/calls/{}/relay/{}", self.call, self.seat);
        let Ok(socket) = WebSocket::new(&address) else { return };
        socket.set_binary_type(BinaryType::Arraybuffer);
        self.heard_at.set(clock());

        let this = Rc::downgrade(self);
        let on_message = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
            let Some(this) = this.upgrade() else { return };
            this.heard_at.set(clock());
            match event.data().as_string() {
                Some(text) => {
                    if let Ok(news) = serde_json::from_str(&text) {
                        this.hear(news);
                    }
                }
                None => this.take(&Uint8Array::new(&event.data()).to_vec()),
            }
        });
        let this = Rc::downgrade(self);
        let on_open = Closure::<dyn FnMut()>::new(move || {
            if let Some(this) = this.upgrade() {
                this.pace.borrow_mut().start_over(clock());
                this.tell_receivers();
            }
        });
        let this = Rc::downgrade(self);
        let on_close = Closure::<dyn FnMut()>::new(move || {
            let Some(inner) = this.upgrade() else { return };
            inner.lose_everybody();
            let this = this.clone();
            // The network may be back in a moment.
            dom::later(900, move || {
                if let Some(this) = this.upgrade().filter(|this| !this.closed.get()) {
                    this.disconnect();
                    this.connect();
                }
            });
        });
        socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));
        socket.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        self.socket.replace(Some(Socket { socket, _heard: on_message, _changed: [on_open, on_close] }));
    }

    fn disconnect(&self) {
        if let Some(Socket { socket, .. }) = self.socket.take() {
            socket.set_onmessage(None);
            socket.set_onopen(None);
            socket.set_onclose(None);
            let _ = socket.close();
        }
        self.lose_everybody();
    }

    fn lose_everybody(&self) {
        self.present.borrow_mut().clear();
        self.queue.borrow_mut().clear();
        for guest in self.guests.borrow_mut().values_mut() {
            guest.here = false;
        }
    }

    /// After a change of the network, browsers hold on to a dead connection for minutes.
    fn revive(self: &Rc<Self>) {
        let state = self.socket.borrow().as_ref().map(|s| s.socket.ready_state());
        let quiet = clock() - self.heard_at.get();
        let dead = match state {
            // As long as somebody is there, something comes in every second.
            Some(WebSocket::OPEN) => quiet > DEAD_AFTER && self.receivers() > 0,
            Some(WebSocket::CONNECTING) => quiet > 2.0 * DEAD_AFTER,
            _ => false,
        };
        if dead {
            self.disconnect();
            self.connect();
        }
    }

    /// The connection, while it is open.
    fn with_socket<T>(&self, f: impl FnOnce(&WebSocket) -> T) -> Option<T> {
        let socket = self.socket.borrow();
        socket.as_ref().map(|s| &s.socket).filter(|s| s.ready_state() == WebSocket::OPEN).map(f)
    }

    fn ask(&self, ask: &RelayAsk) {
        if let Ok(text) = serde_json::to_string(ask) {
            self.with_socket(|socket| {
                let _ = socket.send_with_str(&text);
            });
        }
    }

    fn say(&self, to: SeatId, word: &Word) {
        if let Ok(text) = serde_json::to_string(word) {
            self.ask(&RelayAsk::Say { to, text });
        }
    }

    // ---- Who is there ----

    fn hear(self: &Rc<Self>, news: RelayNews) {
        match news {
            RelayNews::Here { seats } => {
                let mut came = Vec::new();
                for (seat, guest) in self.guests.borrow_mut().iter_mut() {
                    let here = seats.contains(seat);
                    if here && !guest.here {
                        guest.greeted = false;
                        came.push(*seat);
                    }
                    guest.here = here;
                }
                self.present.replace(seats.into_iter().collect());
                came.into_iter().for_each(|seat| self.greet(seat));
                self.tell_receivers();
            }
            RelayNews::Said { from, text } => {
                if let Ok(word) = serde_json::from_str(&text) {
                    self.answer(from, word);
                }
            }
        }
    }

    fn greet(&self, seat: SeatId) {
        match self.guests.borrow_mut().get_mut(&seat) {
            Some(guest) if !guest.greeted => guest.greeted = true,
            _ => return,
        }
        let Skills { hears, sees, .. } = self.skills.borrow().clone();
        self.say(seat, &Word::Hello { key: self.me.public().to_owned(), hears, sees });
    }

    fn answer(self: &Rc<Self>, from: SeatId, word: Word) {
        match word {
            Word::Hello { key, hears, sees } => {
                // They have given up on the direct line before I did.
                if !self.guests.borrow().contains_key(&from) {
                    let Some(line) = (self.find)(from) else { return };
                    self.trusted.borrow_mut().remove(&from);
                    Detour(self.clone()).invite(&line);
                }
                let Some(pair) = self.me.meet(from, &key) else { return };
                let opening = self.with_guest(from, |guest| {
                    guest.here = true;
                    guest.skills = Skills { hears, sees, ..Skills::default() };
                    if guest.public != key {
                        guest.public = key;
                        guest.opener = Opener::default();
                        guest.line.pictures.set(None);
                    }
                    guest.check = Check::new(guest.line.offers());
                    let wrapped = self.sealer.borrow().key_for(&pair);
                    guest.pair = Some(pair);
                    (wrapped, guest.check.begin())
                });
                let Some((wrapped, promise)) = opening else { return };
                self.greet(from);
                if let Some((epoch, wrapped)) = wrapped {
                    self.say(from, &Word::Key { epoch, wrapped });
                }
                if let Some(text) = promise {
                    self.say(from, &Word::Check { text });
                }
                self.tell_receivers();
            }
            Word::Key { epoch, wrapped } => {
                self.with_guest(from, |guest| {
                    if let Some(pair) = &guest.pair {
                        guest.opener.learn(pair, epoch, &wrapped);
                    }
                });
            }
            Word::Got { sound, picture, bytes, clock: theirs } => {
                let report = Report { got: [sound, picture], bytes, clock: theirs };
                self.pace.borrow_mut().report(from.as_u128(), report, clock());
            }
            Word::Again { slot } => {
                if let Some(studio) = &*self.studio.borrow() {
                    studio.again(slot);
                }
            }
            Word::Check { text } => {
                let reply = self.with_guest(from, |guest| {
                    let (mine, theirs) = (self.me.public(), guest.public.as_str());
                    let prints = if guest.line.offers() { (mine, theirs) } else { (theirs, mine) };
                    let step = guest.check.hear(&text, prints);
                    guest.line.pictures.set(step.as_ref().and_then(|step| step.pictures));
                    step.and_then(|step| step.say)
                });
                if let Some(text) = reply.flatten() {
                    self.say(from, &Word::Check { text });
                }
            }
            Word::Bye => {
                self.trusted.borrow_mut().insert(from, clock() + TRUST);
                self.drop_guest(from);
            }
        }
    }

    fn with_guest<T>(&self, seat: SeatId, f: impl FnOnce(&mut Guest) -> T) -> Option<T> {
        self.guests.borrow_mut().get_mut(&seat).map(f)
    }

    fn drop_guest(&self, seat: SeatId) {
        let Some(guest) = self.guests.borrow_mut().remove(&seat) else { return };
        guest.leave();
        self.pace.borrow_mut().forget(seat.as_u128());
        // Whoever has left cannot open what comes next.
        self.sealer.borrow_mut().renew();
        let keys: Vec<_> = {
            let (guests, sealer) = (self.guests.borrow(), self.sealer.borrow());
            let key = |(seat, guest): (&SeatId, &Guest)| {
                Some((*seat, guest.pair.as_ref().and_then(|pair| sealer.key_for(pair))?))
            };
            guests.iter().filter_map(key).collect()
        };
        for (seat, (epoch, wrapped)) in keys {
            self.say(seat, &Word::Key { epoch, wrapped });
        }
        self.tell_receivers();
    }

    /// Tells the server who needs my packets, and packs them in a way that all of them know.
    fn tell_receivers(&self) {
        let (seats, all_hear) = {
            let guests = self.guests.borrow();
            let ready = || guests.iter().filter(|(_, guest)| guest.is_ready());
            (ready().map(|(seat, _)| *seat).collect::<Vec<_>>(), ready().all(|(_, guest)| guest.skills.hears))
        };
        let some = !seats.is_empty();
        self.ask(&RelayAsk::To { seats });
        self.packs.set(self.skills.borrow().speaks && all_hear);
        for slot in Slot::ALL {
            self.load(slot);
        }
        // Whoever is new has to begin with a picture that stands on its own.
        if some && let Some(studio) = &*self.studio.borrow() {
            studio.again(Slot::Camera as u8);
            studio.again(Slot::Screen as u8);
        }
    }

    fn receivers(&self) -> usize {
        self.guests.borrow().values().filter(|guest| guest.is_ready()).count()
    }

    // ---- What I send ----

    /// Hands one of my tracks to the studio, as long as somebody needs it.
    fn load(&self, slot: Slot) {
        let studio = self.studio.borrow();
        let Some(studio) = &*studio else { return };
        let track = self.mine.borrow()[slot as usize].clone().filter(|_| self.receivers() > 0);
        let wanted = track.as_ref().map(|track| (track.id(), self.packs.get()));
        if self.loaded.borrow()[slot as usize] == wanted {
            return;
        }
        self.loaded.borrow_mut()[slot as usize] = wanted;
        let done = match slot {
            Slot::Voice | Slot::ScreenSound => studio.hear(slot as u8, track.as_ref(), self.packs.get()),
            Slot::Camera | Slot::Screen => {
                let mut aims = self.aims.get();
                aims[usize::from(slot == Slot::Screen)] = None;
                self.aims.set(aims);
                studio.show(slot as u8, track.as_ref())
            }
        };
        if let Err(error) = done {
            leptos::logging::warn!("{slot:?} does not get around: {error:?}");
        }
    }

    /// Listens to the studio, which says what is ready to go.
    fn listener(self: &Rc<Self>) -> Result<Object, JsValue> {
        let told = Object::new();
        let this = Rc::downgrade(self);
        let sound = Closure::<dyn FnMut(u8, f64, Uint8Array)>::new(move |slot, at, bytes: Uint8Array| {
            if let Some(this) = this.upgrade() {
                this.send_sound(Label::sound(slot, false), at, &bytes.to_vec());
            }
        });
        let this = Rc::downgrade(self);
        let samples = Closure::<dyn FnMut(u8, f64, Float32Array)>::new(move |slot, at, samples: Float32Array| {
            if let Some(this) = this.upgrade() {
                let packet = this.packers.borrow_mut()[usize::from(slot != 0)].pack(&samples.to_vec());
                this.send_sound(Label::sound(slot, true), at, &packet);
            }
        });
        let this = Rc::downgrade(self);
        let picture = Closure::<dyn FnMut(u8, f64, Uint8Array, bool, u8)>::new(
            move |slot, at, bytes: Uint8Array, alone, kind| {
                if let Some(this) = this.upgrade() {
                    this.send_picture(Label::picture(slot, alone, kind), at, &bytes.to_vec());
                }
            },
        );
        let this = Rc::downgrade(self);
        let room = Closure::<dyn FnMut() -> bool>::new(move || {
            this.upgrade().is_some_and(|this| this.gate.borrow().time_for(this.waiting()) < ROOM)
        });
        let this = Rc::downgrade(self);
        let beat = Closure::<dyn FnMut()>::new(move || {
            if let Some(this) = this.upgrade() {
                this.flush();
            }
        });
        let kept = [
            ("sound", sound.into_js_value()),
            ("samples", samples.into_js_value()),
            ("picture", picture.into_js_value()),
            ("room", room.into_js_value()),
            ("beat", beat.into_js_value()),
        ];
        for (name, function) in &kept {
            Reflect::set(&told, &(*name).into(), function)?;
        }
        self.told.replace(kept.into_iter().map(|(_, function)| function).collect());
        Ok(told)
    }

    fn send_sound(self: &Rc<Self>, label: Label, at: f64, content: &[u8]) {
        if self.receivers() == 0 {
            return;
        }
        self.with_socket(|socket| {
            if socket.buffered_amount() < STUCK
                && let Some(packet) = self.sealer.borrow_mut().seal(label, at, content)
                && socket.send_with_u8_array(&packet).is_ok()
            {
                self.pace.borrow_mut().sent(SOUND, at, clock());
            }
        });
        self.flush();
    }

    fn send_picture(self: &Rc<Self>, label: Label, at: f64, content: &[u8]) {
        if self.receivers() == 0 {
            return;
        }
        let pieces = content.chunks(PIECE).count();
        for (i, piece) in content.chunks(PIECE).enumerate() {
            let last = i + 1 == pieces;
            let label = Label { first: i == 0, last, ..label };
            if let Some(packet) = self.sealer.borrow_mut().seal(label, at, piece) {
                self.queue.borrow_mut().push_back(Piece { packet, ends: last.then_some(at) });
            }
        }
        self.flush();
    }

    /// Bytes that wait in the queue.
    fn waiting(&self) -> usize {
        self.queue.borrow().iter().map(|piece| piece.packet.len()).sum()
    }

    /// Lets pieces of pictures go, as far as there is room for them.
    fn flush(self: &Rc<Self>) {
        let now = clock();
        let open = self.with_socket(|socket| {
            let (mut queue, mut gate) = (self.queue.borrow_mut(), self.gate.borrow_mut());
            while let Some(piece) = queue.pop_front() {
                if socket.buffered_amount() > AHEAD || !gate.pass(piece.packet.len(), now) {
                    queue.push_front(piece);
                    break;
                }
                if socket.send_with_u8_array(&piece.packet).is_ok()
                    && let Some(at) = piece.ends
                {
                    self.pace.borrow_mut().sent(PICTURE, at, now);
                }
            }
        });
        if open.is_none() {
            self.queue.borrow_mut().clear();
        }
        if !self.queue.borrow().is_empty() && !self.flushing.replace(true) {
            let this = Rc::downgrade(self);
            dom::later(10, move || {
                if let Some(this) = this.upgrade() {
                    this.flushing.set(false);
                    this.flush();
                }
            });
        }
    }

    // ---- What comes in ----

    fn take(&self, packet: &[u8]) {
        let Some((seat, packet)) = packet.split_first_chunk::<16>() else { return };
        let seat = Uuid::from_bytes(*seat);
        let words = self.with_guest(seat, |guest| {
            guest.got.bytes += packet.len() as f64;
            let opened = guest.opener.open(packet)?;
            let player = match &guest.player {
                Some(player) => player.clone(),
                None => {
                    let player = self.studio.borrow().as_ref()?.guest().ok()?;
                    guest.line.around.set(Some(self.screen_for(&player)));
                    guest.player.insert(player).clone()
                }
            };
            let now = clock();
            let lost = guest.show(&player, &opened, !self.skills.borrow().sees.is_empty(), now);
            let news = (now - guest.told_at > TELL_EVERY).then(|| guest.news(now));
            Some([lost, news])
        });
        for word in words.flatten().into_iter().flatten().flatten() {
            self.say(seat, &word);
        }
    }

    fn screen_for(&self, player: &Player) -> Around {
        let canvas = |slot: Slot| player.canvas(slot as u8).ok();
        let both = canvas(Slot::Camera).zip(canvas(Slot::Screen)).map(|(camera, screen)| [camera, screen]);
        Around(SendWrapper::new(both.filter(|_| !self.skills.borrow().sees.is_empty())))
    }

    // ---- As time goes by ----

    fn tick(self: &Rc<Self>) {
        let now = clock();
        let mut news = Vec::new();
        for (seat, guest) in self.guests.borrow_mut().iter_mut() {
            let loud = guest.player.as_ref().is_some_and(|player| player.level() > 0.02);
            if guest.line.around.with_untracked(Option::is_some) && guest.line.loud.get_untracked() != loud {
                guest.line.loud.set(loud);
            }
            if guest.is_ready() && now - guest.told_at > TELL_AT_LEAST {
                news.push((*seat, guest.news(now)));
            }
        }
        for (seat, word) in news {
            self.say(seat, &word);
        }
        self.revive();
        let waiting = self.waiting() + self.with_socket(WebSocket::buffered_amount).unwrap_or(0) as usize;
        let streams = [Slot::Camera, Slot::Screen].map(|slot| self.loaded.borrow()[slot as usize].is_some());
        self.pace.borrow_mut().tick(waiting, streams.into_iter().filter(|on| *on).count(), now);
        self.take_aim(now);
        self.flush();
    }

    /// Tells the studio how good the pictures may be right now.
    fn take_aim(&self, now: f64) {
        let studio = self.studio.borrow();
        let Some(studio) = &*studio else { return };
        let (watching, kind) = {
            let (guests, skills) = (self.guests.borrow(), self.skills.borrow());
            let watching = || guests.values().filter(|g| g.is_ready() && !g.skills.sees.is_empty());
            // The first kind that all of them know.
            let kind = skills.shows.iter().copied().find(|kind| watching().all(|g| g.skills.sees.contains(kind)));
            (watching().count(), kind)
        };
        let Some(kind) = kind.filter(|_| watching > 0) else { return };
        let (camera, screen) = {
            let mut pace = self.pace.borrow_mut();
            (pace.camera(watching, now), pace.screen(now))
        };
        let mut aims = self.aims.get();
        let mut bits = 0;
        for (at, slot, aim) in [(0, Slot::Camera, camera), (1, Slot::Screen, screen)] {
            if self.loaded.borrow()[slot as usize].is_some() {
                bits += aim.bits;
            }
            if aims[at] != Some((kind, aim)) {
                aims[at] = Some((kind, aim));
                studio.aim(slot as u8, kind, aim.bits, aim.edge, aim.rate);
            }
        }
        self.aims.set(aims);
        self.gate.borrow_mut().open_for(bits);
    }
}

impl Guest {
    /// Plays or shows what has just come in. Returns what to tell them when something is missing.
    fn show(&mut self, player: &Player, opened: &Opened, sees: bool, now: f64) -> Option<Word> {
        let Label { slot, alone, plain, kind, last, .. } = opened.label;
        if is_sound(slot) {
            self.got.got[SOUND] = self.got.got[SOUND].max(opened.at);
            let _ = if plain {
                let samples = plain::unpack(&opened.content);
                player.play(slot, &Float32Array::from(samples.as_slice()), plain::RATE)
            } else {
                player.sound(slot, opened.at, &Uint8Array::from(opened.content.as_slice()))
            };
            return None;
        }
        if last {
            self.got.got[PICTURE] = self.got.got[PICTURE].max(opened.at);
        }
        if !sees {
            return None;
        }
        let film = &mut self.films[usize::from(slot == Slot::Screen as u8)];
        if let Some(picture) = film.add(opened) {
            let picture = Uint8Array::from(picture.as_slice());
            film.torn = !player.picture(slot, alone, kind, opened.at, &picture).unwrap_or(false);
        }
        film.needs_help(opened.label, now).then_some(Word::Again { slot })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(text: &str, (first, last): (bool, bool), alone: bool, gap: bool) -> Opened {
        let label = Label { first, last, ..Label::picture(1, alone, 0) };
        Opened { label, at: 0.0, gap, content: text.as_bytes().to_vec() }
    }

    #[test]
    fn pictures_are_put_together_again() {
        let mut film = Film::default();
        assert_eq!(film.add(&piece("a large ", (true, false), true, true)), None);
        assert_eq!(film.add(&piece("picture", (false, true), true, false)).unwrap(), b"a large picture");
        assert_eq!(film.add(&piece("change", (true, true), false, false)).unwrap(), b"change");
    }

    #[test]
    fn after_a_gap_it_takes_one_that_stands_on_its_own() {
        let mut film = Film::default();
        film.add(&piece("whole", (true, true), true, false)).unwrap();
        // The second piece of three is missing.
        assert_eq!(film.add(&piece("x", (true, false), false, false)), None);
        assert_eq!(film.add(&piece("x", (false, true), false, true)), None);
        assert!(film.needs_help(Label::picture(1, false, 0), 1_000.0));
        assert!(!film.needs_help(Label::picture(1, false, 0), 1_100.0), "once is enough for a while");
        assert_eq!(film.add(&piece("x", (true, true), false, false)), None, "nothing to build on");

        // The one that was asked for is on its way.
        let coming = piece("new ", (true, false), true, false);
        assert_eq!(film.add(&coming), None);
        assert!(!film.needs_help(coming.label, 5_000.0));
        assert_eq!(film.add(&piece("start", (false, true), true, false)).unwrap(), b"new start");
        assert!(!film.needs_help(Label::picture(1, false, 0), 9_000.0));
        assert_eq!(film.add(&piece("x", (true, true), false, false)).unwrap(), b"x");
    }
}
