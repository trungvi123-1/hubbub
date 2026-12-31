//! What the plugin studio and the widget dialog share: trying a script for real, and an AI that writes one.

use hubbub_protocol::{
    ai::AiTask,
    card::Card,
    lang,
    plugin::{Manifest, PluginEvent, PluginOutput, PreviewPlugin, PreviewReport},
};
use leptos::{prelude::*, task::spawn_local};
use serde_json::Value;
use web_sys::KeyboardEvent;

use super::card::CardView;
use crate::{
    api, dom,
    route::{Route, Tab},
    state::{Answer, App, Run, use_app},
    ui::{Glyph, Icon, Rich},
};

// ---- Trying it ----

/// How long someone has to stop typing before the preview follows.
const PAUSE_MS: u64 = 350;

/// A trial really runs in the server's sandbox, but posts nothing anywhere.
#[derive(Clone, Copy)]
pub struct Trial {
    app: App,
    source: Signal<String>,
    /// What stands in the field to try commands.
    pub command: RwSignal<String>,
    pub running: RwSignal<Option<String>>,
    pub report: RwSignal<Option<PreviewReport>>,
    /// The card on show and its state, so its buttons can be tried too.
    card: RwSignal<Option<Card>>,
    state: RwSignal<Value>,
    /// Goes up with every fresh start. An answer that comes after the next start is thrown away.
    round: StoredValue<u32>,
    /// Goes up with every key, to notice a pause.
    keys: StoredValue<u32>,
}

impl Trial {
    pub fn new(source: Signal<String>) -> Self {
        Self {
            app: use_app(),
            source,
            command: RwSignal::new(String::new()),
            running: RwSignal::new(None),
            report: RwSignal::new(None),
            card: RwSignal::new(None),
            state: RwSignal::new(Value::Null),
            round: StoredValue::new(0),
            keys: StoredValue::new(0),
        }
    }

    /// Back to an empty stage.
    pub fn clear(self) {
        self.round.update_value(|n| *n += 1);
        self.keys.update_value(|n| *n += 1);
        self.running.set(None);
        self.report.set(None);
        self.card.set(None);
        self.state.set(Value::Null);
    }

    pub fn error(self) -> Option<String> {
        self.report.with(|r| r.as_ref().and_then(|r| r.error.clone()))
    }

    /// Runs the plugin's first command. What was typed after it stays.
    pub fn start(self) {
        let Ok(manifest) = self.source.with_untracked(|s| Manifest::parse(s)) else { return };
        let Some(command) = manifest.commands.first() else { return };
        let typed = self.command.get_untracked();
        let same = typed.trim_start_matches('/').split_whitespace().next() == Some(command.name.as_str());
        if !same {
            self.command.set(format!("/{}", command.name));
        }
        self.run_command();
    }

    /// The same once nothing has changed for a moment, for a preview that follows a form.
    pub fn start_soon(self) {
        self.keys.update_value(|n| *n += 1);
        let key = self.keys.get_value();
        dom::later(PAUSE_MS, move || {
            if self.keys.try_get_value() == Some(key) {
                self.start();
            }
        });
    }

    pub fn run_command(self) {
        let text = self.command.get_untracked();
        let text = text.trim().trim_start_matches('/');
        let (name, args) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        self.round.update_value(|n| *n += 1);
        self.run(PluginEvent::Command { name: name.to_owned(), args: args.trim().to_owned() }, "command".into());
    }

    fn press(self, id: String, value: Option<String>) {
        if self.running.with_untracked(Option::is_none) {
            self.run(PluginEvent::Action { id: id.clone(), value: value.unwrap_or_default() }, id);
        }
    }

    fn run(self, event: PluginEvent, what: String) {
        let fresh = matches!(event, PluginEvent::Command { .. });
        let state = if fresh { Value::Null } else { self.state.get_untracked() };
        let request = PreviewPlugin { source: self.source.get_untracked(), event, state };
        let round = self.round.get_value();
        self.running.set(Some(what));
        spawn_local(async move {
            let done = api::post::<PreviewReport>("/plugins/preview", &request).await;
            if self.round.try_get_value() != Some(round) {
                return;
            }
            self.running.set(None);
            match done {
                Ok(report) => {
                    let (card, state) = report.output.clone().map(|o| (o.card, o.state)).unwrap_or_default();
                    // The old card stays until the new one is there, so nothing flickers.
                    if fresh || card.is_some() {
                        self.card.set(card);
                    }
                    if fresh || state.is_some() {
                        self.state.set(state.unwrap_or_default());
                    }
                    self.report.set(Some(report));
                }
                Err(error) => self.app.complain(&error),
            }
        });
    }
}

/// What the trial gave, the way a chat shows it. Its buttons work.
#[component]
pub fn Stage(
    trial: Trial,
    /// Only the card, for people who care about nothing else.
    #[prop(optional)]
    card_only: bool,
) -> impl IntoView {
    let press = move |(id, value): (String, Option<String>)| trial.press(id, value);
    let card = Memo::new(move |_| trial.card.get().unwrap_or_default());
    let origin = Memo::new(move |_| {
        let manifest = trial.source.with(|s| Manifest::parse(s)).ok()?.localized(lang::current());
        Some((manifest.icon, manifest.name))
    });
    view! {
        <div class="tryout-stage">
            {move || trial.report.get().filter(|_| !card_only).and_then(|r| r.output).map(|o| view! { <Said output=o/> })}
            <Show when=move || trial.card.with(Option::is_some)>
                <section class="burst has-card"><div class="sheet"><article class="msg">
                    {move || origin.get().map(|(icon, name)| view! {
                        <p class="origin"><i class="plugin-icon">{icon}</i>{name}</p>
                    })}
                    <CardView card on_press=press busy=trial.running/>
                </article></div></section>
            </Show>
            // A press often answers with a word or two. Its line is always there, so that nothing moves.
            <Show when=move || card_only && trial.card.with(Option::is_some)>
                <p class="quiet desk-note" role="status">{move || {
                    trial.report.get().and_then(|r| r.output).and_then(|o| o.toast.or(o.whisper)).map(|text| view! { <Rich text/> })
                }}</p>
            </Show>
            <Show when=move || trial.report.with(Option::is_none)>
                <p class="quiet">{t!("The result shows up here, just as it would in a chat. Nobody else sees it.")}</p>
            </Show>
        </div>
    }
}

/// The texts a plugin returned, each with where it would go.
#[component]
fn Said(output: PluginOutput) -> impl IntoView {
    let lines = [
        (t!("Posted in the chat"), output.text),
        (t!("Told only to the caller"), output.whisper),
        (t!("Put into the message field"), output.draft),
        (t!("Shown as a small notice"), output.toast),
    ];
    lines
        .into_iter()
        .filter_map(|(label, text)| Some((label, text?)))
        .map(|(label, text)| view! { <div class="report"><small>{label}</small><Rich text/></div> })
        .collect_view()
}

// ---- Letting the AI write it ----

/// My AI writing or changing a script. The text streams into `source`.
#[derive(Clone, Copy)]
pub struct Writer {
    app: App,
    source: RwSignal<String>,
    run: RwSignal<Option<ArcRwSignal<Run>>>,
}

impl Writer {
    /// `on_end` learns whether it worked out. If not, `source` is what it was before.
    pub fn new(source: RwSignal<String>, on_end: impl Fn(bool) + 'static) -> Self {
        let writer = Self { app: use_app(), source, run: RwSignal::new(None) };
        let before = StoredValue::new(String::new());
        Effect::new(move |_| {
            let Some(run) = writer.run.get() else { return };
            let (text, state) = run.with(|r| (r.text.clone(), r.state.clone()));
            match state {
                Answer::Thinking => before.set_value(source.get_untracked()),
                Answer::Writing => source.set(text),
                Answer::Done => {
                    source.set(text);
                    writer.run.set(None);
                    on_end(true);
                }
                Answer::Failed(message) => {
                    source.set(before.get_value());
                    writer.run.set(None);
                    writer.app.toast(message, true, None);
                    on_end(false);
                }
            }
        });
        writer
    }

    pub fn busy(self) -> bool {
        self.run.with(Option::is_some)
    }

    pub fn ask(self, request: String, error: Option<String>) {
        if request.trim().is_empty() || self.run.with_untracked(Option::is_some) {
            return;
        }
        let source = Some(self.source.get_untracked()).filter(|s| !s.trim().is_empty());
        let task = AiTask::WritePlugin { request, source, error };
        spawn_local(async move {
            match self.app.start_ai(None, task).await {
                Ok(run) => self.run.set(Some(run)),
                Err(error) => self.app.complain(&error),
            }
        });
    }
}

/// Where people say in their own words what to build or change.
#[component]
pub fn Wish(
    #[prop(into)] label: Signal<&'static str>,
    /// Each puts a request into the field.
    #[prop(optional)]
    ideas: Vec<&'static str>,
    /// The AI is at work.
    busy: Signal<bool>,
    #[prop(into)] on_ask: Callback<String>,
) -> impl IntoView {
    let app = use_app();
    let wish = RwSignal::new(String::new());
    let ask = move || {
        if !busy.get_untracked() && !wish.with_untracked(|w| w.trim().is_empty()) {
            on_ask.run(wish.get_untracked());
            wish.try_set(String::new());
        }
    };
    let connected = move || app.has_ai();
    view! {
        <form class="wish" on:submit=move |e| { e.prevent_default(); ask() }>
            <label for="wish">{label}</label>
            <Show when=connected fallback=move || view! {
                <p class="quiet">{t!("Say it in your own words and your AI builds it. Connect an AI once to use this.")}</p>
                <a class="btn" href=Route::Settings(Some(Tab::Ai)).href()>{t!("Connect an AI")}</a>
            }>
                <div>
                    <textarea id="wish" class="input" rows="2" maxlength="2000" prop:value=wish disabled=busy
                        placeholder=t!("Say it in your own words")
                        on:input=move |e| wish.set(event_target_value(&e))
                        on:keydown=move |e: KeyboardEvent| if e.key() == "Enter" && !e.shift_key() && !e.is_composing() && e.key_code() != 229 {
                            e.prevent_default();
                            ask();
                        }></textarea>
                    <button type="submit" class="btn" disabled=move || busy.get() || wish.with(|w| w.trim().is_empty())>
                        <Glyph icon=Icon::Ask/>
                        {move || if busy.get() { t!("Writing…") } else { t!("Let AI build it") }}
                    </button>
                </div>
                {(!ideas.is_empty()).then(|| view! {
                    <div class="starters">
                        {ideas.iter().copied().map(|idea| view! {
                            <button type="button" class="btn small" on:click=move |_| { wish.set(idea.into()); dom::focus("wish") }>{idea}</button>
                        }).collect_view()}
                    </div>
                })}
            </Show>
        </form>
    }
}

/// An error in the script, and the way out for people who do not read code.
#[component]
pub fn Trouble(trial: Trial, writer: Writer) -> impl IntoView {
    move || {
        trial.error().map(|error| {
            view! {
                <div class="trouble" role="alert">
                    <p>{error.clone()}</p>
                    <button type="button" class="btn small" disabled=move || writer.busy()
                        on:click=move |_| writer.ask(t!("Please fix this error").into(), Some(error.clone()))>
                        <Glyph icon=Icon::Ask/>{t!("Let AI fix it")}
                    </button>
                </div>
            }
        })
    }
}

/// Stands in for the code while the AI writes, for everyone who does not want to look at code.
#[component]
pub fn Progress(writer: Writer) -> impl IntoView {
    let lines = move || writer.source.with(|s| s.lines().count());
    view! {
        <Show when=move || writer.busy()>
            <p class="quiet" role="status">
                {t!("Your AI is building it…")} " "
                {move || tn!(lines() as i64, "1 line so far", "{n} lines so far")}
            </p>
        </Show>
    }
}
