//! A secret chat. It has less than other chats on purpose: nothing here ever reaches the server in the clear, so there is
//! no AI, no plugin and no search.

use std::{cell::RefCell, collections::HashMap};

use hubbub_protocol::{
    FileId, Uuid,
    file::{FileKind, Voice},
    limits,
    secret::SecretId,
    user::UserBrief,
};
use leptos::{html, prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use web_sys::{File, HtmlInputElement, KeyboardEvent, Url};

use super::{
    chat_list::short_count,
    voice::{Dictaphone, Microphone, RecordBar, VoiceNote, can_record},
};
use crate::{
    dom,
    route::Route,
    secret::{Entry, Secret, SecretFile, Stage, What},
    state::{timeline::SAME_BREATH, use_app},
    time,
    ui::{
        Avatar, Confirm, Dialog, Empty, Face, Glyph, Hold, Icon, IconButton, MenuItem, Popover, Receipt, Rich,
        Size, Spot, rich::is_only_emoji, tint,
    },
    upload::human_size,
};

const FIELD: &str = "composer-secret";

/// How long messages can live after they were read, in seconds.
fn lives() -> [(Option<u32>, &'static str); 7] {
    [
        (None, t!("Off")),
        (Some(5), t!("5 seconds")),
        (Some(60), t!("1 minute")),
        (Some(3_600), t!("1 hour")),
        (Some(86_400), t!("1 day")),
        (Some(604_800), t!("1 week")),
        (Some(2_592_000), t!("30 days")),
    ]
}

fn name_of(life: Option<u32>) -> &'static str {
    lives().into_iter().find(|(seconds, _)| *seconds == life).map_or("", |(_, name)| name)
}

#[component]
pub fn SecretPage(id: SecretId) -> impl IntoView {
    let app = use_app();
    let secret = Memo::new(move |_| app.secrets.with(|all| all.get(&id).cloned()));
    // Whatever is on the screen counts as read.
    Effect::new(move |_| {
        if app.awake.get() && secret.with(|s| s.as_ref().is_some_and(|s| s.stage == Stage::Open)) {
            app.read_secret(id);
        }
    });
    let stage = Memo::new(move |_| secret.with(|s| s.as_ref().map(|s| s.stage)));
    view! {
        <section class="conversation secret" data-kind="direct">
            {move || secret.with(Option::is_some).then(|| view! { <Header id secret/> })}
            {move || match stage.get() {
                None => view! {
                    <Empty icon=Icon::Lock title=t!("This secret chat is not on this device")
                        text=t!("Secret chats stay on the device where they were opened, and end when it signs out.")>
                        <a class="btn" href="/">{t!("Back to your chats")}</a>
                    </Empty>
                }.into_any(),
                Some(Stage::Asked) => view! { <Asked id secret/> }.into_any(),
                Some(stage) => view! {
                    <Stream id secret/>
                    {match stage {
                        Stage::Open => view! { <Writer id/> }.into_any(),
                        Stage::Waiting => view! {
                            <p class="read-only">{move || secret.with(|s| s.as_ref().map(|s| {
                                t!("Waiting until {name} opens it", name = s.peer.name)
                            }))}</p>
                        }.into_any(),
                        _ => view! {
                            <p class="read-only">
                                {t!("This secret chat is over.")}" "
                                <button type="button" class="link" on:click=move |_| app.end_secret(id)>{t!("Delete it")}</button>
                            </p>
                        }.into_any(),
                    }}
                }.into_any(),
            }}
        </section>
    }
}

#[component]
fn Header(id: SecretId, secret: Memo<Option<Secret>>) -> impl IntoView {
    let app = use_app();
    let (lives_open, comparing, ending) =
        (RwSignal::new(None::<Spot>), RwSignal::new(false), RwSignal::new(false));
    let peer = move || secret.with(|s| s.as_ref().map(|s| s.peer.clone()));
    let open = move || secret.with(|s| s.as_ref().is_some_and(|s| s.stage == Stage::Open));
    let life = move || secret.with(|s| s.as_ref().and_then(|s| s.life));
    let me = app.my_id();
    view! {
        <header class="bar">
            <a class="icon-btn back" href="/" aria-label=t!("Back to your chats")><Glyph icon=Icon::Back/></a>
            <div class="bar-title">
                {move || peer().map(|p| view! { <Avatar face=Face::from(&p) size=Size::Small/> })}
                <span>
                    <h1 class="secret-name"><Glyph icon=Icon::Lock/>{move || peer().map(|p| p.name)}</h1>
                    <small>{move || match life() {
                        None => t!("Secret chat").to_owned(),
                        life => t!("Secret chat, messages vanish after {time}", time = name_of(life)),
                    }}</small>
                </span>
            </div>
            <Show when=open>
                <IconButton icon=Icon::Key label=t!("Compare the keys") on_click=move |_| comparing.set(true)/>
                <IconButton icon=Icon::Clock label=t!("Messages that vanish") on_click=move |e| lives_open.set(Spot::of(&e))/>
            </Show>
            <IconButton icon=Icon::Trash label=t!("End the secret chat") on_click=move |_| ending.set(true)/>
            <Popover open=lives_open label=t!("Messages that vanish")>
                <p class="menu-note">{t!("New messages vanish on both devices so long after they were read.")}</p>
                {move || {
                    let now = life();
                    lives().into_iter().map(|(seconds, name)| view! {
                        <MenuItem icon=Icon::Clock label=name checked=Signal::stored(seconds == now)
                            on_pick=move || app.set_secret_life(id, seconds)/>
                    }).collect_view()
                }}
            </Popover>
            <Show when=move || comparing.get()>
                <Dialog title=t!("Compare the keys") on_close=move |()| comparing.set(false) kind="small">
                    <p>{t!("Read these numbers to each other, in person or in a call. If they are the same on both devices, nobody sits in between, not even this server.")}</p>
                    <p class="digits">{move || secret.with(|s| s.as_ref().and_then(|s| s.digits(me)))}</p>
                </Dialog>
            </Show>
            <Show when=move || ending.get()>
                <Confirm title=t!("End this secret chat?") action=t!("End it")
                    text=t!("All of its messages disappear from this device, and the other one cannot write to it any more.")
                    on_close=move |()| ending.set(false) on_yes=move |()| app.end_secret(id)/>
            </Show>
        </header>
    }
}

/// What makes a chat secret, in four lines.
#[component]
fn Facts() -> impl IntoView {
    let facts = [
        (Icon::Lock, t!("Only these two devices can read it. The server passes on what it cannot open.")),
        (Icon::Trash, t!("Once a message has arrived, the server forgets it.")),
        (Icon::Clock, t!("Messages can vanish by themselves after they were read.")),
        (Icon::Device, t!("It stays on this device, and ends when one of you signs out.")),
    ];
    view! {
        <ul class="secret-facts">
            {facts.into_iter().map(|(icon, text)| view! { <li><Glyph icon/><span>{text}</span></li> }).collect_view()}
        </ul>
    }
}

/// Somebody invites me.
#[component]
fn Asked(id: SecretId, secret: Memo<Option<Secret>>) -> impl IntoView {
    let app = use_app();
    let name = secret.with_untracked(|s| s.as_ref().map(|s| s.peer.name.clone()).unwrap_or_default());
    view! {
        <div class="beginning secret-start">
            <h2>{t!("{name} invites you to a secret chat", name)}</h2>
            <Facts/>
            <div class="actions">
                <button type="button" class="btn primary" on:click=move |_| app.accept_secret(id)>{t!("Open it on this device")}</button>
                <button type="button" class="btn" on:click=move |_| app.end_secret(id)>{t!("No, thanks")}</button>
            </div>
        </div>
    }
}

#[component]
fn Stream(id: SecretId, secret: Memo<Option<Secret>>) -> impl IntoView {
    let scroller = NodeRef::<html::Div>::new();
    let entries = Memo::new(move |_| {
        secret.with(|s| s.as_ref().map(|s| s.shown().cloned().collect::<Vec<_>>()).unwrap_or_default())
    });
    let count = Memo::new(move |_| entries.with(Vec::len));
    // New messages come in at the end, where people look.
    Effect::new(move |_| {
        count.track();
        dom::after_paint(move || {
            if let Some(node) = scroller.try_get_untracked().flatten() {
                node.set_scroll_top(node.scroll_height());
            }
        });
    });
    view! {
        <div class="stream">
            <div class="scroller" node_ref=scroller>
                <div class="lines" role="log" aria-label=t!("Messages")>
                    <Facts/>
                    <For each=move || entries.get() key=|e| e.id let:entry><Row id secret entry/></For>
                </div>
            </div>
        </div>
    }
}

#[component]
fn Row(id: SecretId, secret: Memo<Option<Secret>>, entry: Entry) -> impl IntoView {
    let app = use_app();
    let (key, mine, at) = (entry.id, entry.mine, entry.at);
    let menu = RwSignal::new(None::<Spot>);
    let hold = Hold::new(menu);
    let state = Memo::new(move |_| {
        secret.with(|s| {
            s.as_ref().and_then(|s| {
                let entry = s.log.iter().find(|e| e.id == key)?;
                Some((s.is_sent(key), entry.read, entry.dies_at))
            })
        })
    });
    let (body, file) = match entry.what {
        What::Life(life) => {
            let name = secret.with_untracked(|s| s.as_ref().map(|s| s.peer.name.clone()).unwrap_or_default());
            let text = match (mine, life) {
                (true, None) => t!("You made messages stay").to_owned(),
                (false, None) => t!("{name} made messages stay", name),
                (true, life) => t!("Messages now vanish {time} after they were read", time = name_of(life)),
                (false, life) => {
                    t!("{name} makes messages vanish {time} after they were read", name, time = name_of(life))
                }
            };
            return view! { <p class="note">{text}</p> }.into_any();
        }
        What::Broken => return view! { <p class="note">{t!("A message could not be opened")}</p> }.into_any(),
        What::Said { body, file } => (body, file),
    };
    let copy = StoredValue::new(body.clone());
    let has_text = !body.is_empty();
    // Said by the same person as what is right above, and soon after it.
    let joined = Memo::new(move |_| {
        secret.with(|s| {
            let mut before = None;
            for entry in s.iter().flat_map(|s| s.shown()) {
                if entry.id == key {
                    break;
                }
                before = Some((entry.mine, entry.at, matches!(entry.what, What::Said { .. })));
            }
            before.is_some_and(|(who, when, said)| said && who == mine && at - when < SAME_BREATH)
        })
    });
    let who = if mine {
        app.me.with_untracked(|m| m.as_ref().map(|m| UserBrief::from(&m.user)))
    } else {
        secret.with_untracked(|s| s.as_ref().map(|s| s.peer.clone()))
    };
    let arriving = dom::now() - at < 4_000;
    view! {
        <section class="burst" class:mine=mine class:joined=joined>
            // Only seen where everyone is in one column.
            {who.map(|who| view! {
                <span class="speaker-face"><Avatar face=Face::from(&who) size=Size::Small/></span>
                <header class=format!("speaker {}", tint(who.id))><b>{who.name.clone()}</b><time>{time::clock(at)}</time></header>
            })}
            <div class="sheet">
                <article class="msg" class:arriving=arriving tabindex="-1"
                    on:pointerdown=move |e| hold.begin(&e) on:pointermove=move |e| hold.moved(&e)
                    on:pointerup=move |_| hold.cancel() on:pointercancel=move |_| hold.cancel()
                    on:contextmenu=move |e| { e.prevent_default(); menu.set(Some(Spot::at(&e))) }>
                    <div class="said-line">
                        <div class="said">
                            {file.map(|file| view! { <Sealed file/> })}
                            {has_text.then(|| if is_only_emoji(&body) {
                                view! { <p class="big-emoji">{body}</p> }.into_any()
                            } else {
                                view! { <div class="text"><Rich text=body chat=None/></div> }.into_any()
                            })}
                        </div>
                        <span class="stamp">
                            // On its way, or about to vanish.
                            <Show when=move || state.get().is_some_and(|(sent, _, dies)| !sent || dies.is_some())>
                                <Glyph icon=Icon::Clock/>
                            </Show>
                            <time>{time::clock(at)}</time>
                            <Show when=move || mine && state.get().is_some_and(|(sent, ..)| sent)>
                                <Receipt read=Signal::derive(move || state.get().is_some_and(|(_, read, _)| read))/>
                            </Show>
                        </span>
                    </div>
                    <Popover open=menu label=t!("Message options")>
                        {has_text.then(|| view! {
                            <MenuItem icon=Icon::Copy label=t!("Copy text") on_pick=move || spawn_local(async move {
                                let done = dom::copy(&copy.get_value()).await;
                                app.say(if done { t!("Message copied") } else { t!("This browser does not allow copying here") });
                            })/>
                        })}
                        <MenuItem icon=Icon::Trash label=t!("Delete on both devices") danger=true on_pick=move || app.erase_secretly(id, key)/>
                    </Popover>
                </article>
            </div>
        </section>
    }
    .into_any()
}

thread_local! {
    /// Files that are open already, until the page is closed.
    static OPENED: RefCell<HashMap<FileId, String>> = RefCell::default();
}

/// The address of an opened file, for this page only.
async fn address_of(file: &SecretFile) -> Option<String> {
    if let Some(address) = OPENED.with_borrow(|all| all.get(&file.id).cloned()) {
        return Some(address);
    }
    let address = Url::create_object_url_with_blob(&file.open().await?).ok()?;
    OPENED.with_borrow_mut(|all| all.insert(file.id, address.clone()));
    Some(address)
}

#[component]
fn Sealed(file: SecretFile) -> impl IntoView {
    let app = use_app();
    let address = RwSignal::new(None::<Result<String, ()>>);
    let open = {
        let file = file.clone();
        move |then: Box<dyn FnOnce(String)>| {
            let file = file.clone();
            spawn_local(async move {
                let found = address_of(&file).await;
                address.try_set(Some(found.clone().ok_or(())));
                if let Some(found) = found {
                    then(found);
                }
            });
        }
    };
    let gone = || view! { <p class="gone">{t!("This file is no longer there")}</p> };
    match file.kind {
        FileKind::Photo => {
            open(Box::new(|_| {}));
            let large = RwSignal::new(false);
            let name = StoredValue::new(file.name.clone());
            let (w, h) = file.shape.unwrap_or((4, 3));
            let style = format!("--ratio:{w}/{h};--w:{w}px");
            view! {
                <div class="photos" data-count="1" style=style>
                    {move || match address.get() {
                        None => view! { <span class="photo-wait"></span> }.into_any(),
                        Some(Ok(src)) => view! {
                            <button type="button" aria-label=t!("Open the photo") on:click=move |_| large.set(true)>
                                <img src=src alt=t!("Photo")/>
                            </button>
                        }.into_any(),
                        Some(Err(())) => gone().into_any(),
                    }}
                </div>
                <Show when=move || large.get()>
                    <Dialog title=t!("Photo") kind="photo" on_close=move |()| large.set(false)>
                        {address.get().and_then(Result::ok).map(|src| view! {
                            <figure>
                                <img src=src.clone() alt=t!("Photo") width=w height=h/>
                                <figcaption>
                                    <span></span>
                                    <a class="btn" href=src download=name.get_value()><Glyph icon=Icon::Download/>{t!("Download")}</a>
                                </figcaption>
                            </figure>
                        })}
                    </Dialog>
                </Show>
            }
            .into_any()
        }
        FileKind::Voice => {
            open(Box::new(|_| {}));
            let voice = file.voice.clone();
            view! {
                {move || match (address.get(), voice.clone()) {
                    (Some(Ok(src)), Some(voice)) => view! { <VoiceNote src voice/> }.into_any(),
                    (Some(_), _) => gone().into_any(),
                    (None, _) => view! { <p class="quiet">{t!("Loading")}</p> }.into_any(),
                }}
            }
            .into_any()
        }
        _ => {
            let (name, size) = (file.name.clone(), file.size);
            let shown = name.clone();
            let get = move |_| {
                let name = name.clone();
                open(Box::new(move |src| dom::save_as(&src, &name)));
            };
            view! {
                <button type="button" class="file" on:click=get>
                    <Glyph icon=Icon::File/>
                    <span><b>{shown}</b><small>{human_size(size)}</small></span>
                    <Glyph icon=Icon::Download/>
                </button>
                {move || matches!(address.get(), Some(Err(()))).then(|| { app.say(t!("This file is no longer there")); gone() })}
            }
            .into_any()
        }
    }
}

/// Where I write.
#[component]
fn Writer(id: SecretId) -> impl IntoView {
    let app = use_app();
    let text = RwSignal::new(String::new());
    let node = NodeRef::<html::Textarea>::new();
    // How far a file is, from 0.0 to 1.0.
    let sending = RwSignal::new(None::<f64>);
    Effect::new(move |_| {
        text.track();
        let Some(field) = node.get() else { return };
        dom::after_paint(move || {
            let style = web_sys::HtmlElement::style(&field);
            let _ = style.set_property("height", "auto");
            let _ = style.set_property("height", &format!("{}px", field.scroll_height()));
        });
    });
    if !dom::is_touch() {
        dom::after_paint(|| dom::focus(FIELD));
    }
    let send_file = move |file: File, voice: Option<Voice>| {
        if sending.with_untracked(Option::is_some) {
            return app.say(t!("One file after the other, please"));
        }
        sending.set(Some(0.0));
        spawn_local(async move {
            let progress = move |part| {
                sending.try_set(Some(part));
            };
            let sent = SecretFile::send(id, file, voice, progress).await;
            sending.try_set(None);
            match sent {
                Ok(file) => app.say_secretly(id, String::new(), Some(file)),
                Err(error) => app.complain(&error),
            }
        });
    };
    let dictaphone = Dictaphone::new(FIELD, move |file, voice| send_file(file, Some(voice)));
    let send = move || {
        let body = text.get_untracked().trim().to_owned();
        if body.is_empty() {
            return;
        }
        if body.chars().count() > limits::MESSAGE_MAX {
            return app.say(t!("Messages can have {max} characters at most", max = limits::MESSAGE_MAX));
        }
        text.set(String::new());
        app.say_secretly(id, body, None);
        dom::focus(FIELD);
    };
    let on_key = move |event: KeyboardEvent| {
        let composing = event.is_composing() || event.key_code() == 229;
        if event.key() == "Enter" && !event.shift_key() && !composing && !dom::is_touch() {
            event.prevent_default();
            send();
        }
    };
    let on_files = move |event: web_sys::Event| {
        let Some(input) = event.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
        if let Some(file) = input.files().and_then(|files| files.get(0)) {
            send_file(file, None);
        }
        input.set_value("");
    };
    let nothing = Memo::new(move |_| text.with(|t| t.trim().is_empty()));
    view! {
        <div class="composer">
            {move || sending.get().map(|part| view! {
                <p class="quiet" role="status">{t!("Sealing and sending, {percent}%", percent = (part * 100.0).round())}</p>
            })}
            <RecordBar dictaphone/>
            <form class:away=move || !dictaphone.is_idle() on:submit=move |e| { e.prevent_default(); send() }>
                <label class="icon-btn" title=t!("Send photos or files")>
                    <Glyph icon=Icon::Attach/>
                    <input type="file" class="visually-hidden" aria-label=t!("Send photos or files") on:change=on_files/>
                </label>
                <textarea id=FIELD node_ref=node rows="1" placeholder=t!("Secret message") aria-label=t!("Secret message")
                    prop:value=text on:input=move |e| text.set(event_target_value(&e)) on:keydown=on_key></textarea>
                <Show when=move || can_record() && nothing.get()
                    fallback=move || view! {
                        <button type="submit" class="icon-btn send" aria-label=t!("Send") title=t!("Send") disabled=nothing>
                            <Glyph icon=Icon::Send/>
                        </button>
                    }>
                    <Microphone dictaphone/>
                </Show>
            </form>
        </div>
    }
}

/// One line in the list of chats.
#[component]
pub fn SecretRow(id: Uuid) -> impl IntoView {
    let app = use_app();
    let secret = Memo::new(move |_| app.secrets.with(|all| all.get(&id).cloned()));
    let last = move |s: &Secret| match (s.stage, s.shown().next_back().map(|e| (&e.what, e.mine))) {
        (Stage::Asked, _) => t!("Invites you to a secret chat").to_owned(),
        (Stage::Waiting, _) => t!("Not opened yet").to_owned(),
        (_, Some((What::Said { body, file }, mine))) => {
            let text = match file {
                Some(file) if body.is_empty() => match file.kind {
                    FileKind::Photo => t!("Photo").to_owned(),
                    FileKind::Voice => t!("Voice message").to_owned(),
                    _ => file.name.clone(),
                },
                _ => hubbub_protocol::text::ellipsize(&hubbub_protocol::richtext::plain(body), 90),
            };
            if mine { t!("You: {text}", text) } else { text }
        }
        _ => t!("Secret chat").to_owned(),
    };
    move || {
        secret.get().map(|s| {
            let news = s.news();
            view! {
                <a class="room" href=Route::Secret(id).href()
                    aria-current=move || app.route.with(|r| *r == Route::Secret(id)).then_some("page")>
                    <Avatar face=Face::from(&s.peer)/>
                    <span class="room-text">
                        <span class="room-top">
                            <span class="secret-mark" title=t!("Secret chat")><Glyph icon=Icon::Lock/></span>
                            <strong>{s.peer.name.clone()}</strong>
                            <time>{time::short(s.last_at())}</time>
                        </span>
                        <span class="room-bottom">
                            <span class="preview">{last(&s)}</span>
                            {(news > 0).then(|| view! { <span class="badge">{short_count(news as i64)}</span> })}
                        </span>
                    </span>
                </a>
            }
        })
    }
}
