//! Filling in a kit: the tiles to pick one from, and its blanks. The widget dialog and the plugin studio use them.

use leptos::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{FocusEvent, HtmlInputElement, HtmlTextAreaElement};

use super::composer::EmojiPicker;
use crate::{
    dom,
    kits::{Field, Filled, Kind, Kit, command_for, tidy_command},
    ui::{Popover, Segments, Spot, Switch},
};

#[component]
pub fn KitTiles(kits: Vec<&'static Kit>, #[prop(into)] on_pick: Callback<&'static Kit>) -> impl IntoView {
    view! {
        <ul class="kits">
            {kits.into_iter().map(|kit| {
                let intro = kit.intro();
                view! {
                    <li><button type="button" class="kit" on:click=move |_| on_pick.run(kit)>
                        <i class="plugin-icon">{intro.icon}</i>
                        <span><b>{intro.name}</b><small>{intro.about}</small></span>
                    </button></li>
                }
            }).collect_view()}
        </ul>
    }
}

/// The blanks of the kit in `filled`. Belongs to that one kit: draw it anew for another.
#[component]
pub fn Blanks(
    filled: RwSignal<Filled>,
    /// The command follows the title until someone changes it by hand.
    #[prop(optional)]
    follow: Option<RwSignal<bool>>,
) -> impl IntoView {
    let (kit, titled) = filled.with_untracked(|f| (f.kit, !f.get("title").is_empty()));
    // Under a message the title hardly matters.
    let start = usize::from(!titled);
    (kit.fields)()
        .into_iter()
        .enumerate()
        .map(|(i, field)| {
            let (key, title) = (field.key, matches!(field.kind, Kind::Title));
            let write = move |text: String| {
                filled.update(|f| {
                    if title && follow.is_some_and(|follow| follow.get_untracked()) {
                        f.command = command_for(&text).unwrap_or_else(|| f.command.clone());
                    }
                    f.values.insert(key, text);
                });
            };
            view! { <Blank filled field first=i == start write/> }
        })
        .collect_view()
}

/// Selects the example when someone goes to a field, so that typing replaces it.
fn select_example(event: &FocusEvent, field: &Field) {
    let Some(target) = event.target() else { return };
    if let Some(input) = target.dyn_ref::<HtmlInputElement>() {
        if field.stands_in(&input.value()) {
            input.select();
        }
    } else if let Some(input) = target.dyn_ref::<HtmlTextAreaElement>()
        && field.stands_in(&input.value())
    {
        input.select();
    }
}

#[component]
fn Blank(
    filled: RwSignal<Filled>,
    field: Field,
    first: bool,
    write: impl Fn(String) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let Field { key, kind, label, hint, .. } = field;
    let title = matches!(kind, Kind::Title);
    let value = Memo::new(move |_| filled.with(|f| f.get(key).to_owned()));
    let field = StoredValue::new(field);
    let problem = Memo::new(move |_| filled.with(|f| field.with_value(|field| f.problem(field))));
    let id = format!("blank-{key}");
    let for_id = id.clone();
    let note = format!("{id}-note");
    let notes = note.clone();
    // On a card the title is up to you, and so are a few other blanks.
    let free = move || filled.with(|f| f.widget && title) || matches!(kind, Kind::Line { optional: true, .. });
    let below = move || match problem.get() {
        Some(problem) => {
            view! { <small id=note.clone() class="tone-bad" role="alert">{problem}</small> }.into_any()
        }
        None => {
            view! { <small id=note.clone()>{if free() { t!("Can stay empty") } else { hint }}</small> }.into_any()
        }
    };
    let wrong = move || problem.with(Option::is_some).then_some("true");
    if first {
        // A phone would bring up its keyboard and hide half of the form.
        let id = id.clone();
        dom::later(60, move || {
            if !dom::is_touch() {
                dom::focus(&id)
            }
        });
    }
    match kind {
        Kind::Switch => view! {
            <Switch label on=Signal::derive(move || value.with(|v| v == "true")) on_change=move |on: bool| write(on.to_string())/>
        }
        .into_any(),
        Kind::Choice(options) => view! {
            <div class="field">{label}<Segments label options=options() chosen=value on_pick=write/></div>
        }
        .into_any(),
        Kind::Text { .. } | Kind::List { .. } | Kind::Pairs { .. } => {
            let rows = value.with_untracked(|v| v.lines().count()).clamp(3, 8);
            view! {
                <label class="field" for=for_id>
                    {label}
                    <textarea class="input" id=id rows=rows prop:value=value aria-invalid=wrong aria-describedby=notes
                        on:focus=move |e| field.with_value(|field| select_example(&e, field))
                        on:input=move |e| write(event_target_value(&e))></textarea>
                    {below}
                </label>
            }
            .into_any()
        }
        Kind::Title | Kind::Line { .. } | Kind::Number { .. } | Kind::Date => {
            let (kind, limits) = match kind {
                Kind::Number { min, max } => ("number", Some((min, max))),
                Kind::Date => ("date", None),
                _ => ("text", None),
            };
            view! {
                <label class="field" for=for_id>
                    {label}
                    <input class="input" id=id type=kind autocomplete="off" prop:value=value aria-invalid=wrong aria-describedby=notes
                        min=limits.map(|l| l.0) max=limits.map(|l| l.1)
                        on:focus=move |e| field.with_value(|field| select_example(&e, field))
                        on:input=move |e| write(event_target_value(&e))/>
                    {below}
                </label>
            }
            .into_any()
        }
    }
}

/// What a command goes by in the chats: its icon, and the word after the slash.
#[component]
pub fn CommandName(
    filled: RwSignal<Filled>,
    follow: RwSignal<bool>,
    /// The name of another installed plugin that has this command already.
    #[prop(into)]
    taken: Signal<Option<String>>,
) -> impl IntoView {
    let picker = RwSignal::new(None::<Spot>);
    let command = Memo::new(move |_| filled.with(|f| f.command.clone()));
    let problem = move || {
        filled.with(Filled::command_problem).or_else(|| {
            taken.get().map(|name| t!("/{command} belongs to “{name}” already", command = command.get(), name))
        })
    };
    view! {
        <div class="field">
            <label for="command">{t!("What to type in a chat to use it")}</label>
            <div class="command-name">
                <button type="button" class="btn" aria-label=t!("Change the icon") title=t!("Change the icon")
                    on:click=move |e| picker.set(Spot::of(&e))>
                    <i class="plugin-icon">{move || filled.with(|f| f.icon.clone())}</i>
                </button>
                <span class="slash">"/"</span>
                <input class="input" id="command" autocomplete="off" autocapitalize="off" spellcheck="false" maxlength="20"
                    prop:value=command aria-describedby="command-note"
                    on:input=move |e| {
                        follow.set(false);
                        let tidy = tidy_command(&event_target_value(&e));
                        filled.update(|f| f.command = tidy);
                    }/>
            </div>
            {move || match problem() {
                Some(problem) => view! { <small id="command-note" class="tone-bad" role="alert">{problem}</small> }.into_any(),
                None => view! { <small id="command-note">{t!("Short is best. It works in all your chats")}</small> }.into_any(),
            }}
            <Popover open=picker label=t!("Pick an emoji") panel=true>
                <EmojiPicker on_pick=move |icon| { picker.set(None); filled.update(|f| f.icon = icon) }/>
            </Popover>
        </div>
    }
}
