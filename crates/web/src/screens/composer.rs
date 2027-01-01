//! The composer: typing, pasting, dropping files, `/` commands, `@` mentions, and help from the AI.

use std::cell::Cell;

use hubbub_protocol::{
    MessageId, Millis, Uuid,
    ai::{AiTask, RewriteStyle, TONGUES},
    bot::BotCommand,
    chat::{ChatKind, EditMessage, Member, Message, ReplyPreview, typed},
    event::ClientFrame,
    file::FileKind,
    limits,
    plugin::{PluginSource, RunCommand, RunReply},
    text::fold,
    user::UserBrief,
};
use leptos::{html, prelude::*, task::spawn_local};
use wasm_bindgen::JsCast;
use web_sys::{ClipboardEvent, HtmlInputElement, HtmlTextAreaElement, KeyboardEvent};

use super::{
    conversation::{attach, is_mine},
    later::{PickTime, WaitingLine, WaitingList},
    voice::{Dictaphone, Microphone, RecordBar, can_record},
};
use crate::{
    api, dom,
    route::{Route, Side},
    state::{Answer, App, Desk, Overlay, Parcel, Room, Run, Sketch, ToastAction, Whisper, WidgetStart, use_app},
    time,
    ui::{Avatar, Face, Glyph, Hold, Icon, IconButton, MenuItem, Popover, Size, Spot},
    upload::{Upload, human_size},
};

/// Where the writing goes: the main line of the chat, or a thread.
#[derive(Clone, Copy, PartialEq)]
pub struct Place {
    pub room: Room,
    pub thread_root: Option<MessageId>,
}

impl Place {
    pub fn desk(self) -> Desk {
        if self.thread_root.is_some() { self.room.thread_desk } else { self.room.desk }
    }

    pub fn field(self) -> &'static str {
        if self.thread_root.is_some() { "composer-thread" } else { "composer" }
    }
}

#[derive(Clone, PartialEq)]
struct Command {
    name: String,
    usage: String,
    about: String,
    source: Source,
}

#[derive(Clone, PartialEq)]
enum Source {
    Ai,
    Widget,
    Plugin {
        id: Uuid,
        name: String,
        icon: String,
    },
    /// It goes out like any message, and the bot answers.
    Bot(UserBrief),
}

#[derive(Clone, PartialEq)]
enum Hint {
    Commands(Vec<Command>),
    /// The command's name is there; this explains what comes after it.
    Usage(Command),
    People(Vec<UserBrief>),
}

fn commands(app: App, room: Room) -> Vec<Command> {
    let ai = |name: &str, usage: &str, about: &str| Command {
        name: name.into(),
        usage: usage.into(),
        about: about.into(),
        source: Source::Ai,
    };
    let mut list = Vec::new();
    let (kind, allowed) = room.chat.with(|c| (c.kind, c.ai_allowed));
    if allowed && kind != ChatKind::Assistant {
        list.push(ai("ai", t!("[question]"), t!("Ask your AI right here, for everyone to see")));
        list.push(ai("catchup", "", t!("Sum up what you have not read. Only you see it")));
        list.push(ai("suggest", "", t!("Suggest a few replies")));
    }
    if kind != ChatKind::Assistant {
        list.push(Command {
            name: "widget".into(),
            usage: t!("[what it should do]").into(),
            about: t!("Your AI builds something for this chat").into(),
            source: Source::Widget,
        });
    }
    app.plugins.with(|plugins| {
        for plugin in plugins {
            let Some(install) = plugin.install.as_ref().filter(|i| i.enabled) else { continue };
            for command in &install.manifest.commands {
                list.push(Command {
                    name: command.name.clone(),
                    usage: command.usage.clone(),
                    about: command.about.clone(),
                    source: Source::Plugin {
                        id: plugin.id,
                        name: install.manifest.name.clone(),
                        icon: install.manifest.icon.clone(),
                    },
                });
            }
        }
    });
    room.commands.with(|known| list.extend(known.iter().cloned().map(Command::from)));
    list
}

impl From<BotCommand> for Command {
    fn from(c: BotCommand) -> Self {
        Self { name: c.name, usage: c.usage, about: c.about, source: Source::Bot(c.bot) }
    }
}

/// How to call a command of a bot. With its name, when somebody else has a command like that.
fn call_of(app: App, room: Room, command: &Command) -> String {
    let Source::Bot(bot) = &command.source else { return format!("/{}", command.name) };
    let same = untrack(|| commands(app, room)).iter().filter(|c| c.name == command.name).count();
    if same > 1 { format!("/{}@{}", command.name, bot.username) } else { format!("/{}", command.name) }
}

/// `/poll Lunch?` → (`poll`, `Lunch?`)
fn split_command(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let valid = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then_some((name, args.trim()))
}

/// The `@name` right before the cursor: where it starts and what is typed so far.
fn mention_before(text: &str, caret: usize) -> Option<(usize, &str)> {
    let head = text.get(..caret)?;
    let at = head.rfind('@')?;
    let name = &head[at + 1..];
    let clean_start = head[..at].chars().next_back().is_none_or(|c| c.is_whitespace() || "([{“\"".contains(c));
    (clean_start && name.chars().count() <= 24 && !name.contains(char::is_whitespace)).then_some((at, name))
}

/// Browsers count positions in UTF-16, Rust counts bytes.
fn byte_index(text: &str, utf16: usize) -> usize {
    let mut units = 0;
    for (at, c) in text.char_indices() {
        if units >= utf16 {
            return at;
        }
        units += c.len_utf16();
    }
    text.len()
}

fn hint(app: App, room: Room, text: &str, caret: usize) -> Option<Hint> {
    if let Some(rest) = text.strip_prefix('/')
        && !rest.contains('\n')
    {
        let all = commands(app, room);
        if let Some((name, _)) = rest.split_once(' ') {
            let (name, bot) = name.split_once('@').map_or((name, None), |(name, bot)| (name, Some(bot)));
            let meant = |c: &Command| match (&c.source, bot) {
                (Source::Bot(b), Some(bot)) => b.username == bot,
                (_, bot) => bot.is_none(),
            };
            return all.into_iter().find(|c| c.name == name && meant(c) && !c.usage.is_empty()).map(Hint::Usage);
        }
        let typed = fold(rest);
        let mut found: Vec<Command> =
            all.into_iter().filter(|c| c.name.contains(&typed) || fold(&c.about).contains(&typed)).collect();
        found.sort_by_key(|c| !c.name.starts_with(&typed));
        return (!found.is_empty()).then_some(Hint::Commands(found));
    }
    let (_, typed) = mention_before(text, caret)?;
    let crew = room.crew(app);
    crew.load_members();
    let typed = fold(typed);
    let me = app.my_id();
    let fits = |m: &&Member| {
        m.user.id != me
            && (m.user.username.starts_with(&typed)
                || fold(&m.user.display_name).split(' ').any(|w| w.starts_with(&typed)))
    };
    let mut people: Vec<UserBrief> =
        crew.members.with(|all| all.iter().flatten().filter(fits).take(8).map(|m| (&m.user).into()).collect());
    if people.len() < 8 && !typed.is_empty() && crew.has_more_members() {
        if crew.found.with(|(asked, _)| *asked != typed) {
            crew.find_members(typed.clone());
        }
        crew.found.with(|(_, found)| {
            let new: Vec<UserBrief> =
                found.iter().filter(fits).map(|m| (&m.user).into()).filter(|p| !people.contains(p)).collect();
            people.extend(new);
        });
        people.truncate(8);
    }
    (!people.is_empty()).then_some(Hint::People(people))
}

/// Does what a plugin returns for the person who called it.
pub fn take_reply(app: App, place: Place, name: &str, icon: &str, reply: RunReply) {
    if let Some(text) = reply.whisper {
        place.room.whispers.update(|w| {
            w.push(Whisper {
                id: Uuid::new_v4(),
                from: name.to_owned(),
                icon: icon.to_owned(),
                text,
                thread_root: place.thread_root,
            });
        });
    }
    if let Some(text) = reply.draft {
        place.desk().text.set(text);
        dom::focus(place.field());
    }
    if let Some(text) = reply.toast {
        app.say(text);
    }
}

fn run_command(app: App, place: Place, command: Command, args: String) {
    let room = place.room;
    let thread_root = place.thread_root;
    if thread_root.is_none() {
        room.show_latest();
    }
    match (&command.source, command.name.as_str()) {
        (Source::Ai, "catchup") => {
            let since = room.line.with_untracked(|l| l.divider);
            room.ask(app, t!("Sum up what I have not read").into(), Some(AiTask::CatchUp { since }));
            app.go(Route::side(room.id, Side::Ask));
        }
        (Source::Ai, "suggest") => suggest(app, place),
        (Source::Ai, _) => {
            if args.is_empty() {
                place.desk().text.set("/ai ".into());
                app.say(t!("Write your question after /ai"));
                return;
            }
            spawn_local(async move {
                let task = AiTask::Public { prompt: args.clone(), thread_root };
                if let Err(error) = app.start_ai(Some(room.id), task).await {
                    give_back(place, format!("/ai {args}"));
                    app.complain(&error);
                }
            });
        }
        (Source::Widget, _) if args.is_empty() => add_widget(app, place),
        (Source::Widget, _) if !app.me.with_untracked(|m| m.as_ref().is_some_and(|m| m.has_ai)) => {
            give_back(place, format!("/widget {args}"));
            app.toast(
                t!("Connect your AI first, it builds the widget").into(),
                true,
                Some(ToastAction::ConnectAi),
            );
        }
        (Source::Widget, _) => {
            let reply_to = place.desk().replying.get_untracked();
            place.desk().replying.set(None);
            let words = reply_to.as_ref().map(|r| typed(&r.text).to_owned()).unwrap_or_default();
            room.build(app, Sketch::new(thread_root, reply_to, words, String::new()), args);
        }
        (Source::Plugin { id, name, icon }, _) => {
            let (name, icon) = (name.clone(), icon.clone());
            let request = RunCommand { plugin_id: *id, name: command.name, args, thread_root };
            spawn_local(async move {
                match api::post(&format!("/chats/{}/commands", room.id), &request).await {
                    Ok(reply) => take_reply(app, place, &name, &icon, reply),
                    Err(error) => {
                        give_back(place, format!("/{} {}", request.name, request.args).trim_end().to_owned());
                        app.complain(&error);
                    }
                }
            });
        }
        (Source::Bot(_), _) => {
            let text = format!("{} {args}", call_of(app, room, &command));
            room.send(app, text.trim_end().to_owned(), None, thread_root, Vec::new());
        }
    }
}

/// Opens the dialog for a new widget. A reply that was started goes along.
fn add_widget(app: App, place: Place) {
    let reply_to = place.desk().replying.get_untracked();
    app.overlay.set(Some(Overlay::Widget(Box::new(WidgetStart {
        chat: place.room.id,
        thread_root: place.thread_root,
        text: reply_to.as_ref().map(|r| typed(&r.text).to_owned()).unwrap_or_default(),
        reply_to,
        again: None,
    }))));
}

/// Once a widget has answered a message, the reply to it is done.
pub fn stop_replying(room: Room, thread_root: Option<MessageId>, message: Option<MessageId>) {
    let replying = Place { room, thread_root }.desk().replying;
    if message.is_some() && replying.with_untracked(|r| r.as_ref().map(|r| r.id)) == message {
        replying.set(None);
    }
}

/// When a command fails, its text goes back into the field, unless something else was typed meanwhile.
pub fn give_back(place: Place, text: String) {
    if place.desk().text.with_untracked(|t| t.trim().is_empty()) {
        place.desk().text.set(text);
    }
}

fn suggest(app: App, place: Place) {
    spawn_local(async move {
        match app.start_ai(Some(place.room.id), AiTask::Suggest).await {
            Ok(run) => place.desk().ideas.set(Some(run)),
            Err(error) => app.complain(&error),
        }
    });
}

#[component]
pub fn Composer(place: Place) -> impl IntoView {
    let room = place.room;
    let can_post = move || room.chat.with(|c| c.can_post) || place.thread_root.is_some();
    view! {
        <Show when=can_post
            fallback=move || view! {
                <p class="read-only">
                    {t!("Only admins can post in this channel. You can still reply in threads.")}
                </p>
            }>
            <Editor place/>
        </Show>
    }
}

#[component]
fn Editor(place: Place) -> impl IntoView {
    let app = use_app();
    let (room, desk) = (place.room, place.desk());
    let node = NodeRef::<html::Textarea>::new();
    let caret = RwSignal::new(0usize);
    let chosen = RwSignal::new(0usize);
    let dismissed = RwSignal::new(false);
    let emoji = RwSignal::new(None::<Spot>);
    let rewrite = RwSignal::new(None::<Spot>);
    let tongue = RwSignal::new(None::<Spot>);
    // When to send it, if not now.
    let planning = RwSignal::new(None::<Spot>);
    let picking = RwSignal::new(false);
    let waiting = RwSignal::new(false);
    let hold = Hold::new(planning);
    draw_emoji_ahead();
    // The draft the AI is rewriting, with the original to go back to.
    let rewriting = RwSignal::new(None::<(ArcRwSignal<Run>, String)>);
    let typed_at = StoredValue::new(0i64);
    let saver = StoredValue::new(0u32);
    let dictaphone = Dictaphone::new(place.field(), move |file, voice| {
        let reply = desk.replying.get_untracked();
        desk.replying.set(None);
        room.send_parcel(app, String::new(), reply, place.thread_root, vec![Upload::voice(file, voice)]);
    });

    let hints = Memo::new(move |_| {
        if dismissed.get() || desk.editing.with(Option::is_some) {
            return None;
        }
        desk.text.with(|t| hint(app, room, t, caret.get()))
    });
    let options = move || {
        hints.with(|h| match h {
            Some(Hint::Commands(list)) => list.len(),
            Some(Hint::People(list)) => list.len(),
            _ => 0,
        })
    };

    // The field grows with its content.
    Effect::new(move |_| {
        desk.text.track();
        let Some(field) = node.get() else { return };
        dom::after_paint(move || {
            let style = web_sys::HtmlElement::style(&field);
            let _ = style.set_property("height", "auto");
            let _ = style.set_property("height", &format!("{}px", field.scroll_height()));
        });
    });
    // Drafts are kept on this device and survive closing the browser.
    Effect::new(move |_| {
        desk.text.track();
        if place.thread_root.is_some() {
            return;
        }
        saver.update_value(|n| *n += 1);
        let mine = saver.get_value();
        dom::later(400, move || {
            if saver.try_get_value() == Some(mine) {
                room.save_draft();
            }
        });
    });
    if !dom::is_touch() {
        dom::after_paint(move || dom::focus(place.field()));
    }

    let sync_caret = move || {
        if let Some(field) = node.get_untracked() {
            let at = field.selection_start().ok().flatten().unwrap_or(0) as usize;
            caret.set(byte_index(&field.value(), at));
        }
    };
    // Whether this can go out, now or later.
    let is_fine = move |text: &str| {
        if text.chars().count() > limits::MESSAGE_MAX {
            app.say(t!("Messages can have {max} characters at most", max = limits::MESSAGE_MAX));
            return false;
        }
        if desk.uploads.with_untracked(|all| all.iter().any(|u| untrack(|| u.error()).is_some())) {
            app.say(t!("Remove the files that could not be uploaded first"));
            return false;
        }
        true
    };
    let send = move || {
        let text = desk.text.get_untracked().trim().to_owned();
        // Holding the button down has opened the menu below.
        if rewriting.with_untracked(Option::is_some) || planning.with_untracked(Option::is_some) || !is_fine(&text)
        {
            return;
        }
        if let Some(id) = desk.editing.get_untracked() {
            return save_edit(app, desk, id, text);
        }
        let assistant = room.chat.with_untracked(|c| c.kind == ChatKind::Assistant);
        if let Some((name, args)) = split_command(&text).filter(|(name, _)| !(assistant && *name == "ai")) {
            let found = untrack(|| commands(app, room)).into_iter().find(|c| c.name == name);
            match found {
                // It goes out below. A bot may know commands that it has not told anybody about.
                Some(Command { source: Source::Bot(_), .. }) => {}
                None if room.chat.with_untracked(|c| c.bots) => {}
                None => return app.say(t!("There is no command /{name}. Type / to see what there is", name)),
                Some(command) => {
                    let args = args.to_owned();
                    desk.text.set(String::new());
                    return run_command(app, place, command, args);
                }
            }
        }
        let text = if assistant { text.strip_prefix("/ai ").unwrap_or(&text).to_owned() } else { text };
        let uploads = desk.uploads.get_untracked();
        if text.is_empty() && uploads.is_empty() {
            return;
        }
        let reply = desk.replying.get_untracked();
        desk.clear();
        if uploads.is_empty() {
            room.send(app, text, reply, place.thread_root, Vec::new());
        } else {
            room.send_parcel(app, text, reply, place.thread_root, uploads);
        }
        dom::focus(place.field());
    };
    let send_at = move |at: Millis| {
        let text = desk.text.get_untracked().trim().to_owned();
        if !is_fine(&text) {
            return;
        }
        if split_command(&text).is_some() {
            return app.say(t!("Commands cannot be scheduled"));
        }
        let (reply, uploads) = (desk.replying.get_untracked(), desk.uploads.get_untracked());
        desk.clear();
        let thread_root = place.thread_root;
        let parcel = Parcel { id: Uuid::new_v4(), body: text, reply_to: reply, thread_root, uploads, at };
        room.send_later(app, desk, parcel);
        dom::focus(place.field());
    };
    let pick = move |index: usize| {
        match hints.get_untracked() {
            Some(Hint::Commands(list)) => {
                let Some(command) = list.get(index).cloned() else { return };
                if command.usage.is_empty() {
                    desk.text.set(String::new());
                    run_command(app, place, command, String::new());
                } else {
                    desk.text.set(format!("{} ", call_of(app, room, &command)));
                }
            }
            Some(Hint::People(list)) => {
                let Some(person) = list.get(index) else { return };
                let text = desk.text.get_untracked();
                let Some((at, name)) = mention_before(&text, caret.get_untracked()) else { return };
                let end = at + 1 + name.len();
                let head = format!("{}@{} ", &text[..at], person.username);
                let position = head.encode_utf16().count() as u32;
                caret.set(head.len());
                desk.text.set(head + text[end..].trim_start());
                move_caret(place.field(), position);
            }
            _ => return,
        }
        chosen.set(0);
        dom::focus(place.field());
    };

    let on_key = move |event: KeyboardEvent| {
        // In the middle of a character with an input method (Vietnamese, Japanese…): leave the keys to it.
        if event.is_composing() || event.key_code() == 229 {
            return;
        }
        let count = options();
        match event.key().as_str() {
            "ArrowDown" if count > 0 => {
                event.prevent_default();
                chosen.update(|c| *c = (*c + 1) % count);
            }
            "ArrowUp" if count > 0 => {
                event.prevent_default();
                chosen.update(|c| *c = (*c + count - 1) % count);
            }
            "Tab" if count > 0 && !event.shift_key() => {
                event.prevent_default();
                pick(chosen.get_untracked().min(count - 1));
            }
            "Enter" if count > 0 && !event.shift_key() => {
                event.prevent_default();
                pick(chosen.get_untracked().min(count - 1));
            }
            // On phones Enter starts a new line; the button sends.
            "Enter" if !event.shift_key() && !dom::is_touch() => {
                event.prevent_default();
                send();
            }
            "Escape" if hints.with_untracked(Option::is_some) => {
                event.stop_propagation();
                dismissed.set(true);
            }
            "Escape"
                if desk.editing.with_untracked(Option::is_some)
                    || desk.replying.with_untracked(Option::is_some) =>
            {
                event.stop_propagation();
                stop_editing(desk);
                desk.replying.set(None);
            }
            "ArrowUp" if desk.text.with_untracked(String::is_empty) => {
                event.prevent_default();
                edit_last(app, place);
            }
            _ => {}
        }
    };
    let on_input = move |event: web_sys::Event| {
        let begins = desk.text.with_untracked(String::is_empty);
        desk.text.set(event_target_value(&event));
        if begins && desk.text.with_untracked(|t| t.starts_with('/')) {
            room.load_commands();
        }
        dismissed.set(false);
        chosen.set(0);
        sync_caret();
        let quiet = desk.text.with_untracked(|t| t.trim().is_empty() || t.starts_with('/'));
        let now = dom::now();
        if !quiet && desk.editing.with_untracked(Option::is_none) && now - typed_at.get_value() > 3_000 {
            typed_at.set_value(now);
            app.send_frame(ClientFrame::Typing { chat_id: room.id, thread_root: place.thread_root });
        }
    };
    let on_paste = move |event: ClipboardEvent| {
        let files = event.clipboard_data().and_then(|d| d.files()).filter(|f| f.length() > 0);
        if let Some(files) = files {
            event.prevent_default();
            attach(app, desk.uploads, &files, false);
        }
    };
    let on_files = move |event: web_sys::Event| {
        let Some(input) = event.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()) else { return };
        if let Some(files) = input.files() {
            attach(app, desk.uploads, &files, false);
        }
        input.set_value("");
        dom::focus(place.field());
    };
    let insert = move |emoji: String| {
        let text = desk.text.get_untracked();
        let at = caret.get_untracked().min(text.len());
        let at = if text.is_char_boundary(at) { at } else { text.len() };
        let head = format!("{}{emoji}", &text[..at]);
        let position = head.encode_utf16().count() as u32;
        caret.set(head.len());
        desk.text.set(head + &text[at..]);
        move_caret(place.field(), position);
    };
    let hand_over = move |job: &dyn Fn(String) -> AiTask| {
        let text = desk.text.get_untracked().trim().to_owned();
        if text.is_empty() {
            return app.say(t!("Write something first, then let your AI work on it"));
        }
        let task = job(text.clone());
        spawn_local(async move {
            match app.start_ai(None, task).await {
                Ok(run) => rewriting.set(Some((run, text))),
                Err(error) => app.complain(&error),
            }
        });
    };
    // The new text streams right into the field.
    Effect::new(move |_| {
        let Some((run, original)) = rewriting.get() else { return };
        let (text, state) = run.with(|r| (r.text.clone(), r.state.clone()));
        match state {
            Answer::Thinking => {}
            Answer::Writing => desk.text.set(text),
            Answer::Done => {
                desk.text.set(text);
                rewriting.set(None);
                if place.thread_root.is_none() {
                    let action = ToastAction::Restore { chat: room.id, text: original };
                    app.toast(t!("Your AI changed the text").into(), false, Some(action));
                }
                dom::focus(place.field());
            }
            Answer::Failed(message) => {
                desk.text.set(original);
                rewriting.set(None);
                app.toast(message, true, None);
            }
        }
    });

    let placeholder = move || {
        if rewriting.with(Option::is_some) {
            return t!("Your AI is writing…");
        }
        if place.thread_root.is_some() {
            return t!("Reply in this thread");
        }
        room.chat.with(|c| match c.kind {
            ChatKind::Saved => t!("Write a note to yourself"),
            ChatKind::Assistant => t!("Ask your AI"),
            ChatKind::Channel => t!("Post to the channel"),
            _ => t!("Message, or / for more"),
        })
    };
    let nothing = move || desk.text.with(|t| t.trim().is_empty()) && desk.uploads.with(Vec::is_empty);
    let allow_ai = move || room.chat.with(|c| c.ai_allowed);
    let can_speak = can_record() && room.chat.with_untracked(|c| c.kind != ChatKind::Assistant);
    let speak = Memo::new(move |_| can_speak && nothing() && desk.editing.with(Option::is_none));
    let can_wait = Memo::new(move |_| !nothing() && desk.editing.with(Option::is_none));
    let own = room.chat.with_untracked(|c| c.kind == ChatKind::Saved);

    view! {
        <div class="composer">
            <BotKeys place shown=nothing/>
            <Hints hints chosen pick/>
            <Ideas place/>
            <Context desk/>
            <Uploads list=desk.uploads/>
            {place.thread_root.is_none().then(|| view! { <WaitingLine room open=waiting/> })}
            <RecordBar dictaphone/>
            <form class:away=move || !dictaphone.is_idle() on:submit=move |e| { e.prevent_default(); send() }>
                <label class="icon-btn" title=t!("Send photos or files")>
                    <Glyph icon=Icon::Attach/>
                    <input type="file" multiple class="visually-hidden" aria-label=t!("Send photos or files") on:change=on_files/>
                </label>
                <textarea id=place.field() node_ref=node rows="1" aria-label=placeholder placeholder=placeholder
                    prop:value=desk.text readonly=move || rewriting.with(Option::is_some)
                    aria-expanded=move || (options() > 0).to_string() aria-controls="composer-hints"
                    enterkeyhint="send" on:input=on_input on:keydown=on_key on:paste=on_paste
                    on:keyup=move |_| sync_caret() on:click=move |_| sync_caret()></textarea>
                <span class="emoji-button">
                    <IconButton icon=Icon::Smile label=t!("Emoji") on_click=move |e| emoji.set(Spot::of(&e))/>
                </span>
                <Show when=move || room.chat.with(|c| c.kind != ChatKind::Assistant)>
                    <IconButton icon=Icon::Widget label=t!("Add a widget") on_click=move |_| add_widget(app, place)/>
                </Show>
                <Show when=allow_ai>
                    <IconButton icon=Icon::Ask label=t!("Get help from your AI") on_click=move |e| rewrite.set(Spot::of(&e))/>
                </Show>
                <Show when=move || speak.get()
                    fallback=move || view! {
                        <span class="send-group">
                            <button type="submit" class="icon-btn send" aria-label=t!("Send") title=t!("Send") disabled=nothing
                                on:pointerdown=move |e| if can_wait.get_untracked() { hold.begin(&e) }
                                on:pointermove=move |e| hold.moved(&e)
                                on:pointerup=move |_| hold.cancel() on:pointercancel=move |_| hold.cancel()
                                on:contextmenu=move |e| {
                                    e.prevent_default();
                                    if can_wait.get_untracked() {
                                        planning.set(Some(Spot::at(&e)));
                                    }
                                }>
                                <Glyph icon=Icon::Send/>
                            </button>
                            <Show when=move || can_wait.get()>
                                <button type="button" class="send-later" title=later_label(own) aria-label=later_label(own)
                                    aria-haspopup="menu" on:click=move |e| planning.set(Spot::of(&e))>
                                    <Glyph icon=Icon::Down/>
                                </button>
                            </Show>
                        </span>
                    }>
                    <Microphone dictaphone/>
                </Show>
            </form>
            <Popover open=emoji label=t!("Pick an emoji") panel=true>
                <EmojiPicker on_pick=move |e| { emoji.set(None); insert(e) }/>
            </Popover>
            <Popover open=planning label=later_label(own)>
                <p class="menu-note">{if own { t!("Remind me") } else { t!("Send later") }}</p>
                {move || time::later_picks().into_iter().map(|(name, at)| view! {
                    <MenuItem icon=Icon::Clock label=name hint=time::clock(at) on_pick=move || send_at(at)/>
                }).collect_view()}
                <MenuItem icon=Icon::Edit label=t!("Pick a time…") on_pick=move || picking.set(true)/>
            </Popover>
            <Popover open=rewrite label=t!("Get help from your AI")>
                {move || nothing().then(|| view! {
                    <MenuItem icon=Icon::Reply label=t!("Suggest replies") on_pick=move || suggest(app, place)/>
                })}
                {move || (!nothing()).then(|| {
                    let spot = rewrite.get_untracked();
                    view! {
                        {RewriteStyle::ALL
                            .into_iter()
                            .map(|style| view! {
                                <MenuItem icon=Icon::Edit label=style.label()
                                    on_pick=move || hand_over(&|text| AiTask::Rewrite { text, style })/>
                            })
                            .collect_view()}
                        <MenuItem icon=Icon::Translate label=t!("Translate into…") on_pick=move || tongue.set(spot)/>
                    }
                })}
            </Popover>
            <Popover open=tongue label=t!("Translate into…")>
                {move || {
                    // The language used last comes first.
                    let last = dom::recall("tongue").unwrap_or_default();
                    let mut list = TONGUES.to_vec();
                    list.sort_by_key(|(code, ..)| *code != last);
                    list.into_iter()
                        .map(|(code, name, _)| view! {
                            <MenuItem icon=Icon::Translate label=name on_pick=move || {
                                dom::remember("tongue", code);
                                hand_over(&|text| AiTask::TranslateDraft { text, to: code.to_owned() });
                            }/>
                        })
                        .collect_view()
                }}
            </Popover>
        </div>
        <Show when=move || picking.get()>
            <PickTime own on_pick=send_at on_close=move |()| picking.set(false)/>
        </Show>
        <Show when=move || waiting.get()><WaitingList room open=waiting/></Show>
    }
}

/// Puts something into a field, where the cursor is.
pub fn insert_at_caret(field: &'static str, text: RwSignal<String>, new: &str) {
    let before = text.get_untracked();
    let node = dom::element(field).and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok());
    // Before anybody has been in the field, it goes to the end.
    let at = node.and_then(|n| n.selection_end().ok().flatten()).filter(|at| *at > 0);
    let at = at.map_or(before.len(), |at| byte_index(&before, at as usize));
    let head = format!("{}{new}", &before[..at]);
    let position = head.encode_utf16().count() as u32;
    text.set(head + &before[at..]);
    move_caret(field, position);
}

fn move_caret(field: &'static str, position: u32) {
    dom::after_paint(move || {
        if let Some(field) = dom::element(field).and_then(|e| e.dyn_into::<HtmlTextAreaElement>().ok()) {
            let _ = field.focus();
            let _ = field.set_selection_range(position, position);
        }
    });
}

fn save_edit(app: App, desk: Desk, id: MessageId, body: String) {
    if body.is_empty() {
        return app.say(t!("A message cannot be empty. To remove it, choose Delete"));
    }
    spawn_local(async move {
        match api::patch::<Message>(&format!("/messages/{id}"), &EditMessage { body }).await {
            Ok(_) => stop_editing(desk),
            Err(error) => app.complain(&error),
        }
    });
}

fn stop_editing(desk: Desk) {
    if desk.editing.get_untracked().is_some() {
        desk.editing.set(None);
        desk.text.set(String::new());
    }
}

pub fn start_editing(place: Place, message: &Message) {
    let desk = place.desk();
    desk.replying.set(None);
    desk.editing.set(Some(message.id));
    desk.text.set(message.body.clone());
    dom::focus(place.field());
}

pub fn start_reply(place: Place, message: &Message) {
    let desk = place.desk();
    stop_editing(desk);
    desk.replying.set(Some(quote(message)));
    dom::focus(place.field());
}

fn quote(message: &Message) -> ReplyPreview {
    ReplyPreview {
        id: message.id,
        seq: message.seq,
        kind: message.kind,
        sender_name: message.sender.as_ref().map(|s| s.name.clone()),
        text: message.gist(),
        deleted: false,
    }
}

/// Opens the dialog for a widget that answers a message, with what the message lists already filled in.
pub fn widget_about(app: App, place: Place, message: &Message) {
    app.overlay.set(Some(Overlay::Widget(Box::new(WidgetStart {
        chat: place.room.id,
        thread_root: place.thread_root,
        reply_to: Some(quote(message)),
        text: message.body.clone(),
        again: None,
    }))));
}

/// Opens the dialog with a widget I sent before, to change it and send it once more.
pub fn widget_again(app: App, place: Place, message: MessageId) {
    spawn_local(async move {
        match api::get::<PluginSource>(&format!("/messages/{message}/widget")).await {
            Ok(found) => app.overlay.set(Some(Overlay::Widget(Box::new(WidgetStart {
                chat: place.room.id,
                thread_root: place.thread_root,
                reply_to: None,
                text: String::new(),
                again: Some(found.source),
            })))),
            Err(error) => app.complain(&error),
        }
    });
}

/// The up arrow in an empty field edits my latest message.
fn edit_last(app: App, place: Place) {
    let me = app.my_id();
    let find =
        |line: &crate::state::timeline::Timeline| {
            line.rows.iter().rev().map(|r| r.message.get_untracked()).find(|m| {
                is_mine(m, me) && !m.deleted && m.card.is_none() && !m.body.is_empty() && m.via.is_none()
            })
        };
    let last = match place.thread_root {
        None => place.room.line.with_untracked(find),
        Some(_) => place.room.thread.with_untracked(|t| t.as_ref().and_then(|t| find(&t.line))),
    };
    if let Some(message) = last {
        start_editing(place, &message);
    }
}

// ---- What appears above the field ----

#[component]
fn Hints(
    hints: Memo<Option<Hint>>,
    chosen: RwSignal<usize>,
    pick: impl Fn(usize) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let option = move |index: usize, body: AnyView| {
        view! {
            <button type="button" role="option" tabindex="-1" aria-selected=move || (chosen.get() == index).to_string()
                on:pointerenter=move |_| chosen.set(index)
                on:mousedown=move |e| { e.prevent_default(); pick(index) }>{body}</button>
        }
    };
    move || {
        hints.get().map(|hint| match hint {
            Hint::Commands(list) => view! {
                <div class="hints" id="composer-hints" role="listbox" aria-label=t!("Commands")>
                    {list
                        .into_iter()
                        .enumerate()
                        .map(|(i, c)| {
                            let badge = match &c.source {
                                Source::Ai => view! { <Glyph icon=Icon::Ask/> }.into_any(),
                                Source::Widget => view! { <Glyph icon=Icon::Widget/> }.into_any(),
                                Source::Plugin { icon, .. } => {
                                    view! { <i class="plugin-icon">{icon.clone()}</i> }.into_any()
                                }
                                Source::Bot(bot) => {
                                    view! { <Avatar face=Face::from(bot) size=Size::Small/> }.into_any()
                                }
                            };
                            let from = match c.source {
                                Source::Ai => t!("Your AI").to_owned(),
                                // Commands without a description show the name of the plugin there.
                                Source::Plugin { name, .. } if name != c.about => name,
                                Source::Bot(bot) => bot.name,
                                _ => String::new(),
                            };
                            option(i, view! {
                                {badge}
                                <span class="hint-name"><b>"/" {c.name}</b> " " {c.usage}</span>
                                <span class="hint-about">{c.about}</span>
                                <small>{from}</small>
                            }.into_any())
                        })
                        .collect_view()}
                </div>
            }
            .into_any(),
            Hint::Usage(c) => view! {
                <div class="hints usage">
                    <span><b>"/" {c.name}</b> " " {c.usage}</span>
                    <span>{c.about}</span>
                </div>
            }
            .into_any(),
            Hint::People(list) => view! {
                <div class="hints" id="composer-hints" role="listbox" aria-label=t!("Mention someone")>
                    {list
                        .into_iter()
                        .enumerate()
                        .map(|(i, person)| {
                            option(i, view! {
                                <Avatar face=Face::from(&person) size=Size::Small/>
                                <span class="hint-name"><b>{person.name.clone()}</b></span>
                                <span class="hint-about">"@" {person.username}</span>
                            }.into_any())
                        })
                        .collect_view()}
                </div>
            }
            .into_any(),
        })
    }
}

/// In a chat with a bot alone, its commands are buttons, so that nobody has to know what to write.
#[component]
fn BotKeys(place: Place, shown: impl Fn() -> bool + Copy + Send + Sync + 'static) -> impl IntoView {
    let app = use_app();
    let room = place.room;
    let alone =
        room.chat.with_untracked(|c| c.peer.as_ref().is_some_and(|p| p.bot)) && place.thread_root.is_none();
    let list = move || if alone && shown() { room.commands.get() } else { Vec::new() };
    let press = move |command: Command| {
        if command.usage.is_empty() {
            run_command(app, place, command, String::new());
        } else {
            place.desk().text.set(format!("/{} ", command.name));
            dom::focus(place.field());
        }
    };
    view! {
        <Show when=move || !list().is_empty()>
            <div class="bot-keys" role="group" aria-label=t!("What the bot can do")>
                {move || list().into_iter().take(8).map(|command| {
                    let command = Command::from(command);
                    let (name, about) = (command.name.clone(), command.about.clone());
                    view! {
                        <button type="button" class="btn small" title=about on:click=move |_| press(command.clone())>
                            "/" {name}
                        </button>
                    }
                }).collect_view()}
            </div>
        </Show>
    }
}

/// Replies the AI suggests. A press puts one into the field.
#[component]
fn Ideas(place: Place) -> impl IntoView {
    let desk = place.desk();
    move || {
        desk.ideas.get().map(|run| {
            let close = move |_| desk.ideas.set(None);
            view! {
                <div class="ideas">
                    <Glyph icon=Icon::Ask/>
                    {move || {
                        let (state, text) = run.with(|r| (r.state.clone(), r.text.clone()));
                        match state {
                            Answer::Failed(message) => view! { <span class="tone-bad">{message}</span> }.into_any(),
                            Answer::Done => text
                                .lines()
                                .map(str::trim)
                                .filter(|l| !l.is_empty())
                                .map(|line| {
                                    let line = line.to_owned();
                                    let chosen = line.clone();
                                    view! {
                                        <button type="button" class="btn small" on:click=move |_| {
                                            desk.text.set(chosen.clone());
                                            desk.ideas.set(None);
                                            dom::focus(place.field());
                                        }>{line}</button>
                                    }
                                })
                                .collect_view()
                                .into_any(),
                            _ => view! { <span class="waiting">{t!("Thinking of replies…")}</span> }.into_any(),
                        }
                    }}
                    <button type="button" class="icon-btn" aria-label=t!("Dismiss the suggestions") on:click=close>
                        <Glyph icon=Icon::Close/>
                    </button>
                </div>
            }
        })
    }
}

/// The message being replied to or edited.
/// In the chat with myself it is a reminder.
fn later_label(own: bool) -> &'static str {
    if own { t!("Remind me later") } else { t!("Send at another time") }
}

#[component]
fn Context(desk: Desk) -> impl IntoView {
    let content = move || {
        if desk.editing.with(Option::is_some) {
            return Some((Icon::Edit, t!("Editing").to_owned(), t!("Enter to save, Esc to cancel").to_owned()));
        }
        desk.replying.with(|r| {
            r.as_ref().map(|r| (Icon::Reply, t!("Reply to {name}", name = r.who()), r.words().to_owned()))
        })
    };
    let cancel = move |_| {
        stop_editing(desk);
        desk.replying.set(None);
    };
    move || {
        content().map(|(icon, title, text)| {
            view! {
                <div class="context">
                    <Glyph icon/>
                    <span><b>{title}</b><small>{text}</small></span>
                    <button type="button" class="icon-btn" aria-label=t!("Cancel") on:click=cancel><Glyph icon=Icon::Close/></button>
                </div>
            }
        })
    }
}

#[component]
fn Uploads(list: RwSignal<Vec<Upload>, LocalStorage>) -> impl IntoView {
    view! {
        <Show when=move || !list.with(Vec::is_empty)>
            <ul class="uploads">
                <For each=move || list.get() key=|u| u.key let:upload>
                    {
                        let key = upload.key;
                        let (progress, state) = (upload.clone(), upload.clone());
                        let failed = upload.clone();
                        let name = upload.name.clone();
                        let remove = move |_| list.update(|l| {
                            l.iter().filter(|u| u.key == key).for_each(Upload::cancel);
                            l.retain(|u| u.key != key);
                        });
                        view! {
                            <li class:bad=move || failed.error().is_some()>
                                {match (upload.preview.clone(), upload.kind) {
                                    (Some(url), FileKind::Photo) => view! { <img src=url alt=""/> }.into_any(),
                                    _ => view! { <Glyph icon=Icon::File/> }.into_any(),
                                }}
                                <span>
                                    <b>{name.clone()}</b>
                                    <small>{move || match state.error() {
                                        Some(error) => error,
                                        None if state.is_pending() => {
                                            t!("Uploading {percent}%", percent = (state.progress.get() * 100.0).round())
                                        }
                                        None => human_size(state.size),
                                    }}</small>
                                </span>
                                <span class="upload-bar" aria-hidden="true"
                                    style=move || format!("--part:{}", if progress.is_pending() { progress.progress.get() } else { 1.0 })>
                                </span>
                                <button type="button" class="icon-btn" aria-label=t!("Remove {name}", name) on:click=remove>
                                    <Glyph icon=Icon::Close/>
                                </button>
                            </li>
                        }
                    }
                </For>
            </ul>
        </Show>
    }
}

// ---- Emoji ----

fn emoji_groups() -> [(&'static str, &'static str); 5] {
    [
        (
            t!("Faces"),
            "😀 😁 😂 🤣 😊 😇 🙂 😉 😍 🥰 😘 😋 😜 🤪 🤗 🤭 🤫 🤔 😐 😏 🙄 😬 😌 😴 🤤 😷 🤒 🤯 🥳 😎 🤓 😕 😟 😮 😳 🥺 😢 😭 😱 😤 😡 🤬 💀 🤡",
        ),
        (t!("Hands and people"), "👍 👎 👏 🙌 🙏 🤝 👌 ✌️ 🤞 🤟 🤙 👋 💪 👀 🫶 🫡 🤷 🤦 🙋 💁 🏃 💃"),
        (t!("Hearts"), "❤️ 🧡 💛 💚 💙 💜 🖤 🤍 💔 💯 💢 💥 ✨ 🔥 🎉 🎊"),
        (t!("Food and drinks"), "🍜 🍚 🍲 🥖 🥢 🍗 🥟 🍕 🍔 🍰 🎂 🍉 🥭 🍌 🧋 ☕ 🍵 🍻 🥂"),
        (
            t!("Everyday life"),
            "🏠 🏢 🚗 🛵 🚌 ✈️ 🏖️ ⛰️ 🌧️ ☀️ 🌙 ⭐ 🌸 🍃 🐶 🐱 🐔 🐟 ⚽ 🏸 🎮 🎵 📷 📚 💻 📱 💰 🎁 ⏰ 📌 ✅ ❌ ❓ ❗",
        ),
    ]
}

/// The emoji used most recently, remembered on this device.
fn recent() -> Vec<String> {
    let saved = dom::recall("emoji").unwrap_or_default();
    let mut list: Vec<String> = saved.split(' ').filter(|e| !e.is_empty()).map(str::to_owned).collect();
    for default in ["👍", "❤️", "😂", "😮", "😢", "🙏", "🎉", "🔥"] {
        if list.len() < 8 && !list.iter().any(|e| e == default) {
            list.push(default.to_owned());
        }
    }
    list.truncate(8);
    list
}

pub fn quick_emoji() -> Vec<String> {
    recent().into_iter().take(6).collect()
}

pub fn used_emoji(emoji: &str) {
    let mut list = recent();
    list.retain(|e| e != emoji);
    list.insert(0, emoji.to_owned());
    list.truncate(8);
    dom::remember("emoji", &list.join(" "));
}

/// Windows takes a moment for every emoji that it has not drawn before. So that the whole panel does not come late the first
/// time, they are drawn ahead of time and out of sight, a few at a time, whenever there is nothing else to do.
fn draw_emoji_ahead() {
    thread_local!(static BEGUN: Cell<bool> = const { Cell::new(false) });
    if BEGUN.replace(true) {
        return;
    }
    spawn_local(async {
        // The chat comes first.
        dom::sleep(1_500).await;
        let (Some(body), Ok(place)) = (document().body(), document().create_element("div")) else { return };
        place.set_class_name("emoji-ahead");
        let _ = place.set_attribute("aria-hidden", "true");
        let _ = body.append_child(&place);
        let all = emoji_groups().map(|(_, list)| list).join(" ");
        for some in all.split(' ').collect::<Vec<_>>().chunks(4) {
            // Safari never says when it is idle, and its emoji are quick anyway.
            if !dom::idle().await {
                break;
            }
            place.set_text_content(Some(&some.join(" ")));
            // Asking for its size makes the browser do the work now.
            let _ = place.get_bounding_client_rect();
        }
        place.remove();
    });
}

#[component]
pub fn EmojiPicker(on_pick: impl Fn(String) + Copy + 'static) -> impl IntoView {
    let button = move |emoji: String| {
        let (picked, name) = (emoji.clone(), emoji.clone());
        view! {
            <button type="button" aria-label=name on:click=move |_| {
                used_emoji(&picked);
                on_pick(picked.clone());
            }>{emoji}</button>
        }
    };
    view! {
        <div class="emoji">
            <section>
                <h3>{t!("Recent")}</h3>
                <div>{recent().into_iter().map(button).collect_view()}</div>
            </section>
            {emoji_groups()
                .into_iter()
                .map(|(name, list)| view! {
                    <section>
                        <h3>{name}</h3>
                        <div>{list.split(' ').map(|e| button(e.to_owned())).collect_view()}</div>
                    </section>
                })
                .collect_view()}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_commands() {
        assert_eq!(split_command("/poll Lunch today?"), Some(("poll", "Lunch today?")));
        assert_eq!(split_command("/catchup"), Some(("catchup", "")));
        assert_eq!(split_command("/ai\nwrite a poem"), Some(("ai", "write a poem")));
        for text in ["hello", "/ a space", "/usr/bin/env", "/123", "/", "//"] {
            assert_eq!(split_command(text), None, "{text}");
        }
    }

    #[test]
    fn finds_the_name_being_typed() {
        assert_eq!(mention_before("chào @an", 9), Some((6, "an")));
        assert_eq!(mention_before("@", 1), Some((0, "")));
        assert_eq!(mention_before("a@b.vn", 6), None, "an email address is not a mention");
        assert_eq!(mention_before("@ann hi", 7), None, "the name is finished");
    }

    #[test]
    fn converts_browser_positions() {
        let text = "Đà😀Nẵng";
        assert_eq!(byte_index(text, 0), 0);
        assert_eq!(byte_index(text, 2), "Đà".len());
        assert_eq!(byte_index(text, 4), "Đà😀".len(), "an emoji takes two UTF-16 units");
        assert_eq!(byte_index(text, 99), text.len());
    }
}
