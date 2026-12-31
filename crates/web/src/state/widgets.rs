//! Widgets: the ones on the screen, kept in step with the server, and sketches, which only I see until I send them.

use std::collections::VecDeque;

use hubbub_protocol::{
    ChatId, MessageId, Uuid,
    ai::AiTask,
    chat::{Message, ReplyPreview},
    widget::{ChangeWidget, SendWidget, Widget, WidgetChange, page_in},
};
use leptos::{prelude::*, task::spawn_local};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Answer, App, Room, Run, ToastAction};
use crate::{
    api::{self, Reply, fail},
    dom,
};

/// How many changes a widget remembers.
const RECENT: usize = 60;

/// What a widget keeps.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Kept {
    pub widget: Widget,
    /// The latest changes, so that a frame knows when its own are part of it.
    pub recent: VecDeque<Uuid>,
}

impl Kept {
    fn take(&mut self, change: WidgetChange) -> bool {
        let id = change.id;
        let taken = self.widget.take(change);
        if taken {
            self.note(id);
        }
        taken
    }

    /// This change is part of it now.
    fn note(&mut self, id: Uuid) {
        if !self.recent.contains(&id) {
            self.recent.push_back(id);
            self.recent.truncate_front(RECENT);
        }
    }
}

/// Keeps only the last few.
trait TruncateFront {
    fn truncate_front(&mut self, max: usize);
}

impl<T> TruncateFront for VecDeque<T> {
    fn truncate_front(&mut self, max: usize) {
        while self.len() > max {
            self.pop_front();
        }
    }
}

/// `None` while it loads, an error text when it cannot be loaded.
pub type Shared = ArcRwSignal<Option<Result<Kept, String>>>;

// ---- Sent ones ----

impl App {
    /// A widget came on the screen. It stays in step with the server until [`App::leave_widget`].
    pub fn watch_widget(self, id: MessageId) -> Shared {
        let mut first = false;
        let shared = self
            .widgets
            .try_update_value(|all| {
                let (viewers, shared) = all.entry(id).or_insert_with(|| {
                    first = true;
                    (0, ArcRwSignal::new(None))
                });
                *viewers += 1;
                shared.clone()
            })
            .unwrap_or_else(|| ArcRwSignal::new(None));
        if first {
            spawn_local(self.load_widget(id));
        }
        shared
    }

    pub fn leave_widget(self, id: MessageId) {
        self.widgets.update_value(|all| {
            if let Some((viewers, _)) = all.get_mut(&id) {
                *viewers -= 1;
                if *viewers == 0 {
                    all.remove(&id);
                }
            }
        });
    }

    fn widget(self, id: MessageId) -> Option<Shared> {
        self.widgets.with_value(|all| all.get(&id).map(|(_, shared)| shared.clone()))
    }

    pub async fn load_widget(self, id: MessageId) {
        let loaded = api::get::<Widget>(&format!("/messages/{id}/widget")).await;
        let Some(shared) = self.widget(id) else { return };
        shared.update(|now| match loaded {
            Ok(widget) => {
                let recent = match now {
                    Some(Ok(kept)) if kept.widget.revision > widget.revision => return,
                    Some(Ok(kept)) => std::mem::take(&mut kept.recent),
                    _ => VecDeque::new(),
                };
                *now = Some(Ok(Kept { widget, recent }));
            }
            Err(error) if !matches!(now, Some(Ok(_))) => *now = Some(Err(error.message)),
            Err(_) => {}
        });
    }

    pub(super) fn on_widget_change(self, id: MessageId, change: WidgetChange) {
        let Some(shared) = self.widget(id) else { return };
        let (this, revision) = (change.id, change.revision);
        let mut missed = true;
        shared.update(|now| {
            if let Some(Ok(kept)) = now {
                missed = !kept.take(change);
            }
        });
        if missed {
            spawn_local(async move {
                self.load_widget(id).await;
                // Otherwise the frame would still put it on top, and it would count twice.
                shared.update(|now| match now {
                    Some(Ok(kept)) if kept.widget.revision >= revision => kept.note(this),
                    _ => {}
                });
            });
        }
    }

    /// Changes may have been missed while the connection was down.
    pub(super) fn reload_widgets(self) {
        for id in self.widgets.with_value(|all| all.keys().copied().collect::<Vec<_>>()) {
            spawn_local(self.load_widget(id));
        }
    }

    pub async fn change_widget(self, id: MessageId, change: ChangeWidget) -> Reply<()> {
        let done: WidgetChange = api::post(&format!("/messages/{id}/widget"), &change).await?;
        self.on_widget_change(id, done);
        Ok(())
    }

    /// Waits until the AI is done.
    pub async fn finished(self, run: &ArcRwSignal<Run>) -> Result<String, String> {
        loop {
            let ended = run.with_untracked(|r| match &r.state {
                Answer::Done => Some(Ok(r.text.clone())),
                Answer::Failed(message) => Some(Err(message.clone())),
                Answer::Thinking | Answer::Writing => None,
            });
            match ended {
                Some(result) => {
                    self.finish_public_run(run.with_untracked(|r| r.id));
                    return result;
                }
                None => dom::sleep(80).await,
            }
        }
    }
}

// ---- Sketches ----

/// What went wrong with a sketch.
#[derive(Debug, Clone, PartialEq)]
pub enum Trouble {
    /// The AI came up with nothing. This is why.
    Answer(String),
    /// The page has a mistake. These are the words of the browser, which only help those who read code, and the AI.
    Code(String),
}

/// A widget I am still working on. It stands at the end of the chat, and only I see it.
#[derive(Clone)]
pub struct Sketch {
    pub id: Uuid,
    pub thread_root: Option<MessageId>,
    /// The message it answers, and all of its words.
    pub reply_to: Option<ReplyPreview>,
    words: String,
    pub page: ArcRwSignal<String>,
    /// The page before the last change, to go back.
    pub before: ArcRwSignal<Option<String>>,
    /// The AI that is writing right now.
    pub run: ArcRwSignal<Option<ArcRwSignal<Run>>>,
    /// Goes up whenever the page has to start afresh.
    pub version: ArcRwSignal<u32>,
    pub kept: ArcRwSignal<Kept>,
    pub trouble: ArcRwSignal<Option<Trouble>>,
    /// Whether its code is shown.
    pub coding: ArcRwSignal<bool>,
    /// The last thing I asked for, and the mistake it should fix.
    pub asked: ArcRwSignal<(String, Option<String>)>,
    /// I did not want to wait for the answer.
    stopped: ArcRwSignal<bool>,
}

impl PartialEq for Sketch {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

/// What of a sketch survives closing the page.
#[derive(Serialize, Deserialize)]
struct Saved {
    id: Uuid,
    thread_root: Option<MessageId>,
    reply_to: Option<ReplyPreview>,
    words: String,
    page: String,
}

fn key(chat: ChatId) -> String {
    format!("sketches.{chat}")
}

pub(super) fn recall(chat: ChatId) -> Vec<Sketch> {
    let saved: Vec<Saved> =
        dom::recall(&key(chat)).and_then(|saved| serde_json::from_str(&saved).ok()).unwrap_or_default();
    saved
        .into_iter()
        .map(|s| Sketch { id: s.id, ..Sketch::new(s.thread_root, s.reply_to, s.words, s.page) })
        .collect()
}

impl Sketch {
    pub fn new(
        thread_root: Option<MessageId>,
        reply_to: Option<ReplyPreview>,
        words: String,
        page: String,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            thread_root,
            reply_to,
            words,
            page: ArcRwSignal::new(page),
            before: ArcRwSignal::new(None),
            run: ArcRwSignal::new(None),
            version: ArcRwSignal::new(0),
            kept: ArcRwSignal::new(Kept::default()),
            trouble: ArcRwSignal::new(None),
            coding: ArcRwSignal::new(false),
            asked: ArcRwSignal::default(),
            stopped: ArcRwSignal::new(false),
        }
    }

    /// Starts afresh with another page.
    pub fn show(&self, page: String) {
        self.trouble.set(None);
        self.kept.set(Kept::default());
        self.page.set(page);
        self.version.update(|v| *v += 1);
    }

    /// The message it answers, the way widgets see it.
    pub fn about(&self) -> Value {
        self.reply_to.as_ref().map_or(Value::Null, |r| {
            let text = if self.words.is_empty() { &r.text } else { &self.words };
            json!({ "id": r.id, "author": r.who(), "text": text })
        })
    }

    /// What the AI has written so far does not count.
    pub fn stop(&self, app: App) {
        if let Some(run) = self.run.get_untracked() {
            self.stopped.set(true);
            app.stop_ai(run.with_untracked(|r| r.id));
        }
    }

    pub fn change(&self, app: App, change: &ChangeWidget) -> Reply<()> {
        let (me, name) = app
            .me
            .with_untracked(|m| m.as_ref().map(|m| (m.user.id, m.user.display_name.clone())).unwrap_or_default());
        let mut done = Ok(());
        self.kept.update(|kept| match kept.widget.change(change, me, &name) {
            Ok(change) => {
                let _ = kept.take(change);
            }
            Err(message) => done = Err(fail("invalid", message)),
        });
        done
    }
}

impl Room {
    /// Starts a new widget at the end of the chat and lets my AI build it.
    pub fn build(self, app: App, sketch: Sketch, request: String) {
        self.place(sketch.clone());
        self.ask_for(app, sketch, request, None);
    }

    pub fn place(self, sketch: Sketch) {
        let in_thread = sketch.thread_root.is_some();
        self.sketches.update(|list| list.push(sketch));
        self.save_sketches();
        if !in_thread {
            self.show_latest();
        }
    }

    /// Asks for the page, or for a change to it. If that fails, everything stays as it was.
    pub fn ask_for(self, app: App, sketch: Sketch, request: String, error: Option<String>) {
        if request.trim().is_empty() || sketch.run.with_untracked(Option::is_some) {
            return;
        }
        sketch.asked.set((request.clone(), error.clone()));
        sketch.stopped.set(false);
        sketch.trouble.set(None);
        let source = Some(sketch.page.get_untracked()).filter(|page| !page.trim().is_empty());
        let message = Some(sketch.words.clone()).filter(|words| !words.is_empty());
        let task = AiTask::WriteWidget { request, source, error, message };
        spawn_local(async move {
            let run = match app.start_ai(Some(self.id), task).await {
                Ok(run) => run,
                Err(error) => {
                    if error.code == "no_ai" {
                        app.toast(error.message.clone(), true, Some(ToastAction::ConnectAi));
                    }
                    return sketch.trouble.set(Some(Trouble::Answer(error.message)));
                }
            };
            sketch.run.set(Some(run.clone()));
            sketch.version.update(|v| *v += 1);
            // The frame has drawn everything so far and only has to start it, or to go back to the old page.
            match app.finished(&run).await.map(|text| page_in(&text).to_owned()) {
                _ if sketch.stopped.get_untracked() => {}
                Ok(page) if page.is_empty() => {
                    let message = t!("Your AI did not come up with a widget. Try other words").into();
                    sketch.trouble.set(Some(Trouble::Answer(message)));
                }
                Ok(page) => {
                    let old = sketch.page.get_untracked();
                    sketch.before.set(Some(old).filter(|old| !old.is_empty()));
                    sketch.kept.set(Kept::default());
                    sketch.page.set(page);
                }
                Err(message) => sketch.trouble.set(Some(Trouble::Answer(message))),
            }
            sketch.run.set(None);
            self.save_sketches();
        });
    }

    /// Once more, after it did not work.
    pub fn ask_again(self, app: App, sketch: Sketch) {
        let (request, error) = sketch.asked.get_untracked();
        self.ask_for(app, sketch, request, error);
    }

    pub fn drop_sketch(self, app: App, id: Uuid) {
        let gone = self.sketches.try_update(|list| {
            let at = list.iter().position(|s| s.id == id)?;
            Some(list.remove(at))
        });
        if let Some(sketch) = gone.flatten() {
            sketch.stop(app);
        }
        self.save_sketches();
    }

    /// Everyone gets it, just as it is now.
    pub async fn send_sketch(self, app: App, sketch: &Sketch, height: u16) -> Reply<MessageId> {
        let request = SendWidget {
            source: sketch.page.get_untracked(),
            data: sketch.kept.with_untracked(|kept| kept.widget.data.clone()),
            height,
            reply_to: sketch.reply_to.as_ref().map(|r| r.id),
            thread_root: sketch.thread_root,
        };
        let message: Message = api::post(&format!("/chats/{}/widgets", self.id), &request).await?;
        let id = message.id;
        self.drop_sketch(app, sketch.id);
        self.sent(app, message);
        if sketch.thread_root.is_none() {
            self.show_latest();
        }
        Ok(id)
    }

    pub fn save_sketches(self) {
        let saved: Vec<Saved> = self.sketches.with_untracked(|list| {
            list.iter()
                .map(|s| Saved {
                    id: s.id,
                    thread_root: s.thread_root,
                    reply_to: s.reply_to.clone(),
                    words: s.words.clone(),
                    page: s.page.get_untracked(),
                })
                .filter(|s| !s.page.is_empty())
                .collect()
        });
        match serde_json::to_string(&saved) {
            Ok(text) if !saved.is_empty() => dom::remember(&key(self.id), &text),
            _ => dom::forget(&key(self.id)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_counts_once_however_it_arrives() {
        let change = |revision: i64| WidgetChange {
            id: Uuid::from_u128(revision as u128),
            revision,
            data: [("n".to_owned(), json!(revision))].into_iter().collect(),
            part: None,
        };
        let mut kept = Kept::default();
        assert!(kept.take(change(1)) && kept.take(change(1)), "the answer and the event bring the same change");
        assert_eq!(kept.recent.len(), 1);
        assert!(!kept.take(change(3)), "the one before is missing, so everything has to be loaded");
        assert_eq!((kept.widget.revision, kept.recent.len()), (1, 1));
        kept.widget.revision = 3;
        kept.note(change(3).id);
        assert!(kept.take(change(2)) && kept.take(change(3)));
        assert_eq!(kept.recent.len(), 3);
        for revision in 4..200 {
            assert!(kept.take(change(revision)));
        }
        assert_eq!((kept.recent.len(), kept.widget.data["n"].clone()), (RECENT, json!(199)));
    }
}
