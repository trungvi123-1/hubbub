//! Details and settings of a chat.

use hubbub_protocol::{
    chat::{AddMembers, Chat, ChatKind, Invite, Member, Role, SetRole, UpdateChat, UpdateMembership},
    file::{FileInfo, FileKind, SharedFile},
    limits,
    text::fold,
    user::UserBrief,
};
use leptos::{prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use web_sys::HtmlInputElement;

use super::{
    chat_list::settle,
    message::Attachment,
    new_chat::{PeoplePicker, members},
};
use crate::{
    api, dom,
    route::Route,
    secret::can_be_secret,
    state::{App, Overlay, Room, use_app},
    time,
    ui::{
        Avatar, Confirm, Dialog, Face, Glyph, Icon, IconButton, MenuItem, Popover, RoomAvatar, Size, Spot, Switch,
    },
    upload,
};

#[component]
pub fn Info(room: Room) -> impl IntoView {
    let app = use_app();
    let editing = RwSignal::new(false);
    let kind = room.chat.with_untracked(|c| c.kind);
    let community = kind.is_community();
    let manager = Memo::new(move |_| room.chat.with(|c| c.kind.is_community() && c.role.can_manage()));
    let peer = Memo::new(move |_| room.chat.with(|c| c.peer.clone()));

    view! {
        <div class="scroller plain">
            <section class="info-top">
                <RoomAvatar room size=Size::Large/>
                <h3>{move || room.chat.with(|c| c.title.clone())}</h3>
                {move || peer.get().map(|p| {
                    let (online, seen) = app.presence_of(&p);
                    view! {
                        <p class="quiet">"@" {p.username.clone()}</p>
                        <p class="quiet">{time::last_seen(online, seen)}</p>
                        {(!p.bio.is_empty()).then(|| view! { <p>{p.bio.clone()}</p> })}
                    }
                })}
                {move || room.chat.with(|c| c.handle.clone()).map(|h| view! { <p class="quiet">"@" {h}</p> })}
                {move || room.chat.with(|c| (c.kind.is_community() && !c.about.is_empty()).then(|| c.about.clone()))
                    .map(|about| view! { <p>{about}</p> })}
                {move || peer.get().filter(|_| can_be_secret()).map(|p| view! {
                    <button type="button" class="btn" on:click=move |_| app.start_secret(UserBrief::from(&p))>
                        <Glyph icon=Icon::Lock/>{t!("Start a secret chat")}
                    </button>
                })}
                <Show when=move || manager.get()>
                    <button type="button" class="btn" on:click=move |_| editing.set(true)>
                        <Glyph icon=Icon::Edit/>{t!("Edit details")}
                    </button>
                </Show>
            </section>
            <Show when=move || editing.get()><EditChat room editing/></Show>

            <section class="settings-list">
                <Switch label=t!("Mute") hint=t!("No notifications, unless someone mentions you")
                    on=Signal::derive(move || room.chat.with(|c| c.muted))
                    on_change=move |on| settle(app, room, UpdateMembership { muted: Some(on), ..Default::default() })/>
                <Switch label=t!("Pin to the top") on=Signal::derive(move || room.chat.with(|c| c.pinned))
                    on_change=move |on| settle(app, room, UpdateMembership { pinned: Some(on), ..Default::default() })/>
                <Show when=move || community || kind == ChatKind::Direct>
                    <Switch label=t!("Let AI, plugins and widgets read messages")
                        hint=if community {
                            t!("This counts for the AI, plugins and widgets of every member. Only admins can change it.")
                        } else {
                            t!("This counts for the AI, plugins and widgets of both of you.")
                        }
                        on=Signal::derive(move || room.chat.with(|c| c.ai_allowed))
                        disabled=Signal::derive(move || community && !manager.get())
                        on_change=move |on| save(app, room, UpdateChat { ai_allowed: Some(on), ..Default::default() })/>
                </Show>
            </section>

            <Show when=move || community><Members room manager/></Show>
            <Shared room/>
            <Show when=move || community><Leave room/></Show>
        </div>
    }
}

fn save(app: App, room: Room, change: UpdateChat) {
    spawn_local(async move {
        match api::patch::<Chat>(&format!("/chats/{}", room.id), &change).await {
            Ok(chat) => room.chat.set(chat),
            Err(error) => {
                app.complain(&error);
                app.refetch(room.id);
            }
        }
    });
}

#[component]
fn EditChat(room: Room, editing: RwSignal<bool>) -> impl IntoView {
    let app = use_app();
    let chat = room.chat.get_untracked();
    let title = RwSignal::new(chat.title);
    let about = RwSignal::new(chat.about);
    let handle = RwSignal::new(chat.handle.unwrap_or_default());
    let problem = RwSignal::new(None::<String>);
    let submit = move |event: web_sys::SubmitEvent| {
        event.prevent_default();
        let change = UpdateChat {
            title: Some(title.get_untracked()),
            about: Some(about.get_untracked()),
            handle: Some(handle.get_untracked().trim().trim_start_matches('@').to_lowercase()),
            ..Default::default()
        };
        spawn_local(async move {
            match api::patch::<Chat>(&format!("/chats/{}", room.id), &change).await {
                Ok(chat) => {
                    room.chat.set(chat);
                    editing.set(false);
                }
                Err(error) => problem.set(Some(error.message)),
            }
        });
    };
    let pick_photo = move |event: web_sys::Event| {
        let Some(input) = input_of(&event) else { return };
        let Some(file) = input.files().and_then(|f| f.get(0)) else { return };
        input.set_value("");
        spawn_local(async move {
            match upload::send(file, FileKind::Avatar, |_| {}).await {
                Ok(file) => save(app, room, UpdateChat { avatar: Some(file.id), ..Default::default() }),
                Err(error) => app.complain(&error),
            }
        });
    };
    view! {
        <Dialog title=t!("Edit details") on_close=move |()| editing.set(false)>
            <form class="form" on:submit=submit>
                <div class="photo-pick">
                    <RoomAvatar room size=Size::Large/>
                    <label class="btn">
                        {t!("Change photo")}
                        <input type="file" accept="image/*" class="visually-hidden" on:change=pick_photo/>
                    </label>
                </div>
                <label class="field">{t!("Name")}
                    <input class="input" required maxlength=limits::TITLE_MAX prop:value=title
                        on:input=move |e| title.set(event_target_value(&e))/>
                </label>
                <label class="field">{t!("About")}
                    <textarea class="input" rows="3" maxlength=limits::ABOUT_MAX prop:value=about
                        on:input=move |e| about.set(event_target_value(&e))></textarea>
                </label>
                <label class="field">{t!("Public name")}
                    <input class="input" autocapitalize="none" spellcheck="false" prop:value=handle
                        on:input=move |e| handle.set(event_target_value(&e))/>
                    <small>{t!("With a public name, anyone can find it and join. Leave it empty if people should need an invite.")}</small>
                </label>
                <p class="field-error" role="alert">{problem}</p>
                <footer class="actions"><button type="submit" class="btn primary">{t!("Save")}</button></footer>
            </form>
        </Dialog>
    }
}

// ---- Members ----

#[component]
fn Members(room: Room, manager: Memo<bool>) -> impl IntoView {
    let app = use_app();
    room.load_members();
    let adding = RwSignal::new(false);
    let invite = RwSignal::new(None::<String>);
    let make_link = move |_| {
        spawn_local(async move {
            match api::post::<Invite>(&format!("/chats/{}/invite", room.id), &()).await {
                Ok(made) => invite.set(Some(format!("{}{}", dom::origin(), Route::Invite(made.code).href()))),
                Err(error) => app.complain(&error),
            }
        });
    };
    let drop_link = move |_| {
        spawn_local(async move {
            match api::act("DELETE", &format!("/chats/{}/invite", room.id)).await {
                Ok(()) => {
                    invite.set(None);
                    app.say(t!("The old link no longer works"));
                }
                Err(error) => app.complain(&error),
            }
        });
    };
    let query = RwSignal::new(String::new());
    let long = Memo::new(move |_| room.chat.with(|c| c.member_count > 12));
    let list = move || {
        let wanted = fold(query.get().trim());
        let mut list = room.members.get().unwrap_or_default();
        if !wanted.is_empty() {
            list.retain(|m| m.user.username.contains(&wanted) || fold(&m.user.display_name).contains(&wanted));
            // The server knows the others in a large group.
            let found =
                room.found.with(|(asked, found)| if *asked == wanted { found.clone() } else { Vec::new() });
            let new: Vec<_> = found.into_iter().filter(|f| list.iter().all(|m| m.user.id != f.user.id)).collect();
            list.extend(new);
        }
        list.sort_by_key(|m| (std::cmp::Reverse(m.role), fold(&m.user.display_name)));
        list
    };
    Effect::new(move |_| {
        let wanted = fold(query.get().trim());
        if wanted.is_empty() || !room.has_more_members() {
            return;
        }
        dom::later(250, move || {
            if query.try_with_untracked(|q| fold(q.trim()) == wanted) == Some(true) {
                room.find_members(wanted);
            }
        });
    });
    view! {
        <section class="info-block">
            <header>
                <h3>{move || room.chat.with(|c| members(c.member_count))}</h3>
                <Show when=move || manager.get()>
                    <IconButton icon=Icon::Plus label=t!("Add people") on_click=move |_| adding.set(true)/>
                    <IconButton icon=Icon::Link label=t!("Create an invite link") on_click=make_link/>
                </Show>
            </header>
            {move || invite.get().map(|link| {
                let shown = link.clone();
                view! {
                    <div class="invite-link">
                        <input class="input" readonly prop:value=shown aria-label=t!("Invite link") on:focus=select_all/>
                        <button type="button" class="btn" on:click=move |_| {
                            let link = link.clone();
                            spawn_local(async move {
                                app.say(if dom::copy(&link).await {
                                    t!("Invite link copied")
                                } else {
                                    t!("Select the link and copy it yourself")
                                });
                            });
                        }>{t!("Copy")}</button>
                        <button type="button" class="btn" on:click=drop_link>{t!("Revoke link")}</button>
                    </div>
                }
            })}
            <Show when=move || long.get()>
                <input type="search" class="input" placeholder=t!("Find a member") aria-label=t!("Find a member")
                    prop:value=query on:input=move |e| query.set(event_target_value(&e))/>
            </Show>
            <ul class="people">
                <For each=list key=|m| (m.user.id, m.role) let:member><MemberRow room member manager/></For>
            </ul>
            <Show when=move || query.with(|q| q.trim().is_empty()) && room.has_more_members()>
                <button type="button" class="btn small" on:click=move |_| spawn_local(room.more_members())>
                    {t!("Show more members")}
                </button>
            </Show>
        </section>
        <Show when=move || adding.get()>
            <Dialog title=t!("Add people") on_close=move |()| adding.set(false)>
                <PeoplePicker action=t!("Add") on_done=move |people| {
                    adding.set(false);
                    spawn_local(async move {
                        let path = format!("/chats/{}/members", room.id);
                        if let Err(error) = api::post::<()>(&path, &AddMembers { user_ids: people }).await {
                            app.complain(&error);
                        }
                    });
                }/>
            </Dialog>
        </Show>
    }
}

#[component]
fn MemberRow(room: Room, member: Member, manager: Memo<bool>) -> impl IntoView {
    let app = use_app();
    let menu = RwSignal::new(None::<Spot>);
    let id = member.user.id;
    let role = member.role;
    let known = member.user.online;
    let path = StoredValue::new(format!("/chats/{}/members/{id}", room.id));
    let set_role = move |role: Role| {
        spawn_local(async move {
            if let Err(error) = api::patch::<()>(&path.get_value(), &SetRole { role }).await {
                app.complain(&error);
            }
        });
    };
    let remove = move || {
        spawn_local(async move {
            if let Err(error) = api::act("DELETE", &path.get_value()).await {
                app.complain(&error);
            }
        });
    };
    let owner = move || room.chat.with(|c| c.role == Role::Owner);
    // Admins leave each other alone; the owner may change anyone.
    let touchable =
        move || !app.is_me(id) && role != Role::Owner && (owner() || (manager.get() && role == Role::Member));
    view! {
        <li>
            <button type="button" class="person" on:click=move |_| app.overlay.set(Some(Overlay::Person(id)))>
                <span class="face">
                    <Avatar face=Face::from(&member.user) size=Size::Small/>
                    <Show when=move || app.is_online(id, known)><span class="online"></span></Show>
                </span>
                <span>
                    <b>{member.user.display_name.clone()}</b>
                    <small>{match role {
                        Role::Owner => t!("Owner").to_owned(),
                        Role::Admin => t!("Admin").to_owned(),
                        Role::Member => format!("@{}", member.user.username),
                    }}</small>
                </span>
            </button>
            <Show when=touchable>
                <IconButton icon=Icon::More label=t!("Member options") on_click=move |e| menu.set(Spot::of(&e))/>
            </Show>
            <Popover open=menu label=t!("Member options")>
                {move || owner().then(|| match role {
                    Role::Admin => view! {
                        <MenuItem icon=Icon::User label=t!("Remove as admin") on_pick=move || set_role(Role::Member)/>
                        <MenuItem icon=Icon::Key label=t!("Make owner") on_pick=move || set_role(Role::Owner)/>
                    }.into_any(),
                    _ => view! {
                        <MenuItem icon=Icon::Admin label=t!("Make admin") on_pick=move || set_role(Role::Admin)/>
                    }.into_any(),
                })}
                <MenuItem icon=Icon::Exit label=t!("Remove from this chat") danger=true on_pick=remove/>
            </Popover>
        </li>
    }
}

// ---- Shared photos and files ----

#[component]
fn Shared(room: Room) -> impl IntoView {
    let app = use_app();
    let kind = RwSignal::new(FileKind::Photo);
    let files = RwSignal::new(None::<Vec<SharedFile>>);
    Effect::new(move |_| {
        let wanted = kind.get();
        files.set(None);
        spawn_local(async move {
            let path = format!("/chats/{}/files?kind={}", room.id, wanted.as_str());
            if let Ok(list) = api::get(&path).await
                && kind.try_get_untracked() == Some(wanted)
            {
                files.set(Some(list));
            }
        });
    });
    let nothing = move || match kind.get_untracked() {
        FileKind::Photo => t!("No photos yet"),
        FileKind::Voice => t!("No voice messages yet"),
        _ => t!("No files yet"),
    };
    let tab = move |value: FileKind, label: &'static str| {
        view! {
            <button type="button" role="tab" aria-selected=move || (kind.get() == value).to_string()
                on:click=move |_| kind.set(value)>{label}</button>
        }
    };
    view! {
        <section class="info-block">
            <div class="tabs" role="tablist" aria-label=t!("Shared here")>
                {tab(FileKind::Photo, t!("Photos"))} {tab(FileKind::File, t!("Files"))} {tab(FileKind::Voice, t!("Voice"))}
            </div>
            {move || files.get().map(|list| {
                if list.is_empty() {
                    return view! { <p class="quiet">{nothing()}</p> }.into_any();
                }
                if kind.get_untracked() != FileKind::Photo {
                    return list.into_iter().map(|f| view! { <Attachment file=f.file/> }).collect_view().into_any();
                }
                let all: Vec<FileInfo> = list.iter().map(|f| f.file.clone()).collect();
                view! {
                    <div class="photo-grid">
                        {list.into_iter().enumerate().map(|(at, f)| {
                            let all = all.clone();
                            view! {
                                <button type="button" aria-label=t!("View photo {name}", name = f.file.name)
                                    on:click=move |_| app.overlay.set(Some(Overlay::Photos { files: all.clone(), at }))>
                                    <img src=format!("/api/files/{}/thumb", f.file.id) alt="" loading="lazy"/>
                                </button>
                            }
                        }).collect_view()}
                    </div>
                }.into_any()
            })}
        </section>
    }
}

#[component]
fn Leave(room: Room) -> impl IntoView {
    let app = use_app();
    let asking = RwSignal::new(false);
    let owner = room.chat.with_untracked(|c| c.role == Role::Owner);
    let channel = room.chat.with_untracked(|c| c.kind == ChatKind::Channel);
    let name = room.chat.with_untracked(|c| c.title.clone());
    let (label, title, text) = if owner {
        (
            if channel { t!("Delete channel") } else { t!("Delete group") },
            t!("Delete “{name}”?", name),
            t!(
                "All messages and files here are gone for everyone, for good. To keep them, make someone else the owner and leave."
            ),
        )
    } else {
        (
            if channel { t!("Leave channel") } else { t!("Leave group") },
            t!("Leave “{name}”?", name),
            t!("You will no longer get messages from here, and you may need an invite to come back."),
        )
    };
    let go = move |()| {
        let me = app.my_id();
        let path = if owner { format!("/chats/{}", room.id) } else { format!("/chats/{}/members/{me}", room.id) };
        spawn_local(async move {
            if let Err(error) = api::act("DELETE", &path).await {
                app.complain(&error);
            }
        });
    };
    view! {
        <section class="info-block">
            <button type="button" class="btn danger" on:click=move |_| asking.set(true)>{label}</button>
        </section>
        <Show when=move || asking.get()>
            <Confirm title=title.clone() text action=label on_yes=go on_close=move |()| asking.set(false)/>
        </Show>
    }
}

fn input_of(event: &web_sys::Event) -> Option<HtmlInputElement> {
    event.target()?.dyn_into().ok()
}

fn select_all(event: web_sys::FocusEvent) {
    if let Some(input) = input_of(&event) {
        input.select();
    }
}
