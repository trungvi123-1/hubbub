# Widgets

A widget is a small web page that runs right inside a message. Everyone in the chat can use it, and nobody has to install anything. Most people never write one: they press the widget button, say what they want, and their AI builds it. This page is for that AI, and for everyone who would rather write or change a widget by hand.

```html
<!-- 🍕 What do we eat? -->
<style>
  #options { display: grid; gap: 6px; }
  #options button { display: flex; justify-content: space-between; gap: 12px; text-align: left; }
</style>
<h2>What do we eat?</h2>
<div id="options"></div>
<script>
  const options = ["Pizza", "Sushi", "Tacos"];
  hubbub.onChange(() => {
    document.getElementById("options").replaceChildren(...options.map(option => {
      const voters = hubbub.people.filter(person => person.data.choice === option);
      const button = document.createElement("button");
      if (hubbub.mine.choice === option) button.className = "primary";
      button.append(option, document.createElement("small"));
      button.lastChild.textContent = voters.map(person => person.name).join(", ");
      button.onclick = () => hubbub.saveMine({ choice: option });
      return button;
    }));
  });
</script>
```

## The page

- It is one piece of HTML: no `<html>`, `<head>` or `<body>`. Put `<style>` first, then what is on the page, then `<script>`, because the page already shows while the AI is still writing it.
- The first line is a comment with one emoji and a short name: `<!-- 🎡 Who pays? -->`. Both stand above the widget and in the chat list.
- Everything has to be in the page itself. There is no network: no libraries, fonts, pictures or data from other addresses. Draw with CSS, SVG or a canvas.
- Scripts are plain scripts, not modules. `await` only works inside an `async` function. A loop that runs for more than three seconds without a pause ends with an error.
- `localStorage`, `confirm()` and `prompt()` do not work. Keep things with `hubbub.save()` and ask on the page itself.
- A page can have 128 KB.

## Looks

The widget sits in a message that is 280 to 520 pixels wide, on phones as well as on computers. It gets as tall as its content, up to 640 pixels; beyond that it scrolls. Never use `vh` units or a fixed width.

The app already styles headings, text, links, buttons, fields, checkboxes, sliders and tables so that they fit in, in light and dark. Add only what your page needs on top. `class="primary"` makes a button stand out; use it for one button.

Use these variables instead of colors of your own. They follow the person’s theme:

| Variable | For |
|---|---|
| `--bg`, `--surface`, `--surface-2` | The background, and areas that stand out from it |
| `--text`, `--muted` | Text, and text that matters less |
| `--border` | Thin lines, where they are really needed. Areas look best told apart by `--surface`, without outlines around them |
| `--accent`, `--accent-soft` | Highlighted text, and a soft area behind it |
| `--primary`, `--on-primary` | A strong area, and the text on it |
| `--good`, `--warn`, `--bad` | Right, careful, wrong |
| `--c1` to `--c6` | Parts of a chart, a wheel, players. White is easy to read on all of them |
| `--radius`, `--font`, `--font-display`, `--font-mono` | Round corners, and the fonts of the app |

A canvas does not know variables: `hubbub.color("accent")` gives the value.

Keep it calm and clear: one purpose, few words, no title when the page explains itself, no box around everything (the message already is one), nothing that moves without a reason. Everything that can be pressed is at least 40 pixels tall.

## Who and where

These are there as soon as the script runs:

| | |
|---|---|
| `hubbub.me` | Who is looking: `{ id, name }` |
| `hubbub.owner`, `hubbub.isOwner` | Who sent the widget, and whether that is `me` |
| `hubbub.chat` | `{ id, title, kind }`, where `kind` is `"group"`, `"channel"`, `"direct"` or `"saved"` (only `me` is there) |
| `hubbub.message` | The message the widget answers: `{ id, author, text }`, or `null` |
| `hubbub.lang`, `hubbub.dark` | `"en"` or `"vi"`, and whether the theme is dark |

## Keeping things

The page runs separately for everyone who looks at it. What they should share has to be saved, and then everybody sees it within a moment.

| | |
|---|---|
| `hubbub.data` | What the widget keeps for everyone, an object that starts empty |
| `hubbub.save({ round: 2 })` | Sets some of it. Other keys stay as they are, `null` removes one |
| `hubbub.add("score", 1)` | Adds to a number |
| `hubbub.push("moves", move)`, `hubbub.pull("names", name)` | Adds an entry to a list, takes out every entry that is equal |
| `hubbub.mine`, `hubbub.saveMine({ choice: 1 })` | What the widget keeps for the person who is looking. Only they can change it |
| `hubbub.people` | Everyone who has something of their own: `[{ id, name, me, data }]` |
| `hubbub.onChange(draw)` | Calls `draw` now and whenever any of this changes |

- Draw the whole page from what is saved, inside `onChange`. Do not keep a second copy in variables; those are only for what nobody else has to see, such as an open tab.
- Votes, scores and answers belong in `mine`, so that nobody can change those of others. Count them with `hubbub.people`.
- When several people may press at the same time, use `add`, `push` and `pull`. Saving a number or list you read before would undo what others did meanwhile.
- Save because someone pressed something, never inside `onChange` and never on a timer. The app stops a widget that keeps saving by itself.
- `data` can hold 64 KB and `mine` 16 KB.

## The chat

All of these return a promise.

| | |
|---|---|
| `hubbub.messages({ limit, before, search })` | Messages of this chat, oldest first. `limit` is 50 unless you say otherwise, at most 1000. `before` is a message, `search` a text |
| `hubbub.onMessage(message => …)` | Calls you with every new message |
| `hubbub.members()` | `[{ id, name, username, role, online, me }]` |
| `hubbub.picture(file)` | A small version of a photo from this chat, as an address for `<img>` |
| `hubbub.send(text, { replyTo })` | Sends a message. The text can have `**bold**`, `_italic_`, lists and `@username` |
| `hubbub.sendPicture(canvas, { text })` | Sends a picture: a canvas, a `Blob` or a `data:` address |
| `hubbub.edit(message, text)`, `hubbub.remove(message)` | Changes or deletes a message, where the person is allowed to |
| `hubbub.react(message, "👍")`, `hubbub.react(message, "👍", false)` | Reacts, or takes it back |
| `hubbub.pin(message)`, `hubbub.pin(message, false)` | Pins, or unpins |
| `hubbub.forward(message)` | Lets the person pick a chat to forward it to |
| `hubbub.draft(text)` | Puts a text into the message field, for the person to change and send |
| `hubbub.show(message)` | Jumps to a message |

A message looks like this. Wherever a function takes one, its `id` is enough.

```js
{
  id, text, at,              // `at` is a time for `new Date(at)`
  author, authorId, mine,    // who wrote it, and whether that is `me`
  pinned, edited,
  replyTo,                   // { id, author, text } or null
  reactions,                 // [{ emoji, count, mine }]
  files                      // [{ id, name, kind, size }], where `kind` is "photo", "file" or "voice"
}
```

## The rest of the app

| | |
|---|---|
| `hubbub.ai(prompt)` | Asks the person’s own AI and returns its answer as text. It knows only what is in the prompt |
| `hubbub.chats()` | All their chats: `[{ id, title, kind, unread }]` |
| `hubbub.search(text)` | Messages from all their chats. Each also has `chat: { id, title }` |
| `hubbub.openChat(chat)`, `hubbub.openPerson(person)` | Goes to a chat, shows a profile |
| `hubbub.updateChat({ title, about, muted, pinned, archived })` | Changes this chat, or how the person sees it |
| `hubbub.createGroup({ title, people })` | Starts a group and opens it |
| `hubbub.look({ color, mode })` | Changes the look of the app. `color` is `"oxblood"`, `"teal"`, `"moss"`, `"indigo"`, `"violet"`, `"lotus"`, `"umber"` or `"graphite"`, `mode` is `"light"`, `"dark"` or `"auto"` |
| `hubbub.notify(text)` | Shows a short notice |
| `hubbub.open(url)` | Opens a page in a new tab |
| `hubbub.copy(text)` | Copies a text |

## Asking first

A widget can do only what the person who presses it may do themselves, and the app asks them first: before the widget reads messages or members, before it says or changes anything in their name, before it uses their AI. They see exactly what it is about to do. They can tell the app not to ask again for this widget.

- When they say no, the promise fails with an error whose `code` is `"refused"`. Show a line that says what is missing and a button to try again.
- The admins of a chat can forbid AI, plugins and widgets to read its messages. Then reading fails with the code `"ai_blocked"`, and `hubbub.message` is `null`.
- Read when the page needs it. Send, change or delete only right after a press: everyone who has the chat open runs the same script, so something that happens by itself would happen once for each of them.
- `save`, `saveMine` and everything under “Who and where” need no permission.

```html
<!-- 🏆 Who writes the most? -->
<style>
  li { display: grid; grid-template-columns: 7em 1fr 2.5em; align-items: center; gap: 8px; margin-top: 6px; }
  li i { height: 12px; border-radius: 6px; background: var(--c1); }
  ol { margin: 0 0 12px; padding: 0; }
</style>
<div id="result"><p>Reading the last messages…</p></div>
<script>
  const result = document.getElementById("result");

  async function count() {
    let messages;
    try {
      messages = await hubbub.messages({ limit: 500 });
    } catch (error) {
      result.innerHTML = `<p>${error.message}</p><button>Try again</button>`;
      result.querySelector("button").onclick = count;
      return;
    }
    const counts = new Map();
    for (const { author } of messages) counts.set(author, (counts.get(author) ?? 0) + 1);
    const top = [...counts].sort((a, b) => b[1] - a[1]).slice(0, 5);
    const list = document.createElement("ol");
    for (const [name, number] of top) {
      const line = document.createElement("li");
      const bar = document.createElement("i");
      bar.style.width = `${(number / top[0][1]) * 100}%`;
      line.append(name, bar, number);
      list.append(line);
    }
    const share = document.createElement("button");
    share.textContent = "Send the result";
    share.onclick = () => hubbub.send(top.map(([name, number], i) => `${i + 1}. **${name}**: ${number}`).join("\n"));
    result.replaceChildren(list, share);
  }
  count();
</script>
```

Names and messages come from other people. Put them on the page with `textContent` or `append`, never with `innerHTML`.
