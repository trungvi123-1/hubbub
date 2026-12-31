//! Draws a plugin's card. The plugin says what is in it, the app decides how it looks.

use std::collections::HashMap;

use hubbub_protocol::card::{Block, Card, Tone};
use leptos::prelude::*;

use crate::ui::{Glyph, Icon, Rich};

/// The element that was pressed, with its content if it is a text field.
pub type Press = (String, Option<String>);

#[component]
pub fn CardView(
    #[prop(into)] card: Signal<Card>,
    #[prop(into)] on_press: Callback<Press>,
    /// The element that waits for a result.
    #[prop(into)]
    busy: Signal<Option<String>>,
    /// Only to look at, nothing can be pressed.
    #[prop(optional, into)]
    frozen: Signal<bool>,
) -> impl IntoView {
    let count = Memo::new(move |_| card.with(|c| c.blocks.len()));
    let title = Memo::new(move |_| card.with(|c| c.title.clone()));
    let typed = StoredValue::new(HashMap::<String, RwSignal<String>>::new());
    let bench = Bench { on_press, busy, frozen, typed };
    view! {
        <div class="card">
            {move || title.get().map(|t| view! { <h3>{t}</h3> })}
            {move || {
                (0..count.get())
                    .map(|i| {
                        // Every block watches only itself, so someone else's press does not wipe out what you are typing.
                        let block = Memo::new(move |_| card.with(|c| c.blocks.get(i).cloned()));
                        move || block.get().map(|b| draw(b, bench))
                    })
                    .collect_view()
            }}
        </div>
    }
}

#[derive(Clone, Copy)]
struct Bench {
    on_press: Callback<Press>,
    busy: Signal<Option<String>>,
    frozen: Signal<bool>,
    typed: StoredValue<HashMap<String, RwSignal<String>>>,
}

impl Bench {
    fn press(self, id: &str) {
        if self.busy.with_untracked(Option::is_none) {
            self.on_press.run((id.to_owned(), None));
        }
    }

    fn is_busy(self, id: &str) -> bool {
        self.busy.with(|b| b.as_deref() == Some(id))
    }
}

fn tone(tone: Tone) -> &'static str {
    match tone {
        Tone::Normal => "",
        Tone::Muted => "tone-muted",
        Tone::Accent => "tone-accent",
        Tone::Good => "tone-good",
        Tone::Warn => "tone-warn",
        Tone::Bad => "tone-bad",
    }
}

fn draw(block: Block, bench: Bench) -> AnyView {
    match block {
        Block::Text { text, tone: t } => {
            view! { <div class=format!("card-text {}", tone(t))><Rich text/></div> }.into_any()
        }
        // A widget of its own, see `SentWidget`.
        Block::Page { .. } => ().into_any(),
        Block::Divider => view! { <hr/> }.into_any(),
        Block::Facts { rows } => view! {
            <dl class="facts">
                {rows.into_iter().map(|r| view! { <div><dt>{r.label}</dt><dd>{r.value}</dd></div> }).collect_view()}
            </dl>
        }
        .into_any(),
        Block::Buttons { items } => view! {
            <div class="card-buttons">
                {items
                    .into_iter()
                    .map(|b| {
                        let (id, waiting) = (b.id.clone(), b.id);
                        let class = format!("btn {}", tone(b.tone));
                        view! {
                            <button type="button" class=class disabled=move || b.disabled || bench.frozen.get()
                                aria-busy=move || bench.is_busy(&waiting).to_string()
                                on:click=move |_| bench.press(&id)>{b.label}</button>
                        }
                    })
                    .collect_view()}
            </div>
        }
        .into_any(),
        Block::Meter { id, label, value, max, detail, active } => {
            let part = if max > 0.0 { (value / max).clamp(0.0, 1.0) } else { 0.0 };
            let inside = view! {
                <span class="meter-bar" style=format!("--part:{part}") aria-hidden="true"></span>
                <span class="meter-label">{label} {active.then(|| view! { <Glyph icon=Icon::Check/> })}</span>
                <span class="meter-detail">{detail}</span>
            };
            match id {
                Some(id) => {
                    let waiting = id.clone();
                    view! {
                        <button type="button" class="meter" class:active=active aria-pressed=active.to_string()
                            disabled=bench.frozen aria-busy=move || bench.is_busy(&waiting).to_string()
                            on:click=move |_| bench.press(&id)>{inside}</button>
                    }
                    .into_any()
                }
                None => view! { <div class="meter" class:active=active>{inside}</div> }.into_any(),
            }
        }
        Block::Grid { columns, cells } => view! {
            <div class="grid" class:dense=columns.gt(&9) style=format!("--columns:{columns}")>
                {cells
                    .into_iter()
                    .map(|cell| {
                        let mark = if cell.label.chars().count() == 1 { "mark" } else { "" };
                        let class = format!("cell {mark} {}", tone(cell.tone));
                        if cell.id.is_empty() {
                            return view! { <span class=class>{cell.label}</span> }.into_any();
                        }
                        let name = if cell.label.is_empty() { t!("Cell {id}", id = cell.id) } else { cell.label.clone() };
                        view! {
                            <button type="button" class=class aria-label=name disabled=bench.frozen
                                on:click=move |_| bench.press(&cell.id)>{cell.label}</button>
                        }
                        .into_any()
                    })
                    .collect_view()}
            </div>
        }
        .into_any(),
        Block::Checklist { items } => view! {
            <ul class="checklist">
                {items
                    .into_iter()
                    .map(|item| view! {
                        <li>
                            <label>
                                <input type="checkbox" prop:checked=item.done disabled=bench.frozen
                                    on:change=move |_| bench.press(&item.id)/>
                                <span class:done=item.done>{item.label}</span>
                            </label>
                        </li>
                    })
                    .collect_view()}
            </ul>
        }
        .into_any(),
        Block::Input { id, placeholder, button } => {
            let text = bench.typed.with_value(|t| t.get(&id).copied()).unwrap_or_else(|| {
                let text = RwSignal::new(String::new());
                bench.typed.update_value(|t| {
                    t.insert(id.clone(), text);
                });
                text
            });
            let name = if placeholder.is_empty() { t!("Text").to_owned() } else { placeholder.clone() };
            let submit = move |event: web_sys::SubmitEvent| {
                event.prevent_default();
                let value = text.get_untracked().trim().to_owned();
                if !value.is_empty() && bench.busy.with_untracked(Option::is_none) {
                    bench.on_press.run((id.clone(), Some(value)));
                    text.set(String::new());
                }
            };
            view! {
                <form class="card-input" on:submit=submit>
                    <input class="input" aria-label=name placeholder=placeholder disabled=bench.frozen
                        prop:value=text on:input=move |e| text.set(event_target_value(&e))/>
                    <button type="submit" class="btn" disabled=bench.frozen>
                        {if button.is_empty() { t!("Send").to_owned() } else { button }}
                    </button>
                </form>
            }
            .into_any()
        }
    }
}
