//! The page behind an invite link.

use hubbub_protocol::chat::{Chat, ChatCard, ChatKind};
use leptos::{prelude::*, task::spawn_local};

use crate::{
    api,
    route::Route,
    state::use_app,
    ui::{Avatar, Buzz, Empty, Face, Icon, Size},
};

#[component]
pub fn Invite(code: String) -> impl IntoView {
    let app = use_app();
    let found = RwSignal::new(None::<Result<ChatCard, String>>);
    let path = StoredValue::new(format!("/invites/{}", api::encode(&code)));
    spawn_local(async move {
        found.set(Some(api::get(&path.get_value()).await.map_err(|e| e.message)));
    });
    let join = move |_| {
        spawn_local(async move {
            match api::post::<Chat>(&path.get_value(), &()).await {
                Ok(chat) => app.open(chat),
                Err(error) => app.complain(&error),
            }
        });
    };
    move || match found.get() {
        None => view! { <div class="boot"><Buzz/></div> }.into_any(),
        Some(Err(message)) => view! {
            <Empty icon=Icon::Link title=t!("This invite does not work") text=message>
                <a class="btn" href="/">{t!("Go home")}</a>
            </Empty>
        }
        .into_any(),
        Some(Ok(card)) => {
            let channel = card.kind == ChatKind::Channel;
            let count = i64::from(card.member_count);
            let size = if channel {
                tn!(count, "A channel with 1 member", "A channel with {n} members")
            } else {
                tn!(count, "A group with 1 member", "A group with {n} members")
            };
            let (id, joined) = (card.id, card.joined);
            view! {
                <section class="invite">
                    <Avatar face=Face::Place { id, name: card.title.clone(), photo: card.avatar } size=Size::Large/>
                    <h1>{card.title.clone()}</h1>
                    {(!card.about.is_empty()).then(|| view! { <p>{card.about.clone()}</p> })}
                    <p class="quiet">{size}</p>
                    {if joined {
                        view! { <a class="btn primary" href=Route::chat(id).href()>{t!("You are already in. Open it")}</a> }.into_any()
                    } else {
                        view! {
                            <button type="button" class="btn primary" on:click=join>{if channel { t!("Join the channel") } else { t!("Join the group") }}</button>
                        }.into_any()
                    }}
                </section>
            }
            .into_any()
        }
    }
}
