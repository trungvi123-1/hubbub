//! A person's card.

use hubbub_protocol::{UserId, user::User};
use leptos::{prelude::*, task::spawn_local};

use super::{Avatar, Dialog, Face, Size};
use crate::{
    api,
    screens::bots::BotCardView,
    state::{App, Overlay, use_app},
    time,
};

/// Opens the card from a mention in a message.
pub fn open_by_name(app: App, username: String) {
    spawn_local(async move {
        match api::get::<Vec<User>>(&format!("/users?q={}", api::encode(&username))).await {
            Ok(users) => match users.iter().find(|u| u.username.eq_ignore_ascii_case(&username)) {
                Some(user) => app.overlay.set(Some(Overlay::Person(user.id))),
                None => app.say(t!("There is nobody called @{username}", username)),
            },
            Err(error) => app.complain(&error),
        }
    });
}

#[component]
pub fn PersonCard(id: UserId) -> impl IntoView {
    let app = use_app();
    let user = RwSignal::new(None::<User>);
    spawn_local(async move {
        match api::get(&format!("/users/{id}")).await {
            Ok(found) => user.set(Some(found)),
            Err(error) => {
                app.overlay.set(None);
                app.complain(&error);
            }
        }
    });
    let body = move || {
        user.get().map(|user| {
            if user.bot {
                return view! { <BotCardView id/> }.into_any();
            }
            let (online, seen) = app.presence_of(&user);
            view! {
                <div class="card-person">
                    <Avatar face=Face::from(&user) size=Size::Large/>
                    <h3>{user.display_name.clone()}</h3>
                    <p class="quiet">"@" {user.username.clone()}</p>
                    <p class="quiet">{time::last_seen(online, seen)}</p>
                    {(!user.bio.is_empty()).then(|| view! { <p>{user.bio.clone()}</p> })}
                    <Show when=move || !app.is_me(id)>
                        <button type="button" class="btn primary" on:click=move |_| app.open_direct(id)>
                            {t!("Send a message")}
                        </button>
                    </Show>
                </div>
            }
            .into_any()
        })
    };
    view! { <Dialog title=t!("Profile") kind="small" on_close=move |()| app.overlay.set(None)>{body}</Dialog> }
}
