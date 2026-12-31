//! The plugin studio, where people make their own commands. They fill in a form, tell their AI what they want, or
//! write the code. What comes out can be tried right beside.

use std::collections::HashMap;

use hubbub_protocol::{
    Uuid,
    lang::{self, Lang},
    limits,
    plugin::{Manifest, Permission, PluginInfo, PluginSource, SavePlugin},
};
use leptos::{prelude::*, task::spawn_local};
use web_sys::{KeyboardEvent, ScrollLogicalPosition};

use super::{
    bench::{Progress, Stage, Trial, Trouble, Wish, Writer},
    blanks::{Blanks, CommandName, KitTiles},
    guide::{Guide, PLUGINS},
    plugins::{PermissionList, install, my_plugin},
};
use crate::{
    api, dom,
    kits::{Filled, KITS, Kit},
    route::Route,
    state::{Overlay, use_app},
    time,
    ui::{Confirm, Glyph, Icon, Switch},
};

/// Something to start from when writing by hand. Tested in `script-runner`.
fn blank() -> &'static str {
    match lang::current() {
        Lang::En => include_str!("../../../../docs/starter.rhai"),
        Lang::Vi => include_str!("../../../../docs/starter.vi.rhai"),
    }
}

fn ideas() -> Vec<&'static str> {
    vec![
        t!("Draw who pays for the coffee"),
        t!("Guess the word, with six tries for the whole group"),
        t!("Turn the message into a shopping list by aisle"),
    ]
}

/// What the studio shows.
#[derive(Clone, Copy, PartialEq)]
enum Desk {
    /// Nothing there yet.
    Choose,
    /// The blanks of a kit.
    Form,
    /// Anything else: the AI changes it, or people do.
    Free,
}

#[component]
pub fn Workshop(id: Option<Uuid>) -> impl IntoView {
    let app = use_app();
    let key = StoredValue::new(id.map_or_else(|| "workshop".to_owned(), |id| format!("workshop.{id}")));
    let source = RwSignal::new(String::new());
    let desk = RwSignal::new(Desk::Choose);
    let filled = RwSignal::new(Filled::example(&KITS[0], &time::today()));
    // The command follows the title until someone changes it by hand.
    let follow = RwSignal::new(false);
    let public = RwSignal::new(false);
    let saving = RwSignal::new(false);
    let coding = RwSignal::new(dom::recall("studio.code").is_some());
    let reading = RwSignal::new(false);
    let clearing = RwSignal::new(false);
    let trial = Trial::new(source.into());

    // A script made by filling in a form goes back into that form.
    let open = move |script: String| {
        let form = Filled::read(&script).map(|form| if form.widget { form.into_command() } else { form });
        desk.set(match form {
            _ if script.trim().is_empty() => Desk::Choose,
            Some(form) => {
                filled.set(form);
                follow.set(false);
                Desk::Form
            }
            None => Desk::Free,
        });
        source.set(script);
    };
    open(dom::recall(&key.get_value()).unwrap_or_default());
    // Changing an existing plugin: fetch the saved source, unless this device has unfinished edits.
    if let Some(id) = id {
        if let Some(plugin) = my_plugin(app, id) {
            public.set(plugin.public);
        }
        if source.with_untracked(String::is_empty) {
            spawn_local(async move {
                match api::get::<PluginSource>(&format!("/plugins/{id}/source")).await {
                    Ok(found) => open(found.source),
                    Err(error) => app.complain(&error),
                }
            });
        }
    }
    Effect::new(move |_| {
        let text = source.get();
        if text.trim().is_empty() { dom::forget(&key.get_value()) } else { dom::remember(&key.get_value(), &text) }
    });

    let manifest = Memo::new(move |_| {
        source.with(|s| (!s.trim().is_empty()).then(|| Manifest::parse(s).map(|m| m.localized(lang::current()))))
    });
    let asks_ai =
        Memo::new(move |_| manifest.with(|m| matches!(m, Some(Ok(m)) if m.permissions.contains(&Permission::Ai))));
    // The form writes the script, and the preview follows. Only what costs money waits to be started by hand.
    Effect::new(move |_| {
        if desk.get() == Desk::Form {
            source.set(filled.with(Filled::source));
        }
    });
    Effect::new(move |_| {
        source.track();
        if desk.get() == Desk::Form && filled.with(Filled::is_ready) && !asks_ai.get() {
            trial.start_soon();
        }
    });
    // Whatever is on the desk, its command stands ready to run.
    Effect::new(move |_| {
        let first = manifest.with(|m| match m {
            Some(Ok(m)) => m.commands.first().map(|c| format!("/{}", c.name)),
            _ => None,
        });
        if let Some(first) = first.filter(|_| trial.command.with_untracked(String::is_empty)) {
            trial.command.set(first);
        }
    });
    let writer = Writer::new(source, move |done| match done {
        true => trial.start(),
        false if source.with_untracked(|s| s.trim().is_empty()) => desk.set(Desk::Choose),
        false => {}
    });
    let busy = move || writer.busy();
    let writing = Signal::derive(busy);
    Effect::new(move |_| {
        if writer.busy() {
            desk.set(Desk::Free);
        }
    });

    // Half-filled forms wait here while someone looks at the other kits.
    let aside = StoredValue::new(HashMap::<&'static str, Filled>::new());
    let pick = move |kit: &'static Kit| {
        trial.clear();
        trial.command.set(String::new());
        filled.set(
            aside.with_value(|a| a.get(kit.id).cloned()).unwrap_or_else(|| Filled::example(kit, &time::today())),
        );
        follow.set(true);
        desk.set(Desk::Form);
    };
    let clear = move || {
        if desk.get_untracked() == Desk::Form {
            let form = filled.get_untracked();
            aside.update_value(|a| {
                a.insert(form.kit.id, form);
            });
        }
        desk.set(Desk::Choose);
        source.set(String::new());
        trial.clear();
        trial.command.set(String::new());
    };
    let show_code = move |on: bool| {
        if on {
            dom::remember("studio.code", "1")
        } else {
            dom::forget("studio.code")
        }
        coding.set(on);
    };
    let from_template = move |_| {
        show_code(true);
        source.set(blank().into());
        desk.set(Desk::Free);
        trial.start();
    };
    let taken = Memo::new(move |_| {
        let command = filled.with(|f| f.command.clone());
        app.plugins.with(|plugins| {
            let other = plugins.iter().filter(|p| Some(p.id) != id).filter_map(|p| p.install.as_ref());
            let same = other.filter(|i| i.enabled).find(|i| i.manifest.commands.iter().any(|c| c.name == command));
            same.map(|i| i.manifest.localized(lang::current()).name)
        })
    });

    let save = move |_| {
        saving.set(true);
        let request = SavePlugin { source: source.get_untracked(), public: public.get_untracked() };
        let draft = key.get_value();
        spawn_local(async move {
            let saved: api::Reply<PluginInfo> = match id {
                Some(id) => api::put(&format!("/plugins/{id}"), &request).await,
                None => api::post("/plugins", &request).await,
            };
            saving.set(false);
            match saved {
                Ok(plugin) => {
                    dom::forget(&draft);
                    app.load_plugins();
                    app.go(Route::Plugins);
                    if plugin.manifest.permissions.is_empty() {
                        // Nothing to ask about.
                        install(app, &plugin, Vec::new()).await;
                    } else {
                        app.overlay.set(Some(Overlay::Install(Box::new(plugin))));
                    }
                }
                Err(error) => app.complain(&error),
            }
        });
    };
    let can_save = move || {
        let fine = match desk.get() {
            Desk::Form => filled.with(Filled::is_ready) && taken.with(Option::is_none),
            _ => manifest.with(|m| matches!(m, Some(Ok(_)))),
        };
        fine && !busy() && !saving.get()
    };
    let download = move |_| {
        let name = manifest.with_untracked(|m| match m {
            Some(Ok(m)) => hubbub_protocol::text::fold(&m.name).replace(' ', "-"),
            _ => "plugin".to_owned(),
        });
        dom::download_text(&format!("{name}.rhai"), &source.get_untracked());
    };

    let choose = move || {
        view! {
            <div class="scroller plain"><div class="column">
                <p class="lead">
                    {t!("Make a command of your own and use it in all your chats. Pick one and fill in the blanks, no code needed.")}
                </p>
                <KitTiles kits=KITS.iter().collect() on_pick=pick/>
                <Wish label=t!("Something else?") ideas=ideas() busy=writing on_ask=move |wish| writer.ask(wish, None)/>
                <div class="actions by-hand">
                    <p class="quiet">{t!("Do you write code? Start from a template and the guide.")}</p>
                    <button type="button" class="btn small" on:click=from_template>
                        <Glyph icon=Icon::Code/>{t!("Write it yourself")}
                    </button>
                </div>
            </div></div>
        }
    };
    let form = move || {
        let intro = filled.with_untracked(|f| f.kit.intro());
        view! {
            <div class="form">
                <h2><i class="plugin-icon">{intro.icon}</i>{intro.name}</h2>
                <Blanks filled follow/>
                <CommandName filled follow taken/>
            </div>
            <div class="actions">
                {id.is_none().then(|| view! {
                    <button type="button" class="btn small" on:click=move |_| clear()><Glyph icon=Icon::Back/>{t!("All kinds")}</button>
                })}
                <button type="button" class="btn small" on:click=move |_| { show_code(true); desk.set(Desk::Free) }>
                    <Glyph icon=Icon::Code/>{t!("Show the code")}
                </button>
            </div>
        }
    };
    let came_from_form =
        Memo::new(move |_| desk.get() == Desk::Free && source.with(|s| Filled::read(s).is_some()));
    let free = move || {
        view! {
            <Wish label=t!("What should change?") busy=writing on_ask=move |wish| writer.ask(wish, None)/>
            <Show when=move || coding.get() fallback=move || view! { <Progress writer/> }>
                <div class="editor">
                    <div>
                        <label for="source">{t!("Source code")}</label>
                        <button type="button" class="btn small" aria-pressed=move || reading.get().to_string()
                            on:click=move |_| {
                                reading.update(|on| *on = !*on);
                                // On a phone the guide is further down.
                                dom::later(50, || if let Some(guide) = dom::element("guide") {
                                    dom::scroll_to(&guide, ScrollLogicalPosition::Nearest, true);
                                });
                            }>
                            {t!("Guide")}
                        </button>
                    </div>
                    <textarea id="source" spellcheck="false" autocapitalize="off" autocomplete="off" wrap="off"
                        maxlength=limits::PLUGIN_SOURCE_MAX prop:value=source readonly=busy
                        on:input=move |e| source.set(event_target_value(&e)) on:keydown=indent></textarea>
                </div>
            </Show>
            <div class="actions">
                {id.is_none().then(|| view! {
                    <button type="button" class="btn small" disabled=busy on:click=move |_| clearing.set(true)>
                        <Glyph icon=Icon::Back/>{t!("Start over")}
                    </button>
                })}
                <Show when=move || came_from_form.get()>
                    <button type="button" class="btn small" on:click=move |_| open(source.get_untracked())>{t!("Back to the form")}</button>
                </Show>
                <button type="button" class="btn small" aria-pressed=move || coding.get().to_string()
                    on:click=move |_| { reading.set(false); show_code(!coding.get_untracked()) }>
                    <Glyph icon=Icon::Code/>{move || if coding.get() { t!("Hide the code") } else { t!("Show the code") }}
                </button>
            </div>
        }
    };

    view! {
        <section class="page">
            <header class="bar">
                <a class="icon-btn back" href=Route::Plugins.href() aria-label=t!("Back to plugins")><Glyph icon=Icon::Back/></a>
                <h1>{if id.is_some() { t!("Edit plugin") } else { t!("Plugin studio") }}</h1>
                <Show when=move || desk.get() != Desk::Choose>
                    <Show when=move || desk.get() == Desk::Free && coding.get()>
                        <button type="button" class="btn" on:click=download><Glyph icon=Icon::Download/>{t!("Download")}</button>
                    </Show>
                    <button type="button" class="btn primary" on:click=save disabled=move || !can_save()>{t!("Save and install")}</button>
                </Show>
            </header>
            <Show when=move || desk.get() != Desk::Choose fallback=choose>
                <div class="workshop">
                    <div class="bench">{move || if desk.get() == Desk::Form { form().into_any() } else { free().into_any() }}</div>
                    <Show when=move || reading.get() && desk.get() == Desk::Free><div class="bench"><Guide source=PLUGINS/></div></Show>
                    <div class="bench" hidden=move || reading.get() && desk.get() == Desk::Free>
                        {move || manifest.get().map(|m| match m {
                            // The form says it in its own words.
                            Err(_) if desk.get() == Desk::Form => ().into_any(),
                            Err(error) => view! { <p class="tone-bad" role="alert">{error}</p> }.into_any(),
                            Ok(m) => view! {
                                {(desk.get() == Desk::Free).then(|| view! {
                                    <div class="install-head">
                                        <i class="plugin-icon big">{m.icon.clone()}</i>
                                        <div><h2>{m.name.clone()}</h2><p>{m.about.clone()}</p></div>
                                    </div>
                                })}
                                {(desk.get() == Desk::Free || !m.permissions.is_empty())
                                    .then(|| view! { <PermissionList wanted=m.permissions.clone()/> })}
                            }.into_any(),
                        })}
                        <Tryout trial details=coding/>
                        <Trouble trial writer/>
                        <Switch label=t!("Let everyone on this server install it") hint=t!("They can read the source before they do")
                            on=public on_change=move |on| public.set(on)/>
                    </div>
                </div>
            </Show>
            <Show when=move || clearing.get()>
                <Confirm title=t!("Start over?") action=t!("Start over")
                    text=t!("What you have here is thrown away. Plugins you have saved stay as they are.")
                    on_yes=move |()| clear() on_close=move |()| clearing.set(false)/>
            </Show>
        </section>
    }
}

/// The Tab key indents instead of leaving the field.
fn indent(event: KeyboardEvent) {
    use wasm_bindgen::JsCast;
    if event.key() != "Tab" || event.shift_key() || event.ctrl_key() || event.alt_key() {
        return;
    }
    let Some(field) = event.target().and_then(|t| t.dyn_into::<web_sys::HtmlTextAreaElement>().ok()) else {
        return;
    };
    event.prevent_default();
    if field.set_range_text("    ").is_ok() {
        let at = field.selection_start().ok().flatten().unwrap_or(0) + 4;
        let _ = field.set_selection_range(at, at);
        if let Ok(input) = web_sys::InputEvent::new("input") {
            let _ = field.dispatch_event(&input);
        }
    }
}

/// Typing a command as in a chat, with what comes out below.
#[component]
fn Tryout(
    trial: Trial,
    /// Whether to say how much work the script was, for people who write one.
    #[prop(into)]
    details: Signal<bool>,
) -> impl IntoView {
    view! {
        <div class="tryout">
            <form on:submit=move |e| { e.prevent_default(); trial.run_command() }>
                <label for="try">{t!("Try it")}</label>
                <div>
                    <input id="try" class="input" placeholder=t!("/command and more") autocomplete="off" spellcheck="false"
                        prop:value=trial.command on:input=move |e| trial.command.set(event_target_value(&e))/>
                    <button type="submit" class="btn" disabled=move || {
                        trial.running.with(Option::is_some) || trial.command.with(|c| c.trim().is_empty())
                    }><Glyph icon=Icon::Play/>{t!("Run")}</button>
                </div>
            </form>
            <Stage trial/>
            {move || trial.report.get().filter(|_| details.get()).map(|r| view! {
                <p class="quiet">{t!("Done in {ms} ms with {percent}% of the computing time allowed", ms = r.millis, percent = r.fuel_percent)}</p>
                {(!r.logs.is_empty()).then(|| view! { <pre class="logs">{r.logs.join("\n")}</pre> })}
            })}
        </div>
    }
}
