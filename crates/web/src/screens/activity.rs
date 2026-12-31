//! Who mentioned me, replied to me or reacted to me, all in one place.

use hubbub_protocol::chat::{Activity as Entry, ActivityKind, in_words};
use leptos::{prelude::*, task::spawn_local};

use crate::{
    api,
    route::{Route, Side},
    state::use_app,
    time,
    ui::{Avatar, Empty, Face, Glyph, Icon, Skeleton},
};

#[component]
pub fn Activity() -> impl IntoView {
    let app = use_app();
    let entries = RwSignal::new(None::<Vec<Entry>>);
    let unread = Memo::new(move |_| app.me.with(|m| m.as_ref().map_or(0, |m| m.unread_activity)));
    Effect::new(move |_| {
        // When this number changes, the list has changed too.
        unread.track();
        spawn_local(async move {
            match api::get("/activity").await {
                Ok(list) => entries.set(Some(list)),
                Err(error) => app.complain(&error),
            }
        });
    });
    let clear = move |_| {
        spawn_local(async move {
            if let Err(error) = api::post::<()>("/activity", &serde_json::json!({})).await {
                app.complain(&error);
            }
        });
    };
    view! {
        <section class="page">
            <header class="bar">
                <a class="icon-btn back" href="/" aria-label=t!("Back to your chats")><Glyph icon=Icon::Back/></a>
                <h1>{t!("Activity")}</h1>
                <Show when=move || (unread.get() > 0)>
                    <button type="button" class="btn" on:click=clear>{t!("Mark all as seen")}</button>
                </Show>
            </header>
            <div class="scroller plain">
                <div class="column">
                    {move || match entries.get() {
                        None => view! { <Skeleton rows=6/> }.into_any(),
                        Some(list) if list.is_empty() => view! {
                            <Empty icon=Icon::Bell title=t!("Nothing new")
                                text=t!("When someone mentions you, replies in one of your threads or reacts to a message of yours, it shows up here.")/>
                        }.into_any(),
                        Some(list) => view! {
                            <ul class="activity">{list.into_iter().map(|e| view! { <EntryRow entry=e/> }).collect_view()}</ul>
                        }.into_any(),
                    }}
                </div>
            </div>
        </section>
    }
}

#[component]
fn EntryRow(entry: Entry) -> impl IntoView {
    let what = match entry.kind {
        ActivityKind::Mention => t!("mentioned you in {chat}", chat = entry.chat_title),
        ActivityKind::ThreadReply => t!("replied to a thread in {chat}", chat = entry.chat_title),
        ActivityKind::Reaction => {
            t!(
                "reacted with {emoji} to your message in {chat}",
                emoji = entry.emoji.as_deref().unwrap_or("👍"),
                chat = entry.chat_title
            )
        }
    };
    let href = match entry.thread_root {
        Some(root) => Route::side(entry.chat_id, Side::Thread(root)),
        None => Route::message(entry.chat_id, entry.message_seq),
    }
    .href();
    let id = entry.message_id;
    let seen = move |_| {
        spawn_local(async move {
            let _ = api::post::<()>("/activity", &serde_json::json!({ "thread_root": id })).await;
        });
    };
    view! {
        <li>
            <a href=href class:unread=entry.unread on:click=seen>
                <Avatar face=Face::from(&entry.actor)/>
                <span>
                    <span><b>{entry.actor.name.clone()}</b> " " {what}</span>
                    <q>{in_words(&entry.text).to_owned()}</q>
                </span>
                <time title=time::full(entry.created_at)>{time::short(entry.created_at)}</time>
            </a>
        </li>
    }
}
