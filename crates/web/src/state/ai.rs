//! AI runs in progress. Their text streams in over the WebSocket.

use hubbub_protocol::{
    ChatId, MessageId, Uuid,
    ai::{AiFrame, AiStarted, AiStep, AiTask, AiTurn, StartAi},
    user::UserBrief,
};
use leptos::{prelude::*, task::spawn_local};

use super::{App, Ask, Room, ToastAction};
use crate::{
    api::{self, Reply},
    dom, prefs,
};

/// Stop waiting after this much silence.
const GIVE_UP_AFTER: u64 = 180_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    Thinking,
    Writing,
    Done,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub id: Uuid,
    pub chat_id: Option<ChatId>,
    pub thread_root: Option<MessageId>,
    /// Set when the whole chat is watching.
    pub by: Option<UserBrief>,
    pub model: String,
    pub text: String,
    pub state: Answer,
}

impl Run {
    pub fn is_live(&self) -> bool {
        matches!(self.state, Answer::Thinking | Answer::Writing)
    }
}

impl App {
    /// A run by its id. Frames can arrive before the call that started it returns, so create it when it is missing.
    fn run(self, id: Uuid) -> ArcRwSignal<Run> {
        if let Some(run) = self.runs.with_untracked(|r| r.get(&id).cloned()) {
            return run;
        }
        let run = ArcRwSignal::new(Run {
            id,
            chat_id: None,
            thread_root: None,
            by: None,
            model: String::new(),
            text: String::new(),
            state: Answer::Thinking,
        });
        self.runs.update(|r| {
            r.insert(id, run.clone());
        });
        run
    }

    pub(super) fn on_ai(self, frame: AiFrame) {
        // The answer is here as a real message already, so its last frames have nothing left to say.
        if self.ended.with_value(|ended| ended.contains(&frame.run_id)) {
            return;
        }
        let run = self.run(frame.run_id);
        // The list of live bubbles only has to be drawn again when it becomes known where this run belongs.
        let placed = run.with_untracked(|r| r.chat_id == frame.chat_id && r.by == frame.public_by);
        let public = frame.public_by.is_some();
        run.update(|r| {
            r.chat_id = frame.chat_id;
            r.thread_root = frame.thread_root;
            r.by = frame.public_by;
            match frame.step {
                AiStep::Started { model } => r.model = model,
                AiStep::Delta { text } => {
                    r.text.push_str(&text);
                    r.state = Answer::Writing;
                }
                AiStep::Done { text } => {
                    if !text.is_empty() {
                        r.text = text;
                    }
                    r.state = Answer::Done;
                }
                AiStep::Failed { message } => r.state = Answer::Failed(message),
            }
        });
        if !placed {
            self.runs.update(|_| {});
        }
        // Someone else's failure is not worth a bubble. The server does not even say what went wrong.
        let mine = run.with_untracked(|r| r.by.as_ref().is_some_and(|by| self.is_me(by.id)));
        if public && !mine && run.with_untracked(|r| matches!(r.state, Answer::Failed(_))) {
            self.finish_public_run(frame.run_id);
        }
        // The real message usually arrives at the same time. If it got lost, the bubble must not stay forever.
        if public && run.with_untracked(|r| r.state == Answer::Done) {
            dom::later(5_000, move || self.finish_public_run(frame.run_id));
        }
    }

    pub fn finish_public_run(self, id: Uuid) {
        self.ended.update_value(|ended| {
            ended.insert(id);
        });
        if self.runs.with_untracked(|r| r.contains_key(&id)) {
            self.runs.update(|r| {
                r.remove(&id);
            });
        }
    }

    /// After losing the connection halfway, the rest of the text never comes.
    pub(super) fn drop_stale_runs(self) {
        self.runs.update(|runs| {
            runs.retain(|_, run| run.with_untracked(|r| r.by.is_none()));
            for run in runs.values() {
                if run.with_untracked(Run::is_live) {
                    run.update(|r| {
                        r.state = Answer::Failed(t!("The connection dropped halfway. Ask again").into())
                    });
                }
            }
        });
    }

    pub async fn start_ai(self, chat_id: Option<ChatId>, task: AiTask) -> Reply<ArcRwSignal<Run>> {
        let request = StartAi { chat_id, task };
        let started: AiStarted = api::post("/ai/runs", &request).await?;
        let run = self.run(started.run_id);
        run.update(|r| {
            if r.model.is_empty() {
                r.model = started.model;
            }
        });
        let watched = run.clone();
        let mut seen = 0;
        spawn_local(async move {
            loop {
                dom::sleep(GIVE_UP_AFTER as i32).await;
                let (live, length) = watched.with_untracked(|r| (r.is_live(), r.text.len()));
                if !live {
                    return;
                }
                if length == seen {
                    watched.update(|r| r.state = Answer::Failed(t!("The AI has gone quiet. Try again").into()));
                    return;
                }
                seen = length;
            }
        });
        Ok(run)
    }

    pub fn stop_ai(self, id: Uuid) {
        spawn_local(async move {
            let _ = api::act("DELETE", &format!("/ai/runs/{id}")).await;
        });
    }

    /// Translates a message. The result appears right below it and only for me.
    pub fn translate(self, room: Room, message_id: MessageId) {
        spawn_local(async move {
            match self.start_ai(Some(room.id), AiTask::Translate { message_id, to: prefs::translate_into() }).await
            {
                Ok(run) => self.translations.update(|t| {
                    t.insert(message_id, run);
                }),
                Err(error) => self.complain(&error),
            }
        });
    }
}

impl Room {
    /// Asks the AI in private; the answer appears in the side panel.
    pub fn ask(self, app: App, question: String, task: Option<AiTask>) {
        let typed = task.is_none();
        let ask = Ask { id: Uuid::new_v4(), question: question.clone(), typed, answer: ArcRwSignal::new(None) };
        let history = self.asks.with_untracked(|asks| history(asks));
        let answer = ask.answer.clone();
        self.asks.update(|asks| asks.push(ask));
        let task = task.unwrap_or(AiTask::Ask { question, history, thread_root: None });
        spawn_local(async move {
            match app.start_ai(Some(self.id), task).await {
                Ok(run) => answer.set(Some(Ok(run))),
                Err(error) => {
                    if error.code == "no_ai" {
                        app.toast(error.message.clone(), true, Some(ToastAction::ConnectAi));
                    }
                    answer.set(Some(Err(error.message)));
                }
            }
        });
    }
}

/// Earlier questions and answers, so the AI understands what "and yesterday?" is about.
fn history(asks: &[Ask]) -> Vec<AiTurn> {
    asks.iter()
        .filter_map(|ask| {
            let text = ask.answer.with_untracked(|a| match a {
                Some(Ok(run)) => run.with_untracked(|r| (r.state == Answer::Done).then(|| r.text.clone())),
                _ => None,
            })?;
            Some([AiTurn { from_me: true, text: ask.question.clone() }, AiTurn { from_me: false, text }])
        })
        .flatten()
        .collect()
}
