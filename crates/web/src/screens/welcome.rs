//! What the middle shows before a chat is open.

use leptos::prelude::*;

use crate::{
    route::{Route, Tab},
    state::{Overlay, use_app},
    ui::{Glyph, Icon, Wordmark},
};

#[component]
pub fn Welcome() -> impl IntoView {
    let app = use_app();
    let tips = [
        (Icon::Ask, t!("Your own AI"), t!("Write /ai in any chat, or ask on the side where only you can see it.")),
        (
            Icon::Space,
            t!("Spaces"),
            t!("A big group with a channel for every topic. Press the plus at the left edge."),
        ),
        (
            Icon::Bot,
            t!("Bots"),
            t!("They answer in your groups by themselves. Making one takes a minute and no code."),
        ),
        (Icon::Plugin, t!("Plugins"), t!("Polls, games, a bill to split. Missing something? Write it yourself.")),
    ];
    view! {
        <section class="welcome">
            <Wordmark/>
            <h1>{t!("Who do you want to talk to first?")}</h1>
            <div class="actions">
                <button type="button" class="btn primary" on:click=move |_| app.overlay.set(Some(Overlay::NewChat { space: false }))>
                    {t!("Start a chat")}
                </button>
                <Show when=move || !app.has_ai()>
                    <a class="btn" href=Route::Settings(Some(Tab::Ai)).href()>{t!("Connect your AI")}</a>
                </Show>
                <a class="btn" href=Route::Plugins.href()>{t!("Browse plugins")}</a>
            </div>
            <dl class="tips">
                {tips
                    .into_iter()
                    .map(|(icon, name, what)| view! { <div><dt><Glyph icon/>{name}</dt><dd>{what}</dd></div> })
                    .collect_view()}
            </dl>
        </section>
    }
}
