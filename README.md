<div align="center">

<img src="crates/web/static/icon.svg" width="88" alt="">

# Hubbub

**The chat app where everyone brings their own AI.**<br>
Messenger and team chat in one, self-hosted, written in Rust from end to end.

[![CI](https://github.com/trungvi123-1/hubbub/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/trungvi123-1/hubbub/actions/workflows/ci.yml)
[![License: AGPL-3.0-or-later](https://img.shields.io/badge/license-AGPL--3.0--or--later-7b2a2a)](LICENSE)
[![Rust 1.101](https://img.shields.io/badge/rust-1.101-7b2a2a?logo=rust)](rust-toolchain.toml)

[Features](#features) · [Quick start](#quick-start) · [Configuration](#configuration) · [How it works](#how-it-works) · [Development](#development) · [Documentation](#documentation) · [Tiếng Việt](README.vi.md)

</div>

![A group chat, with a private answer from the reader's own AI beside it](docs/images/chat.png)

Hubbub is as quick and calm as a messenger, and has the threads, channels and commands of a team chat. Two things set it apart. Every person connects an AI of their own with their own API key, so nobody pays for anybody else. And anyone can add features to a chat, even without knowing how to program.

## Features

| Feature | What you get |
| --- | --- |
| **Chat** | Direct messages, groups and channels with threads, reactions, mentions, pins, edits, forwarding and voice messages |
| **Spaces** | A big group with a channel for every topic, under headings that you drag into order. Private channels for a few |
| **Search and inbox** | Filters such as `from:@ann has:photo after:2026-12-01`, and one place for everything that mentions you |
| **Your own AI** | Claude, OpenAI, Gemini, DeepSeek, Groq, OpenRouter, Ollama and anything else that speaks `chat/completions` |
| **Widgets** | Say what you need in the chat, and your AI builds it on the spot, live for everybody |
| **Plugins** | Commands, buttons and cards that run in a WebAssembly sandbox. Seven are included |
| **Bots** | They answer in your groups by themselves: with words you wrote down, with your AI, or at a time you picked. No code needed |
| **Calls** | Voice, video and screen sharing for up to eight devices, straight from device to device, or through your server when a network does not allow that |
| **Secret chats** | End-to-end encrypted between two devices, with messages that can vanish |
| **Files** | Up to 2 GB each. An upload goes on where it stopped when the connection breaks |
| **Later** | Messages that go out at a time you choose, and reminders for yourself |
| **On every device** | Installs from the browser on phones and computers, and rings while it is closed |
| **Sign-in** | Username and password, or [Google](docs/deploy.md#signing-in-with-google) |
| **Your look** | English and Vietnamese, eight colors, light and dark |

<table>
<tr>
<td width="33%"><img src="docs/images/phone-list.png" alt="The list of chats on a phone"></td>
<td width="33%"><img src="docs/images/phone-chat.png" alt="A chat with a voice message"></td>
<td width="33%"><img src="docs/images/phone-secret.png" alt="A secret chat in dark blue"></td>
</tr>
<tr>
<td align="center">All your chats</td>
<td align="center">Voice messages</td>
<td align="center">Secret chats</td>
</tr>
</table>

### A space for everything about one group

![A space with its channels on the left. In one of them, a bot answers when somebody asks for the homework](docs/images/space.png)

Start with a template for friends, a class or a team, or turn a group you already have into a space: everybody stays in, and nothing that was written gets lost. Whoever joins a space is in all of its open channels at once.

### Features that people add themselves

<img src="docs/images/widget.png" width="320" align="right" alt="A wheel with everybody's names, made in the chat, asks before it sends the result">

**A widget** lives in one message. Write `/widget a wheel with all our names that picks who pays`, watch it take shape, change it by asking, and send it once you like it. It can read messages, reply, react, pin or ask your AI, and it asks you before it does any of that. Without an AI there are votes, sign-up lists, checklists, countdowns and more to fill in.

**A plugin** adds a command to all your chats. Fill in a form, describe it to your AI, or write it yourself in [Rhai](https://rhai.rs) or Rust. It only gets the permissions you gave it.

**A bot** is in a group like a person. Write down that “homework” is answered with page 42, let it welcome whoever joins, or have it say good morning at seven. It can bring plugins along, so that nobody has to install them, and programmers can put a program of their own behind it.

Read more in the guides to [widgets](docs/widgets.md), [plugins](docs/plugins.md) and [bots](docs/bots.md).

### An AI for each person

- `/ai question` answers in the chat for everyone, `/catchup` tells only you what you missed, and `/suggest` drafts a reply.
- Ask about a chat in private, at its side. Answers point to the messages they come from.
- Fix, shorten, soften or translate what you are about to send, and translate what others wrote.
- Admins decide for each chat whether AI, plugins and widgets may read along.

<br clear="right">

### Calls and the plugin studio

<table>
<tr>
<td width="50%"><img src="docs/images/call.png" alt="A call between four people, one of them speaking"></td>
<td width="50%"><img src="docs/images/studio.png" alt="The plugin studio with things to pick, such as a vote, a checklist or a quiz"></td>
</tr>
<tr>
<td>Sound and pictures go from device to device and are encrypted. When two people talk, four little pictures that both of them see prove that nobody listens in.</td>
<td>In the plugin studio you pick what you need and fill in the blanks. What comes out works in all your chats, and you can offer it to everyone on your server.</td>
</tr>
</table>

*The people in the pictures are made up. The answer in the first one comes from a pretend AI.*

## Quick start

You need [Docker](https://docs.docker.com/get-docker/). The first build compiles everything, so give it a while.

```sh
git clone https://github.com/trungvi123-1/hubbub.git
cd hubbub
cp .env.example .env          # then set POSTGRES_PASSWORD in it
docker compose up --build
```

Open <http://localhost:8080> and create an account. To use AI, connect one under **Settings › Your AI**.

To let others in, put Hubbub behind HTTPS: browsers only allow the microphone, the camera, notifications and secret chats there. [docs/deploy.md](docs/deploy.md) shows how, together with cloud storage, calls between networks, sign-in with Google and backups.

## Configuration

Everything is set with environment variables. These are the ones that most servers need; [`.env.example`](.env.example) explains all of them.

| Variable | Default | What it does |
| --- | --- | --- |
| `HUBBUB_PUBLIC_URL` | `http://localhost:8080` | The address people type into their browser |
| `DATABASE_URL` | set by Docker Compose | PostgreSQL 15 or newer |
| `HUBBUB_SIGNUP_OPEN` | `true` | Whether strangers can create accounts |
| `HUBBUB_TRUST_PROXY` | `false` | Set it behind a reverse proxy |
| `HUBBUB_MASTER_KEY` | made at the first start | Encrypts people's API keys. Back it up |
| `HUBBUB_S3_BUCKET`, … | none | Keeps files in Amazon S3, Cloudflare R2, Backblaze B2, MinIO and the like |
| `HUBBUB_CALLS_THROUGH_SERVER` | `true` | Passes calls on when devices cannot reach each other directly |

## How it works

```mermaid
flowchart LR
    app["Web app<br>Leptos, WebAssembly"] -- "HTTP" --> server["hubbub-server<br>axum"]
    server -- "WebSocket" --> app
    server --- db[("PostgreSQL")]
    server --- files[("Disk or S3")]
    server --- ai["Each person's AI"]
    server --- box["Plugin sandbox<br>wasmi"]
    app <-. "calls, WebRTC" .-> other["Other devices"]
```

- **One executable** holds the server, the web app and the plugin sandbox. Next to it you need PostgreSQL and nothing else.
- **No gaps.** Every chat numbers its events, and they are saved together with the message. A device that was offline asks for the numbers it is missing.
- **Several servers** can run side by side without Redis or a message queue, because PostgreSQL carries the events between them.
- **Large groups.** In a load test on one ordinary PC, a group had 100,000 members with 1,000 devices connected. [The numbers and the conditions](docs/architecture.md#large-groups) are in the documentation.

[docs/architecture.md](docs/architecture.md) explains the decisions that are hard to guess from the code.

## Development

You need [Rust](https://rustup.rs). The right version installs itself, and the first start downloads a PostgreSQL just for development.

```sh
cargo xtask dev               # everything on http://localhost:8080
cargo xtask test              # all tests, with a database of their own
cargo run -p hubbub-mock-llm  # a pretend AI, so that trying things out costs nothing
```

| Folder | What is in it |
| --- | --- |
| [`crates/protocol`](crates/protocol) | What the server and the app have to agree on: messages, events, limits, texts |
| [`crates/server`](crates/server) | The server: axum, PostgreSQL, realtime, storage, AI, plugins |
| [`crates/web`](crates/web) | The app: Leptos compiled to WebAssembly, plain CSS |
| [`crates/script-runner`](crates/script-runner) | Runs Rhai plugins inside the sandbox |
| [`crates/plugin-sdk`](crates/plugin-sdk) | For plugins in Rust, with a game as an [example](examples/plugin-rust) |
| [`plugins`](plugins) | The plugins that come with Hubbub |
| [`locales`](locales) | Translations |

Bug reports, ideas and pull requests are welcome. Please run `cargo xtask test` before you send one.

**To add a language,** copy `locales/vi.json`, translate the right-hand side and add the language to `Lang` in `crates/protocol/src/lang.rs`. The compiler points out what else is needed, and a test finds texts that are missing.

## Documentation

| Guide | What is in it |
| --- | --- |
| [Deployment](docs/deploy.md) | HTTPS, Google, cloud storage, calls, notifications, backups |
| [Architecture](docs/architecture.md) | How the parts work together, and why they are built that way |
| [Widgets](docs/widgets.md) | Making small tools inside a chat |
| [Plugins](docs/plugins.md) | Writing commands and cards, with everything a plugin may ask for |
| [Bots](docs/bots.md) | Making one without code, and the interface for programs |
| [Security](SECURITY.md) | What Hubbub protects and how, and where to report a problem |

## Good to know

Hubbub is young, and nobody from outside has reviewed its security yet. Secret chats use [vodozemac](https://github.com/matrix-org/vodozemac), the audited library of the Matrix project, but the code around it is Hubbub's own.

Not there yet: apps in the app stores, secret chats with more than two devices, calls with more than eight, and stickers.

## License

[AGPL-3.0-or-later](LICENSE). Run it, change it, host it for others. Whoever offers a changed version over a network shares the changes.
