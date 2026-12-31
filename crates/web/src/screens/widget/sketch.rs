//! A widget I am still working on. It stands at the end of the chat, only I see it, and it works already.

use hubbub_protocol::widget::{Heading, SOURCE_MAX, page_in};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{Value, json};
use web_sys::KeyboardEvent;

use super::{
    calls::Host,
    frame::{Frame, Shown},
    line,
};
use crate::{
    dom,
    screens::composer::{Place, give_back, stop_replying},
    state::{Kept, Sketch, Trouble, use_app},
    ui::{Confirm, Glyph, Icon, IconButton},
};

/// The guide that lets any AI write a widget, also one that is not connected to the app.
const GUIDE: &str = include_str!("../../../../../docs/widgets.md");

#[component]
pub fn SketchRow(place: Place, sketch: Sketch) -> impl IntoView {
    let app = use_app();
    let room = place.room;
    let id = sketch.id;
    let answered = sketch.reply_to.as_ref().map(|r| r.id);
    let page: RwSignal<String> = sketch.page.clone().into();
    let before: RwSignal<Option<String>> = sketch.before.clone().into();
    let kept: RwSignal<Kept> = sketch.kept.clone().into();
    let trouble: RwSignal<Option<Trouble>> = sketch.trouble.clone().into();
    let coding: RwSignal<bool> = sketch.coding.clone().into();
    let version: RwSignal<u32> = sketch.version.clone().into();
    let written = {
        let run = sketch.run.clone();
        Memo::new(move |_| run.with(|run| run.as_ref().map(|run| run.with(|r| page_in(&r.text).to_owned()))))
    };
    let busy = Memo::new(move |_| written.with(Option::is_some));
    let shown = Memo::new(move |_| match written.get() {
        Some(so_far) => Some(Shown::Halfway(so_far)),
        None => Some(page.get()).filter(|page| !page.trim().is_empty()).map(Shown::Page),
    });
    let heading = Memo::new(move |_| {
        shown.with(|shown| match shown {
            Some(Shown::Halfway(page) | Shown::Page(page)) if page.contains("-->") => Heading::of(page),
            _ => Heading { icon: "🧩".into(), title: t!("New widget").into() },
        })
    });
    let host = Host::new(app, place, None, Some(sketch.clone()), heading.into());
    let height = RwSignal::new(120_u16);

    let me = app.me.with_untracked(|m| m.as_ref().map(|m| (m.user.id, m.user.display_name.clone())));
    let owner = me.map_or(Value::Null, |(id, name)| json!({ "id": id, "name": name }));
    let about = StoredValue::new(sketch.about());
    let quoted = sketch.reply_to.clone();
    let sketch = StoredValue::new(sketch);

    let note = move |error: String| {
        // The first mistake is the one to fix, others often come from it.
        if trouble.with_untracked(Option::is_none) {
            trouble.set(Some(Trouble::Code(error)));
        }
    };

    let wish = RwSignal::new(String::new());
    let ask = move |request: String, error: Option<String>| room.ask_for(app, sketch.get_value(), request, error);
    let change = move || {
        ask(wish.get_untracked(), None);
        wish.set(String::new());
    };
    let sending = RwSignal::new(false);
    let send = move |_| {
        sending.set(true);
        spawn_local(async move {
            let done = room.send_sketch(app, &sketch.get_value(), height.get_untracked()).await;
            sending.try_set(false);
            match done {
                Ok(message) => {
                    host.keep_rights(message);
                    stop_replying(room, place.thread_root, answered);
                }
                Err(error) => app.complain(&error),
            }
        });
    };
    let undo = move |_| {
        if let Some(old) = before.get_untracked() {
            before.set(None);
            sketch.with_value(|s| s.show(old));
            room.save_sketches();
        }
    };
    // Typing in the code starts the page again, but not after every key.
    let keys = StoredValue::new(0_u32);
    let write = move |text: String| {
        keys.update_value(|n| *n += 1);
        let key = keys.get_value();
        dom::later(500, move || {
            if keys.try_get_value() == Some(key) {
                // People paste whole answers of other AIs.
                sketch.with_value(|s| s.show(page_in(&text).to_owned()));
                room.save_sketches();
            }
        });
    };
    let code_id = move || format!("widget-code-{id}");
    let dropping = RwSignal::new(false);
    let drop_it = move || room.drop_sketch(app, id);
    // Stopping leads back to my words, so that I can say it differently.
    let answers = StoredValue::new(sketch.with_value(|s| s.reply_to.clone()));
    let stop = move |_| {
        let (request, error) = sketch.with_value(|s| s.asked.get_untracked());
        if page.with_untracked(|p| p.trim().is_empty()) {
            place.desk().replying.set(answers.get_value());
            give_back(place, format!("/widget {request}"));
            dom::focus(place.field());
            return drop_it();
        }
        sketch.with_value(|s| s.stop(app));
        match error {
            Some(error) => trouble.set(Some(Trouble::Code(error))),
            None => wish.set(request),
        }
    };
    let copy_guide = move |_| {
        spawn_local(async move {
            let text = format!(
                "{GUIDE}\n\n---\n\nWrite a widget following this guide. Return only its page, as one block of code. \
                 This is what I want:\n\n"
            );
            app.say(if dom::copy(&text).await {
                t!("Copied. Paste it into any AI chat and add what you want")
            } else {
                t!("This browser does not allow copying here")
            });
        });
    };

    view! {
        <section class="burst mine has-card sketch">
            <div class="sheet"><article class="msg">
                {quoted.map(|q| view! {
                    <span class="quote"><b>{q.who().to_owned()}</b><span>{q.words().to_owned()}</span></span>
                })}
                <header class="origin">
                    <i class="plugin-icon">{move || heading.with(|h| h.icon.clone())}</i>
                    <span>{move || heading.with(|h| h.title.clone())}</span>
                    <small>{t!("Only you can see this")}</small>
                    <IconButton icon=Icon::Close label=t!("Discard") on_click=move |_| {
                        if page.with_untracked(|p| p.trim().is_empty()) && !busy.get_untracked() { drop_it() } else { dropping.set(true) }
                    }/>
                </header>
                {move || {
                    if version.get() > 0 {
                        // Another page, so whatever kept the last one from starting is gone.
                        line::forgive(id);
                    }
                    let owner = owner.clone();
                    view! {
                        <Show when=move || shown.with(Option::is_some)>
                            <Frame host shown kept owner=owner.clone() about=Signal::derive(move || about.get_value()) height
                                on_trouble=note/>
                        </Show>
                    }
                }}
                <Show when=move || busy.get()>
                    <p class="quiet working" role="status">
                        <span>{t!("Your AI is building it…")} " " {move || {
                            let lines = written.with(|w| w.as_ref().map_or(0, |w| w.lines().count()));
                            tn!(lines as i64, "1 line so far", "{n} lines so far")
                        }}</span>
                        <button type="button" class="btn small" on:click=stop>
                            <Glyph icon=Icon::Stop/>{t!("Stop")}
                        </button>
                    </p>
                </Show>
                {move || trouble.get().map(|trouble| match trouble {
                    Trouble::Answer(error) => view! {
                        <div class="trouble" role="alert">
                            <p>{error}</p>
                            <button type="button" class="btn small" on:click=move |_| room.ask_again(app, sketch.get_value())>
                                {t!("Try again")}
                            </button>
                        </div>
                    }.into_any(),
                    Trouble::Code(error) => view! {
                        <div class="trouble" role="alert">
                            <p>{t!("Something in this widget does not work.")}</p>
                            <small>{error.clone()}</small>
                            {app.has_ai().then(|| view! {
                                <button type="button" class="btn small" on:click=move |_| {
                                    ask(t!("Please fix this error").into(), Some(error.clone()));
                                }><Glyph icon=Icon::Ask/>{t!("Let AI fix it")}</button>
                            })}
                        </div>
                    }.into_any(),
                })}
                <Show when=move || coding.get()>
                    <div class="code-desk">
                        <label for=code_id()>{t!("Code")}</label>
                        <button type="button" class="btn small" on:click=copy_guide>
                            <Glyph icon=Icon::Copy/>{t!("Copy the guide for any AI")}
                        </button>
                        <textarea id=code_id() class="input" rows="12" wrap="off" spellcheck="false" autocapitalize="off"
                            autocomplete="off" maxlength=SOURCE_MAX prop:value=page readonly=busy
                            placeholder=t!("Write the page here, or paste what an AI wrote")
                            on:input=move |e| write(event_target_value(&e))></textarea>
                    </div>
                </Show>
            </article></div>
            <form class="under sketch-desk" on:submit=move |e| { e.prevent_default(); change() }>
                <Show when=move || app.has_ai() && page.with(|p| !p.trim().is_empty())>
                    <input class="input" aria-label=t!("What should change?") placeholder=t!("What should change?") maxlength="2000"
                        prop:value=wish disabled=busy on:input=move |e| wish.set(event_target_value(&e))
                        on:keydown=move |e: KeyboardEvent| if e.key() == "Enter" && (e.is_composing() || e.key_code() == 229) {
                            e.prevent_default();
                        }/>
                    <button type="submit" class="btn" disabled=move || busy.get() || wish.with(|w| w.trim().is_empty())>
                        <Glyph icon=Icon::Ask/>{t!("Change it")}
                    </button>
                </Show>
                <span class="actions">
                    <button type="button" class="btn small" aria-pressed=move || coding.get().to_string()
                        on:click=move |_| coding.update(|on| *on = !*on)>
                        <Glyph icon=Icon::Code/>{t!("Code")}
                    </button>
                    <Show when=move || before.with(Option::is_some) && !busy.get()>
                        <button type="button" class="btn small" on:click=undo>{t!("Undo the change")}</button>
                    </Show>
                    <button type="button" class="btn primary" on:click=send
                        disabled=move || busy.get() || sending.get() || page.with(|p| p.trim().is_empty())>
                        <Glyph icon=Icon::Send/>{t!("Send")}
                    </button>
                </span>
            </form>
            <Show when=move || dropping.get()>
                <Confirm title=t!("Discard this widget?") action=t!("Discard")
                    text=t!("Only you have seen it. It cannot be brought back.")
                    on_yes=move |()| drop_it() on_close=move |()| dropping.set(false)/>
            </Show>
        </section>
    }
}
