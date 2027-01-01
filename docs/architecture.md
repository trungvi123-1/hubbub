# How Hubbub is built

One server program, one database, one web app, all in Rust. This page explains the decisions that are hard to guess from the code.

```
 browser (Leptos, WebAssembly)
    │  HTTP: everything a person does        ▲ WebSocket: everything that happens
    ▼                                        │
 hubbub-server (axum) ── LISTEN/NOTIFY ── hubbub-server ── …
    │            │              │
 PostgreSQL   S3 bucket     AI providers, plugin sandbox
```

## Shared between both ends

[`crates/protocol`](../crates/protocol) holds every type that travels, every limit and every rule both sides have to agree on: how messages are formatted, what a mention is, what a plugin may ask for. The server and the app use the same code, so they cannot drift apart. Change a field, and the compiler shows every place that has to follow.

## Realtime without gaps

Every chat numbers its events. When someone sends, edits, reacts or joins, the server writes the change and an event with the next number in one transaction, and PostgreSQL's `NOTIFY` tells the other servers once it is saved. Nobody can see a message that the database does not have.

A device remembers the last number it saw in every chat. When a number is missing, after a tunnel, a sleeping laptop or a restarted server, it asks `POST /api/sync` for what lies between. If that is too much, it loads the chat afresh. There is no separate path for "reconnected": catching up is always the same request.

Things that only matter now (typing, online, an AI answer growing word by word) travel the same way but have no number and are not saved.

Sending works offline. Messages wait in the browser with an id of their own, and the server recognizes that id, so trying again never posts twice.

## Spaces

A space is a chat in which nobody writes. Its channels are ordinary groups and channels that point to it, so threads, search, calls and everything else work in them without knowing about spaces.

Everybody in a space has a row in `chat_members` for each of its open channels. That is more rows than looking the space up each time, but it means that there is only one way to ask who may read a chat, and only one place that knows how far somebody has read. When people come and go, [`spaces.rs`](../crates/server/src/spaces.rs) changes all of these rows in one transaction, and it always locks the space before its channels, so that two people who join at the same moment do not wait for each other for ever.

## Several servers

A server keeps nothing that another one needs. Connections, presence and running AI answers are announced through PostgreSQL, so any number of servers can run side by side without Redis or a message queue. See [`bus.rs`](../crates/server/src/bus.rs).

The same goes for signing in with Google. What we asked Google, and who came back, travel in cookies that only the servers can open, so one server can finish what another one started. See [`google.rs`](../crates/server/src/google.rs).

## Files

[`storage.rs`](../crates/server/src/storage.rs) talks to anything that speaks S3, or to a folder. The device sends a file straight to the bucket if that is switched on, otherwise through the server. Then the server checks for itself what arrived. Photos are decoded, turned upright, freed of location data and given a small preview. Uploads that never became part of a message are deleted after a while.

Files above 8 MB travel in parts, three at a time. A part that got lost is sent again, so a broken connection costs seconds and not the whole file. A bucket collects them as a multipart upload, a folder as numbered files that are joined at the end. The message shows up at once and goes out when everything has arrived ([`parcels.rs`](../crates/web/src/state/parcels.rs)).

## Calls

Devices talk to each other directly with WebRTC, everybody with everybody, which is why eight are the limit. The server keeps a *seat* for every device in a call and passes on the few messages with which two of them find each other. A device says every 15 seconds that it is still there; a seat that goes silent is taken away, so a closed laptop does not stay in a call for ever. See [`calls.rs`](../crates/server/src/calls.rs) and, on the other side, [`calls/line.rs`](../crates/web/src/calls/line.rs): four fixed places for voice, camera, screen and the sound of the screen, so switching something on never needs a new round of negotiation.

When a direct line does not come about, or breaks, the two devices take the way through the server until there is one (again). Each of them keeps a second WebSocket open for that during a call, [`relay.rs`](../crates/server/src/relay.rs). It knows two things: *these seats get my packets*, and *tell this seat something*. Packets that a slow device cannot take in time are dropped, pictures before sound. Everything else happens in the app, in [`calls/`](../crates/web/src/calls):

- `detour.rs` decides who takes this way, sends and receives.
- `seal.rs` has the keys and the packets. Every packet is numbered, so a missing or repeated one is noticed.
- `pace.rs` finds out how much the network can carry. The others say a few times per second what they have got. When that falls behind, pictures get smaller, or stop for a moment, until the road is free again. Its tests simulate whole calls on narrow and uneven roads.
- `plain.rs` packs speech for browsers that have no encoder for it.
- [`studio.js`](../crates/web/static/studio.js) and [`sound.js`](../crates/web/static/sound.js) talk to the microphone, the camera, the loudspeaker and the encoders of the browser (WebCodecs, audio worklets). They are loaded with the first call.

## Hearing about things while Hubbub is closed

A small script stays behind in the browser ([`sw.js`](../crates/web/static/sw.js)). The server waits two seconds after a message, and whoever has read it on some device by then is left in peace. Everybody else gets a sealed note through the service of their browser ([`push.rs`](../crates/server/src/push.rs)). The same script keeps the app itself on the device, so it opens without a network.

## Secret chats

The server knows a secret chat as two sessions and a queue of sealed texts for each of them ([`secret.rs`](../crates/server/src/secret.rs)). Everything else happens in [`secret/`](../crates/web/src/secret) on the devices. All tabs of a browser share the same keys, so every step runs under a lock and is saved before anything leaves the device: a key that is used twice protects nothing.

## Later

Scheduled messages wait in a table of their own, where nobody else sees them. Every server looks once a second for those whose time has come and locks each one while it writes the message, so two servers never send the same one. From there on it is a message like any other. See [`later.rs`](../crates/server/src/later.rs).

## Large groups

From 200 members on, nobody is told who is typing, who has read what, and who comes and goes. From 1,000 on, only mentions ring. Events go to the members who are connected, not to all of them. The limits are in [`lib.rs`](../crates/protocol/src/lib.rs).

To give an idea: on one ordinary PC with 12 threads, with PostgreSQL and the pretend devices on the same machine, a group had 100,000 members. With 1,000 devices connected and 20 messages a second, half of the deliveries took less than 17 ms and 99 % less than 32 ms. With 5,000 devices connected and 5 messages a second it was 64 ms and 160 ms. These were short runs of eight seconds; a server on the internet adds the way there and back.

## Personal AI

A person's key is encrypted ([`vault.rs`](../crates/server/src/vault.rs)) and only opened for the moment of a request. There are two adapters: Claude through Anthropic's SDK, and everything else through the `chat/completions` format that nearly all providers and local servers understand.

Every use of AI is a *task* (answer a question, catch up, rewrite, write a plugin) with a prompt in [`prompts.rs`](../crates/server/src/ai/prompts.rs). The task decides what the AI may see, and the server collects that with the rights of the person asking. Answers stream to all of that person's devices, or to the whole chat for `/ai`. A run belongs to the server that started it; "Stop" finds it through the bus.

Addresses that people type in are resolved by [`outbound.rs`](../crates/server/src/outbound.rs), which refuses everything that leads into the private network.

## Plugins

A plugin is a function: *event and state in, card and state out*. It keeps nothing in memory between runs, so it works on any server, and a mistake in it cannot leave anything behind.

- Plugins run in [wasmi](https://github.com/wasmi-labs/wasmi), a WebAssembly interpreter, with a budget of instructions instead of a clock. The same input costs the same everywhere.
- Rhai scripts run inside that same sandbox, in a runner that is compiled into the server ([`crates/script-runner`](../crates/script-runner)). There is one sandbox to get right, not two.
- A plugin describes *what* is on a card: text, buttons, meters, boards. The app decides what it looks like. So every card fits light, dark and phone, and no plugin can put its own code into the page.
- When two people press at the same moment, both runs start from the same state. The slower one is repeated with the new state, so no vote gets lost.
- `ai`, `history` and `fetch` only work when the owner is the one pressing. Otherwise anyone could spend the owner's money by clicking a card.

## Bots

A bot is a row in `users` that nobody can sign in to. So it has a name, a picture and a place in chats like everybody else, and nearly all of the code does not have to know that bots exist.

A new message puts a line into the inbox of every bot in the chat, in the same transaction, and all servers are told. Whichever of them takes the line off (`for update skip locked`) does the work, so no answer comes twice, and what a server could not get to any more waits for the next one. Then [`work.rs`](../crates/server/src/bots/work.rs) goes through what the bot can do and stops at the first thing that fits: an answer its owner wrote down, a plugin it carries, its AI. Bots do not hear each other, or they would never stop talking.

Fixed times are kept as a time on the clock and a time zone. PostgreSQL works out when that is next, so a bot that says good morning at seven still does so after the clocks have changed.

A program behind a bot uses the same API as the app, with a key instead of a cookie. [`program.rs`](../crates/server/src/bots/program.rs) has the short list of what it may call. See [bots.md](bots.md).

## Widgets

There are two kinds, and both are made right in a chat, without anything to install.

The ready-made ones are cards, just like those of plugins. [`kits`](../crates/web/src/kits) turns a filled-in form into a script, and the server runs it without any permissions.

Everything else is a small web page that someone's AI wrote. The server never runs it. It keeps the source, one shared JSON object and one more for each person, and passes on what changes. Changes are steps on single keys (set, add, push, pull) that the server applies one after the other, so people who press at the same time do not undo each other; [`widget.rs`](../crates/protocol/src/widget.rs) has the rules for both ends.

- The page runs in [`frame.html`](../crates/server/src/frame.html), in a sandboxed frame without a network. That file also holds the `hubbub` object, which puts changes on the screen before the server has confirmed them.
- [`calls.rs`](../crates/web/src/screens/widget/calls.rs) is the other end: every function of `hubbub` with the right it needs and the question the person gets.
- A widget that is not sent yet is a *sketch*. It works like a real one, but what it keeps stays on the device.
- Browsers tend to run all widgets of a page in one process, where a loop that never ends would freeze every one of them. So [`loops.rs`](../crates/web/src/screens/widget/loops.rs) makes each loop look at the clock, and [`line.rs`](../crates/web/src/screens/widget/line.rs) finds the culprit when one hangs all the same.

## The web app

[Leptos](https://leptos.dev) with fine-grained signals: a new message creates one element, it does not compare the whole list. [`state/`](../crates/web/src/state) keeps the chats and applies events; [`screens/`](../crates/web/src/screens) draws them; [`ui/`](../crates/web/src/ui) has the parts they share. Styles are plain CSS with every color and distance in [`tokens.css`](../crates/web/style/tokens.css). `cargo xtask web` compiles, shrinks and compresses it all, gives the files names that change with their content, and the server carries them inside its own executable.

How things move is in [`motion.rs`](../crates/web/src/motion.rs) and [`motion.css`](../crates/web/style/motion.css). One page blends into the next with view transitions, and rows that change their place glide there. Only places and transparency are animated, because the browser can do that without working out the page again. Nobody has to wait for it either: whoever presses something meanwhile ends the movement, and the press counts for the new page. Nothing moves for people who asked their device for less movement. A chat draws its last messages first and the ones above them right after, so that it opens at once however long it is.

An app that stays open for days gets older than its server. When a connection starts, the server says which version it hands out. A page that is another one offers to reload, and does so by itself once nobody looks at it and nothing would be cut off.

## Texts in several languages

English texts in the code are the keys: `t!("Save")`, `t!("Delete {name}?", name)`, `tn!(count, "1 member", "{n} members")`. The macros check placeholders while compiling, and a test goes through the source and fails when a translation in [`locales/`](../locales) is missing, unused or has lost a placeholder. The server answers in the language of the request, so error messages match the app.

## Tests

- `crates/protocol`, `crates/web`, `crates/script-runner`: fast tests of the rules.
- `crates/server/tests/it`: every test starts a real server with a database of its own and talks to it over HTTP and WebSocket, several of them with two servers at once. The pretend AI in `crates/mock-llm` answers, refuses, breaks off or stalls on demand.
