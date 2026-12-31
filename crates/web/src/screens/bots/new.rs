//! Making a bot: pick what it should be good at, give it a name, done. Everything can be changed afterwards.

use hubbub_protocol::{
    bot::{Bot, CarryPlugin, CreateBot, Habits, Mind, Reply},
    limits,
};
use leptos::{prelude::*, task::spawn_local};

use crate::{
    api, dom,
    route::Route,
    state::{App, use_app},
    ui::{Choice, Icon},
};

/// What a new bot can start with.
struct Plan {
    icon: Icon,
    name: &'static str,
    about: &'static str,
    /// A name for the bot, if nobody thinks of a better one.
    call_it: &'static str,
    habits: Habits,
    /// Commands of plugins that come with Hubbub. The bot brings those plugins along.
    carries: &'static [&'static str],
}

/// `on` holds words separated by commas, the way people write them on the bot's page.
fn reply(on: &str, say: &str) -> Reply {
    Reply { on: on.split(',').map(str::to_owned).collect(), say: vec![say.to_owned()] }
}

fn plans() -> Vec<Plan> {
    // The bot fills these in when somebody comes.
    let (name, group) = ("{name}", "{group}");
    let welcome = t!("Hi {name}, welcome to {group}!", name, group);
    vec![
        Plan {
            icon: Icon::Book,
            name: t!("Class helper"),
            about: t!("Knows the timetable, homework and rules"),
            call_it: t!("Class helper"),
            habits: Habits {
                welcome: welcome.clone(),
                replies: vec![
                    reply(
                        t!("timetable, when is class, /timetable"),
                        t!("Monday: \nTuesday: \nWednesday: \nThursday: \nFriday: "),
                    ),
                    reply(t!("homework, /homework"), t!("Nothing new so far.")),
                    reply(t!("exam, /exam"), t!("No date yet. I will tell you as soon as there is one.")),
                ],
                ..Habits::default()
            },
            carries: &[],
        },
        Plan {
            icon: Icon::Smile,
            name: t!("Welcomes people"),
            about: t!("Greets everyone who joins and explains the rules"),
            call_it: t!("Doorman"),
            habits: Habits {
                welcome: t!("Hi {name}, welcome to {group}! Tell us a little about yourself.", name, group),
                replies: vec![reply(
                    t!("rules, /rules"),
                    t!("1. Be kind to each other.\n2. No advertising.\n3. Have fun."),
                )],
                ..Habits::default()
            },
            carries: &[],
        },
        Plan {
            icon: Icon::Ask,
            name: t!("Thinks with your AI"),
            about: t!("Answers questions in its own words"),
            call_it: t!("Know-it-all"),
            habits: Habits {
                welcome,
                mind: Some(Mind {
                    instructions: t!(
                        "You help the people in our group. You are friendly and keep it short.\n\nWhat you should know:\n- "
                    )
                    .into(),
                }),
                ..Habits::default()
            },
            carries: &[],
        },
        Plan {
            icon: Icon::Clock,
            name: t!("Reminds people"),
            about: t!("Writes something at a time you pick"),
            call_it: t!("Alarm clock"),
            habits: Habits::default(),
            carries: &[],
        },
        Plan {
            icon: Icon::Plugin,
            name: t!("Games and polls"),
            about: t!("Everyone can use them, without installing anything"),
            call_it: t!("Game master"),
            habits: Habits::default(),
            carries: &["poll", "roll", "gomoku"],
        },
        Plan {
            icon: Icon::Plus,
            name: t!("Empty"),
            about: t!("You decide everything yourself"),
            call_it: "",
            habits: Habits::default(),
            carries: &[],
        },
    ]
}

/// Lets a bot bring the plugins with these commands along.
async fn hand_plugins(app: App, bot: &Bot, commands: &[&str]) {
    let wanted = app.plugins.with_untracked(|plugins| {
        plugins
            .iter()
            .filter(|p| {
                p.author.is_none() && p.manifest.commands.iter().any(|c| commands.contains(&c.name.as_str()))
            })
            .map(|p| (p.id, p.manifest.permissions.clone()))
            .collect::<Vec<_>>()
    });
    for (plugin, grant) in wanted {
        let path = format!("/bots/{}/plugins/{plugin}", bot.user.id);
        if let Err(error) = api::put::<Bot>(&path, &CarryPlugin { grant }).await {
            app.complain(&error);
        }
    }
}

#[component]
pub fn NewBot() -> impl IntoView {
    let app = use_app();
    let chosen = RwSignal::new(0usize);
    let name = RwSignal::new(String::new());
    let problem = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let plan = plans().swap_remove(chosen.get_untracked());
        let typed = name.get_untracked().trim().to_owned();
        let name = if typed.is_empty() { plan.call_it.to_owned() } else { typed };
        if name.is_empty() {
            problem.set(Some(t!("Give it a name first").into()));
            return dom::focus("bot-name");
        }
        busy.set(true);
        problem.set(None);
        spawn_local(async move {
            let new = CreateBot { name, username: None, about: String::new(), habits: plan.habits };
            match api::post::<Bot>("/bots", &new).await {
                Ok(bot) => {
                    hand_plugins(app, &bot, plan.carries).await;
                    app.go(Route::Bot(Some(bot.user.id)));
                }
                Err(error) => {
                    problem.set(Some(error.message));
                    busy.set(false);
                }
            }
        });
    };
    let suggestion = move || plans().swap_remove(chosen.get()).call_it;
    view! {
        <form class="form" on:submit=submit>
            <h2>{t!("What should it be good at?")}</h2>
            <div class="choices" role="radiogroup" aria-label=t!("What should it be good at?")>
                {plans().into_iter().enumerate().map(|(i, plan)| view! {
                    <Choice icon=plan.icon name=plan.name about=plan.about
                        on=Signal::derive(move || chosen.get() == i) on_pick=move || chosen.set(i)/>
                }).collect_view()}
            </div>
            <label class="field">{t!("Name")}
                <input id="bot-name" class="input" maxlength=limits::DISPLAY_NAME_MAX placeholder=suggestion prop:value=name
                    on:input=move |e| name.set(event_target_value(&e))/>
                <small>{t!("You can change everything later.")}</small>
            </label>
            <p class="field-error" role="alert">{problem}</p>
            <footer class="actions">
                <button type="submit" class="btn primary" disabled=busy>{t!("Make this bot")}</button>
            </footer>
        </form>
    }
}
