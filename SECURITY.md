# Security

## Reporting a problem

Please do not describe the problem in a public issue. Use **Report a vulnerability** under the *Security* tab of the repository, and say what an attacker could do and how to reproduce it. If you do not see that button, open an issue that only asks for a private way to get in touch.

## What Hubbub protects, and how

**Accounts.** Passwords are hashed with Argon2id. Sessions are random tokens in `HttpOnly`, `SameSite` cookies, and the database only has their hashes. Every session is listed under *Settings › Devices and sign-in* and can be ended there. Sign-in attempts are limited per address and per account.

**Google.** Where it is switched on, people can sign in with Google instead of a password. Hubbub uses the authorization code flow with PKCE, `state` and `nonce`, and each trip only counts in the browser that started it and for the account that was signed in. It recognizes people by the number Google has for them and never by their e-mail address, which can change hands, and it does not keep any Google tokens. Connecting Google to an account is one press and does not ask for the password again. That is a choice in favor of ease: someone else on a device that was left open could connect a Google account of their own. The owner sees it under *Settings › Devices and sign-in* and can disconnect it, and it does not let anyone change the password. Setting a first password takes a fresh sign-in with Google.

**API keys.** Before a key reaches the database it is encrypted with XChaCha20-Poly1305 and tied to the person and the row it belongs to, so a stolen database gives away nothing and a key cannot be moved to someone else. The app only ever sees the last characters. The master key lives outside the database, see [docs/deploy.md](docs/deploy.md).

**Messages and files.** The server checks membership on every single request, including live events, search, files and quotes. Messages are drawn as elements and never as HTML. Uploaded files are served as downloads, or as pictures after the server has decoded them itself.

**AI.** An AI sees a chat only when someone in it asks, only with that person's key (or, when they ask a bot, with the key of whoever made it), and never when the chat's admins have switched it off. Text from chats is marked as quoted material in the prompt. An answer can still be wrong or be talked into something, so nothing an AI writes has consequences by itself: it becomes a message, a draft or a plugin that a person then installs.

**Plugins.** Plugins run in WebAssembly with limits on time and memory. They have no files, no clock and no network of their own. Reading messages, using the AI, saving data and reaching a certain website are separate permissions, checked on the server at every call. A plugin only uses its owner's permissions when the owner is the one who pressed the button. Updates that want more permissions wait until you agree.

**Bots.** Nobody can sign in to a bot. A program speaks for it with a key of which the database only has the hash, and it can only read and write in the chats where the bot is: no new chats, no looking for people, no settings. Where the admins do not let AI and plugins read along, a bot gets what is meant for it (its commands, mentions and replies to it) and nothing else, and its program cannot fetch the rest. Everywhere else, assume that whoever made a bot can read what is said in the chats it is in, just like a person you add. Webhooks are signed, and their addresses go through the check described under *Your network*. When a bot thinks, it does so with the API key of its owner, who sets how many answers it gives a day.

**Widgets.** A widget is a page that someone in the chat made, usually with their AI, and it runs in the browser of everyone who looks at it. It gets a frame that counts as another site (`sandbox` without `allow-same-origin`), under rules that forbid every connection: no cookies, no storage, no requests, no pictures or scripts from anywhere. All it can do is send requests to the app around it. The app shows what a widget wants in words, asks before it reads or changes anything, and does it with the rights of the person who agreed. Deleting, editing, changing the chat and opening a page are asked about every time, and nothing is said in anyone’s name unless they have just pressed something in that widget. Where the admins do not let AI and plugins read along, widgets cannot either. People can read the code of every widget. Two things need no question: a widget knows the name of whoever looks at it, and it keeps data that everyone in the chat can see, so it can show who has looked. And like any message, it can try to talk someone into something.

**Secret chats.** Two devices agree on keys with Olm, the double ratchet that Matrix uses, in the audited [vodozemac](https://github.com/matrix-org/vodozemac) library. Keys and messages exist on these two devices only. The server passes on sealed messages and deletes them once they have arrived; it learns who writes to whom, when, and roughly how much. Files are sealed on the device with a key of their own that travels inside a message, and photos lose their location before. A server that lies could hand out keys of its own when a chat begins. That is what the sixty digits are for: if both devices show the same, nobody sits in between. What a browser keeps can be read by whoever has the unlocked device in their hands, so secret chats end with signing out.

**Calls.** Sound, video and shared screens are encrypted from device to device (DTLS-SRTP), and a relay only sees encrypted packets. Where no direct line is possible, the call goes through the server over a WebSocket, and the app encrypts it itself: two devices agree on a key with X25519, every device encrypts what it sends once with ChaCha20-Poly1305, and hands the key for that to each of the others under the key it shares with them. There is a new one as soon as somebody leaves. The server sees who sends how much to whom, and whether it is sound or a picture, so that sound can go first. Unlike what protects direct lines and secret chats, this part has not been audited by anybody else.

The server introduces the devices to each other, and a dishonest one could put itself in between. In a call between two people, both see four little pictures made from the keys of the call; each side commits to a random number before it learns the other one, so a server in the middle would have to be right by luck, once in sixteen million. People in a call can learn each other's internet address unless calls are sent through a relay, see [docs/deploy.md](docs/deploy.md#calls).

**Notifications.** What a notification says is sealed for the one device it is meant for (RFC 8291). The services of the browser makers that deliver it see when and to which device, but not what. Secret chats only say that there is something new.

**Your network.** Addresses that people enter themselves, for AI servers, plugins and the webhooks of bots, can only lead to public addresses unless `HUBBUB_ALLOW_PRIVATE_NETWORK` is on. The check sits in name resolution, so redirects and changing domains do not get around it.

## What it does not protect

Ordinary messages are encrypted on the way when you use HTTPS, but not end to end. Whoever runs the server and its database can read them. Use a secret chat for what nobody else may see.

Hubbub is a web app, so the code that encrypts secret chats comes from the server each time it is updated. That protects against a stolen database, a curious administrator and anybody on the way, but not against somebody who changes the app itself on the server.

A widget made in bad faith can keep the browser busy. Endless loops are stopped after three seconds, but there are other ways, and then the widgets on that page freeze until the tab is closed. The app does not start such a widget by itself again.
