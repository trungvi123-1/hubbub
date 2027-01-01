//! The side panel: threads, private questions to the AI, details.

use hubbub_protocol::{MessageId, ai::AiTask, chat::Message};
use leptos::{html, prelude::*};

use super::{
    composer::{Composer, Place},
    conversation::growing,
    info::Info,
    message::{LiveAnswer, ParcelRow, PendingRow, RunText, Sheet, WhisperRow},
    shell::close_side,
    widget::SketchRow,
};
use crate::{
    dom, motion,
    route::{Route, Side, Tab},
    state::{
        Answer, Ask, Room, Run,
        timeline::{self, Item, Row},
        use_app,
    },
    time,
    ui::{Glyph, Icon, IconButton, Skeleton},
};

#[component]
pub fn SidePanel(room: Room, side: Side) -> impl IntoView {
    let app = use_app();
    let title = match side {
        Side::Thread(_) => t!("Thread"),
        Side::Ask => t!("Ask your AI"),
        Side::Info => t!("Details"),
    };
    view! {
        <aside class="side" aria-label=title>
            <header class="bar">
                <h2>{title}</h2>
                <IconButton icon=Icon::Close label=t!("Close the side panel") on_click=move |_| close_side(app, room.id, side)/>
            </header>
            {match side {
                Side::Thread(root) => view! { <ThreadView room root/> }.into_any(),
                Side::Ask => view! { <AskView room/> }.into_any(),
                Side::Info => view! { <Info room/> }.into_any(),
            }}
        </aside>
    }
}

// ---- Threads ----

#[component]
fn ThreadView(room: Room, root: MessageId) -> impl IntoView {
    let app = use_app();
    room.load_thread(app, root);
    let place = Place { room, thread_root: Some(root) };
    let top = Memo::new_with_compare(
        move |_| room.thread.with(|t| t.as_ref().filter(|t| t.id == root).map(|t| t.root.clone())),
        |a, b| a.and_then(Option::as_ref).is_some() != b.and_then(Option::as_ref).is_some(),
    );
    let items = Memo::new(move |_| {
        room.thread.with(|t| t.as_ref().map(|t| timeline::arrange(&t.line, time::day)).unwrap_or_default())
    });
    let runs = move || {
        app.runs.with(|runs| {
            runs.values()
                .filter(|r| r.with_untracked(|r| r.by.is_some() && r.thread_root == Some(root)))
                .cloned()
                .collect::<Vec<ArcRwSignal<Run>>>()
        })
    };
    let pending = move || {
        room.outbox.with(|o| o.iter().filter(|m| m.thread_root == Some(root)).cloned().collect::<Vec<_>>())
    };
    let parcels = move || {
        room.parcels.with(|p| p.iter().filter(|p| p.thread_root == Some(root)).cloned().collect::<Vec<_>>())
    };
    let whispers = move || {
        room.whispers.with(|w| w.iter().filter(|w| w.thread_root == Some(root)).cloned().collect::<Vec<_>>())
    };
    let sketches = move || {
        room.sketches.with(|s| s.iter().filter(|s| s.thread_root == Some(root)).cloned().collect::<Vec<_>>())
    };
    let count = move || top.get().map(|m| m.with(|m| m.thread.as_ref().map_or(0, |t| t.replies)));
    let typing = move || {
        room.typing.with(|t| {
            t.iter().find(|t| t.thread_root == Some(root)).map(|t| t!("{name} is typing…", name = t.user.name))
        })
    };
    let (scroller, lines) = (NodeRef::<html::Div>::new(), NodeRef::<html::Div>::new());
    let opened = dom::now();
    Effect::new(move |_| {
        if let Some(lines) = lines.get() {
            let at_end = move || motion::element(scroller).is_some_and(|frame| frame.scroll_top() > -48);
            motion::climb(&lines, move || dom::now() - opened > 700 && at_end());
        }
    });
    view! {
        <div class="scroller" node_ref=scroller>
            <div class="lines" role="log" aria-label=t!("Replies") node_ref=lines>
                {move || match top.get() {
                    None => view! { <Skeleton rows=4/> }.into_any(),
                    Some(message) => {
                        let at = message.with_untracked(|m: &Message| m.created_at);
                        view! {
                            <div class="day"><time>{time::day_label(at)}</time></div>
                            <Sheet place rows=vec![Row::of(message)]/>
                            <p class="thread-count">
                                <Glyph icon=Icon::Thread/>
                                {move || match count() {
                                    None | Some(0) => t!("No replies yet").to_owned(),
                                    Some(n) => tn!(n, "1 reply", "{n} replies"),
                                }}
                            </p>
                        }.into_any()
                    }
                }}
                <For each=move || items.get() key=Item::key let:item>
                    {match item {
                        Item::Sheet(rows) => view! { <Sheet place rows=growing(items, rows)/> }.into_any(),
                        _ => ().into_any(),
                    }}
                </For>
                <For each=runs key=|r| r.with_untracked(|r| r.id) let:run><LiveAnswer run/></For>
                <For each=pending key=|m| (m.client_id, m.failed.clone()) let:message><PendingRow room message/></For>
                <For each=parcels key=|p| p.id let:parcel><ParcelRow room parcel/></For>
                <For each=whispers key=|w| w.id let:whisper><WhisperRow room whisper/></For>
                <For each=sketches key=|s| s.id let:sketch><SketchRow place sketch/></For>
            </div>
        </div>
        <p class="side-note" role="status">{typing}</p>
        <Composer place/>
    }
}

// ---- Asking the AI in private ----

#[component]
fn AskView(room: Room) -> impl IntoView {
    let app = use_app();
    let text = RwSignal::new(String::new());
    let field = NodeRef::<html::Textarea>::new();
    let allowed = move || room.chat.with(|c| c.ai_allowed);
    let working = move || {
        room.asks.with(|asks| {
            asks.last().is_some_and(|a| {
                a.answer.with(|a| match a {
                    None => true,
                    Some(Ok(run)) => run.with(Run::is_live),
                    Some(Err(_)) => false,
                })
            })
        })
    };
    let submit = move || {
        let question = text.get_untracked().trim().to_owned();
        if question.is_empty() || untrack(working) {
            return;
        }
        text.set(String::new());
        room.ask(app, question, None);
    };
    let quick = move |label: &'static str, task: Option<AiTask>| {
        view! {
            <button type="button" class="btn" on:click=move |_| room.ask(app, label.into(), task.clone())>{label}</button>
        }
    };
    Effect::new(move |_| {
        if let Some(field) = field.get()
            && !dom::is_touch()
        {
            let _ = field.focus();
        }
    });

    view! {
        <div class="scroller">
            <div class="lines" role="log" aria-label=t!("Questions and answers")>
                <Show when=move || room.asks.with(Vec::is_empty)>
                    <div class="beginning">
                        {move || match (app.has_ai(), allowed()) {
                            (_, false) => view! {
                                <h2>{t!("AI cannot read this chat")}</h2>
                                <p>{t!("Someone here has switched off reading for AI, plugins and widgets. You can see it under Details.")}</p>
                            }.into_any(),
                            (false, _) => view! {
                                <h2>{t!("You have no AI yet")}</h2>
                                <p>{t!("Paste your API key once and use it in every chat.")}</p>
                                <a class="btn primary" href=Route::Settings(Some(Tab::Ai)).href()>{t!("Connect an AI")}</a>
                            }.into_any(),
                            _ => view! {
                                <h2>{t!("What do you want to know?")}</h2>
                                <p>{t!("Your AI reads the latest messages and answers. Nobody else knows you asked.")}</p>
                                <div class="starters">
                                    {quick(t!("Sum it up"), Some(AiTask::CatchUp { since: None }))}
                                    {quick(t!("What do I still have to do?"), None)}
                                    {quick(t!("Who is waiting for my answer?"), None)}
                                    {quick(t!("What has been decided?"), None)}
                                </div>
                            }.into_any(),
                        }}
                    </div>
                </Show>
                <For each=move || room.asks.get() key=|a| a.id let:ask><AskRow room ask/></For>
            </div>
        </div>
        <Show when=move || app.has_ai() && allowed()>
            <div class="composer">
                <form on:submit=move |e| { e.prevent_default(); submit() }>
                    <textarea node_ref=field rows="1" aria-label=t!("Question for your AI") placeholder=t!("Ask about this chat")
                        prop:value=text on:input=move |e| text.set(event_target_value(&e))
                        on:keydown=move |e| {
                            if e.key() == "Enter" && !e.shift_key() && !e.is_composing() && e.key_code() != 229 {
                                e.prevent_default();
                                submit();
                            }
                        }></textarea>
                    <button type="submit" class="icon-btn send" aria-label=t!("Ask")
                        disabled=move || working() || text.with(|t| t.trim().is_empty())>
                        <Glyph icon=Icon::Send/>
                    </button>
                </form>
            </div>
        </Show>
    }
}

#[component]
fn AskRow(room: Room, ask: Ask) -> impl IntoView {
    let app = use_app();
    let answer = ask.answer.clone();
    let typed = ask.typed;
    view! {
        <section class="burst mine"><div class="sheet"><article class="msg"><p class:quiet=!typed>{ask.question}</p></article></div></section>
        <section class="burst answer">
            {move || match answer.get() {
                None => view! {
                    <div class="sheet"><article class="msg"><p class="waiting">{t!("Reading the messages…")}</p></article></div>
                }.into_any(),
                Some(Err(error)) => view! {
                    <div class="sheet"><article class="msg"><p class="tone-bad" role="alert">{error}</p></article></div>
                }.into_any(),
                Some(Ok(run)) => {
                    let (id, model) = run.with_untracked(|r| (r.id, r.model.clone()));
                    let live = {
                        let run = run.clone();
                        Memo::new(move |_| run.with(Run::is_live))
                    };
                    let source = run.clone();
                    let usable = {
                        let run = run.clone();
                        Memo::new(move |_| run.with(|r| r.state == Answer::Done && !r.text.is_empty()))
                    };
                    view! {
                        <div class="sheet"><article class="msg"><RunText run chat=Some(room.id)/></article></div>
                        <div class="under">
                            <small>{model}</small>
                            <Show when=move || live.get()>
                                <button type="button" class="btn small" on:click=move |_| app.stop_ai(id)>
                                    <Glyph icon=Icon::Stop/>{t!("Stop")}
                                </button>
                            </Show>
                            <Show when=move || usable.get()>
                                <UseAnswer room run=source.clone()/>
                            </Show>
                        </div>
                    }.into_any()
                }
            }}
        </section>
    }
}

/// Puts the AI's answer into the composer, to read it over before sending.
#[component]
fn UseAnswer(room: Room, run: ArcRwSignal<Run>) -> impl IntoView {
    let app = use_app();
    let can_post = room.chat.with_untracked(|c| c.can_post);
    let copied = run.clone();
    view! {
        <button type="button" class="btn small" on:click=move |_| {
            let text = copied.with_untracked(|r| r.text.clone());
            leptos::task::spawn_local(async move {
                app.say(if dom::copy(&text).await {
                    t!("Answer copied")
                } else {
                    t!("This browser does not allow copying here")
                });
            });
        }><Glyph icon=Icon::Copy/>{t!("Copy")}</button>
        {can_post.then(|| view! {
            <button type="button" class="btn small" on:click=move |_| {
                room.desk.text.set(run.with_untracked(|r| r.text.clone()));
                dom::focus("composer");
            }><Glyph icon=Icon::Edit/>{t!("Use as message")}</button>
        })}
    }
}
