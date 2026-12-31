//! Messages that wait for their time: picking one, and the list of those that wait.

use hubbub_protocol::{
    Millis,
    chat::{ChangeLater, ChatKind, Later, Message},
};
use leptos::{prelude::*, task::spawn_local};
use web_sys::SubmitEvent;

use crate::{
    api, dom,
    state::{App, Room, use_app},
    time,
    ui::{Dialog, Glyph, Icon, IconButton, Rich},
};

#[component]
pub fn PickTime(
    /// It is a reminder for myself.
    own: bool,
    #[prop(into)] on_pick: Callback<Millis>,
    #[prop(into)] on_close: Callback<()>,
) -> impl IntoView {
    let app = use_app();
    let value = RwSignal::new(time::to_field(dom::now() + 3_600_000));
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        let Some(at) = time::from_field(&value.get_untracked()).filter(|at| *at > dom::now()) else {
            return app.say(t!("Pick a time that is still to come"));
        };
        on_close.run(());
        on_pick.run(at);
    };
    view! {
        <Dialog title=if own { t!("Remind me") } else { t!("Send later") } kind="small" on_close>
            <form class="form" on:submit=submit>
                <TimeField value/>
                <footer class="actions">
                    <button type="submit" class="btn primary">{t!("Schedule")}</button>
                </footer>
            </form>
        </Dialog>
    }
}

#[component]
fn TimeField(value: RwSignal<String>) -> impl IntoView {
    let min = time::to_field(dom::now());
    view! {
        <label class="field">
            <span>{t!("When")}</span>
            <input type="datetime-local" class="input" required min=min prop:value=value on:input=move |e| value.set(event_target_value(&e))/>
        </label>
    }
}

/// One line above the composer that says what waits here.
#[component]
pub fn WaitingLine(room: Room, open: RwSignal<bool>) -> impl IntoView {
    let own = room.chat.with_untracked(|c| c.kind == ChatKind::Saved);
    let summary = Memo::new(move |_| {
        room.later.with(|all| {
            let next = all.iter().find(|l| !l.failed).map(|l| l.at);
            (all.len() as i64, next, all.iter().filter(|l| l.failed).count() as i64)
        })
    });
    let count = move || summary.get().0;
    view! {
        <Show when=move || (count() > 0)>
            <button type="button" class="waiting-line" class:bad=move || (summary.get().2 > 0) on:click=move |_| open.set(true)>
                <Glyph icon=Icon::Clock/>
                <b>{move || {
                    let n = count();
                    if own {
                        tn!(n, "1 reminder", "{n} reminders")
                    } else {
                        tn!(n, "1 scheduled message", "{n} scheduled messages")
                    }
                }}</b>
                <small>{move || match summary.get() {
                    (_, _, bad) if bad > 0 => tn!(bad, "1 could not be sent", "{n} could not be sent"),
                    (_, Some(at), _) => time::ahead(at),
                    _ => String::new(),
                }}</small>
            </button>
        </Show>
    }
}

#[component]
pub fn WaitingList(room: Room, open: RwSignal<bool>) -> impl IntoView {
    let own = room.chat.with_untracked(|c| c.kind == ChatKind::Saved);
    let some = Memo::new(move |_| room.later.with(|all| !all.is_empty()));
    view! {
        <Dialog title=if own { t!("Reminders") } else { t!("Scheduled messages") } on_close=move |()| open.set(false)>
            <Show when=move || some.get() fallback=|| view! { <p class="quiet">{t!("Nothing is waiting any more.")}</p> }>
                <ul class="later-list">
                    <For each=move || room.later.get() key=|l| (l.id, l.at, l.failed, l.body.clone()) let:later>
                        <Waiting room later/>
                    </For>
                </ul>
            </Show>
        </Dialog>
    }
}

#[component]
fn Waiting(room: Room, later: Later) -> impl IntoView {
    let app = use_app();
    let editing = RwSignal::new(false);
    let (id, at, failed, in_thread) = (later.id, later.at, later.failed, later.in_thread);
    let files: Vec<String> = later.files.iter().map(|f| f.name.clone()).collect();
    let body = StoredValue::new(later.body);
    let send_now = move |_| {
        spawn_local(async move {
            settle(app, room, api::post::<Message>(&format!("/later/{id}/send"), &()).await.map(|_| ()));
        });
    };
    let remove = move |_| {
        // Gone at once; if that did not work, it comes back with the next list.
        room.later.update(|all| all.retain(|l| l.id != id));
        spawn_local(async move { settle(app, room, api::act("DELETE", &format!("/later/{id}")).await) });
    };
    view! {
        <li class:bad=failed>
            <Show when=move || !editing.get() fallback=move || view! { <Change room id at body editing/> }>
                <header>
                    <time>{time::ahead(at)}</time>
                    {in_thread.then(|| view! { <small>{t!("in a thread")}</small> })}
                    <IconButton icon=Icon::Send label=t!("Send now") on_click=send_now/>
                    <IconButton icon=Icon::Edit label=t!("Edit") on_click=move |_| editing.set(true)/>
                    <IconButton icon=Icon::Trash label=t!("Delete") on_click=remove/>
                </header>
                {failed.then(|| view! {
                    <p class="problem">{t!("This could not be sent. Maybe you may not write here any more.")}</p>
                })}
                {body.with_value(|b| (!b.is_empty()).then(|| view! {
                    <div class="waiting-text"><Rich text=b.clone() chat=None/></div>
                }))}
                {(!files.is_empty()).then(|| view! {
                    <p class="quiet"><Glyph icon=Icon::File/>{files.join(", ")}</p>
                })}
            </Show>
        </li>
    }
}

/// Another text, or another time.
#[component]
fn Change(
    room: Room,
    id: hubbub_protocol::Uuid,
    at: Millis,
    body: StoredValue<String>,
    editing: RwSignal<bool>,
) -> impl IntoView {
    let app = use_app();
    let text = RwSignal::new(body.get_value());
    let value = RwSignal::new(time::to_field(at.max(dom::now())));
    let submit = move |event: SubmitEvent| {
        event.prevent_default();
        let change =
            ChangeLater { body: Some(text.get_untracked()), at: time::from_field(&value.get_untracked()) };
        spawn_local(async move {
            let done = api::patch::<Later>(&format!("/later/{id}"), &change).await;
            if done.is_ok() {
                editing.try_set(false);
            }
            settle(app, room, done.map(|_| ()));
        });
    };
    view! {
        <form class="form" on:submit=submit>
            <label class="field">
                <span>{t!("Message")}</span>
                <textarea class="input" rows="3" prop:value=text on:input=move |e| text.set(event_target_value(&e))></textarea>
            </label>
            <TimeField value/>
            <footer class="actions">
                <button type="button" class="btn" on:click=move |_| editing.set(false)>{t!("Cancel")}</button>
                <button type="submit" class="btn primary">{t!("Save")}</button>
            </footer>
        </form>
    }
}

fn settle(app: App, room: Room, done: api::Reply<()>) {
    if let Err(error) = done {
        app.complain(&error);
    }
    room.load_later();
}
