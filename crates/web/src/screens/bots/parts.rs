//! The rest of a bot's page: its profile, plugins, chats, who can use it, and the way in for programs.

use hubbub_protocol::{
    bot::{Bot, BotKey, CarryPlugin, UpdateBot},
    file::FileKind,
    limits,
    plugin::PluginInfo,
};
use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use web_sys::HtmlInputElement;

use super::{desk::refresh, places_of};
use crate::{
    api, dom,
    route::Route,
    screens::{
        guide::{Guide, for_programs},
        plugins::PermissionList,
    },
    state::{App, use_app},
    ui::{Avatar, Confirm, Dialog, Face, Glyph, Icon, IconButton, Size, Switch},
    upload,
};

/// Changes something about the bot, and shows it as it is then.
fn change(app: App, set: RwSignal<Option<Bot>>, bot: Signal<Bot>, change: UpdateBot) {
    let id = bot.with_untracked(|b| b.user.id);
    spawn_local(async move {
        match api::patch::<Bot>(&format!("/bots/{id}"), &change).await {
            Ok(bot) => drop(set.try_set(Some(bot))),
            Err(error) => app.complain(&error),
        }
    });
}

#[component]
pub fn Profile(
    bot: Signal<Bot>,
    set: RwSignal<Option<Bot>>,
    #[prop(into)] on_close: Callback<()>,
) -> impl IntoView {
    let app = use_app();
    let user = bot.with_untracked(|b| b.user.clone());
    let id = user.id;
    let name = RwSignal::new(user.display_name);
    let username = RwSignal::new(user.username);
    let about = RwSignal::new(user.bio);
    let problem = RwSignal::new(None::<String>);
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let change = UpdateBot {
            name: Some(name.get_untracked()),
            username: Some(username.get_untracked().trim().trim_start_matches('@').to_lowercase()),
            about: Some(about.get_untracked()),
            ..UpdateBot::default()
        };
        spawn_local(async move {
            match api::patch::<Bot>(&format!("/bots/{id}"), &change).await {
                Ok(bot) => {
                    set.set(Some(bot));
                    // They may have closed it themselves meanwhile.
                    on_close.try_run(());
                }
                Err(error) => problem.set(Some(error.message)),
            }
        });
    };
    let pick_photo = move |event: web_sys::Event| {
        let Some(input) = event.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
        let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
        input.set_value("");
        spawn_local(async move {
            match upload::send(file, FileKind::Avatar, |_| {}).await {
                Ok(file) => change(app, set, bot, UpdateBot { avatar: Some(file.id), ..UpdateBot::default() }),
                Err(error) => app.complain(&error),
            }
        });
    };
    view! {
        <Dialog title=t!("Name and picture") on_close>
            <form class="form" on:submit=submit>
                <div class="photo-pick">
                    {move || bot.with(|b| view! { <Avatar face=Face::from(&b.user) size=Size::Large/> })}
                    <label class="btn">{t!("Change photo")}
                        <input type="file" accept="image/*" class="visually-hidden" on:change=pick_photo/>
                    </label>
                </div>
                <label class="field">{t!("Name")}
                    <input class="input" required maxlength=limits::DISPLAY_NAME_MAX prop:value=name
                        on:input=move |e| name.set(event_target_value(&e))/>
                </label>
                <label class="field">{t!("Username")}
                    <input class="input" required autocapitalize="none" spellcheck="false" maxlength=limits::USERNAME_MAX
                        prop:value=username on:input=move |e| username.set(event_target_value(&e))/>
                    <small>{t!("People write it with an @ to talk to the bot in a group.")}</small>
                </label>
                <label class="field">{t!("What it can do, in one sentence")}
                    <textarea class="input" rows="2" maxlength=limits::BIO_MAX prop:value=about
                        on:input=move |e| about.set(event_target_value(&e))></textarea>
                </label>
                <p class="field-error" role="alert">{problem}</p>
                <footer class="actions"><button type="submit" class="btn primary">{t!("Save")}</button></footer>
            </form>
        </Dialog>
    }
}

// ---- Plugins it carries ----

#[component]
pub fn Plugins(bot: Signal<Bot>, set: RwSignal<Option<Bot>>) -> impl IntoView {
    let app = use_app();
    let id = bot.with_untracked(|b| b.user.id);
    // A plugin that wants more than to remember something has to be let in on purpose.
    let asking = RwSignal::new(None::<PluginInfo>);
    let carry = move |plugin: PluginInfo, on: bool| {
        spawn_local(async move {
            let path = format!("/bots/{id}/plugins/{}", plugin.id);
            let done = if on {
                api::put::<Bot>(&path, &CarryPlugin { grant: plugin.manifest.permissions }).await
            } else {
                api::remove::<Bot>(&path).await
            };
            match done {
                Ok(bot) => drop(set.try_set(Some(bot))),
                Err(error) => {
                    app.complain(&error);
                    refresh(app, id, set);
                }
            }
        });
    };
    let useful = move || {
        app.plugins.with(|plugins| {
            plugins.iter().filter(|p| !p.manifest.commands.is_empty()).cloned().collect::<Vec<_>>()
        })
    };
    view! {
        <h2>{t!("Plugins")}</h2>
        <p class="quiet">{t!("Everyone in the bot’s chats can use them, without installing anything.")}</p>
        <div class="settings-list">
            {move || useful().into_iter().map(|plugin| {
                let (key, manifest) = (plugin.id, plugin.manifest.clone());
                let commands: Vec<String> = manifest.commands.iter().map(|c| format!("/{}", c.name)).collect();
                let on = Signal::derive(move || bot.with(|b| b.plugins.contains(&key)));
                let on_change = move |on: bool| {
                    if on && plugin.manifest.permissions.iter().any(|p| p.is_sensitive()) {
                        // The switch goes back until they have agreed.
                        set.update(|_| {});
                        asking.set(Some(plugin.clone()));
                    } else {
                        carry(plugin.clone(), on);
                    }
                };
                view! {
                    <Switch label=format!("{} {}", manifest.icon, manifest.name)
                        hint=t!("{commands}: {about}", commands = commands.join(", "), about = manifest.about) on on_change/>
                }
            }).collect_view()}
        </div>
        {move || asking.get().map(|plugin| {
            let wanted = plugin.manifest.permissions.clone();
            let yes = move |_| {
                asking.set(None);
                carry(plugin.clone(), true);
            };
            view! {
                <Dialog title=t!("The bot may do this with it") on_close=move |()| asking.set(None)>
                    <PermissionList wanted/>
                    <p class="quiet">{t!("It counts for everyone who uses the plugin through your bot, and what it costs is yours to pay.")}</p>
                    <footer class="actions">
                        <button type="button" class="btn" on:click=move |_| asking.set(None)>{t!("Cancel")}</button>
                        <button type="button" class="btn primary" on:click=yes>{t!("Allow")}</button>
                    </footer>
                </Dialog>
            }
        })}
    }
}

// ---- Where it is ----

#[component]
pub fn Places(bot: Signal<Bot>, set: RwSignal<Option<Bot>>, #[prop(into)] on_add: Callback<()>) -> impl IntoView {
    let app = use_app();
    let id = bot.with_untracked(|b| b.user.id);
    let list = Memo::new(move |_| bot.with(|b| places_of(app, b)));
    let remove = move |chat| {
        spawn_local(async move {
            if let Err(error) = api::act("DELETE", &format!("/chats/{chat}/members/{id}")).await {
                app.complain(&error);
            }
            refresh(app, id, set);
        });
    };
    view! {
        <h2>{t!("Where it is")}</h2>
        <Show when=move || list.with(|l| !l.is_empty())
            fallback=|| view! { <p class="quiet">{t!("In no chat yet. Add it to a group, and it starts to listen there.")}</p> }>
            <ul class="people">
                <For each=move || list.get() key=|chat| *chat let:chat>
                    {move || app.room(chat).map(|room| view! {
                        <li>
                            <a class="person" href=Route::chat(chat).href()>
                                {move || room.chat.with(|c| view! { <Avatar face=Face::from(c) size=Size::Small/> })}
                                <span><b>{move || room.chat.with(|c| c.title.clone())}</b></span>
                            </a>
                            <IconButton icon=Icon::Exit label=t!("Take it out of this chat") on_click=move |_| remove(chat)/>
                        </li>
                    })}
                </For>
            </ul>
        </Show>
        <div class="actions">
            <button type="button" class="btn" on:click=move |_| on_add.run(())><Glyph icon=Icon::Plus/>{t!("Add to a chat")}</button>
        </div>
    }
}

#[component]
pub fn Sharing(bot: Signal<Bot>, set: RwSignal<Option<Bot>>) -> impl IntoView {
    let app = use_app();
    view! {
        <h2>{t!("Who can use it")}</h2>
        <Switch label=t!("Everyone on this server can add it to their chats")
            hint=t!("Otherwise only you can. People in its chats can talk to it either way.")
            on=Signal::derive(move || bot.with(|b| b.public))
            on_change=move |on| change(app, set, bot, UpdateBot { public: Some(on), ..UpdateBot::default() })/>
    }
}

// ---- For programs ----

#[component]
pub fn Program(bot: Signal<Bot>, set: RwSignal<Option<Bot>>) -> impl IntoView {
    let app = use_app();
    let id = bot.with_untracked(|b| b.user.id);
    let has_key = Memo::new(move |_| bot.with(|b| b.has_key));
    let key = RwSignal::new(None::<String>);
    let reading = RwSignal::new(false);
    let deleting = RwSignal::new(false);
    let webhook = RwSignal::new(bot.with_untracked(|b| b.webhook.clone()).unwrap_or_default());
    let make = move |_| {
        spawn_local(async move {
            match api::post::<BotKey>(&format!("/bots/{id}/key"), &()).await {
                Ok(made) => {
                    key.set(Some(made.key));
                    refresh(app, id, set);
                }
                Err(error) => app.complain(&error),
            }
        });
    };
    let drop_key = move |_| {
        spawn_local(async move {
            match api::act("DELETE", &format!("/bots/{id}/key")).await {
                Ok(()) => {
                    key.set(None);
                    webhook.set(String::new());
                    app.say(t!("The key no longer works"));
                }
                Err(error) => app.complain(&error),
            }
            refresh(app, id, set);
        });
    };
    let save_webhook = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let address = webhook.get_untracked();
        spawn_local(async move {
            let change = UpdateBot { webhook: Some(address), ..UpdateBot::default() };
            match api::patch::<Bot>(&format!("/bots/{id}"), &change).await {
                Ok(bot) => {
                    set.set(Some(bot));
                    app.say(t!("Saved"));
                }
                Err(error) => app.complain(&error),
            }
        });
    };
    let delete = move |()| {
        spawn_local(async move {
            match api::act("DELETE", &format!("/bots/{id}")).await {
                Ok(()) => app.go(Route::Bots),
                Err(error) => app.complain(&error),
            }
        });
    };
    let title = move || t!("Delete “{name}”?", name = bot.with_untracked(|b| b.user.display_name.clone()));
    view! {
        <details class="bot-program">
            <summary>{t!("For programmers")}</summary>
            <p class="quiet">{t!("With a key, a program of yours reads and writes as this bot, in the chats where the bot is.")}</p>
            {move || key.get().map(|text| {
                let copied = text.clone();
                view! {
                    <div class="new-key">
                        <input class="input" readonly prop:value=text aria-label=t!("The new key")/>
                        <button type="button" class="btn" on:click=move |_| {
                            let copied = copied.clone();
                            spawn_local(async move {
                                app.say(if dom::copy(&copied).await { t!("Copied") } else { t!("Select the key and copy it yourself") });
                            });
                        }>{t!("Copy")}</button>
                        <p class="quiet">{t!("Keep it like a password. It is shown only this once.")}</p>
                    </div>
                }
            })}
            <div class="actions">
                <button type="button" class="btn" on:click=make>
                    <Glyph icon=Icon::Key/>{move || if has_key.get() { t!("Make a new key") } else { t!("Make a key") }}
                </button>
                <Show when=move || has_key.get()>
                    <button type="button" class="btn danger" on:click=drop_key>{t!("Take the key back")}</button>
                </Show>
                <button type="button" class="btn" on:click=move |_| reading.set(true)>
                    <Glyph icon=Icon::Book/>{t!("How it works")}
                </button>
            </div>
            <Show when=move || has_key.get()>
                <form class="form" on:submit=save_webhook>
                    <div class="field">
                        <label for="bot-webhook">{t!("Webhook")}</label>
                        <span class="say">
                            <input id="bot-webhook" type="url" class="input" placeholder="https://example.com/hubbub" prop:value=webhook
                                on:input=move |e| webhook.set(event_target_value(&e))/>
                            <button type="submit" class="btn">{t!("Save")}</button>
                        </span>
                        <small>{t!("Hubbub calls this address for every message. Leave it empty if your program asks by itself.")}</small>
                    </div>
                </form>
            </Show>
        </details>
        <div class="actions">
            <button type="button" class="btn danger" on:click=move |_| deleting.set(true)>
                <Glyph icon=Icon::Trash/>{t!("Delete this bot")}
            </button>
        </div>
        <Show when=move || reading.get()>
            <Dialog title=t!("For programmers") kind="wide" on_close=move |()| reading.set(false)>
                <Guide source=for_programs()/>
            </Dialog>
        </Show>
        <Show when=move || deleting.get()>
            <Confirm title=title() action=t!("Delete this bot")
                text=t!("It leaves all of its chats at once, and your own chat with it is deleted. What it has written elsewhere stays, without its name.")
                on_yes=delete on_close=move |()| deleting.set(false)/>
        </Show>
    }
}
