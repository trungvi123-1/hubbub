//! Settings: profile, AI, looks, language, notifications, devices.

use hubbub_protocol::{
    Uuid,
    ai::{
        AiConnection, AiModel, AiPrefs, AiProvider, AiUsage, PRESETS, ProbeAi, SaveAiConnection, TONGUES,
        UpdateAiConnection, first_choice,
    },
    file::FileKind,
    lang::{self, Lang},
    limits,
    user::{ChangePassword, Me, MyLogins, SessionInfo, UpdateProfile, User, UserBrief},
};
use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use web_sys::HtmlInputElement;

use super::auth::google_page;
use crate::{
    api, dom, motion,
    outside::{self, Deaf},
    prefs::{self, Look},
    route::{Route, Tab},
    state::{App, FromGoogle, use_app},
    time,
    ui::{
        self, Avatar, Confirm, Dialog, Face, Glyph, GoogleMark, Icon, IconButton, Receipt, Segments, Size,
        Skeleton, Switch, Wordmark, tint,
    },
    upload,
};

#[component]
pub fn Settings(tab: Option<Tab>) -> impl IntoView {
    let shown = tab.unwrap_or(Tab::Profile);
    view! {
        <section class="page settings" data-open=tab.is_some().to_string()>
            <header class="bar">
                <a class="icon-btn back" href=if tab.is_some() { Route::Settings(None).href() } else { "/".to_owned() } aria-label=t!("Back")>
                    <Glyph icon=Icon::Back/>
                </a>
                <h1>{if tab.is_some() { shown.label() } else { t!("Settings") }}</h1>
            </header>
            <div class="settings-body">
                <nav class="settings-nav" aria-label=t!("Sections")>
                    {Tab::ALL.into_iter().map(|t| view! {
                        <a href=Route::Settings(Some(t)).href() aria-current=(t == shown).then_some("page")>{t.label()}</a>
                    }).collect_view()}
                </nav>
                <div class="scroller plain">
                    <div class="column">
                        {match shown {
                            Tab::Profile => view! { <Profile/> }.into_any(),
                            Tab::Ai => view! { <Ai/> }.into_any(),
                            Tab::Look => view! { <LookTab/> }.into_any(),
                            Tab::Language => view! { <LanguageTab/> }.into_any(),
                            Tab::Alerts => view! { <Alerts/> }.into_any(),
                            Tab::Devices => view! { <Devices/> }.into_any(),
                            Tab::About => view! { <About/> }.into_any(),
                        }}
                    </div>
                </div>
            </div>
        </section>
    }
}

// ---- Profile ----

#[component]
fn Profile() -> impl IntoView {
    let app = use_app();
    let me = Memo::new(move |_| app.me.with(|m| m.as_ref().map(|m| m.user.clone())));
    let user: Option<User> = me.get_untracked();
    let name = RwSignal::new(user.as_ref().map(|u| u.display_name.clone()).unwrap_or_default());
    let bio = RwSignal::new(user.map(|u| u.bio).unwrap_or_default());
    let status = RwSignal::new(None::<Result<(), String>>);
    let update = move |change: UpdateProfile| {
        spawn_local(async move {
            match api::patch::<Me>("/me", &change).await {
                Ok(me) => {
                    app.me.set(Some(me));
                    status.set(Some(Ok(())));
                }
                Err(error) => status.set(Some(Err(error.message))),
            }
        });
    };
    let save = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        update(UpdateProfile {
            display_name: Some(name.get_untracked()),
            bio: Some(bio.get_untracked()),
            ..Default::default()
        });
    };
    let pick_photo = move |event: web_sys::Event| {
        let Some(input) = event.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
        let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
        input.set_value("");
        spawn_local(async move {
            match upload::send(file, FileKind::Avatar, |_| {}).await {
                Ok(file) => update(UpdateProfile { avatar: Some(file.id), ..Default::default() }),
                Err(error) => app.complain(&error),
            }
        });
    };
    view! {
        <form class="form" on:submit=save>
            <div class="photo-pick">
                {move || me.get().map(|user| view! { <Avatar face=Face::from(&user) size=Size::Large/> })}
                <label class="btn">{t!("Change photo")}
                    <input type="file" accept="image/*" class="visually-hidden" on:change=pick_photo/>
                </label>
                <Show when=move || me.with(|u| u.as_ref().is_some_and(|u| u.avatar.is_some()))>
                    <button type="button" class="btn" on:click=move |_| {
                        update(UpdateProfile { remove_avatar: true, ..Default::default() });
                    }>{t!("Remove photo")}</button>
                </Show>
            </div>
            <label class="field">{t!("Name")}
                <input class="input" required maxlength=limits::DISPLAY_NAME_MAX autocomplete="name" prop:value=name
                    on:input=move |e| { status.set(None); name.set(event_target_value(&e)) }/>
            </label>
            <label class="field">{t!("About you")}
                <textarea class="input" rows="3" maxlength=limits::BIO_MAX prop:value=bio
                    on:input=move |e| { status.set(None); bio.set(event_target_value(&e)) }></textarea>
            </label>
            <p class="quiet">
                {move || me.with(|u| u.as_ref().map(|u| t!("Friends find you as @{username}", username = u.username)))}
            </p>
            <footer class="actions">
                <button type="submit" class="btn primary">{t!("Save")}</button>
                <Outcome status/>
            </footer>
        </form>
    }
}

/// `Saved`, or the reason why not.
#[component]
fn Outcome(status: RwSignal<Option<Result<(), String>>>) -> impl IntoView {
    view! {
        <span role="status">
            {move || status.get().map(|s| match s {
                Ok(()) => view! { <span class="tone-good">{t!("Saved")}</span> }.into_any(),
                Err(error) => view! { <span class="tone-bad">{error}</span> }.into_any(),
            })}
        </span>
    }
}

// ---- AI ----

#[component]
fn Ai() -> impl IntoView {
    let app = use_app();
    let list = RwSignal::new(None::<Vec<AiConnection>>);
    let adding = RwSignal::new(false);
    spawn_local(async move {
        match api::get("/ai/connections").await {
            Ok(found) => list.set(Some(found)),
            Err(error) => app.complain(&error),
        }
    });
    let changed = move |found: Vec<AiConnection>| {
        list.set(Some(found));
        app.reload_me();
    };
    view! {
        <p class="lead">
            {t!("This AI is yours alone. You pay the provider directly through your own API key, and nobody else can use it.")}
        </p>
        {move || match list.get() {
            None => view! { <Skeleton rows=2/> }.into_any(),
            Some(found) if found.is_empty() => view! { <AddAi on_done=changed/> }.into_any(),
            Some(found) => view! {
                <ul class="connections">
                    {found.into_iter().map(|c| view! { <ConnectionRow connection=c on_change=changed/> }).collect_view()}
                </ul>
                <Show when=move || adding.get()
                    fallback=move || view! {
                        <button type="button" class="btn" on:click=move |_| adding.set(true)>{t!("Connect another AI")}</button>
                    }>
                    <AddAi on_done=move |found| { adding.set(false); changed(found) }/>
                </Show>
                <Instructions/>
                <Usage/>
            }.into_any(),
        }}
    }
}

/// Connecting an AI: pick a service, paste a key, press once. The connection starts with a sensible model, and another one
/// can be picked at any time.
#[component]
fn AddAi(on_done: impl Fn(Vec<AiConnection>) + Copy + Send + Sync + 'static) -> impl IntoView {
    let app = use_app();
    let preset = RwSignal::new(PRESETS[0]);
    let address = RwSignal::new(String::new());
    let secret = RwSignal::new(String::new());
    // Some servers do not say which models they have. Then people have to know the name of one.
    let nameless = RwSignal::new(false);
    let model = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);

    let start_over = move || {
        nameless.set(false);
        problem.set(None);
    };
    let choose = move |id: String| {
        if let Some(found) = PRESETS.iter().find(|p| p.id == id) {
            preset.set(*found);
            start_over();
        }
    };
    let is_custom = move || preset.get().id == "custom";
    let connect = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let p = preset.get_untracked();
        let base_url = match p.id {
            "custom" => Some(address.get_untracked().trim().to_owned()),
            _ => p.base_url.map(str::to_owned),
        };
        let api_key = secret.get_untracked().trim().to_owned();
        let named =
            if nameless.get_untracked() { model.get_untracked().trim().to_owned() } else { p.model.to_owned() };
        busy.set(true);
        problem.set(None);
        spawn_local(async move {
            let connected = async {
                let probe = ProbeAi { provider: p.provider, base_url: base_url.clone(), api_key: api_key.clone() };
                let found = api::post::<Vec<AiModel>>("/ai/probe", &probe).await?;
                let first = found.iter().find(|m| m.id == p.model).or_else(|| first_choice(&found));
                let model = first.map_or(named, |m| m.id.clone());
                if model.is_empty() {
                    return Ok(None);
                }
                let label = p.title().to_owned();
                let request = SaveAiConnection { provider: p.provider, label, base_url, api_key, model };
                api::post::<Vec<AiConnection>>("/ai/connections", &request).await.map(Some)
            };
            let connected = connected.await;
            busy.set(false);
            match connected {
                Ok(Some(list)) => {
                    // The key is on the server now, encrypted. Do not keep it in the page.
                    secret.set(String::new());
                    app.say(t!("Your AI is ready. Write /ai in any chat to ask it something"));
                    on_done(list);
                }
                Ok(None) => nameless.set(true),
                Err(error) => problem.set(Some(error.message)),
            }
        });
    };
    let incomplete = move || {
        (secret.with(|s| s.trim().is_empty()) && !is_custom())
            || (nameless.get() && model.with(|m| m.trim().is_empty()))
    };
    view! {
        <form class="form add-ai" autocomplete="off" on:submit=connect>
            <Segments label=t!("AI service") chosen=Signal::derive(move || preset.get().id.to_owned()) on_pick=choose
                options=PRESETS.iter().map(|p| (p.id, p.title())).collect()/>
            <Show when=is_custom>
                <label class="field">{t!("Server address")}
                    <input class="input" type="url" placeholder="https://ai.example.com/v1" prop:value=address
                        on:input=move |e| { start_over(); address.set(event_target_value(&e)) }/>
                    <small>{t!("Anything that speaks chat/completions: Ollama, vLLM, LM Studio…")}</small>
                </label>
            </Show>
            <label class="field">{t!("API key")}
                <input class="input" type="password" name="ai-key" autocomplete="off" spellcheck="false" prop:value=secret
                    on:input=move |e| { start_over(); secret.set(event_target_value(&e)) }/>
                <small>
                    {t!("Encrypted before it is saved, and never shown again.")}
                    " "
                    {move || {
                        let page = preset.get().key_page;
                        (!page.is_empty()).then(|| view! {
                            <a href=page target="_blank" rel="noopener noreferrer">{t!("Get a key from {name}", name = preset.get().name)}</a>
                        })
                    }}
                </small>
            </label>
            <Show when=move || nameless.get()>
                <label class="field">{t!("Model")}
                    <input class="input" placeholder=t!("Name of the model") prop:value=model
                        on:input=move |e| model.set(event_target_value(&e))/>
                    <small>{t!("This server does not say which models it has. Write the name of one.")}</small>
                </label>
            </Show>
            <p class="field-error" role="alert">{problem}</p>
            <footer class="actions">
                <button type="submit" class="btn primary" disabled=move || busy.get() || incomplete()>
                    {move || if busy.get() { t!("Checking…") } else { t!("Connect this AI") }}
                </button>
            </footer>
        </form>
    }
}

#[component]
fn ModelSelect(list: Vec<AiModel>, model: RwSignal<String>) -> impl IntoView {
    view! {
        <span class="select">
            <select on:change=move |e| model.set(event_target_value(&e)) prop:value=model>
                {list.into_iter().map(|m| {
                    let id = m.id.clone();
                    view! {
                        <option value=m.id.clone() selected=move || model.with(|x| *x == id)>
                            {if m.name.is_empty() || m.name == m.id { m.id.clone() } else { format!("{} ({})", m.name, m.id) }}
                        </option>
                    }
                }).collect_view()}
            </select>
            <Glyph icon=Icon::Down/>
        </span>
    }
}

#[component]
fn ConnectionRow(
    connection: AiConnection,
    on_change: impl Fn(Vec<AiConnection>) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let app = use_app();
    let id: Uuid = connection.id;
    let models = RwSignal::new(None::<Vec<AiModel>>);
    let model = RwSignal::new(connection.model.clone());
    let removing = RwSignal::new(false);
    let current = connection.model.clone();
    let send = move |change: UpdateAiConnection| {
        spawn_local(async move {
            match api::patch(&format!("/ai/connections/{id}"), &change).await {
                Ok(list) => on_change(list),
                Err(error) => app.complain(&error),
            }
        });
    };
    let load = move |_| {
        spawn_local(async move {
            match api::get::<Vec<AiModel>>(&format!("/ai/connections/{id}/models")).await {
                Ok(list) => models.set(Some(list)),
                Err(error) => app.complain(&error),
            }
        });
    };
    Effect::new(move |before: Option<String>| {
        let now = model.get();
        if before.is_some_and(|b| b != now) {
            send(UpdateAiConnection { model: Some(now.clone()), ..Default::default() });
        }
        now
    });
    let remove = move |()| {
        spawn_local(async move {
            match api::remove::<Vec<AiConnection>>(&format!("/ai/connections/{id}")).await {
                Ok(list) => on_change(list),
                Err(error) => app.complain(&error),
            }
        });
    };
    let service = match connection.provider {
        AiProvider::Anthropic => "api.anthropic.com".to_owned(),
        AiProvider::OpenAiCompatible => connection.base_url.clone().unwrap_or_default(),
    };
    let removal = t!("Remove “{name}”?", name = connection.label);
    // For very short keys the server shows no characters at all.
    let mut facts = Vec::new();
    if connection.key_hint.contains(char::is_alphanumeric) {
        facts.push(t!("Key {hint}", hint = connection.key_hint));
    }
    if let Some(at) = connection.last_used_at {
        facts.push(t!("last used {when}", when = time::since(at)));
    }
    view! {
        <li class="connection" class:default=connection.is_default>
            <div>
                <h3>{connection.label.clone()}</h3>
                <p class="quiet">{service}</p>
                <p class="quiet">{facts.join(", ")}</p>
            </div>
            <div class="connection-model">
                {move || match models.get() {
                    None => view! {
                        <button type="button" class="btn" on:click=load title=t!("Pick another model")>
                            {current.clone()}<Glyph icon=Icon::Down/>
                        </button>
                    }.into_any(),
                    Some(list) => view! { <ModelSelect list model/> }.into_any(),
                }}
            </div>
            <div class="actions">
                {if connection.is_default {
                    view! { <span class="tone-good">{t!("In use")}</span> }.into_any()
                } else {
                    view! {
                        <button type="button" class="btn" on:click=move |_| {
                            send(UpdateAiConnection { make_default: true, ..Default::default() });
                        }>{t!("Use this AI")}</button>
                    }.into_any()
                }}
                <IconButton icon=Icon::Trash label=t!("Remove this AI") on_click=move |_| removing.set(true)/>
            </div>
            <Show when=move || removing.get()>
                <Confirm title=removal.clone() action=t!("Remove") text=t!("The API key is deleted from the server. Your chats stay.")
                    on_yes=remove on_close=move |()| removing.set(false)/>
            </Show>
        </li>
    }
}

#[component]
fn Instructions() -> impl IntoView {
    let app = use_app();
    let text = RwSignal::new(String::new());
    let status = RwSignal::new(None::<Result<(), String>>);
    spawn_local(async move {
        if let Ok(prefs) = api::get::<AiPrefs>("/ai/prefs").await {
            text.set(prefs.instructions);
        }
    });
    let save = move |_| {
        spawn_local(async move {
            let done = api::put::<AiPrefs>("/ai/prefs", &AiPrefs { instructions: text.get_untracked() }).await;
            if let Err(error) = &done {
                app.complain(error);
            }
            status.set(Some(done.map(drop).map_err(|e| e.message)));
        });
    };
    view! {
        <h2>{t!("Instructions for your AI")}</h2>
        <label class="field">{t!("What should it know about you, and how should it write?")}
            <textarea class="input" rows="4" maxlength=limits::AI_INSTRUCTIONS_MAX prop:value=text
                placeholder=t!("For example: Call me Ann and keep it short. I work in accounting.")
                on:input=move |e| { status.set(None); text.set(event_target_value(&e)) }></textarea>
        </label>
        <footer class="actions"><button type="button" class="btn" on:click=save>{t!("Save")}</button><Outcome status/></footer>
    }
}

#[component]
fn Usage() -> impl IntoView {
    let rows = RwSignal::new(Vec::<AiUsage>::new());
    spawn_local(async move {
        if let Ok(found) = api::get("/ai/usage").await {
            rows.set(found);
        }
    });
    view! {
        <Show when=move || rows.with(|r| !r.is_empty())>
            <h2>{t!("Used in the last 30 days")}</h2>
            <table>
                <thead><tr><th>{t!("Model")}</th><th>{t!("Runs")}</th><th>{t!("Tokens sent")}</th><th>{t!("Tokens received")}</th></tr></thead>
                <tbody>
                    {move || rows.get().into_iter().map(|r| view! {
                        <tr>
                            <td>{r.model}</td><td>{group(r.runs)}</td><td>{group(r.input_tokens)}</td><td>{group(r.output_tokens)}</td>
                        </tr>
                    }).collect_view()}
                </tbody>
            </table>
            <p class="quiet">{t!("The provider’s website shows what it cost.")}</p>
        </Show>
    }
}

/// `1234567` → `1,234,567`
fn group(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(match lang::current() {
                Lang::En => ',',
                Lang::Vi => '.',
            });
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

// ---- Looks ----

#[component]
fn LookTab() -> impl IntoView {
    let app = use_app();
    let look = app.look;
    let change =
        move |change: Box<dyn FnOnce(&mut Look)>| motion::blend(motion::Change::Look, move || look.update(change));
    view! {
        <LookSample/>
        <h2>{t!("Color")}</h2>
        <div class="colors" role="radiogroup" aria-label=t!("Color")>
            {prefs::colors().into_iter().map(|(id, name)| view! {
                <button type="button" role="radio" class="color" data-color=id
                    aria-checked=move || look.with(|l| l.color == id).to_string()
                    on:click=move |_| change(Box::new(move |l| l.color = id.to_owned()))>
                    <span aria-hidden="true"></span>{name}
                </button>
            }).collect_view()}
        </div>
        <h2>{t!("Light and dark")}</h2>
        <Segments label=t!("Light and dark") options=prefs::modes().to_vec() chosen=Signal::derive(move || look.with(|l| l.mode.clone()))
            on_pick=move |v| change(Box::new(move |l| l.mode = v))/>
        <h2>{t!("Messages")}</h2>
        <Segments label=t!("Messages") options=prefs::layouts().to_vec() chosen=Signal::derive(move || look.with(|l| l.layout.clone()))
            on_pick=move |v| change(Box::new(move |l| l.layout = v))/>
        <p class="quiet">{t!("Bubbles put you on the right and everyone else on the left. Rows keep everyone in one column, which reads faster in busy groups.")}</p>
        <h2>{t!("Background")}</h2>
        <Segments label=t!("Background") options=prefs::backdrops().to_vec() chosen=Signal::derive(move || look.with(|l| l.backdrop.clone()))
            on_pick=move |v| change(Box::new(move |l| l.backdrop = v))/>
    }
}

/// A few words between two people, to see at once what a choice does.
#[component]
fn LookSample() -> impl IntoView {
    let app = use_app();
    let me = app.me.with_untracked(|m| m.as_ref().map(|m| UserBrief::from(&m.user)));
    let me = me.unwrap_or_else(|| UserBrief {
        id: Uuid::nil(),
        username: String::new(),
        name: t!("You").into(),
        avatar: None,
        bot: false,
    });
    let friend = UserBrief {
        id: Uuid::from_u128(3),
        username: "linh".into(),
        name: "Linh".into(),
        avatar: None,
        bot: false,
    };
    let now = dom::now();
    let burst = move |who: UserBrief, mine: bool, at: i64, texts: [&'static str; 2]| {
        view! {
            <section class="burst" class:mine=mine>
                <span class="speaker-face"><Avatar face=Face::from(&who) size=Size::Small/></span>
                <header class=format!("speaker {}", tint(who.id))><b>{who.name.clone()}</b><time>{time::clock(at)}</time></header>
                <div class="sheet">
                    {texts.into_iter().map(|text| view! {
                        <div class="msg">
                            <div class="said-line">
                                <div class="said"><p>{text}</p></div>
                                <span class="stamp">
                                    <time>{time::clock(at)}</time>
                                    {mine.then(|| view! { <Receipt read=Signal::stored(true)/> })}
                                </span>
                            </div>
                        </div>
                    }).collect_view()}
                </div>
            </section>
        }
    };
    view! {
        <div class="look-sample" aria-hidden="true">
            <div class="stream"><div class="lines">
                {burst(friend, false, now - 120_000, [t!("Are we still on for Saturday?"), t!("I can bring the tent")])}
                {burst(me, true, now, [t!("Yes! At nine, by the station"), t!("I’ll take care of breakfast")])}
            </div></div>
        </div>
    }
}

// ---- Language ----

#[component]
fn LanguageTab() -> impl IntoView {
    let into = RwSignal::new(prefs::translate_into());
    view! {
        <h2>{t!("App language")}</h2>
        <div class="languages" role="radiogroup" aria-label=t!("App language")>
            {Lang::ALL.into_iter().map(|lang| {
                let current = lang == lang::current();
                let english = Some(lang.english_name()).filter(|name| *name != lang.name());
                view! {
                    <button type="button" role="radio" aria-checked=current.to_string()
                        on:click=move |_| prefs::change_lang(lang)>
                        <span><b lang=lang.code()>{lang.name()}</b>{english.map(|name| view! { <small>{name}</small> })}</span>
                        {current.then(|| view! { <Glyph icon=Icon::Check/> })}
                    </button>
                }
            }).collect_view()}
        </div>
        <p class="quiet">{t!("The page reloads to switch. Drafts stay.")}</p>
        <h2>{t!("Translate messages into")}</h2>
        <span class="select">
            <select aria-label=t!("Translate messages into") on:change=move |e| {
                into.set(event_target_value(&e));
                prefs::set_translate_into(&into.get_untracked());
            }>
                {TONGUES.iter().map(|(code, name, _)| view! {
                    <option value=*code lang=*code selected=move || into.with(|c| c == code)>{*name}</option>
                }).collect_view()}
            </select>
            <Glyph icon=Icon::Down/>
        </span>
        <p class="quiet">{t!("Your AI uses this language when you choose Translate in the menu of a message.")}</p>
    }
}

// ---- Notifications ----

/// Has to be called right from a click. Says itself what is in the way.
pub fn turn_on_alerts(app: App, done: impl Fn(bool) + 'static) {
    if outside::is_apple_mobile() && !outside::is_installed() {
        app.say(Deaf::InstallFirst.why());
        return done(false);
    }
    ui::ask_to_notify(move |allowed| {
        prefs::set_alerts(allowed);
        if !allowed {
            app.say(t!("Your browser blocks notifications from Hubbub. Allow them next to the address bar"));
        }
        done(allowed);
    });
}

#[component]
fn Alerts() -> impl IntoView {
    let app = use_app();
    let on = RwSignal::new(prefs::alerts());
    let closed = RwSignal::new(None::<Result<(), Deaf>>);
    let listen = move || {
        closed.set(None);
        spawn_local(async move {
            let heard = outside::listen().await;
            closed.try_set(Some(heard));
        });
    };
    if on.get_untracked() {
        listen();
    }
    let change = move |wanted: bool| {
        if !wanted {
            prefs::set_alerts(false);
            spawn_local(outside::stop_listening());
            return on.set(false);
        }
        turn_on_alerts(app, move |allowed| {
            // Set it again even when nothing changed, because the switch has already moved under the finger.
            on.set(allowed);
            on.notify();
            if allowed {
                listen();
            }
        });
    };
    view! {
        <div class="settings-list">
            <Switch label=t!("Notify me about new messages")
                hint=t!("While you look at something else. Muted chats only notify you when someone mentions you.")
                on on_change=change/>
        </div>
        <Show when=move || on.get()>
            <p class="quiet" role="status">
                {move || closed.get().map(|heard| match heard {
                    Ok(()) => t!("This device also gets them while Hubbub is closed."),
                    Err(deaf) => deaf.why(),
                })}
            </p>
        </Show>
        <h2>{t!("Hubbub as an app")}</h2>
        <p class="quiet">{t!("With an icon and a window of its own, on your phone as well as on your computer.")}</p>
        {move || if outside::is_installed() {
            view! { <p class="quiet">{t!("You are using the installed app.")}</p> }.into_any()
        } else if app.installable.get() {
            view! {
                <div class="actions">
                    <button type="button" class="btn" on:click=move |_| outside::install()>
                        <Glyph icon=Icon::Device/>{t!("Install Hubbub")}
                    </button>
                </div>
            }.into_any()
        } else if outside::is_apple_mobile() {
            view! { <p>{t!("Tap Share, then “Add to Home Screen”.")}</p> }.into_any()
        } else {
            view! {
                <p>{t!("Open the menu of your browser and choose “Install” or “Add to Home Screen”. Firefox on computers cannot do it.")}</p>
            }.into_any()
        }}
    }
}

// ---- Devices ----

#[component]
fn Devices() -> impl IntoView {
    let app = use_app();
    let sessions = RwSignal::new(None::<Vec<SessionInfo>>);
    let load = move || {
        spawn_local(async move {
            match api::get("/sessions").await {
                Ok(list) => sessions.set(Some(list)),
                Err(error) => app.complain(&error),
            }
        });
    };
    load();
    view! {
        <Logins/>
        <h2>{t!("Where you are signed in")}</h2>
        {move || match sessions.get() {
            None => view! { <Skeleton rows=2/> }.into_any(),
            Some(list) => view! {
                <ul class="people devices">
                    {list.into_iter().map(|s| {
                        let id = s.id;
                        view! {
                            <li>
                                <Glyph icon=Icon::Device/>
                                <span>
                                    <b>{s.device.clone()}</b>
                                    <small>{if s.current {
                                        t!("This device").to_owned()
                                    } else {
                                        t!("{ip}, used {when}", ip = s.ip, when = time::since(s.last_used_at))
                                    }}</small>
                                </span>
                                {(!s.current).then(|| view! {
                                    <button type="button" class="btn" on:click=move |_| {
                                        spawn_local(async move {
                                            if let Err(error) = api::act("DELETE", &format!("/sessions/{id}")).await {
                                                app.complain(&error);
                                            }
                                            load();
                                        });
                                    }>{t!("Sign out")}</button>
                                })}
                            </li>
                        }
                    }).collect_view()}
                </ul>
            }.into_any(),
        }}
        <div class="actions">
            <button type="button" class="btn danger" on:click=move |_| app.log_out()>{t!("Sign out here")}</button>
            <Show when=move || app.secrets.with(|all| !all.is_empty())>
                <p class="quiet">{t!("Your secret chats on this device are deleted when you sign out.")}</p>
            </Show>
        </div>
    }
}

/// What lies on top of the ways to sign in.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Password { first: bool },
    Disconnect,
}

/// The ways to sign in: a password, Google, or both.
#[component]
fn Logins() -> impl IntoView {
    let app = use_app();
    let logins = RwSignal::new(None::<MyLogins>);
    let change = RwSignal::new(None::<Change>);
    let load = move || {
        spawn_local(async move {
            match api::get("/me/logins").await {
                Ok(found) => logins.set(Some(found)),
                Err(error) => app.complain(&error),
            }
        });
    };
    // Just back from Google, to go on where they left off.
    match app.from_google.get_untracked() {
        Some(FromGoogle::Connecting) => spawn_local(async move {
            app.connect_google().await;
            load();
        }),
        Some(FromGoogle::Password) => {
            change.set(Some(Change::Password { first: true }));
            load();
        }
        _ => load(),
    }
    app.from_google.set(None);
    let close = move |changed: bool| {
        change.set(None);
        if changed {
            load();
        }
    };
    let here = Route::Settings(Some(Tab::Devices)).href();
    let disconnect = move |()| {
        spawn_local(async move {
            if let Err(error) = api::act("DELETE", "/me/google").await {
                app.complain(&error);
            }
            load();
        });
    };
    let google = StoredValue::new(here);
    let trip = move |aim: &str| google.with_value(|here| google_page(aim, here));
    view! {
        <h2>{t!("How you sign in")}</h2>
        {move || match logins.get() {
            None => view! { <Skeleton rows=2/> }.into_any(),
            Some(MyLogins { password, google, google_offered }) => view! {
                <ul class="people devices">
                    <li>
                        <Glyph icon=Icon::Key/>
                        <span>
                            <b>{t!("Password")}</b>
                            <small>{if password { t!("Together with your username") } else { t!("Not set yet") }}</small>
                        </span>
                        {if password {
                            view! {
                                <button type="button" class="btn"
                                    on:click=move |_| change.set(Some(Change::Password { first: false }))>{t!("Change password")}</button>
                            }.into_any()
                        } else {
                            // Google vouches for them, because there is no old password to ask for.
                            view! { <a class="btn" href=trip("password")>{t!("Set a password")}</a> }.into_any()
                        }}
                    </li>
                    {(google_offered || google.is_some()).then(|| view! {
                        <li>
                            <GoogleMark/>
                            <span><b>"Google"</b><small>{google.clone().unwrap_or_else(|| t!("Not connected").into())}</small></span>
                            {if google.is_some() {
                                view! {
                                    <button type="button" class="btn"
                                        on:click=move |_| change.set(Some(Change::Disconnect))>{t!("Disconnect")}</button>
                                }.into_any()
                            } else {
                                view! { <a class="btn" href=trip("connect")>{t!("Connect")}</a> }.into_any()
                            }}
                        </li>
                    })}
                </ul>
            }.into_any(),
        }}
        {move || change.get().map(|what| match what {
            Change::Password { first } => view! { <NewPassword first on_close=close/> }.into_any(),
            Change::Disconnect => view! {
                <Confirm title=t!("Disconnect Google?") action=t!("Disconnect")
                    text=t!("From then on you sign in with your username and password.")
                    on_yes=disconnect on_close=move |()| change.set(None)/>
            }.into_any(),
        })}
    }
}

#[component]
fn NewPassword(
    /// There is no old one.
    first: bool,
    #[prop(into)] on_close: Callback<bool>,
) -> impl IntoView {
    let app = use_app();
    let old = RwSignal::new(String::new());
    let new = RwSignal::new(String::new());
    let problem = RwSignal::new(None::<String>);
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        if new.with_untracked(|n| n.chars().count() < limits::PASSWORD_MIN) {
            return problem
                .set(Some(t!("The new password needs at least {min} characters", min = limits::PASSWORD_MIN)));
        }
        let request = ChangePassword { current: old.get_untracked(), new: new.get_untracked() };
        spawn_local(async move {
            match api::post::<()>("/me/password", &request).await {
                Ok(()) => {
                    on_close.try_run(true);
                    app.say(t!("Your new password works. Your other devices have been signed out"));
                }
                Err(error) => problem.set(Some(error.message)),
            }
        });
    };
    view! {
        <Dialog title=if first { t!("Set a password") } else { t!("Change password") } kind="small"
            on_close=move |()| on_close.run(false)>
            <form class="form" on:submit=submit>
                {(!first).then(|| view! {
                    <label class="field">{t!("Current password")}
                        <input class="input" type="password" autocomplete="current-password" required prop:value=old
                            on:input=move |e| old.set(event_target_value(&e))/>
                    </label>
                })}
                <label class="field">{t!("New password")}
                    <input class="input" type="password" autocomplete="new-password" required maxlength=limits::PASSWORD_MAX
                        prop:value=new on:input=move |e| new.set(event_target_value(&e))/>
                </label>
                <p class="field-error" role="alert">{problem}</p>
                <footer class="actions"><button type="submit" class="btn primary">{t!("Save")}</button></footer>
            </form>
        </Dialog>
    }
}

// ---- About ----

#[component]
fn About() -> impl IntoView {
    view! {
        <div class="about">
            <Wordmark/>
            <p class="lead">
                {t!("A hubbub is the sound of many people talking at once. In this one, everybody brings their own AI and their own plugins.")}
            </p>
            <p class="quiet">
                {t!("Version {version}. Free software under the AGPL-3.0: read it, change it, run your own server.", version = env!("CARGO_PKG_VERSION"))}
            </p>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::{Lang, group};

    #[test]
    fn groups_thousands_the_way_the_language_does() {
        assert_eq!(group(7), "7");
        assert_eq!(group(1_234), "1,234");
        assert_eq!(group(1_234_567), "1,234,567");
        crate::prefs::use_lang(Lang::Vi);
        assert_eq!(group(1_234_567), "1.234.567");
    }
}
