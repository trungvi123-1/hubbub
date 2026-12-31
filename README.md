<p align="center"><img src="crates/web/static/icon.svg" width="96" alt=""></p>

<h1 align="center">Hubbub</h1>

<p align="center">A chat app in Rust for people who bring their own AI.<br><a href="README.vi.md">Tiếng Việt</a></p>

Hubbub is an open-source chat server and web app. It has the speed and calm of a messenger like Telegram and the threads, channels and commands of a team chat like Slack. What makes it different: every person connects an AI of their own with their own API key, and anyone can add features with plugins, even without knowing how to program.

![A group chat with a private AI answer beside it](docs/images/chat.png)

<img src="docs/images/widget.png" width="560" alt="A wheel made right in the chat asks before it sends the result">

![The plugin studio with a plugin being tried out](docs/images/studio.png)

The pictures show made-up people, and the answer on the right comes from the pretend AI that Hubbub is tested with.

## What it does

**Chat.** Direct messages, groups and channels. Threads, replies, reactions, mentions, pins, edits, forwarding, drafts, voice messages, read receipts, typing and online status. Write now and let it go out later, or leave yourself a reminder. Files up to 2 GB, which pick up where they stopped when the connection breaks. Search with filters such as `from:@ann has:photo after:2026-12-01`. One inbox for everything that mentions you. All devices stay in sync, and a device that was offline catches up without gaps. Sign in with a username and password, or [with Google](docs/deploy.md#signing-in-with-google).

**Calls.** Voice and video for up to eight devices, with screen sharing, and you can go on chatting meanwhile. Sound and pictures go straight from device to device. In a call between two people, four little pictures prove that nobody listens in.

**Secret chats.** End-to-end encrypted between two devices, with messages and files that can vanish after they were read. The server passes on what it cannot open and then forgets it.

**On every device.** Install Hubbub from the browser and it works like any other app on phones and computers. It rings and shows new messages even while it is closed.

**Your own AI.** Connect Claude, OpenAI, Gemini, Groq, OpenRouter or any server that speaks the same language, such as Ollama. Every person uses their own key, so nobody pays for anybody else.

- `/ai question` answers in the chat for everyone, `/catchup` tells only you what you missed, `/suggest` drafts a reply.
- Ask about a chat in private, at its side. Answers point to the messages they come from.
- Fix, shorten, soften or translate what you are about to send. Translate what others wrote.
- Admins decide per chat whether AI, plugins and widgets may read along.

**Widgets.** Say what you need right in a chat, `/widget a wheel with all our names that picks who pays`, and your own AI builds it on the spot. You see it take shape, change it by asking, and send it once you like it. Everyone in the chat uses the same live widget and nobody installs anything. A widget can work with the chat too: read messages, reply, react, pin, send pictures, ask your AI. It asks you before it does any of that. Without an AI there are votes, sign-up lists, checklists, orders, countdowns, scoreboards and quizzes to fill in, and any message can become one: “Pizza, sushi or tacos?” turns into a vote with three answers.

**Plugins.** A plugin is one small file that adds commands, buttons and interactive cards. Seven come with Hubbub: polls, to-do lists, bill splitting, dice, five in a row, event sign-ups and quick translation. For your own, open the plugin studio and fill in a form, describe what you want and let your AI build it, or write it yourself in [Rhai](https://rhai.rs) or Rust. Every plugin runs in a WebAssembly sandbox with only the permissions you gave it.

**Files in the cloud.** Photos and files go to any S3-compatible storage: Amazon S3, Cloudflare R2, Backblaze B2, MinIO. Without one they stay on the server's disk.

**Your language, your look.** English and Vietnamese so far, eight colors, light and dark, bubbles or compact rows.

## Try it

You need [Docker](https://docs.docker.com/get-docker/).

```sh
cp .env.example .env       # then set POSTGRES_PASSWORD in it
docker compose up --build
```

Open <http://localhost:8080> and create an account. Then connect an AI under **Settings › Your AI**.

[docs/deploy.md](docs/deploy.md) explains how to put it on a server with HTTPS, cloud storage, calls across networks and backups.

## Work on it

You need [Rust](https://rustup.rs). The right version installs itself, and the first start downloads a PostgreSQL of its own for development.

```sh
cargo xtask dev            # everything on http://localhost:8080
cargo xtask test           # all tests, with a database just for them
cargo xtask web            # packs the web app into dist/ for a release build
```

| Folder | What is in it |
| --- | --- |
| [`crates/protocol`](crates/protocol) | Everything the server and the app have to agree on: messages, events, limits, texts |
| [`crates/server`](crates/server) | The server: axum, PostgreSQL, realtime, storage, AI, plugins |
| [`crates/web`](crates/web) | The app: Leptos compiled to WebAssembly, plain CSS |
| [`crates/script-runner`](crates/script-runner) | Runs Rhai plugins inside the sandbox |
| [`crates/plugin-sdk`](crates/plugin-sdk) | For plugins in Rust, with a game as an [example](examples/plugin-rust) |
| [`crates/mock-llm`](crates/mock-llm) | A pretend AI, so trying things out costs nothing: `cargo run -p hubbub-mock-llm` |
| [`plugins`](plugins) | The seven plugins that come with Hubbub |
| [`locales`](locales) | Translations |

[docs/architecture.md](docs/architecture.md) explains how the parts work together and why they are built that way. [docs/widgets.md](docs/widgets.md) is the guide to widgets, [docs/plugins.md](docs/plugins.md) the one to plugins.

## Add a language

Copy `locales/vi.json`, name it after the language, and translate the right-hand side. Then add the language to `Lang` in `crates/protocol/src/lang.rs`; the compiler points out what else is needed, and a test finds texts that are missing or have lost a placeholder.

## Not there yet

Apps in the app stores, secret chats with more than two devices, calls with more than eight, stickers, and polls or widgets in secret chats.

## License

[AGPL-3.0-or-later](LICENSE). Run it, change it, host it for others. Whoever offers a changed version over the network shares the changes.

To report a security problem, see [SECURITY.md](SECURITY.md).
