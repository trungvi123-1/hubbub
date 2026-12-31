# Bots in Hubbub

A bot is in your chats like a person: it has a name and a picture, and it can be mentioned, added and removed. The difference is that it answers by itself.

## Make one without code

Press the robot at the bottom left, pick what the bot should be good at, and give it a name. On its page you decide the rest, and everything is saved while you type:

- **What it answers.** Write down words, separated by commas, and the answer. When a message contains one of the words, the bot answers. Capital letters and accents make no difference, so `giờ học` also fits `GIO HOC`. Several versions of an answer are picked from by chance.
- **Commands.** A word with a `/` in front, such as `/rules`, becomes a command. Everyone in the chat sees it after typing `/`.
- **When someone joins.** A welcome message. The blanks `{name}` and `{group}` are filled in.
- **Everything else.** Your AI can answer when somebody talks to the bot and nothing above fits. Tell it in your own words what it is there for and what it should know. It works with your API key, so you set how many answers it gives a day.
- **At fixed times.** The bot writes something at a time you pick, on the days you pick.
- **Plugins.** Everyone in its chats can use the plugins the bot carries, without installing anything.

Press “Talk to it” to try the bot alone, and “Add to a chat” to let it into a group, a channel or a whole space.

## When a bot answers

In a chat with the bot alone, it answers everything. In a group, it answers

- messages that contain its words, and commands it knows,
- messages that mention it (`@its_name`),
- replies to something it wrote, and its threads.

Bots never answer each other, and a bot only writes in a channel once it is an admin there. If the admins of a chat have switched off “Let AI, plugins and widgets read messages”, the bot only gets to see what is meant for it.

Only you can add your bot to chats, until you share it with everyone on the server. What it says costs nothing, except for the answers of your AI.

## For programmers

A program of yours can speak for the bot. Make a key on the bot’s page, under “For programmers”, and send it along with every call:

```sh
curl https://chat.example.com/api/me -H "Authorization: Bearer hubbub_bot_…"
```

This bot answers “ping” with “pong”:

```python
import uuid, requests

HUBBUB = "https://chat.example.com/api"
KEY = {"Authorization": "Bearer hubbub_bot_…"}
last = 0

while True:
    # Waits up to 50 seconds until something happens.
    news = requests.get(f"{HUBBUB}/bot/updates?after={last}&wait=50", headers=KEY).json()
    for update in news:
        last = update["id"]
        if update["type"] == "message" and "ping" in update["message"]["body"]:
            requests.post(
                f"{HUBBUB}/chats/{update['chat']['id']}/messages",
                headers=KEY,
                json={"client_id": str(uuid.uuid4()), "body": "pong", "reply_to": update["message"]["id"]},
            )
```

### What it hears

Updates have a growing `id` and a `type`. Asking for what comes after an `id` says that everything up to it has arrived. What nobody fetches is thrown away after a day.

| Type | What comes with it |
| --- | --- |
| `message` | `chat` (`id`, `title`, `kind`) and `message` (`id`, `body`, `sender`, `files`, `reply_to`, `thread_root` and more) |
| `joined` | `chat` and `person`. When the bot itself comes into a chat, the person is the bot |

The program hears the same messages that the bot would answer, and everything else that is said where the chat lets AI, plugins and widgets read along. The answers from the bot’s page go out as well, so leave that page empty if the program should do all the talking.

### What it can do

| Call | What it does |
| --- | --- |
| `GET /chats` | The chats the bot is in |
| `GET /chats/{id}/messages` | The latest messages. `before` and `after` with a `seq` turn the pages. Refused where the admins do not let AI read along |
| `POST /chats/{id}/messages` | Writes. Needs `client_id`, a UUID of your own: the same one twice writes only once. Then `body`, `reply_to`, `thread_root`, `files` |
| `PATCH /messages/{id}` | Changes the `body` of a message the bot wrote |
| `DELETE /messages/{id}` | Deletes a message |
| `PUT /messages/{id}/reactions/{emoji}` | Reacts. `DELETE` takes the reaction back |
| `GET /chats/{id}/members` | Who is in the chat |
| `POST /files` | Begins to upload a file, then `PUT` its content and `POST …/complete` |

Messages know **bold**, *italics*, `code`, lists and links. Everything else in the API is closed to bots: they cannot start chats, look for people or change settings.

### A webhook instead of asking

Set an address on the bot’s page, and Hubbub sends every update there with `POST`. Answer with `{"body": "pong"}` to write right away, or with nothing. Hubbub tries three times. If that does not work, the update is dropped and the bot’s page says why.

Whoever knows the address could call it too, so check the header `X-Hubbub-Signature`:

```python
import hashlib, hmac

def is_from_hubbub(key: str, body: bytes, header: str) -> bool:
    secret = hashlib.sha256(key.encode()).hexdigest().encode()
    expected = "sha256=" + hmac.new(secret, body, hashlib.sha256).hexdigest()
    return hmac.compare_digest(expected, header)
```
