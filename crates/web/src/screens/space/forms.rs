//! Making a space, a channel in it, or a heading.

use hubbub_protocol::{
    ChatId, UserId, Uuid,
    chat::{Chat, ChatKind, CreateChat, FirstChannel, Section},
    limits,
};
use leptos::{prelude::*, task::spawn_local};

use crate::{
    api, dom,
    screens::new_chat::PeoplePicker,
    state::{App, Room, Shelf, use_app},
    ui::{Choice, Dialog, Glyph, Icon, Segments, Switch},
};

/// What a new space can start with.
struct Plan {
    icon: Icon,
    name: &'static str,
    about: &'static str,
    /// Whether only admins write there, its name, and the heading above it.
    channels: Vec<(bool, &'static str, &'static str)>,
}

fn plans() -> [Plan; 4] {
    let general = (false, t!("general"), "");
    [
        Plan {
            icon: Icon::Smile,
            name: t!("Friends"),
            about: t!("Chatter, photos and plans"),
            channels: vec![
                general,
                (false, t!("photos"), ""),
                (false, t!("plans"), t!("Doing things")),
                (false, t!("games"), t!("Doing things")),
            ],
        },
        Plan {
            icon: Icon::Book,
            name: t!("Class"),
            about: t!("Announcements, homework, questions"),
            channels: vec![
                (true, t!("announcements"), ""),
                general,
                (false, t!("homework"), t!("Studying")),
                (false, t!("questions"), t!("Studying")),
                (false, t!("documents"), t!("Studying")),
            ],
        },
        Plan {
            icon: Icon::Case,
            name: t!("Team"),
            about: t!("News, projects and ideas"),
            channels: vec![
                (true, t!("announcements"), ""),
                general,
                (false, t!("projects"), t!("Work")),
                (false, t!("ideas"), t!("Work")),
                (false, t!("help"), t!("Work")),
            ],
        },
        Plan {
            icon: Icon::Plus,
            name: t!("Empty"),
            about: t!("One channel, you add the rest"),
            channels: vec![general],
        },
    ]
}

/// The part of the "New chat" dialog where a space is made.
#[component]
pub fn CreateSpace() -> impl IntoView {
    let app = use_app();
    let title = RwSignal::new(String::new());
    let chosen = RwSignal::new(0usize);
    let problem = RwSignal::new(None::<String>);
    let create = move |members: Vec<UserId>| {
        if title.with_untracked(|t| t.trim().is_empty()) {
            problem.set(Some(t!("Give it a name first").into()));
            return dom::focus("space-title");
        }
        let channels = plans()[chosen.get_untracked()]
            .channels
            .iter()
            .map(|(quiet, title, section)| FirstChannel {
                kind: if *quiet { ChatKind::Channel } else { ChatKind::Group },
                title: (*title).into(),
                section: (*section).into(),
            })
            .collect();
        let request =
            CreateChat { title: title.get_untracked(), members, channels, ..CreateChat::new(ChatKind::Space) };
        spawn_local(async move {
            match api::post::<Chat>("/chats", &request).await {
                Ok(space) => {
                    app.overlay.set(None);
                    app.open(space);
                }
                Err(error) => problem.set(Some(error.message)),
            }
        });
    };
    view! {
        <div class="form">
            <p class="quiet">{t!("A big group with several channels inside, one for every topic. Whoever joins sees them all.")}</p>
            <label class="field">{t!("Name")}
                <input id="space-title" class="input" autofocus maxlength=limits::TITLE_MAX prop:value=title
                    on:input=move |e| title.set(event_target_value(&e))/>
            </label>
            <div class="choices" role="radiogroup" aria-label=t!("Start with")>
                {plans().into_iter().enumerate().map(|(i, plan)| view! {
                    <Choice icon=plan.icon name=plan.name about=plan.about
                        on=Signal::derive(move || chosen.get() == i) on_pick=move || chosen.set(i)/>
                }).collect_view()}
            </div>
            <ul class="starts" aria-label=t!("Channels it starts with")>
                {move || plans()[chosen.get()].channels.iter().map(|(quiet, title, _)| view! {
                    <li><Glyph icon=if *quiet { Icon::Channel } else { Icon::Hash }/>{*title}</li>
                }).collect_view()}
            </ul>
            <p class="field-error" role="alert">{problem}</p>
            <PeoplePicker action=t!("Create space") allow_none=true on_done=create/>
        </div>
    }
}

/// Makes a channel in a space.
#[component]
pub fn ChannelDialog(space: ChatId, section: Option<Uuid>) -> impl IntoView {
    let app = use_app();
    let title = RwSignal::new(String::new());
    let kind = RwSignal::new("group".to_owned());
    let private = RwSignal::new(false);
    let problem = RwSignal::new(None::<String>);
    let create = move |members: Vec<UserId>| {
        if title.with_untracked(|t| t.trim().is_empty()) {
            problem.set(Some(t!("Give it a name first").into()));
            return dom::focus("channel-title");
        }
        let kind = if kind.with_untracked(|k| k == "channel") { ChatKind::Channel } else { ChatKind::Group };
        let request = CreateChat {
            title: title.get_untracked(),
            members,
            space: Some(space),
            section,
            private: private.get_untracked(),
            ..CreateChat::new(kind)
        };
        spawn_local(async move {
            match api::post::<Chat>("/chats", &request).await {
                Ok(channel) => {
                    app.overlay.set(None);
                    app.open(channel);
                }
                Err(error) => problem.set(Some(error.message)),
            }
        });
    };
    let options = vec![("group", t!("Everyone writes")), ("channel", t!("Only admins write"))];
    view! {
        <Dialog title=t!("New channel") on_close=move |()| app.overlay.set(None)>
            <div class="form">
                <label class="field">{t!("Name")}
                    <input id="channel-title" class="input" autofocus maxlength=limits::TITLE_MAX prop:value=title
                        on:input=move |e| title.set(event_target_value(&e))
                        on:keydown=move |e| if e.key() == "Enter" && !private.get_untracked() {
                            e.prevent_default();
                            create(Vec::new());
                        }/>
                </label>
                <Segments label=t!("Who writes here") options chosen=kind on_pick=move |k| kind.set(k)/>
                <Switch label=t!("Private channel") hint=t!("Only the people you pick can see it")
                    on=private on_change=move |on| private.set(on)/>
                <p class="field-error" role="alert">{problem}</p>
                {move || if private.get() {
                    view! { <PeoplePicker action=t!("Create channel") allow_none=true within=Some(space) on_done=create/> }.into_any()
                } else {
                    view! {
                        <footer class="actions">
                            <button type="button" class="btn primary" on:click=move |_| create(Vec::new())>{t!("Create channel")}</button>
                        </footer>
                    }.into_any()
                }}
            </div>
        </Dialog>
    }
}

/// Names a heading in the list of a space. Without one, it makes a new one at the end.
#[component]
pub fn HeadingDialog(space: ChatId, section: Option<Section>) -> impl IntoView {
    let app = use_app();
    let title = RwSignal::new(section.as_ref().map(|s| s.title.clone()).unwrap_or_default());
    let id = section.map(|s| s.id);
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let title = title.get_untracked().trim().to_owned();
        if let (false, Some(space)) = (title.is_empty(), app.room_now(space)) {
            name_heading(app, space, id, title);
            app.overlay.set(None);
        }
    };
    let heading = if id.is_some() { t!("Rename heading") } else { t!("New heading") };
    view! {
        <Dialog title=heading kind="small" on_close=move |()| app.overlay.set(None)>
            <form class="form" on:submit=submit>
                <label class="field">{t!("Name")}
                    <input class="input" required autofocus maxlength=limits::TITLE_MAX prop:value=title
                        on:input=move |e| title.set(event_target_value(&e))/>
                    <small>{t!("Channels stand below it in the list. Drag them there, or use their menu.")}</small>
                </label>
                <footer class="actions"><button type="submit" class="btn primary">{t!("Save")}</button></footer>
            </form>
        </Dialog>
    }
}

fn name_heading(app: App, space: Room, id: Option<Uuid>, title: String) {
    let mut shelves = untrack(|| app.shelves(space));
    match shelves.iter_mut().filter_map(|s| s.section.as_mut()).find(|s| Some(s.id) == id) {
        Some(section) => section.title = title,
        None => shelves.push(Shelf { section: Some(Section { id: Uuid::new_v4(), title }), rooms: Vec::new() }),
    }
    app.arrange(space, shelves);
}
