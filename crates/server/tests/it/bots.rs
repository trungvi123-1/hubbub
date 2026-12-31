//! Bots: made without code, thinking with an AI, or with a program of their own.

use std::{sync::Arc, time::Duration};

use axum::{Json, Router, extract::State, http::HeaderMap, routing::post};
use hubbub_protocol::{
    ChatId, Uuid,
    ai::AiUsage,
    bot::{Bot, BotCard, BotCommand, BotKey, News, Update},
    chat::{Chat, ChatKind, Invite, Member, Message, Role, SendMessage, SystemNote},
    event::{ChatEvent, ServerFrame},
    plugin::PluginInfo,
    user::{Me, User as Account},
};
use reqwest::Method;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use tokio::sync::Mutex;

use crate::{
    ai::connect_ai,
    common::{Server, Socket, User},
};

async fn make(owner: &User, username: &str, habits: Value) -> Bot {
    let new = json!({ "username": username, "name": format!("The {username}"), "habits": habits });
    owner.post("/bots", new).await
}

async fn change(owner: &User, bot: &Bot, changes: Value) -> Bot {
    owner.send(Method::PATCH, &format!("/bots/{}", bot.user.id), changes).await
}

async fn add(owner: &User, chat: ChatId, bot: &Bot) {
    owner.ok(Method::POST, &format!("/chats/{chat}/members"), json!({ "user_ids": [bot.user.id] })).await;
}

/// The next message of a bot in this chat.
async fn next(socket: &mut Socket, chat: ChatId) -> Message {
    let from_a_bot = |f: &ServerFrame| match f {
        ServerFrame::Event { chat_id, data, .. } if *chat_id == chat => {
            matches!(&**data, ChatEvent::MessageNew { message, .. } if message.sender.as_ref().is_some_and(|s| s.bot))
        }
        _ => false,
    };
    let ServerFrame::Event { data, .. } = socket.wait("a message from a bot", from_a_bot).await else {
        unreachable!()
    };
    let ChatEvent::MessageNew { message, .. } = *data else { unreachable!() };
    *message
}

/// Nothing comes from a bot for a while.
async fn silence(socket: &mut Socket) {
    let from_a_bot = |f: &ServerFrame| {
        matches!(f, ServerFrame::Event { data, .. } if matches!(&**data, ChatEvent::MessageNew { message, .. }
            if message.sender.as_ref().is_some_and(|s| s.bot)))
    };
    socket.never("a message from a bot", from_a_bot).await;
}

#[tokio::test]
async fn it_answers_words_and_commands() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let helper = make(
        &ann,
        "helper",
        json!({ "replies": [
            { "on": ["/rules"], "say": ["Be kind, {name}"] },
            { "on": ["giờ học", "lịch học"], "say": ["7:30 in {group}"] },
        ] }),
    )
    .await;
    let echo = make(&ann, "echo_1", json!({ "replies": [{ "on": ["kind", "/rules"], "say": ["Kind!"] }] })).await;
    let chat = ann.group("K19", &[&lan]).await;
    add(&ann, chat, &helper).await;
    let mut on_lan = lan.connect().await;

    let asked = lan.say(chat, "May GIO HOC the?").await;
    let answer = next(&mut on_lan, chat).await;
    assert_eq!(answer.body, "7:30 in K19");
    assert_eq!(answer.reply_to.map(|r| r.id), Some(asked.id), "in a group it says whom it answers");
    lan.say(chat, "/rules").await;
    assert_eq!(next(&mut on_lan, chat).await.body, "Be kind, Nguyễn Lan");
    lan.say(chat, "see you at eight").await;
    silence(&mut on_lan).await;

    // Two bots do not start talking to each other, and one can be meant by name.
    add(&ann, chat, &echo).await;
    lan.say(chat, "/rules@echo_1").await;
    assert_eq!(next(&mut on_lan, chat).await.body, "Kind!");
    lan.say(chat, "/rules@helper").await;
    assert_eq!(next(&mut on_lan, chat).await.body, "Be kind, Nguyễn Lan");
    silence(&mut on_lan).await;

    // In a thread, the answer goes into the thread.
    let message = SendMessage { body: "lịch học?".into(), thread_root: Some(asked.id), ..Default::default() };
    lan.say_with(chat, message).await;
    assert_eq!(next(&mut on_lan, chat).await.thread_root, Some(asked.id));

    let known: Vec<BotCommand> = lan.get(&format!("/chats/{chat}/commands")).await;
    let known: Vec<_> = known.iter().map(|c| (c.bot.username.as_str(), c.name.as_str())).collect();
    assert_eq!(known, [("helper", "rules"), ("echo_1", "rules")]);
    let members: Vec<Member> = lan.get(&format!("/chats/{chat}/members")).await;
    assert_eq!(members.iter().filter(|m| m.user.bot).count(), 2);
    assert!(!lan.chat(chat).await.last_message.unwrap().sender.unwrap().name.is_empty());
}

#[tokio::test]
async fn a_private_bot_belongs_to_its_owner() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let bot =
        make(&ann, "mine_1", json!({ "welcome": "Hi {name}!", "replies": [{ "on": ["/x"], "say": ["y"] }] }))
            .await;
    assert_eq!((bot.public, bot.habits.daily, bot.user.bot), (false, 100, true));
    let me: Me = ann.get("/me").await;
    assert!(!me.user.bot);

    // Others cannot find it, write to it, add it or change it.
    let found: Vec<Account> = lan.get("/users?q=mine").await;
    assert!(found.is_empty());
    let direct = format!("/chats/direct/{}", bot.user.id);
    assert_eq!(lan.fails(Method::POST, &direct, json!({})).await.0, 403);
    let chat = lan.group("Lan’s", &[]).await;
    let members = json!({ "user_ids": [bot.user.id] });
    assert_eq!(lan.fails(Method::POST, &format!("/chats/{chat}/members"), &members).await.0, 403);
    let new = json!({ "kind": "group", "title": "x", "members": [bot.user.id] });
    assert_eq!(lan.fails(Method::POST, "/chats", new).await.0, 403);
    let path = format!("/bots/{}", bot.user.id);
    for (method, path) in [
        (Method::GET, path.clone()),
        (Method::PATCH, path.clone()),
        (Method::DELETE, path.clone()),
        (Method::POST, format!("{path}/key")),
    ] {
        assert_eq!(lan.fails(method, &path, json!({ "name": "Mine now" })).await.0, 404);
    }
    let card: BotCard = lan.get(&format!("{path}/card")).await;
    assert_eq!((card.owner.username.as_str(), card.commands.len()), ("ann_1", 0));
    // Nobody can sign in as a bot, and names belong to one account.
    let login = json!({ "username": "mine_1", "password": "mat-khau-dai-123" });
    assert_eq!(lan.fails(Method::POST, "/auth/login", login).await.0, 401);
    let taken = json!({ "username": "lan", "name": "Lan" });
    assert_eq!(ann.fails(Method::POST, "/bots", taken).await.1.code, "username_taken");
    let clash = json!({ "username": "ann_1" });
    assert_eq!(ann.fails(Method::PATCH, &path, clash).await.1.code, "username_taken");

    // Once it is public, everyone can.
    assert!(lan.get::<Vec<BotCard>>("/bots/public").await.is_empty());
    assert!(change(&ann, &bot, json!({ "public": true })).await.public);
    let shown: Vec<BotCard> = lan.get("/bots/public?q=MINE").await;
    assert_eq!((shown[0].user.id, shown[0].owner.id, shown[0].commands.len()), (bot.user.id, ann.id(), 1));
    assert!(lan.get::<Vec<BotCard>>("/bots/public?q=else").await.is_empty());
    assert!(ann.get::<Vec<BotCard>>("/bots/public").await.is_empty(), "my own are on another list");
    let found: Vec<Account> = lan.get("/users?q=mine").await;
    assert!(found[0].bot);
    let mut on_lan = lan.connect().await;
    let talk: Chat = lan.post(&direct, json!({})).await;
    assert_eq!(talk.kind, ChatKind::Direct);
    let hello = next(&mut on_lan, talk.id).await;
    assert!(hello.body.starts_with("Hi Nguyễn Lan!") && hello.body.contains("/x"), "{}", hello.body);
    lan.say(talk.id, "what is this?").await;
    assert!(next(&mut on_lan, talk.id).await.body.contains("/x"), "it says again what it can do");
    lan.say(talk.id, "/x").await;
    let answer = next(&mut on_lan, talk.id).await;
    assert_eq!((answer.body.as_str(), answer.reply_to), ("y", None));
    let last = lan.chat(talk.id).await;
    assert!(last.bots && last.peers_read_seq > 0 && last.peer.unwrap().bot);

    // There is nobody behind it who could pick up.
    let seat = json!({ "seat": Uuid::new_v4(), "video": false, "on": { "sound": true, "camera": false, "screen": false } });
    let (_, refused) = lan.fails(Method::POST, &format!("/chats/{}/call", talk.id), seat).await;
    assert!(refused.message.contains("Bots cannot take calls"), "{}", refused.message);
}

#[tokio::test]
async fn it_gets_a_username_from_its_name() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    for (name, username) in [
        ("Trợ lý lớp K19", "trolylopk19bot"),
        ("Trợ lý lớp K19", "trolylopk19bot2"),
        ("Botanik", "botanik"),
        ("🤖", "bot"),
    ] {
        let bot: Bot = ann.post("/bots", json!({ "name": name })).await;
        assert_eq!((bot.user.display_name.as_str(), bot.user.username.as_str()), (name, username));
    }
}

#[tokio::test]
async fn newcomers_are_welcomed() {
    let server = Server::start().await;
    let (ann, lan, minh) = (server.user("ann_1").await, server.user("lan").await, server.user("minh").await);
    let bot = make(&ann, "doorman", json!({ "welcome": "Chào {tên} đến với {nhóm}" })).await;
    let chat = ann.group("K19", &[]).await;
    let mut on_ann = ann.connect().await;
    add(&ann, chat, &bot).await;
    silence(&mut on_ann).await;
    ann.ok(Method::POST, &format!("/chats/{chat}/members"), json!({ "user_ids": [lan.id()] })).await;
    assert_eq!(next(&mut on_ann, chat).await.body, "Chào Nguyễn Lan đến với K19");
    let link: Invite = ann.post(&format!("/chats/{chat}/invite"), json!({})).await;
    minh.ok(Method::POST, &format!("/invites/{}", link.code), json!({})).await;
    assert_eq!(next(&mut on_ann, chat).await.body, "Chào Trần Minh đến với K19");

    // In a space it stands at the door, and is in every open channel.
    let new = json!({ "kind": "space", "title": "Campus", "members": [bot.user.id], "channels": [
        { "kind": "group", "title": "general" }, { "kind": "channel", "title": "News" },
    ] });
    let space: Chat = ann.post("/chats", new).await;
    let inside: Vec<Chat> = ann.get(&format!("/chats?space={}", space.id)).await;
    let channel = |title: &str| inside.iter().find(|c| c.title == title).unwrap();
    assert!(inside.iter().all(|c| c.member_count == 2));
    ann.ok(Method::POST, &format!("/chats/{}/members", space.id), json!({ "user_ids": [lan.id()] })).await;
    let hello = next(&mut on_ann, channel("general").id).await;
    assert_eq!(hello.body, "Chào Nguyễn Lan đến với general");

    // Where only admins write, it is quiet until it is one. It never becomes the owner.
    change(&ann, &bot, json!({ "habits": { "replies": [{ "on": ["ping"], "say": ["pong"] }] } })).await;
    let news = channel("News").id;
    ann.say(news, "ping").await;
    silence(&mut on_ann).await;
    let role = format!("/chats/{}/members/{}", space.id, bot.user.id);
    assert_eq!(ann.fails(Method::PATCH, &role, json!({ "role": "owner" })).await.0, 400);
    ann.ok(Method::PATCH, &role, json!({ "role": "admin" })).await;
    ann.say(news, "ping").await;
    assert_eq!(next(&mut on_ann, news).await.body, "pong");

    // When the last person leaves, the place is gone. Bots do not keep it.
    ann.ok(Method::DELETE, &format!("/chats/{}/members/{}", space.id, ann.id()), json!({})).await;
    assert_eq!(lan.chat(space.id).await.role, Role::Owner);
    lan.ok(Method::DELETE, &format!("/chats/{}/members/{}", space.id, lan.id()), json!({})).await;
    let left: Bot = ann.get(&format!("/bots/{}", bot.user.id)).await;
    assert_eq!(left.chats.iter().map(|c| c.id).collect::<Vec<_>>(), [chat]);
}

#[tokio::test]
async fn it_thinks_with_the_ai_of_its_owner() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let mind = json!({ "mind": { "instructions": "You know everything about pancakes" }, "daily": 3 });
    let bot = make(&ann, "cook", mind).await;
    let chat = ann.group("Kitchen", &[&lan]).await;
    add(&ann, chat, &bot).await;
    let mut on_lan = lan.connect().await;

    // Without a key it says so, and its owner can read why.
    lan.say(chat, "@cook hello").await;
    assert!(next(&mut on_lan, chat).await.body.contains("cannot think"));
    let mine: Bot = ann.get(&format!("/bots/{}", bot.user.id)).await;
    assert!(mine.trouble.unwrap().contains("not connected an AI"));

    connect_ai(&ann, "sk-good").await;
    lan.say(chat, "nobody means the bot here").await;
    silence(&mut on_lan).await;
    lan.say(chat, "@cook how many eggs?").await;
    let answer = next(&mut on_lan, chat).await;
    assert!(answer.body.starts_with("Beep! Nguyễn Lan writes to you: @cook how many eggs?"), "{}", answer.body);
    assert_eq!(answer.sender.unwrap().id, bot.user.id);
    assert!(answer.via.is_some());
    // Everybody watches it write.
    let public = |f: &ServerFrame| matches!(f, ServerFrame::Ai(a) if a.public_by.as_ref().is_some_and(|b| b.bot));
    assert!(on_lan.seen.iter().any(public));
    let mine: Bot = ann.get(&format!("/bots/{}", bot.user.id)).await;
    assert_eq!((mine.trouble, mine.answers_today), (None, 2));

    // It only reads what others say where that is allowed. What is meant for it still arrives.
    ann.ok(Method::PATCH, &format!("/chats/{chat}"), json!({ "ai_allowed": false })).await;
    let reply = SendMessage { body: "and milk?".into(), reply_to: Some(answer.id), ..Default::default() };
    lan.say_with(chat, reply).await;
    assert!(next(&mut on_lan, chat).await.body.ends_with("and milk? (1 read)"));

    // Its owner pays, so there is an end to it.
    lan.say(chat, "@cook and butter?").await;
    assert!(next(&mut on_lan, chat).await.body.contains("tomorrow"));
    lan.say(chat, "@cook please?").await;
    silence(&mut on_lan).await;
    let used: Vec<AiUsage> = ann.get("/ai/usage").await;
    assert_eq!(used.iter().map(|u| u.runs).sum::<i64>(), 2);
    assert!(lan.get::<Vec<AiUsage>>("/ai/usage").await.is_empty());
}

#[tokio::test]
async fn it_does_not_read_along_where_that_is_switched_off() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let bot = make(&ann, "helper", json!({ "replies": [{ "on": ["wifi", "/wifi"], "say": ["guest"] }] })).await;
    let chat = ann.group("Office", &[&lan]).await;
    add(&ann, chat, &bot).await;
    ann.ok(Method::PATCH, &format!("/chats/{chat}"), json!({ "ai_allowed": false })).await;
    let mut on_lan = lan.connect().await;
    lan.say(chat, "is the wifi down?").await;
    silence(&mut on_lan).await;
    for meant in ["/wifi", "@helper wifi?"] {
        lan.say(chat, meant).await;
        assert_eq!(next(&mut on_lan, chat).await.body, "guest", "{meant}");
    }
}

#[tokio::test]
async fn everybody_can_use_the_plugins_it_carries() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let bot = make(&ann, "games", json!({})).await;
    let plugins: Vec<PluginInfo> = ann.get("/plugins").await;
    let find = |name: &str| plugins.iter().find(|p| p.manifest.name == name).unwrap().id;
    let mut carried = bot.clone();
    for name in ["Dice", "Poll"] {
        let path = format!("/bots/{}/plugins/{}", bot.user.id, find(name));
        carried = ann.send(Method::PUT, &path, json!({ "grant": ["storage"] })).await;
    }
    assert_eq!(carried.plugins, [find("Dice"), find("Poll")]);
    assert!(
        ann.get::<Vec<PluginInfo>>("/plugins").await.iter().all(|p| p.install.is_none()),
        "only the bot has them"
    );

    let chat = ann.group("Game night", &[&lan]).await;
    add(&ann, chat, &bot).await;
    let known: Vec<BotCommand> = lan.speaking("vi").get(&format!("/chats/{chat}/commands")).await;
    assert!(known.iter().any(|c| c.name == "roll" && c.about == "Tung xúc xắc"));
    let mut on_lan = lan.connect().await;
    lan.say(chat, "/roll 2d6").await;
    let rolled = next(&mut on_lan, chat).await;
    assert!(rolled.body.contains('+') || rolled.card.is_some(), "{rolled:?}");
    assert_eq!(rolled.sender.unwrap().id, bot.user.id);
    lan.say(chat, "/poll Lunch? | Pizza | Sushi").await;
    let poll = next(&mut on_lan, chat).await;
    let press = |id: &str| json!({ "action": id });
    let action = serde_json::to_value(poll.card.unwrap()).unwrap().to_string();
    let vote = action.split("\"id\":\"").nth(1).or_else(|| action.split("\"action\":\"").nth(1));
    let vote = vote.unwrap().split('"').next().unwrap();
    for voter in [&ann, &lan] {
        voter.ok(Method::POST, &format!("/messages/{}/card", poll.id), press(vote)).await;
    }
    // What the plugin has to say about a mistake is an answer of the bot.
    lan.say(chat, "/poll").await;
    assert!(!next(&mut on_lan, chat).await.body.is_empty());

    let path = format!("/bots/{}/plugins/{}", bot.user.id, find("Dice"));
    let left: Bot = ann.send(Method::DELETE, &path, json!({})).await;
    assert_eq!(left.plugins, [find("Poll")]);
}

#[tokio::test]
async fn it_speaks_at_fixed_times() {
    let server = Server::start().await;
    let ann = server.user("ann_1").await;
    let bot = make(&ann, "clock", json!({})).await;
    let chat = ann.group("Team", &[]).await;
    let path = format!("/bots/{}/alarms", bot.user.id);
    let alarm = |body: &str, zone: &str, days: i32| json!({ "chat_id": chat, "body": body, "minute": 450, "days": days, "zone": zone });
    let zone = "Asia/Ho_Chi_Minh";
    assert_eq!(ann.fails(Method::POST, &path, alarm("x", zone, 127)).await.0, 400, "it is not there yet");
    add(&ann, chat, &bot).await;
    for wrong in [alarm("x", "Mars/Olympus", 127), alarm(" ", zone, 127), alarm("x", zone, 0)] {
        assert_eq!(ann.fails(Method::POST, &path, wrong).await.0, 400);
    }
    let set: Bot = ann.post(&path, alarm("Good morning, {group}", zone, 0b0011111)).await;
    let first = set.alarms[0].clone();
    let at = |ms: i64| chrono_like(ms + 7 * 3_600_000);
    let (weekday, minute) = at(first.next_at);
    assert!(weekday < 5 && minute == 450, "{weekday} {minute}");

    // Pretend that it is time.
    let mut on_ann = ann.connect().await;
    let mut db = PgConnection::connect(server.database_url()).await.unwrap();
    sqlx::query("update bot_alarms set next_at = now()").execute(&mut db).await.unwrap();
    assert_eq!(next(&mut on_ann, chat).await.body, "Good morning, Team");
    silence(&mut on_ann).await;
    let again: Bot = ann.get(&format!("/bots/{}", bot.user.id)).await;
    assert_eq!(again.alarms[0].next_at, first.next_at);
    // After a long night, yesterday's reminders are left out.
    sqlx::query("update bot_alarms set next_at = now() - interval '5 hours'").execute(&mut db).await.unwrap();
    silence(&mut on_ann).await;

    let one = format!("{path}/{}", first.id);
    let moved: Bot = ann.send(Method::PUT, &one, alarm("Later", zone, 0b1000000)).await;
    assert_eq!((moved.alarms[0].body.as_str(), at(moved.alarms[0].next_at).0), ("Later", 6));
    ann.ok(Method::DELETE, &one, json!({})).await;
    assert!(ann.get::<Bot>(&format!("/bots/{}", bot.user.id)).await.alarms.is_empty());
}

/// Day of the week from Monday, and minutes after midnight.
fn chrono_like(ms: i64) -> (i64, i64) {
    let minutes = ms / 60_000;
    // The first day of 1970 was a Thursday.
    ((minutes / 1_440 + 3) % 7, minutes % 1_440)
}

/// A program calls with its key instead of a cookie.
struct Program {
    http: reqwest::Client,
    base: String,
    key: String,
}

impl Program {
    async fn of(owner: &User, bot: &Bot) -> Self {
        let made: BotKey = owner.post(&format!("/bots/{}/key", bot.user.id), json!({})).await;
        Self { http: reqwest::Client::new(), base: owner.base.clone(), key: made.key }
    }

    async fn call(&self, method: Method, path: &str, body: Value) -> (u16, Value) {
        let request = self.http.request(method, format!("{}/api{path}", self.base)).bearer_auth(&self.key);
        let response = request.json(&body).send().await.unwrap();
        (response.status().as_u16(), response.json().await.unwrap_or_default())
    }

    async fn updates(&self, after: i64, wait: u64) -> Vec<Update> {
        let (status, list) =
            self.call(Method::GET, &format!("/bot/updates?after={after}&wait={wait}"), json!({})).await;
        assert_eq!(status, 200, "{list}");
        serde_json::from_value(list).unwrap()
    }
}

#[tokio::test]
async fn a_program_can_speak_for_it() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let bot = make(&ann, "robot", json!({})).await;
    let program = Program::of(&ann, &bot).await;
    let (_, me) = program.call(Method::GET, "/me", json!({})).await;
    let me: Me = serde_json::from_value(me).unwrap();
    assert_eq!((me.user.username.as_str(), me.user.bot), ("robot", true));

    // It learns where it is, and from then on hears everything the moment it happens.
    let chat = ann.group("Lab", &[&lan]).await;
    add(&ann, chat, &bot).await;
    let added = program.updates(0, 20).await;
    let News::Joined { person, .. } = &added[0].news else { panic!("{added:?}") };
    assert_eq!(person.id, bot.user.id);
    let last = added[0].id;
    let (heard, sent) = tokio::join!(program.updates(last, 20), async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        lan.say(chat, "hello robot").await
    });
    let News::Message { chat: place, message } = &heard[0].news else { panic!("{heard:?}") };
    assert_eq!((place.title.as_str(), message.id, heard.len()), ("Lab", sent.id, 1));
    assert_eq!(program.updates(last, 0).await, heard, "until it says that it has them");
    assert!(program.updates(heard[0].id, 0).await.is_empty());

    let mut on_lan = lan.connect().await;
    let messages = format!("/chats/{chat}/messages");
    let new = json!({ "client_id": Uuid::new_v4(), "body": "**beep**", "reply_to": sent.id });
    let (status, answer) = program.call(Method::POST, &messages, new).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(next(&mut on_lan, chat).await.body, "**beep**");
    let like = format!("/messages/{}/reactions/%F0%9F%91%8D", sent.id);
    assert_eq!(program.call(Method::PUT, &like, json!({})).await.0, 204);
    assert!(program.updates(0, 0).await.is_empty(), "it does not hear itself");

    // Where only people may read along, it gets what is meant for it and nothing else.
    ann.ok(Method::PATCH, &format!("/chats/{chat}"), json!({ "ai_allowed": false })).await;
    lan.say(chat, "between you and me").await;
    let meant = lan.say(chat, "@robot this is for you").await;
    let heard = program.updates(heard[0].id, 20).await;
    assert!(matches!(&heard[..], [Update { news: News::Message { message, .. }, .. }] if message.id == meant.id));
    for path in [messages.clone(), format!("/messages/{}", meant.id), format!("/messages/{}/thread", meant.id)] {
        assert_eq!(program.call(Method::GET, &path, json!({})).await.0, 403, "{path}");
    }
    let (_, chats) = program.call(Method::GET, "/chats", json!({})).await;
    assert!(chats[0]["title"] == "Lab" && chats[0]["last_message"].is_null(), "{chats}");
    ann.ok(Method::PATCH, &format!("/chats/{chat}"), json!({ "ai_allowed": true })).await;
    assert_eq!(program.call(Method::GET, &messages, json!({})).await.0, 200);

    // Everything else is closed, and so are chats where the bot is not.
    for (method, path) in [
        (Method::GET, "/users?q=lan".to_owned()),
        (Method::POST, format!("/chats/direct/{}", lan.id())),
        (Method::POST, "/me/password".to_owned()),
        (Method::DELETE, format!("/chats/{chat}")),
        (Method::GET, "/bots".to_owned()),
    ] {
        assert_eq!(program.call(method, &path, json!({})).await.0, 403, "{path}");
    }
    let elsewhere = lan.group("Private", &[]).await;
    assert_eq!(program.call(Method::GET, &format!("/chats/{elsewhere}/messages"), json!({})).await.0, 404);
    assert_eq!(ann.fails(Method::GET, "/bot/updates", json!({})).await.0, 403);

    // A new key replaces the old one, and without one the program is out.
    let newer = Program::of(&ann, &bot).await;
    assert_eq!(program.call(Method::GET, "/me", json!({})).await.0, 401);
    assert_eq!(newer.call(Method::GET, "/me", json!({})).await.0, 200);
    ann.ok(Method::DELETE, &format!("/bots/{}/key", bot.user.id), json!({})).await;
    assert_eq!(newer.call(Method::GET, "/me", json!({})).await.0, 401);
}

type Calls = Arc<Mutex<Vec<(String, String)>>>;

#[tokio::test]
async fn a_webhook_hears_and_answers() {
    async fn take(
        State(calls): State<Calls>,
        headers: HeaderMap,
        body: String,
    ) -> (axum::http::StatusCode, Json<Value>) {
        let signature = headers["x-hubbub-signature"].to_str().unwrap().to_owned();
        let broken = body.contains("fall over");
        calls.lock().await.push((signature, body));
        let status = if broken { 500 } else { 200 };
        (axum::http::StatusCode::from_u16(status).unwrap(), Json(json!({ "body": "Got it" })))
    }
    let calls = Calls::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/hook", listener.local_addr().unwrap());
    let router = Router::new().route("/hook", post(take)).with_state(calls.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let bot = make(&ann, "robot", json!({})).await;
    let chat = ann.group("Lab", &[&lan]).await;
    let path = format!("/bots/{}", bot.user.id);
    let hook = json!({ "webhook": address });
    assert_eq!(ann.fails(Method::PATCH, &path, &hook).await.0, 400, "a key comes first");
    let made: BotKey = ann.post(&format!("{path}/key"), json!({})).await;
    assert_eq!(change(&ann, &bot, hook).await.webhook, Some(address));

    let mut on_lan = lan.connect().await;
    add(&ann, chat, &bot).await;
    assert_eq!(next(&mut on_lan, chat).await.body, "Got it", "it knows that it is in a new chat");
    lan.say(chat, "are you there?").await;
    assert_eq!(next(&mut on_lan, chat).await.body, "Got it");
    let (signature, body) = calls.lock().await[1].clone();
    let update: Update = serde_json::from_str(&body).unwrap();
    assert!(matches!(update.news, News::Message { message, .. } if message.body == "are you there?"));
    // Whoever has the key can check that the call is real.
    assert_eq!(signature, sign(&made.key, &body));

    lan.say(chat, "fall over").await;
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(200)).await;
        if ann.get::<Bot>(&path).await.trouble.is_some() {
            break;
        }
    }
    let trouble = ann.get::<Bot>(&path).await.trouble.expect("its owner has to know");
    assert!(trouble.contains("500"), "{trouble}");
    assert_eq!(calls.lock().await.len(), 5, "it tries three times");
}

/// The way that docs/bots.md describes it.
fn sign(key: &str, body: &str) -> String {
    use aws_lc_rs::{digest, hmac};
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let secret = hex(digest::digest(&digest::SHA256, key.as_bytes()).as_ref());
    let signature = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()), body.as_bytes());
    format!("sha256={}", hex(signature.as_ref()))
}

#[tokio::test]
async fn two_servers_answer_once() {
    let first = Server::start().await;
    let second = Server::on(first.database_url(), |_| {}).await;
    let ann = first.user("ann_1").await;
    let lan = first.user("lan").await.through(&second);
    let bot = make(&ann, "counter", json!({ "replies": [{ "on": ["count"], "say": ["one more"] }] })).await;
    let chat = ann.group("Numbers", &[&lan]).await;
    add(&ann, chat, &bot).await;
    let mut on_ann = ann.connect().await;
    for n in 0..8 {
        if n % 2 == 0 {
            ann.say(chat, "count").await
        } else {
            lan.say(chat, "count").await
        };
    }
    for _ in 0..8 {
        next(&mut on_ann, chat).await;
    }
    silence(&mut on_ann).await;
    assert_eq!(ann.messages(chat).await.iter().filter(|m| m.body == "one more").count(), 8);
}

#[tokio::test]
async fn a_deleted_bot_leaves_its_words() {
    let server = Server::start().await;
    let (ann, lan) = (server.user("ann_1").await, server.user("lan").await);
    let bot = make(&ann, "short_1", json!({ "replies": [{ "on": ["hi"], "say": ["Hello"] }] })).await;
    let chat = ann.group("K19", &[&lan]).await;
    add(&ann, chat, &bot).await;
    let direct = format!("/chats/direct/{}", bot.user.id);
    let (trial, talk): (Chat, Chat) = (ann.post(&direct, json!({})).await, lan.post(&direct, json!({})).await);
    let mut on_lan = lan.connect().await;
    lan.say(chat, "hi").await;
    let said = next(&mut on_lan, chat).await;
    ann.ok(Method::DELETE, &format!("/bots/{}", bot.user.id), json!({})).await;
    on_lan
        .wait_event(
            "the bot leaving",
            |e| matches!(e, ChatEvent::MemberLeft { user_id, .. } if *user_id == bot.user.id),
        )
        .await;
    assert_eq!(lan.chat(chat).await.member_count, 2);
    let left = lan.message(chat, said.id).await;
    assert_eq!((left.body.as_str(), left.sender), ("Hello", None));
    // What it told others stays with them. The chat in which Ann tried it out is of no use any more.
    assert!(lan.chat(talk.id).await.peer.is_none());
    assert!(ann.get::<Vec<Chat>>("/chats").await.iter().all(|c| c.id != trial.id));
    assert!(ann.get::<Vec<Bot>>("/bots").await.is_empty());
    // Its name can be used again.
    make(&ann, "short_1", json!({})).await;
    let notes = lan.messages(chat).await;
    assert!(notes.iter().any(|m| matches!(&m.system, Some(SystemNote::Added { names, .. }) if names.len() == 1)));
}
