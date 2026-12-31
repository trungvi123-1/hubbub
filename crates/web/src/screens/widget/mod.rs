//! Widgets: making one right in a chat, and showing it inside its message.
//!
//! There are two kinds. Ready-made ones are cards: people fill in the blanks of a kit, and a script on the server does the
//! rest. Everything else is a page of its own that an AI writes from a description. It runs in the browser, see `frame`.

mod calls;
mod frame;
mod line;
mod loops;
mod sketch;

use std::collections::HashMap;

use hubbub_protocol::{
    MessageId,
    chat::Message,
    plugin::{RunReply, SendCard},
    widget::{Heading, Widget},
};
use leptos::{prelude::*, task::spawn_local};
use serde_json::{Value, json};

pub use self::sketch::SketchRow;
use self::{
    calls::Host,
    frame::{Frame, Shown},
};
use super::{
    bench::{Stage, Trial, Wish},
    blanks::{Blanks, KitTiles},
    composer::{Place, stop_replying},
};
use crate::{
    api, dom,
    kits::{Filled, KITS, Kit},
    route::Route,
    state::{App, Kept, Sketch, WidgetStart, use_app},
    time,
    ui::{Confirm, Dialog, Glyph, Icon, rich::CodeBlock},
};

/// What a page looks like, for people who write one by hand.
const STARTER: &str = include_str!("../../../../../docs/starter.html");

/// A widget inside its message.
#[component]
pub fn SentWidget(place: Place, message: RwSignal<Message>, height: u16) -> impl IntoView {
    let app = use_app();
    let (id, sender, answered) =
        message.with_untracked(|m| (m.id, m.sender.clone(), m.reply_to.clone().filter(|r| !r.deleted)));
    let shared: RwSignal<_> = app.watch_widget(id).into();
    on_cleanup(move || app.leave_widget(id));
    let heading = Memo::new(move |_| {
        use hubbub_protocol::chat::Via;
        message.with(|m| match &m.via {
            Some(Via::Widget { name, icon }) => Heading { icon: icon.clone(), title: name.clone() },
            _ => Heading::of(""),
        })
    });
    let host = Host::new(app, place, Some(id), None, heading.into());

    // The quote above the message is short. The widget gets all the words.
    let about = RwSignal::new(answered.is_none().then_some(Value::Null));
    if let Some(answered) = answered {
        spawn_local(async move {
            let text = host.message(answered.id).await.map_or_else(|_| answered.text.clone(), |m| m.body);
            about.try_set(Some(json!({ "id": answered.id, "author": answered.who(), "text": text })));
        });
    }
    let page = Memo::new(move |_| {
        shared.with(|now| now.as_ref().and_then(|now| now.as_ref().ok()).map(|kept| kept.widget.source.clone()))
    });
    let shown = Memo::new(move |_| about.with(Option::is_some).then(|| page.get().map(Shown::Page)).flatten());
    let kept = Memo::new(move |_| {
        shared.with(|now| match now {
            Some(Ok(kept)) => Kept {
                widget: Widget { source: String::new(), ..kept.widget.clone() },
                recent: kept.recent.clone(),
            },
            _ => Kept::default(),
        })
    });
    let error = Memo::new(move |_| shared.with(|now| now.as_ref().and_then(|now| now.as_ref().err().cloned())));
    let owner = sender.map_or(Value::Null, |s| json!({ "id": s.id, "name": s.name }));
    view! {
        <Frame host shown kept owner about=Signal::derive(move || about.get().unwrap_or_default())
            height=RwSignal::new(height.max(24)) on_trouble=|_: String| ()/>
        {move || error.get().map(|error| view! { <p class="tone-bad" role="alert">{error}</p> })}
    }
}

/// Makes a sketch of my own out of a widget that somebody sent.
pub fn use_again(app: App, place: Place, message: MessageId) {
    spawn_local(async move {
        match api::get::<Widget>(&format!("/messages/{message}/widget")).await {
            Ok(widget) => {
                place.room.place(Sketch::new(place.thread_root, None, String::new(), widget.source));
            }
            Err(error) => app.complain(&error),
        }
    });
}

/// Anyone can look at the code before they trust a widget.
#[component]
pub fn CodeDialog(id: MessageId) -> impl IntoView {
    let app = use_app();
    let code = RwSignal::new(None::<String>);
    spawn_local(async move {
        match api::get::<Widget>(&format!("/messages/{id}/widget")).await {
            Ok(widget) => {
                code.try_set(Some(widget.source));
            }
            Err(error) => {
                app.overlay.set(None);
                app.complain(&error);
            }
        }
    });
    view! {
        <Dialog title=t!("Code of this widget") kind="widget" on_close=move |()| app.overlay.set(None)>
            <p class="quiet">
                {t!("It runs in a frame that is cut off from the app and the network. Hubbub asks you before it reads or changes anything.")}
            </p>
            {move || code.get().map(|code| view! { <CodeBlock lang="html" text=code/> })}
        </Dialog>
    }
}

fn ideas(about: bool) -> Vec<&'static str> {
    if about {
        return vec![
            t!("Let everyone rank these"),
            t!("A table where everyone fills in a row"),
            t!("Split this between all of us"),
        ];
    }
    vec![
        t!("A wheel with all our names that picks who pays"),
        t!("Show who writes the most here"),
        t!("A drawing board that sends the picture to this chat"),
        t!("Collect all links from this chat"),
    ]
}

/// Making a widget: say what it should do, or fill in a ready-made one.
#[component]
pub fn WidgetDialog(start: WidgetStart) -> impl IntoView {
    let app = use_app();
    let WidgetStart { chat, thread_root, reply_to, text, again } = start;
    let today = StoredValue::new(time::today());
    let filled = RwSignal::new(None::<Filled>);
    let form = RwSignal::new(Filled { widget: true, ..Filled::example(&KITS[0], &today.get_value()) });
    let source = Memo::new(move |_| match filled.with(Option::is_some) {
        true => form.with(Filled::source),
        false => String::new(),
    });
    let trial = Trial::new(source.into());
    // Half-filled forms wait here while someone looks at the other kits.
    let aside = StoredValue::new(HashMap::<&'static str, Filled>::new());
    let fill = move |new: Filled| {
        trial.clear();
        form.set(new.clone());
        filled.set(Some(new));
    };
    if let Some(old) = again.and_then(|script| Filled::read(&script)) {
        fill(old);
    }
    // The preview follows the form.
    Effect::new(move |_| {
        source.track();
        if filled.with(Option::is_some) && form.with(Filled::is_ready) {
            trial.start_soon();
        }
    });

    let about = reply_to.is_some();
    let message = StoredValue::new(text);
    let answered = StoredValue::new(reply_to.clone());
    let new_sketch =
        move |page: &str| Sketch::new(thread_root, answered.get_value(), message.get_value(), page.to_owned());
    let build = move |request: String| {
        if let Some(room) = app.room(chat) {
            app.overlay.set(None);
            room.build(app, new_sketch(""), request);
        }
    };
    let by_hand = move |_| {
        if let Some(room) = app.room(chat) {
            let sketch = new_sketch(STARTER);
            sketch.coding.set(true);
            app.overlay.set(None);
            room.place(sketch);
        }
    };
    let pick = move |kit: &'static Kit| {
        let new = aside.with_value(|a| a.get(kit.id).cloned()).unwrap_or_else(|| {
            let today = today.get_value();
            message.with_value(|text| match text.is_empty() {
                true => Filled { widget: true, ..Filled::example(kit, &today) },
                false => Filled::about(kit, text, &today),
            })
        });
        fill(new);
    };
    let back = move |_| {
        let old = form.get_untracked();
        aside.update_value(|a| {
            a.insert(old.kit.id, old);
        });
        trial.clear();
        filled.set(None);
    };

    let sending = RwSignal::new(false);
    let refused = RwSignal::new(None::<String>);
    Effect::new(move |_| {
        source.track();
        refused.set(None);
    });
    let send = move |_| {
        sending.set(true);
        let reply_to = answered.with_value(|a| a.as_ref().map(|r| r.id));
        let request = SendCard { source: source.get_untracked(), reply_to, thread_root };
        spawn_local(async move {
            match api::post::<RunReply>(&format!("/chats/{chat}/cards"), &request).await {
                Ok(_) => {
                    if let Some(room) = app.room(chat) {
                        if thread_root.is_none() {
                            room.show_latest();
                        }
                        stop_replying(room, thread_root, reply_to);
                    }
                    app.overlay.set(None);
                }
                Err(error) => {
                    sending.set(false);
                    refused.set(Some(error.message));
                }
            }
        });
    };

    let replacing = RwSignal::new(false);
    let save = move || {
        dom::remember("workshop", &form.get_untracked().into_command().source());
        app.go(Route::Workshop(None));
    };
    let keep = move |_| {
        // The studio remembers one unfinished plugin. A form is quickly filled in again, code is not.
        let precious =
            dom::recall("workshop").is_some_and(|old| !old.trim().is_empty() && Filled::read(&old).is_none());
        if precious { replacing.set(true) } else { save() }
    };

    let kits: Vec<_> = KITS.iter().filter(|kit| if about { kit.about } else { kit.widget }).collect();
    // Where AI may not read along, it cannot see the message either.
    let describe = !about || app.room_now(chat).is_some_and(|r| r.chat.with_untracked(|c| c.ai_allowed));
    // Whoever has no AI yet gets what works right away first.
    let ready_made_first = !app.me.with_untracked(|m| m.as_ref().is_some_and(|m| m.has_ai));
    let choose = move || {
        let kits = kits.clone();
        view! {
            <div class="choose" class:turned=ready_made_first>
                {describe.then(|| view! {
                    <Wish label=t!("What should it do?") ideas=ideas(about) busy=Signal::derive(|| false) on_ask=build/>
                })}
                <section>
                    <h3>{t!("Ready to fill in")}</h3>
                    <KitTiles kits on_pick=pick/>
                </section>
            </div>
            <p class="quiet by-hand">
                {t!("You can also write the page yourself, or paste one from any AI.")}
                <button type="button" class="btn small" on:click=by_hand><Glyph icon=Icon::Code/>{t!("Start with code")}</button>
            </p>
        }
    };
    let blanks = move |intro: hubbub_protocol::plugin::Manifest| {
        view! {
            <div class="widget-desk">
                <div class="form">
                    <h3><i class="plugin-icon">{intro.icon}</i>{intro.name}</h3>
                    <Blanks filled=form/>
                </div>
                <Stage trial card_only=true/>
            </div>
            <footer class="actions">
                <button type="button" class="btn" on:click=back><Glyph icon=Icon::Back/>{t!("All widgets")}</button>
                <button type="button" class="btn" on:click=keep>{t!("Save as a command")}</button>
                <button type="button" class="btn primary" disabled=move || sending.get() || !form.with(Filled::is_ready)
                    on:click=send><Glyph icon=Icon::Send/>{t!("Send")}</button>
                {move || refused.get().map(|error| view! { <p class="field-error" role="alert">{error}</p> })}
            </footer>
        }
    };
    view! {
        <Dialog title=if about { t!("Turn it into a widget") } else { t!("Add a widget") } kind="widget"
            on_close=move |()| app.overlay.set(None)>
            {reply_to.map(|q| view! {
                <p class="quote"><b>{q.who().to_owned()}</b><span>{q.words().to_owned()}</span></p>
            })}
            {move || match filled.with(|f| f.as_ref().map(|f| f.kit.intro())) {
                None => choose().into_any(),
                Some(intro) => blanks(intro).into_any(),
            }}
            <Show when=move || replacing.get()>
                <Confirm title=t!("Replace your unfinished plugin?") action=t!("Replace")
                    text=t!("The plugin studio still has code you have not saved. It can only hold one draft.")
                    on_yes=move |()| save() on_close=move |()| replacing.set(false)/>
            </Show>
        </Dialog>
    }
}
