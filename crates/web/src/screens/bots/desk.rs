//! The page of one of my bots. Whatever is written here is saved while it is written.

use hubbub_protocol::{
    UserId,
    bot::{Bot, Habits, Mind, Reply, UpdateBot},
    limits,
    user::UserBrief,
};
use leptos::{html, prelude::*, task::spawn_local};

use super::{
    AddTo, NewBot,
    alarms::Alarms,
    parts::{Places, Plugins, Profile, Program, Sharing},
};
use crate::{
    api, dom,
    route::{Route, Tab},
    screens::composer::insert_at_caret,
    state::{App, use_app},
    ui::{Avatar, BotMark, Empty, Face, Glyph, Icon, IconButton, Size, Skeleton, Switch},
};

/// Long enough to finish a word, short enough not to wonder.
const PAUSE_MS: u64 = 800;

#[component]
pub fn BotPage(id: Option<UserId>) -> impl IntoView {
    let app = use_app();
    let bot = RwSignal::new(None::<Bot>);
    let missing = RwSignal::new(false);
    let saving = RwSignal::new(Saving::Nothing);
    if let Some(id) = id {
        spawn_local(async move {
            match api::get(&format!("/bots/{id}")).await {
                Ok(found) => drop(bot.try_set(Some(found))),
                Err(error) if error.code == "not_found" => drop(missing.try_set(true)),
                Err(error) => app.complain(&error),
            }
        });
    }
    let title = move || match id {
        None => t!("New bot").to_owned(),
        Some(_) => bot.with(|b| b.as_ref().map(|b| b.user.display_name.clone())).unwrap_or_default(),
    };
    let ready = Memo::new(move |_| bot.with(Option::is_some));
    view! {
        <section class="page">
            <header class="bar">
                <a class="icon-btn back always" href=Route::Bots.href() aria-label=t!("Back to your bots")><Glyph icon=Icon::Back/></a>
                <h1>{title}</h1>
                <span class="saving" role="status">{move || saving.get().words()}</span>
            </header>
            <div class="scroller plain">
                <div class="column">
                    {move || match (id, ready.get(), missing.get()) {
                        (None, ..) => view! { <NewBot/> }.into_any(),
                        (_, true, _) => view! { <Desk bot=Signal::derive(move || bot.get().expect("it is there")) set=bot saving/> }.into_any(),
                        (_, _, true) => view! {
                            <Empty icon=Icon::Bot title=t!("This bot is gone") text=t!("It may have been deleted, or it belongs to someone else.")>
                                <a class="btn" href=Route::Bots.href()>{t!("Back to your bots")}</a>
                            </Empty>
                        }.into_any(),
                        _ => view! { <Skeleton rows=5/> }.into_any(),
                    }}
                </div>
            </div>
        </section>
    }
}

/// Whether the server knows what is on the screen.
#[derive(Debug, Clone, PartialEq)]
pub enum Saving {
    Nothing,
    Going,
    Done,
    Failed(String),
}

impl Saving {
    fn words(self) -> AnyView {
        match self {
            Self::Nothing => ().into_any(),
            Self::Going => t!("Saving…").into_any(),
            Self::Done => t!("Saved").into_any(),
            Self::Failed(why) => view! { <b class="tone-bad">{why}</b> }.into_any(),
        }
    }
}

// ---- What it says, while it is written ----

/// An answer and what calls for it, as they stand in their fields.
#[derive(Clone, Copy, PartialEq)]
struct Rule {
    id: u32,
    /// Separated by commas.
    on: RwSignal<String>,
    say: RwSignal<Vec<Line>>,
}

#[derive(Clone, Copy, PartialEq)]
struct Line {
    id: u32,
    text: RwSignal<String>,
}

impl Rule {
    fn read(self) -> Reply {
        let on = self.on.with(|on| on.split(',').map(str::to_owned).collect());
        let say = self.say.with(|lines| lines.iter().map(|line| line.text.get()).collect());
        Reply { on, say }.tidy()
    }
}

#[derive(Clone, Copy)]
struct Draft {
    welcome: RwSignal<String>,
    rules: RwSignal<Vec<Rule>>,
    thinks: RwSignal<bool>,
    instructions: RwSignal<String>,
    daily: RwSignal<u32>,
    count: StoredValue<u32>,
    /// New fields live as long as the page, even when a press makes them.
    owner: StoredValue<Owner>,
}

impl Draft {
    fn of(habits: &Habits) -> Self {
        let draft = Self {
            welcome: RwSignal::new(habits.welcome.clone()),
            rules: RwSignal::new(Vec::new()),
            thinks: RwSignal::new(habits.mind.is_some()),
            instructions: RwSignal::new(habits.mind.as_ref().map(|m| m.instructions.clone()).unwrap_or_default()),
            daily: RwSignal::new(habits.daily),
            count: StoredValue::new(0),
            owner: StoredValue::new(Owner::current().expect("the page has an owner")),
        };
        draft.rules.set(habits.replies.iter().map(|reply| draft.rule(reply)).collect());
        draft
    }

    fn next(self) -> u32 {
        self.count.update_value(|n| *n += 1);
        self.count.get_value()
    }

    fn line(self, text: &str) -> Line {
        let text = self.owner.with_value(|owner| owner.with(|| RwSignal::new(text.to_owned())));
        Line { id: self.next(), text }
    }

    fn rule(self, reply: &Reply) -> Rule {
        let mut lines: Vec<Line> = reply.say.iter().map(|say| self.line(say)).collect();
        if lines.is_empty() {
            lines.push(self.line(""));
        }
        let make = || (RwSignal::new(reply.on.join(", ")), RwSignal::new(lines.clone()));
        let (on, say) = self.owner.with_value(|owner| owner.with(make));
        Rule { id: self.next(), on, say }
    }

    /// Everything that the bot can use as it is. Half an answer waits until it is whole.
    fn habits(self) -> Habits {
        let replies = self.rules.with(|rules| {
            rules.iter().map(|rule| rule.read()).filter(|r| !r.is_blank() && r.problem().is_none()).collect()
        });
        Habits {
            welcome: self.welcome.with(|w| w.trim().to_owned()),
            replies,
            mind: self
                .thinks
                .get()
                .then(|| Mind { instructions: self.instructions.with(|i| i.trim().to_owned()) }),
            daily: self.daily.get().clamp(1, limits::BOT_DAILY_MAX),
        }
    }
}

/// Tells the server what the bot says from now on.
async fn save(id: UserId, habits: Habits) -> Result<Bot, String> {
    let change = UpdateBot { habits: Some(habits), ..UpdateBot::default() };
    api::patch::<Bot>(&format!("/bots/{id}"), &change).await.map_err(|error| error.message)
}

// ---- The page ----

#[component]
fn Desk(bot: Signal<Bot>, set: RwSignal<Option<Bot>>, saving: RwSignal<Saving>) -> impl IntoView {
    let app = use_app();
    let id = bot.with_untracked(|b| b.user.id);
    let draft = bot.with_untracked(|b| Draft::of(&b.habits));
    let known = StoredValue::new(untrack(|| draft.habits()));
    let turn = StoredValue::new(0u32);
    let is_new = move |habits: &Habits| known.with_value(|k| k != habits);
    let send = move |habits: Habits| async move {
        let _ = saving.try_set(Saving::Going);
        let done = save(id, habits.clone()).await;
        let after = match done {
            Ok(bot) => {
                let _ = known.try_set_value(habits);
                let _ = set.try_set(Some(bot));
                Saving::Done
            }
            Err(why) => Saving::Failed(why),
        };
        let _ = saving.try_set(after);
    };
    Effect::new(move |_| {
        let habits = draft.habits();
        turn.update_value(|n| *n += 1);
        let mine = turn.get_value();
        if is_new(&habits) {
            dom::later(PAUSE_MS, move || {
                if turn.try_get_value() == Some(mine) {
                    spawn_local(send(habits));
                }
            });
        }
    });
    // Whoever leaves right after the last word keeps it too.
    on_cleanup(move || {
        let habits = untrack(|| draft.habits());
        if is_new(&habits) {
            spawn_local(async move {
                if let Err(why) = save(id, habits).await {
                    app.toast(why, true, None);
                }
            });
        }
    });
    let talk = move |_| {
        let habits = untrack(|| draft.habits());
        spawn_local(async move {
            if is_new(&habits) {
                send(habits).await;
            }
            app.open_direct(id);
        });
    };
    let user = Memo::new(move |_| bot.with(|b| b.user.clone()));
    let nowhere = Memo::new(move |_| bot.with(|b| b.chats.is_empty()));
    let trouble = Memo::new(move |_| bot.with(|b| b.trouble.clone()));
    let (editing, adding) = (RwSignal::new(false), RwSignal::new(false));

    view! {
        <section class="bot-top">
            {move || user.with(|user| view! {
                <Avatar face=Face::from(user) size=Size::Large/>
                <div>
                    <h2>{user.display_name.clone()} " " <BotMark/></h2>
                    <p class="quiet">"@" {user.username.clone()}</p>
                    {(!user.bio.is_empty()).then(|| view! { <p>{user.bio.clone()}</p> })}
                </div>
            })}
            <div class="actions">
                <button type="button" class="btn" class:primary=nowhere on:click=move |_| adding.set(true)>
                    <Glyph icon=Icon::Plus/>{t!("Add to a chat")}
                </button>
                <button type="button" class="btn" on:click=talk><Glyph icon=Icon::Chat/>{t!("Talk to it")}</button>
                <button type="button" class="btn" on:click=move |_| editing.set(true)>
                    <Glyph icon=Icon::Edit/>{t!("Name and picture")}
                </button>
            </div>
        </section>
        {move || trouble.get().map(|why| view! {
            <aside class="bot-trouble" role="status">
                <Glyph icon=Icon::Warn/>
                <p><b>{t!("Something went wrong the last time")}</b><span>{why}</span></p>
            </aside>
        })}
        <Rules draft/>
        <Welcome draft/>
        <Brain draft bot/>
        <Alarms bot set/>
        <Plugins bot set/>
        <Places bot set on_add=move |()| adding.set(true)/>
        <Sharing bot set/>
        <Program bot set/>
        <Show when=move || editing.get()><Profile bot set on_close=move |()| editing.set(false)/></Show>
        <Show when=move || adding.get()>
            {
                let (brief, there) = bot.with_untracked(|b| {
                    (UserBrief::from(&b.user), b.chats.iter().map(|c| c.id).collect::<Vec<_>>())
                });
                view! {
                    <AddTo bot=brief there on_added=move |_| refresh(app, id, set)
                        on_close=move |()| adding.set(false)/>
                }
            }
        </Show>
    }
}

/// Fetches the bot again, after something about it has changed elsewhere.
pub fn refresh(app: App, id: UserId, set: RwSignal<Option<Bot>>) {
    spawn_local(async move {
        match api::get(&format!("/bots/{id}")).await {
            Ok(bot) => drop(set.try_set(Some(bot))),
            Err(error) => app.complain(&error),
        }
    });
}

#[component]
fn Rules(draft: Draft) -> impl IntoView {
    let add = move |_| {
        let rule = draft.rule(&Reply::default());
        draft.rules.update(|rules| rules.push(rule));
        dom::after_paint(move || dom::focus(&format!("rule-{}", rule.id)));
    };
    view! {
        <h2>{t!("What it answers")}</h2>
        <p class="quiet">
            {t!("When a message contains these words, the bot writes the answer. With a / in front, a word becomes a command that everyone sees when they type /.")}
        </p>
        <Show when=move || draft.rules.with(|r| !r.is_empty())>
            <ol class="rules">
                <For each=move || draft.rules.get() key=|rule| rule.id let:rule><RuleRow draft rule/></For>
            </ol>
        </Show>
        <div class="actions">
            <button type="button" class="btn" on:click=add
                disabled=move || draft.rules.with(|r| r.len() >= limits::BOT_REPLIES_MAX)>
                <Glyph icon=Icon::Plus/>{t!("Add an answer")}
            </button>
        </div>
    }
}

#[component]
fn RuleRow(draft: Draft, rule: Rule) -> impl IntoView {
    let problem = Memo::new(move |_| rule.read().problem());
    let several = Memo::new(move |_| rule.say.with(|lines| lines.len() > 1));
    let another = move |_| {
        let line = draft.line("");
        rule.say.update(|lines| lines.push(line));
        dom::after_paint(move || dom::focus(&format!("say-{}", line.id)));
    };
    let remove = move |_| draft.rules.update(|rules| rules.retain(|r| r.id != rule.id));
    view! {
        <li class="rule">
            <label class="field">{t!("Someone writes")}
                <input id=format!("rule-{}", rule.id) class="input" placeholder=t!("wifi, password, /wifi") prop:value=rule.on
                    on:input=move |e| rule.on.set(event_target_value(&e))/>
            </label>
            <div class="says">
                <For each=move || rule.say.get() key=|line| line.id let:line>
                    <label class="field">
                        {move || if several.get() { t!("The bot answers one of these") } else { t!("The bot answers") }}
                        <span class="say">
                            <textarea id=format!("say-{}", line.id) class="input" rows="2" maxlength=limits::BOT_TEXT_MAX
                                prop:value=line.text on:input=move |e| line.text.set(event_target_value(&e))></textarea>
                            <Show when=move || several.get()>
                                <IconButton icon=Icon::Close label=t!("Delete this version")
                                    on_click=move |_| rule.say.update(|lines| lines.retain(|l| l.id != line.id))/>
                            </Show>
                        </span>
                    </label>
                </For>
            </div>
            <footer>
                <p class="quiet" role="status">{problem}</p>
                <button type="button" class="btn small" on:click=another title=t!("The bot picks one by chance")
                    disabled=move || rule.say.with(|lines| lines.len() >= limits::BOT_CHOICES_MAX)>
                    {t!("Another version")}
                </button>
                <IconButton icon=Icon::Trash label=t!("Delete this answer") on_click=remove/>
            </footer>
        </li>
    }
}

#[component]
fn Welcome(draft: Draft) -> impl IntoView {
    const FIELD: &str = "bot-welcome";
    view! {
        <h2>{t!("When someone joins")}</h2>
        <div class="field">
            <label for=FIELD>{t!("The bot welcomes them with")}</label>
            <textarea id=FIELD class="input" rows="3" maxlength=limits::BOT_TEXT_MAX placeholder=t!("Nothing. Leave it empty if the bot should stay quiet.")
                prop:value=draft.welcome on:input=move |e| draft.welcome.set(event_target_value(&e))></textarea>
            <Blanks field=FIELD text=draft.welcome/>
        </div>
    }
}

/// Puts blanks into a text that the bot fills in.
#[component]
fn Blanks(field: &'static str, text: RwSignal<String>) -> impl IntoView {
    let blank = move |label: &'static str, blank: &'static str| {
        view! {
            <button type="button" class="btn small" on:click=move |_| insert_at_caret(field, text, blank)>
                <Glyph icon=Icon::Plus/>{label}
            </button>
        }
    };
    view! {
        <div class="actions">
            {blank(t!("Name of the person"), "{name}")}
            {blank(t!("Name of the group"), "{group}")}
        </div>
    }
}

#[component]
fn Brain(draft: Draft, bot: Signal<Bot>) -> impl IntoView {
    let app = use_app();
    let node = NodeRef::<html::Textarea>::new();
    let used = Memo::new(move |_| bot.with(|b| b.answers_today));
    let set_daily = move |event: web_sys::Event| {
        if let Ok(n) = event_target_value(&event).parse::<u32>() {
            draft.daily.set(n);
        }
    };
    view! {
        <h2>{t!("Everything else")}</h2>
        <Switch label=t!("Let your AI answer") hint=t!("When someone talks to the bot and nothing above fits")
            on=draft.thinks on_change=move |on| draft.thinks.set(on)/>
        <Show when=move || draft.thinks.get()>
            <Show when=move || !app.has_ai()>
                <aside class="bot-trouble">
                    <Glyph icon=Icon::Ask/>
                    <p><b>{t!("Connect your AI first")}</b><span>{t!("The bot thinks with it, whoever asks. You pay for the answers, so there is a limit for each day.")}</span></p>
                    <a class="btn small" href=Route::Settings(Some(Tab::Ai)).href()>{t!("Connect")}</a>
                </aside>
            </Show>
            <label class="field">{t!("What it is there for and what it should know")}
                <textarea node_ref=node class="input" rows="7" maxlength=limits::BOT_INSTRUCTIONS_MAX
                    placeholder=t!("You help the people in our group. Opening hours, prices, addresses: write down everything it should know.")
                    prop:value=draft.instructions on:input=move |e| draft.instructions.set(event_target_value(&e))></textarea>
            </label>
            <label class="field narrow">{t!("Answers a day at most")}
                <input type="number" class="input" min="1" max=limits::BOT_DAILY_MAX inputmode="numeric" prop:value=move || draft.daily.get().to_string()
                    on:change=set_daily/>
                <small>{move || tn!(used.get(), "1 used today", "{n} used today")}</small>
            </label>
        </Show>
    }
}
