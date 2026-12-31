//! Secret chats. Everything about them is kept on this device only, and the server passes on what it cannot read.

mod files;
mod keys;

use std::future::Future;

use futures_channel::oneshot;
use hubbub_protocol::{
    ApiErrorBody, Millis, UserId, Uuid,
    secret::{Arrived, Offer, SecretChat, SecretId, SendSealed, StartSecret},
    user::UserBrief,
};
use js_sys::{Function, Promise, Reflect};
use leptos::{prelude::*, task::spawn_local};
use serde::{Deserialize, Serialize};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::future_to_promise;

pub use self::files::SecretFile;
use self::keys::{Keys, Line, digits};
use crate::{api, dom, outside, prefs, route::Route, state::App};

/// Everything here begins like this.
const SECRET: &str = "secret.";
/// Whose secrets these are.
const OWNER: &str = "secret.owner";
/// Where the keys of this device are.
const KEYS: &str = "secret.keys";
/// The name of a chat follows.
const CHAT: &str = "secret.chat.";
/// Older messages are forgotten.
const LOG_MAX: usize = 1_000;
/// Sealed texts are a multiple of this long.
const PADDING: usize = 160;
/// How many arrived messages to remember, so that none is taken twice.
const SEEN_MAX: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// I invited the other side.
    Waiting,
    /// The other side invites me.
    Asked,
    Open,
    Over,
}

/// A secret chat, the way it lies on this device.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Secret {
    pub id: SecretId,
    pub peer: UserBrief,
    pub stage: Stage,
    pub since: Millis,
    /// How many seconds a message lives once it was read.
    pub life: Option<u32>,
    pub log: Vec<Entry>,
    offer: Offer,
    /// The key of the other device.
    theirs: Option<String>,
    /// My side of the line.
    line: Option<String>,
    /// Sealed, but the server does not have it yet. Oldest first.
    outbox: Vec<SendSealed>,
    seen: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: Uuid,
    pub mine: bool,
    pub at: Millis,
    pub what: What,
    /// Read by whoever it is for.
    pub read: bool,
    pub life: Option<u32>,
    pub dies_at: Option<Millis>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum What {
    Said {
        body: String,
        file: Option<SecretFile>,
    },
    /// Changed how long messages live.
    Life(Option<u32>),
    /// Arrived, but does not open.
    Broken,
}

/// What travels inside a sealed message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
enum Content {
    Say {
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<SecretFile>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        life: Option<u32>,
    },
    Read {
        ids: Vec<Uuid>,
    },
    Life {
        seconds: Option<u32>,
    },
    Erase {
        ids: Vec<Uuid>,
    },
}

impl Secret {
    fn new(chat: &SecretChat, stage: Stage) -> Self {
        Self {
            id: chat.id,
            peer: chat.peer.clone(),
            stage,
            since: chat.created_at,
            life: None,
            log: Vec::new(),
            offer: chat.offer.clone(),
            theirs: None,
            line: None,
            outbox: Vec::new(),
            seen: Vec::new(),
        }
    }

    pub fn last_at(&self) -> Millis {
        self.log.last().map_or(self.since, |entry| entry.at)
    }

    pub fn unread(&self) -> usize {
        self.log.iter().filter(|e| !e.mine && !e.read && !matches!(e.what, What::Life(_))).count()
    }

    /// What has not vanished yet.
    pub fn shown(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        let now = dom::now();
        self.log.iter().filter(move |e| e.dies_at.is_none_or(|at| at > now))
    }

    /// How much there is to look at, an invitation included.
    pub fn news(&self) -> usize {
        self.unread() + usize::from(self.stage == Stage::Asked)
    }

    fn write(&mut self, entry: Entry) {
        self.log.push(entry);
        let extra = self.log.len().saturating_sub(LOG_MAX);
        self.log.drain(..extra);
    }

    /// Seals something for the other side and puts it where it waits to be sent.
    fn seal(&mut self, id: Uuid, content: &Content) -> bool {
        let Some(mut line) = self.line.as_deref().and_then(Line::load) else { return false };
        let Ok(mut text) = serde_json::to_string(content) else { return false };
        // Spaces at the end, so that the length does not tell how much was written.
        text.extend(std::iter::repeat_n(' ', text.len().next_multiple_of(PADDING) - text.len()));
        let Ok(sealed) = line.seal(&text) else { return false };
        self.line = Some(line.save());
        let quiet = !matches!(content, Content::Say { .. });
        self.outbox.push(SendSealed { id, text: sealed, quiet });
        true
    }

    fn say(&mut self, body: String, file: Option<SecretFile>, now: Millis) {
        let (id, life) = (Uuid::now_v7(), self.life);
        if self.seal(id, &Content::Say { body: body.clone(), file: file.clone(), life }) {
            let what = What::Said { body, file };
            self.write(Entry { id, mine: true, at: now, what, read: false, life, dies_at: None });
        }
    }

    fn set_life(&mut self, seconds: Option<u32>, now: Millis) {
        let id = Uuid::now_v7();
        if self.life != seconds && self.seal(id, &Content::Life { seconds }) {
            self.life = seconds;
            let what = What::Life(seconds);
            self.write(Entry { id, mine: true, at: now, what, read: true, life: None, dies_at: None });
        }
    }

    /// Takes in a sealed message. Returns `true` when it is something to read.
    fn take(&mut self, id: Uuid, sealed: &str, at: Millis) -> bool {
        if self.seen.contains(&id) {
            return false;
        }
        self.seen.push(id);
        let extra = self.seen.len().saturating_sub(SEEN_MAX);
        self.seen.drain(..extra);

        let opened = self.line.as_deref().and_then(Line::load).and_then(|mut line| {
            let text = line.open(sealed).ok()?;
            self.line = Some(line.save());
            serde_json::from_str(&text).ok()
        });
        let theirs = |what, life| Entry { id, mine: false, at, what, read: false, life, dies_at: None };
        match opened {
            Some(Content::Say { body, file, life }) => {
                self.write(theirs(What::Said { body, file }, life));
                true
            }
            Some(Content::Life { seconds }) => {
                self.life = seconds;
                self.write(theirs(What::Life(seconds), None));
                false
            }
            Some(Content::Read { ids }) => {
                for entry in self.log.iter_mut().filter(|e| e.mine && ids.contains(&e.id)) {
                    entry.seen_at(at);
                }
                false
            }
            Some(Content::Erase { ids }) => {
                self.log.retain(|e| !ids.contains(&e.id));
                false
            }
            None => {
                self.write(theirs(What::Broken, None));
                true
            }
        }
    }

    /// I have seen everything that is there.
    fn read(&mut self, now: Millis) {
        let mut ids = Vec::new();
        for entry in self.log.iter_mut().filter(|e| !e.mine && !e.read) {
            entry.seen_at(now);
            ids.push(entry.id);
        }
        if !ids.is_empty() && self.stage == Stage::Open {
            self.seal(Uuid::now_v7(), &Content::Read { ids });
        }
    }

    fn erase(&mut self, id: Uuid) {
        self.log.retain(|e| e.id != id);
        if self.stage == Stage::Open {
            self.seal(Uuid::now_v7(), &Content::Erase { ids: vec![id] });
        }
    }

    /// Forgets what has lived long enough, and returns it.
    fn expire(&mut self, now: Millis) -> Vec<Entry> {
        let (dead, alive) = self.log.drain(..).partition(|e: &Entry| e.dies_at.is_some_and(|at| at <= now));
        self.log = alive;
        dead
    }

    /// The digits that both sides can compare.
    pub fn digits(&self, me: UserId) -> Option<String> {
        let mine = Keys::load(&dom::recall(KEYS)?)?.identity();
        Some(digits((me, &mine), (self.peer.id, self.theirs.as_deref()?)))
    }

    /// Whether the server has it.
    pub fn is_sent(&self, id: Uuid) -> bool {
        self.outbox.iter().all(|waiting| waiting.id != id)
    }
}

impl Entry {
    fn seen_at(&mut self, at: Millis) {
        self.read = true;
        self.dies_at = self.dies_at.or(self.life.map(|seconds| at + Millis::from(seconds) * 1_000));
    }
}

// ---- On this device ----

/// Browsers offer the lock below only over HTTPS and on localhost.
pub fn can_be_secret() -> bool {
    locks().is_some()
}

fn locks() -> Option<JsValue> {
    Reflect::get(&window().navigator(), &"locks".into()).ok().filter(JsValue::is_object)
}

/// Does one thing after the other, in all tabs together. Two tabs that use the same keys at the same time would ruin them.
async fn alone<T: 'static>(work: impl Future<Output = T> + 'static) -> Option<T> {
    let locks = locks()?;
    let (done, result) = oneshot::channel();
    let run = Closure::once_into_js(move || -> Promise {
        future_to_promise(async move {
            let _ = done.send(work.await);
            Ok(JsValue::UNDEFINED)
        })
    });
    let request: Function = Reflect::get(&locks, &"request".into()).ok()?.dyn_into().ok()?;
    request.call2(&locks, &"hubbub-secret".into(), &run).ok()?;
    result.await.ok()
}

fn load(id: SecretId) -> Option<Secret> {
    serde_json::from_str(&dom::recall(&format!("{CHAT}{id}"))?).ok()
}

/// All secret chats of this device.
fn saved() -> Vec<Secret> {
    dom::keys(CHAT).iter().filter_map(|id| load(id.parse().ok()?)).collect()
}

fn my_keys() -> Keys {
    dom::recall(KEYS).and_then(|keys| Keys::load(&keys)).unwrap_or_else(Keys::new)
}

fn nothing_is_kept() -> ApiErrorBody {
    api::fail("invalid", t!("Secret chats need HTTPS, and a browser that keeps data"))
}

/// Has to work before anything is sent: a key that is used twice protects nothing.
fn save(secret: &mut Secret) -> bool {
    loop {
        let Ok(text) = serde_json::to_string(secret) else { return false };
        if dom::keep(&format!("{CHAT}{}", secret.id), &text) {
            return true;
        }
        // The browser gives every page only so much room. The oldest messages make way.
        let half = secret.log.len() / 2;
        if half == 0 {
            return false;
        }
        secret.log.drain(..half);
    }
}

impl App {
    /// Reads what lies on this device.
    pub fn load_secrets(self) {
        // Somebody else was signed in here before, and their session ran out.
        let me = self.my_id().to_string();
        if dom::recall(OWNER).is_some_and(|owner| owner != me) {
            for key in dom::keys(SECRET) {
                dom::forget(&format!("{SECRET}{key}"));
            }
        }
        dom::remember(OWNER, &me);
        self.secrets.set(saved().into_iter().map(|secret| (secret.id, secret)).collect());
    }

    /// Called once, when the app starts.
    pub fn watch_secrets(self) {
        dom::listen::<web_sys::StorageEvent>(&window(), "storage", move |event| {
            // Another tab has written something.
            let Some(id) = event.key().and_then(|k| k.strip_prefix(&format!("hubbub.{CHAT}"))?.parse().ok())
            else {
                return;
            };
            self.secrets.update(|all| match load(id) {
                Some(secret) => {
                    all.insert(id, secret);
                }
                None => {
                    all.remove(&id);
                }
            });
        });
        set_interval(
            move || {
                let now = dom::now();
                let due: Vec<SecretId> = self.secrets.with_untracked(|all| {
                    let due = |s: &&Secret| s.log.iter().any(|e| e.dies_at.is_some_and(|at| at <= now));
                    all.values().filter(due).map(|s| s.id).collect()
                });
                for id in due {
                    self.change_secret(id, move |secret| {
                        let dead = secret.expire(now);
                        forget_files(&dead);
                    });
                }
            },
            std::time::Duration::from_secs(1),
        );
    }

    fn show_secret(self, secret: Secret) {
        self.secrets.update(|all| {
            all.insert(secret.id, secret);
        });
    }

    /// Changes a secret chat. Everything is on the disk before anything is sent.
    fn change_secret(self, id: SecretId, change: impl FnOnce(&mut Secret) + 'static) {
        spawn_local(async move {
            let done = alone(async move {
                let mut secret = load(id)?;
                change(&mut secret);
                save(&mut secret).then_some(secret)
            });
            match done.await.flatten() {
                Some(secret) => {
                    self.show_secret(secret);
                    self.send_secrets(id).await;
                }
                None => self.complain(&nothing_is_kept()),
            }
        });
    }

    /// Hands sealed messages to the server, oldest first.
    async fn send_secrets(self, id: SecretId) {
        let waiting =
            self.secrets.with_untracked(|all| all.get(&id).map(|s| s.outbox.clone()).unwrap_or_default());
        for request in waiting {
            let message = request.id;
            match api::post::<()>(&format!("/secret/{id}/messages"), &request).await {
                Ok(()) => {
                    let sent = alone(async move {
                        let mut secret = load(id)?;
                        secret.outbox.retain(|m| m.id != message);
                        save(&mut secret).then_some(secret)
                    });
                    if let Some(secret) = sent.await.flatten() {
                        self.show_secret(secret);
                    }
                }
                // Tried again after connecting.
                Err(error) if error.code == api::OFFLINE => return,
                Err(error) if error.code == "not_found" => return self.secret_is_over(id).await,
                Err(error) => return self.complain(&error),
            }
        }
    }

    async fn secret_is_over(self, id: SecretId) {
        let over = alone(async move {
            let mut secret = load(id)?;
            (secret.stage, secret.line) = (Stage::Over, None);
            secret.outbox.clear();
            save(&mut secret).then_some(secret)
        });
        if let Some(secret) = over.await.flatten() {
            self.show_secret(secret);
        }
    }

    /// Fetches what is new, and sends what could not be sent before.
    pub async fn sync_secrets(self) {
        if !can_be_secret() {
            return;
        }
        let known: Vec<SecretId> = self
            .secrets
            .with_untracked(|all| all.values().filter(|s| s.stage != Stage::Over).map(|s| s.id).collect());
        let Ok(chats) = api::get::<Vec<SecretChat>>("/secret").await else { return };
        for id in known {
            if chats.iter().all(|c| c.id != id) {
                match self.secrets.with_untracked(|all| all.get(&id).map(|s| s.stage)) {
                    // Opened on another device, or taken back.
                    Some(Stage::Asked) => self.secrets.update(|all| {
                        all.remove(&id);
                    }),
                    _ => self.secret_is_over(id).await,
                }
            }
        }
        for chat in chats {
            self.take_secret(chat).await;
        }
    }

    async fn take_secret(self, chat: SecretChat) {
        let id = chat.id;
        if !chat.mine && chat.reply.is_none() {
            // An invitation lives on the server until somebody opens it.
            if self.secrets.with_untracked(|all| !all.contains_key(&id)) {
                let secret = Secret::new(&chat, Stage::Asked);
                self.notify_secretly(&secret, t!("Invites you to a secret chat"));
                self.show_secret(secret);
            }
            return;
        }
        if chat.mine && chat.reply.is_none() {
            return;
        }
        if chat.waiting.is_empty()
            && self.secrets.with_untracked(|all| all.get(&id).is_some_and(|s| s.stage == Stage::Open))
        {
            return self.send_secrets(id).await;
        }
        let arrived: Vec<Uuid> = chat.waiting.iter().map(|m| m.id).collect();
        let done = alone(async move {
            let Some(mut secret) = load(id) else { return Err(()) };
            if let (Stage::Waiting, Some(reply)) = (secret.stage, &chat.reply) {
                let mut keys = dom::recall(KEYS).and_then(|k| Keys::load(&k)).ok_or(())?;
                let line = keys.complete(reply).map_err(|_| ())?;
                secret.line = Some(line.save());
                secret.theirs = Some(reply.identity.clone());
                secret.stage = Stage::Open;
                if !dom::keep(KEYS, &keys.save()) {
                    return Err(());
                }
            }
            let mut news = false;
            for sealed in &chat.waiting {
                news |= secret.take(sealed.id, &sealed.text, sealed.at);
            }
            if save(&mut secret) { Ok((secret, news)) } else { Err(()) }
        });
        match done.await {
            Some(Ok((secret, news))) => {
                self.show_secret(secret.clone());
                if !arrived.is_empty() {
                    let _ = api::post::<()>("/secret/arrived", &Arrived { ids: arrived }).await;
                }
                if news && !self.is_watching_secret(id) {
                    self.notify_secretly(&secret, t!("Secret message"));
                }
                self.send_secrets(id).await;
            }
            // The keys on this device are gone, or somebody tampered with the answer. There is no way to go on.
            Some(Err(())) => {
                let _ = api::act("DELETE", &format!("/secret/{id}")).await;
                self.secret_is_over(id).await;
            }
            None => {}
        }
    }

    pub fn is_watching_secret(self, id: SecretId) -> bool {
        self.awake.get_untracked() && self.route.with_untracked(|r| *r == Route::Secret(id))
    }

    /// Says who, but not what.
    fn notify_secretly(self, secret: &Secret, what: &str) {
        if !prefs::alerts() || document().hidden() && outside::hears() {
            return;
        }
        let address = Route::Secret(secret.id).href();
        outside::show(self, &secret.peer.name, what, &format!("secret-{}", secret.id), address);
    }

    // ---- What people do ----

    /// Invites somebody, or opens the secret chat that is there already.
    pub fn start_secret(self, with: UserBrief) {
        spawn_local(async move {
            // The lock stays closed until everything is saved, so that the answer cannot overtake it, and two clicks do
            // not make two chats.
            let started = alone(async move {
                if let Some(there) = saved().into_iter().find(|s| s.peer.id == with.id && s.stage != Stage::Over) {
                    return Ok(there);
                }
                let mut keys = my_keys();
                let offer = keys.offer();
                if !dom::keep(KEYS, &keys.save()) {
                    return Err(nothing_is_kept());
                }
                let id = api::post("/secret", &StartSecret { with: with.id, offer: offer.clone() }).await?;
                let (reply, created_at, waiting) = (None, dom::now(), Vec::new());
                let chat = SecretChat { id, peer: with, mine: true, offer, reply, created_at, waiting };
                let mut secret = Secret::new(&chat, Stage::Waiting);
                if save(&mut secret) { Ok(secret) } else { Err(nothing_is_kept()) }
            });
            match started.await.unwrap_or_else(|| Err(nothing_is_kept())) {
                Ok(secret) => {
                    let id = secret.id;
                    self.show_secret(secret);
                    self.go(Route::Secret(id));
                }
                Err(error) => self.complain(&error),
            }
        });
    }

    /// Opens an invitation on this device.
    pub fn accept_secret(self, id: SecretId) {
        let Some(mut secret) = self.secrets.with_untracked(|all| all.get(&id).cloned()) else { return };
        spawn_local(async move {
            let accepted = alone(async move {
                // A second click, or another tab that was faster.
                if let Some(there) = load(id) {
                    return Ok(there);
                }
                let keys = my_keys();
                let (line, reply) = keys
                    .accept(&secret.offer)
                    .map_err(|_| api::fail("invalid", t!("This secret chat could not be opened")))?;
                secret.theirs = Some(secret.offer.identity.clone());
                (secret.line, secret.stage) = (Some(line.save()), Stage::Open);
                if !dom::keep(KEYS, &keys.save()) || !save(&mut secret) {
                    return Err(nothing_is_kept());
                }
                let done = api::post::<()>(&format!("/secret/{id}/accept"), &reply).await;
                done.map(|()| secret).inspect_err(|_| dom::forget(&format!("{CHAT}{id}")))
            });
            match accepted.await.unwrap_or_else(|| Err(nothing_is_kept())) {
                Ok(secret) => self.show_secret(secret),
                Err(error) => {
                    self.complain(&error);
                    // Without a network, the invitation is still there for another try.
                    if error.code == "not_found" {
                        self.secrets.update(|all| {
                            all.remove(&id);
                        });
                        self.go(Route::Home);
                    }
                }
            }
        });
    }

    /// Ends a secret chat for both, and removes it from this device.
    pub fn end_secret(self, id: SecretId) {
        spawn_local(async move {
            if let Err(error) = api::act("DELETE", &format!("/secret/{id}")).await {
                return self.complain(&error);
            }
            let gone = alone(async move {
                if let Some(secret) = load(id) {
                    forget_files(&secret.log);
                }
                dom::forget(&format!("{CHAT}{id}"));
            });
            gone.await;
            self.secrets.update(|all| {
                all.remove(&id);
            });
            if self.route.with_untracked(|r| *r == Route::Secret(id)) {
                self.go(Route::Home);
            }
        });
    }

    pub fn say_secretly(self, id: SecretId, body: String, file: Option<SecretFile>) {
        self.change_secret(id, move |secret| secret.say(body, file, dom::now()));
    }

    pub fn set_secret_life(self, id: SecretId, seconds: Option<u32>) {
        self.change_secret(id, move |secret| secret.set_life(seconds, dom::now()));
    }

    pub fn read_secret(self, id: SecretId) {
        let unread = self
            .secrets
            .with_untracked(|all| all.get(&id).is_some_and(|s| s.log.iter().any(|e| !e.mine && !e.read)));
        if unread {
            outside::clear(format!("secret-{id}"));
            self.change_secret(id, |secret| secret.read(dom::now()));
        }
    }

    /// Removes a message on both devices.
    pub fn erase_secretly(self, id: SecretId, entry: Uuid) {
        self.change_secret(id, move |secret| {
            let gone: Vec<Entry> = secret.log.iter().filter(|e| e.id == entry).cloned().collect();
            forget_files(&gone);
            secret.erase(entry);
        });
    }
}

/// The server does not need to keep my files any longer than the messages.
fn forget_files(entries: &[Entry]) {
    for entry in entries.iter().filter(|e| e.mine) {
        if let What::Said { file: Some(file), .. } = &entry.what {
            let id = file.id;
            spawn_local(async move {
                let _ = api::act("DELETE", &format!("/files/{id}")).await;
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use vodozemac::olm::OlmMessage;

    use super::*;

    /// Two devices that are in a secret chat with each other.
    fn pair() -> (Secret, Secret) {
        let (mut anns, bens) = (Keys::new(), Keys::new());
        let offer = anns.offer();
        let person = |n, name: &str| UserBrief {
            id: Uuid::from_u128(n),
            username: name.to_lowercase(),
            name: name.into(),
            avatar: None,
            bot: false,
        };
        let chat = |peer, mine| SecretChat {
            id: Uuid::nil(),
            peer,
            mine,
            offer: offer.clone(),
            reply: None,
            created_at: 0,
            waiting: Vec::new(),
        };
        let (mut ann, mut ben) = (
            Secret::new(&chat(person(2, "Ben"), true), Stage::Open),
            Secret::new(&chat(person(1, "Ann"), false), Stage::Open),
        );
        let (line, reply) = bens.accept(&offer).unwrap();
        ben.line = Some(line.save());
        ann.line = Some(anns.complete(&reply).unwrap().save());
        (ann, ben)
    }

    /// Everything that one has written goes to the other.
    fn pass(from: &mut Secret, to: &mut Secret, at: Millis) -> usize {
        from.outbox.drain(..).filter(|sent| to.take(sent.id, &sent.text, at)).count()
    }

    fn words(secret: &Secret) -> Vec<String> {
        let words = |e: &Entry| match &e.what {
            What::Said { body, .. } => body.clone(),
            What::Life(seconds) => format!("{seconds:?}"),
            What::Broken => "broken".into(),
        };
        secret.log.iter().map(words).collect()
    }

    #[test]
    fn messages_arrive_once_and_are_seen() {
        let (mut ann, mut ben) = pair();
        ann.say("Hi".into(), None, 1);
        ann.say("Are you there?".into(), None, 2);
        let twice = ann.outbox.clone();
        assert!(!ann.is_sent(ann.log[0].id));
        let sealed = serde_json::from_str::<OlmMessage>(&twice[1].text).unwrap().to_parts().1;
        assert!(!sealed.windows(14).any(|w| w == b"Are you there?"), "nobody on the way can read it");
        assert!(twice[0].text.len() == twice[1].text.len() && !twice[0].quiet, "the length says nothing");
        assert_eq!(pass(&mut ann, &mut ben, 3), 2);
        assert!(twice.iter().all(|sent| !ben.take(sent.id, &sent.text, 4)), "another tab was faster");
        assert_eq!((words(&ben), ben.unread()), (vec!["Hi".into(), "Are you there?".into()], 2));

        ben.read(5);
        assert!(ben.unread() == 0 && ben.outbox[0].quiet);
        pass(&mut ben, &mut ann, 6);
        assert!(ann.log.iter().all(|e| e.read) && ann.log.len() == 2);

        ben.erase(ann.log[0].id);
        pass(&mut ben, &mut ann, 7);
        assert_eq!(
            (words(&ann), words(&ben)),
            (vec!["Are you there?".to_owned()], vec!["Are you there?".to_owned()])
        );
    }

    #[test]
    fn messages_die_when_their_time_is_up() {
        let (mut ann, mut ben) = pair();
        ann.say("stays".into(), None, 0);
        ann.set_life(Some(5), 0);
        ann.set_life(Some(5), 0);
        ann.say("goes".into(), None, 0);
        pass(&mut ann, &mut ben, 1_000);
        assert_eq!((ben.life, words(&ben)), (Some(5), vec!["stays".into(), "Some(5)".into(), "goes".into()]));
        assert!(ben.expire(1_000_000).is_empty(), "not before it was read");

        ben.read(10_000);
        pass(&mut ben, &mut ann, 11_000);
        assert!(ben.expire(14_999).is_empty());
        assert_eq!(ben.expire(15_000).len(), 1);
        assert_eq!(ann.expire(16_000).len(), 1);
        assert_eq!(words(&ann), ["stays", "Some(5)"]);
    }

    #[test]
    fn nonsense_is_shown_as_such() {
        let (mut ann, mut ben) = pair();
        assert!(ben.take(Uuid::from_u128(9), "{}", 1));
        assert_eq!(words(&ben), ["broken"]);
        ann.say("still works".into(), None, 2);
        assert_eq!(pass(&mut ann, &mut ben, 2), 1);
    }

    #[test]
    fn old_messages_make_way() {
        let (mut ann, _) = pair();
        for n in 0..LOG_MAX as i64 + 5 {
            ann.write(Entry {
                id: Uuid::now_v7(),
                mine: true,
                at: n,
                what: What::Broken,
                read: true,
                life: None,
                dies_at: None,
            });
        }
        assert_eq!((ann.log.len(), ann.log[0].at, ann.last_at()), (LOG_MAX, 5, LOG_MAX as i64 + 4));
    }
}
