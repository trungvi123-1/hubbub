//! Draws formatted messages. Every part is a real element; no HTML strings are put together.

use hubbub_protocol::{
    ChatId,
    richtext::{self, Block, Inline},
};
use leptos::{prelude::*, task::spawn_local};

use super::{Glyph, Icon};
use crate::{
    dom,
    route::Route,
    state::{App, use_app},
};

/// `chat` is where message numbers like `#12` lead.
#[component]
pub fn Rich(#[prop(into)] text: String, #[prop(optional_no_strip)] chat: Option<ChatId>) -> impl IntoView {
    let app = use_app();
    let origin = dom::origin();
    view! { <div class="rich">{draw_blocks(app, chat, &origin, richtext::parse(&text))}</div> }
}

fn draw_blocks(app: App, chat: Option<ChatId>, origin: &str, blocks: Vec<Block>) -> Vec<AnyView> {
    blocks.into_iter().map(|block| draw_block(app, chat, origin, block)).collect()
}

fn draw_block(app: App, chat: Option<ChatId>, origin: &str, block: Block) -> AnyView {
    match block {
        Block::Paragraph(inline) => view! { <p>{draw_line(app, chat, origin, inline)}</p> }.into_any(),
        Block::Quote(blocks) => {
            view! { <blockquote>{draw_blocks(app, chat, origin, blocks)}</blockquote> }.into_any()
        }
        Block::Code { lang, text } => view! { <CodeBlock lang text/> }.into_any(),
        Block::List { ordered: true, start, items } => view! {
            <ol start=start>
                {items.into_iter().map(|i| view! { <li>{draw_line(app, chat, origin, i)}</li> }).collect_view()}
            </ol>
        }
        .into_any(),
        Block::List { items, .. } => view! {
            <ul>
                {items.into_iter().map(|i| view! { <li>{draw_line(app, chat, origin, i)}</li> }).collect_view()}
            </ul>
        }
        .into_any(),
    }
}

fn draw_line(app: App, chat: Option<ChatId>, origin: &str, line: Vec<Inline>) -> Vec<AnyView> {
    line.into_iter().map(|inline| draw_inline(app, chat, origin, inline)).collect()
}

fn draw_inline(app: App, chat: Option<ChatId>, origin: &str, inline: Inline) -> AnyView {
    let inner = |inline| draw_line(app, chat, origin, inline);
    match inline {
        Inline::Text(text) => text.into_any(),
        Inline::Bold(line) => view! { <strong>{inner(line)}</strong> }.into_any(),
        Inline::Italic(line) => view! { <em>{inner(line)}</em> }.into_any(),
        Inline::Strike(line) => view! { <s>{inner(line)}</s> }.into_any(),
        Inline::Code(text) => view! { <code>{text}</code> }.into_any(),
        Inline::Break => view! { <br/> }.into_any(),
        Inline::Link { url, label } => match url.strip_prefix(origin).filter(|path| path.starts_with('/')) {
            // Links into the app itself open right here.
            Some(path) => view! { <a href=path.to_owned()>{inner(label)}</a> }.into_any(),
            None => view! {
                <a href=url target="_blank" rel="noopener noreferrer nofollow">{inner(label)}</a>
            }
            .into_any(),
        },
        Inline::Mention(name) => {
            let mine =
                app.me.with_untracked(|m| m.as_ref().is_some_and(|m| m.user.username.eq_ignore_ascii_case(&name)));
            let target = name.clone();
            view! {
                <button type="button" class="mention" class:mine=mine
                    on:click=move |_| super::person::open_by_name(app, target.clone())>
                    "@" {name}
                </button>
            }
            .into_any()
        }
        Inline::MessageRef(seq) => match chat {
            Some(chat) => {
                view! { <a class="ref" href=Route::message(chat, seq).href() title=t!("Go to this message")>"#" {seq}</a> }
                    .into_any()
            }
            None => format!("#{seq}").into_any(),
        },
    }
}

#[component]
pub fn CodeBlock(#[prop(into)] lang: String, #[prop(into)] text: String) -> impl IntoView {
    let copied = RwSignal::new(false);
    let source = text.clone();
    let copy = move |_| {
        let source = source.clone();
        spawn_local(async move {
            if dom::copy(&source).await {
                copied.set(true);
                dom::later(2_500, move || copied.set(false));
            }
        });
    };
    view! {
        <figure class="code">
            <figcaption>
                <span>{if lang.is_empty() { t!("code").to_owned() } else { lang }}</span>
                <button type="button" on:click=copy>
                    <Glyph icon=Icon::Copy/>
                    {move || if copied.get() { t!("Copied") } else { t!("Copy") }}
                </button>
            </figcaption>
            <pre><code>{text}</code></pre>
        </figure>
    }
}

/// Messages that are just a few emoji are shown large.
pub fn is_only_emoji(text: &str) -> bool {
    let text = text.trim();
    let mut count = 0;
    for c in text.chars() {
        match c as u32 {
            0x20 | 0x200d | 0xfe0f | 0x20e3 | 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f => {}
            0x2190..=0x21ff
            | 0x2300..=0x27bf
            | 0x2900..=0x297f
            | 0x2b00..=0x2bff
            | 0x3030
            | 0x303d
            | 0x1f000..=0x1faff => count += 1,
            _ => return false,
        }
    }
    // The family 👨‍👩‍👧 is three pictures joined together but a single emoji.
    (1..=6).contains(&count) && text.chars().count() <= 14
}

#[cfg(test)]
mod tests {
    use super::is_only_emoji;

    #[test]
    fn spots_messages_made_of_emoji() {
        for yes in ["👍", "❤️", "😂😂😂", "👨‍👩‍👧", "🇻🇳", "👋🏽"] {
            assert!(is_only_emoji(yes), "{yes}");
        }
        for no in ["", "ok 👍", "123", "é", "😂😂😂😂😂😂😂"] {
            assert!(!is_only_emoji(no), "{no}");
        }
    }
}
