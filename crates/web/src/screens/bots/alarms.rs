//! What a bot says by itself, at the same time on some days of the week.

use hubbub_protocol::{
    ChatId, UserId, Uuid,
    bot::{Alarm, Bot, SetAlarm},
    limits,
};
use leptos::{prelude::*, task::spawn_local};

use super::desk::refresh;
use crate::{
    api, dom,
    state::use_app,
    time,
    ui::{Dialog, Glyph, Icon, IconButton},
};

const EVERY_DAY: i16 = 0b111_1111;
const WEEKDAYS: i16 = 0b001_1111;

#[component]
pub fn Alarms(bot: Signal<Bot>, set: RwSignal<Option<Bot>>) -> impl IntoView {
    let app = use_app();
    let id = bot.with_untracked(|b| b.user.id);
    // The one that is being changed, or none for a new one.
    let editing = RwSignal::new(None::<Option<Alarm>>);
    let list = Memo::new(move |_| bot.with(|b| b.alarms.clone()));
    let somewhere = Memo::new(move |_| bot.with(|b| !b.chats.is_empty()));
    let title_of = move |chat: ChatId| {
        bot.with(|b| b.chats.iter().find(|c| c.id == chat).map(|c| c.title.clone())).unwrap_or_default()
    };
    let remove = move |alarm: Uuid| {
        set.update(|b| {
            if let Some(b) = b {
                b.alarms.retain(|a| a.id != alarm);
            }
        });
        spawn_local(async move {
            if let Err(error) = api::act("DELETE", &format!("/bots/{id}/alarms/{alarm}")).await {
                app.complain(&error);
                refresh(app, id, set);
            }
        });
    };
    view! {
        <h2>{t!("At fixed times")}</h2>
        <Show when=move || list.with(|l| !l.is_empty())>
            <ul class="alarms">
                <For each=move || list.get() key=|a| (a.id, a.next_at, a.body.clone(), a.days) let:alarm>
                    {
                        let (this, key) = (alarm.clone(), alarm.id);
                        view! {
                            <li>
                                <time>{time::at_minute(alarm.minute)}</time>
                                <p>
                                    <b>{alarm.body.clone()}</b>
                                    <small>{move || t!("{days} in “{chat}”", days = time::days(alarm.days), chat = title_of(alarm.chat_id))}</small>
                                </p>
                                <IconButton icon=Icon::Edit label=t!("Edit") on_click=move |_| editing.set(Some(Some(this.clone())))/>
                                <IconButton icon=Icon::Trash label=t!("Delete") on_click=move |_| remove(key)/>
                            </li>
                        }
                    }
                </For>
            </ul>
        </Show>
        <Show when=move || somewhere.get()
            fallback=|| view! { <p class="quiet">{t!("Add the bot to a chat first. Then you can pick when it should write there.")}</p> }>
            <div class="actions">
                <button type="button" class="btn" on:click=move |_| editing.set(Some(None))
                    disabled=move || list.with(|l| l.len() >= limits::BOT_ALARMS_MAX)>
                    <Glyph icon=Icon::Clock/>{t!("Add a time")}
                </button>
            </div>
        </Show>
        {move || editing.get().map(|alarm| view! {
            <Edit id bot set alarm on_close=move |()| editing.set(None)/>
        })}
    }
}

#[component]
fn Edit(
    id: UserId,
    bot: Signal<Bot>,
    set: RwSignal<Option<Bot>>,
    alarm: Option<Alarm>,
    #[prop(into)] on_close: Callback<()>,
) -> impl IntoView {
    let places = bot.with_untracked(|b| b.chats.clone());
    let which = alarm.as_ref().map(|a| a.id);
    let chat = RwSignal::new(alarm.as_ref().map(|a| a.chat_id).or_else(|| places.first().map(|p| p.id)));
    let at = RwSignal::new(alarm.as_ref().map_or_else(|| "07:00".to_owned(), |a| time::to_time_field(a.minute)));
    let days = RwSignal::new(alarm.as_ref().map_or(EVERY_DAY, |a| a.days));
    let body = RwSignal::new(alarm.map(|a| a.body).unwrap_or_default());
    let problem = RwSignal::new(None::<String>);
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let (Some(chat_id), Some(minute)) = (chat.get_untracked(), time::from_time_field(&at.get_untracked()))
        else {
            return;
        };
        let (body, days) = (body.get_untracked(), days.get_untracked());
        let alarm = SetAlarm { chat_id, body, minute, days, zone: dom::time_zone() };
        spawn_local(async move {
            let done = match which {
                Some(alarm_id) => api::put::<Bot>(&format!("/bots/{id}/alarms/{alarm_id}"), &alarm).await,
                None => api::post::<Bot>(&format!("/bots/{id}/alarms"), &alarm).await,
            };
            match done {
                Ok(bot) => {
                    set.set(Some(bot));
                    // They may have closed it themselves meanwhile.
                    on_close.try_run(());
                }
                Err(error) => problem.set(Some(error.message)),
            }
        });
    };
    let quick = move |label: &'static str, bits: i16| {
        view! {
            <button type="button" class="btn small" aria-pressed=move || (days.get() == bits).to_string()
                on:click=move |_| days.set(bits)>{label}</button>
        }
    };
    let title = if which.is_some() { t!("Change the time") } else { t!("Add a time") };
    view! {
        <Dialog title on_close>
            <form class="form" on:submit=submit>
                <label class="field">{t!("The bot writes")}
                    <textarea class="input" rows="3" required autofocus maxlength=limits::BOT_TEXT_MAX
                        placeholder=t!("Good morning! Class starts at 7:30.") prop:value=body
                        on:input=move |e| body.set(event_target_value(&e))></textarea>
                </label>
                <label class="field">{t!("In")}
                    <span class="select">
                        <select on:change=move |e| chat.set(event_target_value(&e).parse().ok())>
                            {places.into_iter().map(|p| view! {
                                <option value=p.id.to_string() selected=chat.get_untracked() == Some(p.id)>{p.title}</option>
                            }).collect_view()}
                        </select>
                        <Glyph icon=Icon::Down/>
                    </span>
                </label>
                <label class="field narrow">{t!("At")}
                    <input type="time" class="input" required prop:value=at on:input=move |e| at.set(event_target_value(&e))/>
                </label>
                <fieldset class="field">
                    <legend>{t!("On these days")}</legend>
                    <div class="days">
                        {time::weekdays().into_iter().enumerate().map(|(day, (short, long))| {
                            let bit = 1i16 << day;
                            view! {
                                <button type="button" aria-label=long aria-pressed=move || (days.get() & bit != 0).to_string()
                                    on:click=move |_| days.update(|d| *d ^= bit)>{short}</button>
                            }
                        }).collect_view()}
                    </div>
                    <div class="actions">{quick(t!("Every day"), EVERY_DAY)} {quick(t!("Monday to Friday"), WEEKDAYS)}</div>
                </fieldset>
                <p class="field-error" role="alert">{problem}</p>
                <footer class="actions"><button type="submit" class="btn primary">{t!("Save")}</button></footer>
            </form>
        </Dialog>
    }
}
