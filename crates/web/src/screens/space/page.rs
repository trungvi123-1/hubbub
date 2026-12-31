//! What a space is about, who is in it, and its settings.

use hubbub_protocol::ChatId;
use leptos::prelude::*;

use crate::{
    route::Route,
    screens::info::Info,
    state::use_app,
    ui::{Buzz, Empty, Glyph, Icon},
};

#[component]
pub fn SpacePage(id: ChatId) -> impl IntoView {
    let app = use_app();
    let space = Memo::new(move |_| app.room(id));
    move || match (space.get(), app.rooms_loaded.get()) {
        (Some(room), _) => view! {
            <section class="page">
                <header class="bar">
                    <a class="icon-btn back" href=Route::Space(id).href() aria-label=t!("Back to the channels")>
                        <Glyph icon=Icon::Back/>
                    </a>
                    <h1>{t!("People and details")}</h1>
                </header>
                <Info room/>
            </section>
        }
        .into_any(),
        (None, false) => view! { <div class="boot"><Buzz/></div> }.into_any(),
        (None, true) => view! {
            <Empty icon=Icon::Lock title=t!("This space cannot be opened")
                text=t!("It may have been deleted, or you are no longer in it.")>
                <a class="btn" href="/">{t!("Back to your chats")}</a>
            </Empty>
        }
        .into_any(),
    }
}
