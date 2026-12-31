//! Plugins: looking around, installing, permissions, switching on and off, updating, uninstalling.

use hubbub_protocol::{
    Uuid,
    plugin::{InstallPlugin, Permission, PluginInfo, PluginSource, Runtime, SharePlugin, TogglePlugin},
    text::fold,
};
use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, HtmlInputElement, RequestInit, Response};

use crate::{
    api::{self, Reply},
    route::Route,
    state::{App, Overlay, use_app},
    ui::{Confirm, Dialog, Empty, Glyph, Icon, Skeleton, Switch, rich::CodeBlock},
};

#[component]
pub fn PluginStore() -> impl IntoView {
    let app = use_app();
    let query = RwSignal::new(String::new());
    app.load_plugins();
    let shown = move |installed: bool| {
        let needle = fold(query.get().trim());
        app.plugins.with(|plugins| {
            plugins
                .iter()
                .filter(|p| p.install.is_some() == installed)
                .filter(|p| {
                    let m = &p.manifest;
                    needle.is_empty()
                        || fold(&m.name).contains(&needle)
                        || fold(&m.about).contains(&needle)
                        || m.commands.iter().any(|c| c.name.contains(&needle))
                })
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    view! {
        <section class="page">
            <header class="bar">
                <a class="icon-btn back" href="/" aria-label=t!("Back to your chats")><Glyph icon=Icon::Back/></a>
                <h1>{t!("Plugins")}</h1>
                <label class="btn" title=t!("Plugins written in Rust or another language, compiled to WebAssembly")>
                    {t!("Upload .wasm file")}
                    <WasmFile/>
                </label>
                <a class="btn primary" href=Route::Workshop(None).href()>{t!("Make a plugin")}</a>
            </header>
            <div class="scroller plain">
                <div class="column">
                    <p class="lead">
                        {t!("Every plugin is a small file that adds commands to your chats. It runs in a sandbox of its own and can only do what you allow.")}
                    </p>
                    <input class="input" type="search" placeholder=t!("Search by name or command") aria-label=t!("Find plugins")
                        prop:value=query on:input=move |e| query.set(event_target_value(&e))/>
                    <Show when=move || app.plugins.with(|p| !p.is_empty()) fallback=|| view! { <Skeleton rows=6/> }>
                        {move || {
                            let mine = shown(true);
                            (!mine.is_empty()).then(|| view! {
                                <h2>{t!("Installed")}</h2>
                                <ul class="plugins">
                                    {mine.into_iter().map(|p| view! { <PluginRow plugin=p/> }).collect_view()}
                                </ul>
                            })
                        }}
                        <h2>{t!("Available")}</h2>
                        {move || {
                            let others = shown(false);
                            if others.is_empty() {
                                return view! {
                                    <Empty icon=Icon::Plugin title=t!("Nothing left to install")
                                        text=t!("Describe what you are missing and let your AI write the plugin.")>
                                        <a class="btn" href=Route::Workshop(None).href()>{t!("Open the plugin studio")}</a>
                                    </Empty>
                                }.into_any();
                            }
                            view! {
                                <ul class="plugins">
                                    {others.into_iter().map(|p| view! { <PluginRow plugin=p/> }).collect_view()}
                                </ul>
                            }.into_any()
                        }}
                    </Show>
                </div>
            </div>
        </section>
    }
}

/// Picks a `.wasm` file for a new plugin, or for a new version of `replaces`.
#[component]
fn WasmFile(#[prop(optional)] replaces: Option<PluginInfo>) -> impl IntoView {
    let app = use_app();
    let replaces = replaces.map(|p| (p.id, p.public));
    let upload = move |event: web_sys::Event| {
        let Some(input) = event.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
        let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
        input.set_value("");
        spawn_local(async move {
            match send_wasm(&file, replaces).await {
                Ok(plugin) => {
                    app.load_plugins();
                    app.overlay.set(Some(Overlay::Install(Box::new(plugin))));
                }
                Err(error) => app.complain(&error),
            }
        });
    };
    view! { <input type="file" accept=".wasm,application/wasm" class="visually-hidden" on:change=upload/> }
}

/// Sends the `.wasm` file as it is. The server reads the introduction inside.
async fn send_wasm(file: &web_sys::File, replaces: Option<(Uuid, bool)>) -> Reply<PluginInfo> {
    let broken = || api::fail(api::OFFLINE, t!("The file could not be sent. Try again"));
    let (method, path) = match replaces {
        Some((id, public)) => ("PUT", format!("/api/plugins/{id}/wasm?public={public}")),
        None => ("POST", "/api/plugins/wasm".to_owned()),
    };
    let init = RequestInit::new();
    init.set_method(method);
    init.set_body(file);
    if let Ok(headers) = Headers::new() {
        api::introduce(&headers);
        init.set_headers(&headers);
    }
    let response: Response = JsFuture::from(window().fetch_with_str_and_init(&path, &init))
        .await
        .map_err(|_| broken())?
        .unchecked_into();
    let text: JsValue = JsFuture::from(response.text().map_err(|_| broken())?).await.map_err(|_| broken())?;
    let text = text.as_string().unwrap_or_default();
    if response.ok() {
        return serde_json::from_str(&text).map_err(|_| broken());
    }
    Err(serde_json::from_str(&text)
        .unwrap_or_else(|_| api::fail("too_large", t!("The file is too large (2 MB at most)"))))
}

#[component]
fn PluginRow(plugin: PluginInfo) -> impl IntoView {
    let app = use_app();
    let id = plugin.id;
    let removing = RwSignal::new(false);
    let deleting = RwSignal::new(false);
    let source = RwSignal::new(None::<String>);
    let installed = plugin.install.clone();
    let update = installed.as_ref().is_some_and(|i| i.version < plugin.version);
    let script = plugin.runtime == Runtime::Script;
    let manifest = plugin.manifest.clone();
    let from = match &plugin.author {
        None => t!("Comes with Hubbub").to_owned(),
        Some(_) if plugin.mine => if plugin.public {
            t!("Written by you, shared with everyone")
        } else {
            t!("Written by you, only you see it")
        }
        .to_owned(),
        Some(author) => t!("By {name}", name = author.name),
    };
    let toggle = move |on: bool| {
        spawn_local(async move {
            let path = format!("/plugins/{id}/install");
            if let Err(error) = api::patch::<serde_json::Value>(&path, &TogglePlugin { enabled: on }).await {
                app.complain(&error);
            }
            app.load_plugins();
        });
    };
    let uninstall = move |()| {
        spawn_local(async move {
            if let Err(error) = api::act("DELETE", &format!("/plugins/{id}/install")).await {
                app.complain(&error);
            }
            app.load_plugins();
        });
    };
    let share = move |public: bool| {
        spawn_local(async move {
            if let Err(error) = api::patch::<PluginInfo>(&format!("/plugins/{id}"), &SharePlugin { public }).await
            {
                app.complain(&error);
            }
            app.load_plugins();
        });
    };
    let delete = move |()| {
        spawn_local(async move {
            if let Err(error) = api::act("DELETE", &format!("/plugins/{id}")).await {
                app.complain(&error);
            }
            app.load_plugins();
        });
    };
    let show_source = move |_| {
        if source.with_untracked(Option::is_some) {
            return source.set(None);
        }
        spawn_local(async move {
            match api::get::<PluginSource>(&format!("/plugins/{id}/source")).await {
                Ok(found) => source.set(Some(found.source)),
                Err(error) => app.complain(&error),
            }
        });
    };
    let removal = t!("Uninstall “{name}”?", name = manifest.name);
    let deletion = t!("Delete “{name}”?", name = manifest.name);
    let whole = StoredValue::new(plugin.clone());
    let install = move |_| app.overlay.set(Some(Overlay::Install(Box::new(whole.get_value()))));

    view! {
        <li class="plugin">
            <i class="plugin-icon big">{manifest.icon.clone()}</i>
            <div class="plugin-text">
                <h3>{manifest.name.clone()}</h3>
                <p>{manifest.about.clone()}</p>
                <p class="plugin-commands">
                    {manifest.commands.iter().map(|c| view! { <code title=c.about.clone()>"/" {c.name.clone()}</code> }).collect_view()}
                    {manifest.actions.iter().map(|a| view! { <span title=t!("In the menu of every message")>{a.label.clone()}</span> }).collect_view()}
                </p>
                <p class="quiet">{from} {(plugin.installs > 0).then(|| format!(", {}", tn!(plugin.installs, "1 person uses it", "{n} people use it")))}</p>
                <details>
                    <summary>{t!("Details")}</summary>
                    <PermissionList wanted=manifest.permissions.clone()/>
                    {plugin.mine.then(|| view! {
                        <Switch label=t!("Let everyone on this server install it") on=plugin.public on_change=share/>
                    })}
                    <div class="actions">
                        {script.then(|| view! {
                            <button type="button" class="btn small" on:click=show_source>
                                <Glyph icon=Icon::Code/>
                                {move || if source.with(Option::is_some) { t!("Hide source") } else { t!("View source") }}
                            </button>
                        })}
                        {(plugin.mine && script).then(|| view! {
                            <a class="btn small" href=Route::Workshop(Some(id)).href()><Glyph icon=Icon::Edit/>{t!("Edit in the studio")}</a>
                        })}
                        {(plugin.mine && !script).then(|| view! {
                            <label class="btn small">{t!("Upload a new version")}<WasmFile replaces=whole.get_value()/></label>
                        })}
                        {installed.is_some().then(|| view! {
                            <button type="button" class="btn small danger" on:click=move |_| removing.set(true)>{t!("Uninstall")}</button>
                        })}
                        {plugin.mine.then(|| view! {
                            <button type="button" class="btn small danger" on:click=move |_| deleting.set(true)>{t!("Delete")}</button>
                        })}
                    </div>
                    {move || source.get().map(|text| view! { <CodeBlock lang="rhai" text/> })}
                </details>
            </div>
            <div class="plugin-side">
                {match installed {
                    None => view! {
                        <button type="button" class="btn" on:click=install>{t!("Install")}</button>
                    }.into_any(),
                    Some(install_info) => view! {
                        {update.then(|| view! {
                            <button type="button" class="btn" on:click=install>{t!("Update")}</button>
                        })}
                        <Switch label=t!("On") on=install_info.enabled on_change=toggle/>
                    }.into_any(),
                }}
            </div>
            <Show when=move || removing.get()>
                <Confirm title=removal.clone() action=t!("Uninstall")
                    text=t!("The plugin’s own data is deleted. The cards it has sent stay, but their buttons stop working.")
                    on_yes=uninstall on_close=move |()| removing.set(false)/>
            </Show>
            <Show when=move || deleting.get()>
                <Confirm title=deletion.clone() action=t!("Delete")
                    text=t!("It disappears for everyone who uses it, together with its data. The cards it has sent stay, but their buttons stop working.")
                    on_yes=delete on_close=move |()| deleting.set(false)/>
            </Show>
        </li>
    }
}

#[component]
pub fn PermissionList(wanted: Vec<Permission>) -> impl IntoView {
    if wanted.is_empty() {
        return view! { <p class="quiet">{t!("Asks for nothing. The plugin only sees what you type after its command.")}</p> }
            .into_any();
    }
    view! {
        <ul class="permissions">
            {wanted.into_iter().map(|p| view! { <li><b>{p.title()}</b><small>{p.explain()}</small></li> }).collect_view()}
        </ul>
    }
    .into_any()
}

/// Installs a plugin, or its new version, and says how to use it.
pub async fn install(app: App, plugin: &PluginInfo, grant: Vec<Permission>) -> bool {
    let done = api::post::<PluginInfo>(&format!("/plugins/{}/install", plugin.id), &InstallPlugin { grant }).await;
    if let Err(error) = done {
        app.complain(&error);
        return false;
    }
    app.load_plugins();
    app.say(match plugin.manifest.commands.first() {
        Some(command) => {
            t!("Installed. Type {command} in any chat to use it", command = format!("/{}", command.name))
        }
        None => t!("Installed. You find it in the menu of every message").to_owned(),
    });
    true
}

/// Asks for permissions before installing. A plugin installs without them too, it just cannot do those things.
#[component]
pub fn InstallDialog(plugin: PluginInfo) -> impl IntoView {
    let app = use_app();
    let busy = RwSignal::new(false);
    let wanted = plugin.manifest.permissions.clone();
    let before = plugin.install.as_ref().map(|i| i.granted.clone());
    // Updating keeps the old choices. Whatever it asks for on top has to be switched on by hand.
    let grant = RwSignal::new(match &before {
        Some(granted) => wanted.iter().filter(|p| granted.contains(p)).cloned().collect(),
        None => wanted.clone(),
    });
    let updating = before.is_some();
    let old = before.unwrap_or_default();
    let name = plugin.manifest.name.clone();
    let chosen = StoredValue::new(plugin.clone());
    let confirm = move |_| {
        busy.set(true);
        spawn_local(async move {
            let done = install(app, &chosen.get_value(), grant.get_untracked()).await;
            busy.set(false);
            if done {
                app.overlay.set(None);
            }
        });
    };
    view! {
        <Dialog title=if updating { t!("Update “{name}”", name) } else { t!("Install “{name}”", name) }
            on_close=move |()| app.overlay.set(None)>
            <div class="install-head">
                <i class="plugin-icon big">{plugin.manifest.icon.clone()}</i>
                <p>{plugin.manifest.about.clone()}</p>
            </div>
            {if wanted.is_empty() {
                view! { <PermissionList wanted=Vec::new()/> }.into_any()
            } else {
                view! {
                    <h3>{t!("This plugin asks to")}</h3>
                    <div class="settings-list">
                        {wanted.into_iter().map(|p| {
                            let new = updating && !old.contains(&p);
                            let (mine, title) = (p.clone(), p.title());
                            let hint = if new { t!("New: {what}", what = p.explain()) } else { p.explain().to_owned() };
                            view! {
                                <Switch label=title hint on=Signal::derive(move || grant.with(|g| g.contains(&mine)))
                                    on_change=move |on| grant.update(|g| {
                                        g.retain(|x| *x != p);
                                        if on {
                                            g.push(p.clone());
                                        }
                                    })/>
                            }
                        }).collect_view()}
                    </div>
                    <p class="quiet">{t!("Without a permission the plugin still runs. It just cannot do that part.")}</p>
                }.into_any()
            }}
            <footer class="actions">
                <button type="button" class="btn primary" disabled=busy on:click=confirm>
                    {if updating { t!("Update") } else { t!("Install") }}
                </button>
            </footer>
        </Dialog>
    }
}

/// A plugin I wrote, by its id.
pub fn my_plugin(app: App, id: Uuid) -> Option<PluginInfo> {
    app.plugins.with(|p| p.iter().find(|p| p.id == id && p.mine).cloned())
}
