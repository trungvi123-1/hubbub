# Writing plugins for Hubbub

A plugin is **one script file**. The top of the file introduces it, the functions follow below. Write it yourself in the plugin studio, or describe what you want and let your AI write it.

```rust
//! name: Greeting
//! icon: 👋
//! about: Say hello with a button to wave back
//! command: /hello [name] - Greet someone

fn command(ctx) {
    let who = if ctx.args == "" { "everyone" } else { ctx.args };
    let state = #{ who: who, waves: 0 };
    #{ card: draw(state), state: state }
}

fn action(ctx) {
    let state = ctx.state;
    state.waves += 1;
    #{ card: draw(state), state: state }
}

fn draw(state) {
    card(`Hello ${state.who}!`, [
        text(`Waves so far: ${state.waves}`, "muted"),
        buttons([button("wave", "Wave back 👋", "accent")]),
    ])
}
```

## The introduction

Every line starts with `//!` and stands at the very top of the file.

| Field | Meaning |
| --- | --- |
| `name` | The plugin's name, up to 40 characters |
| `icon` | One emoji |
| `about` | One sentence that describes it, up to 160 characters |
| `command` | `/name [hint for the arguments] - Description`. Command names have lowercase letters a to z, digits and `_`. Repeat the line for more commands |
| `action` | `id - Label`. Adds an item to the menu of every message |
| `allow` | Permissions to ask for, separated by commas: `storage`, `ai`, `history`, `net:api.example.com` |

Ask only for permissions the plugin really needs. People see the list before they install it and can say no.

`name`, `about`, `command` and `action` can be repeated for another language by adding its code: `//! name.vi: Chào hỏi`, `//! command.vi: /hello [tên] - Chào ai đó`.

## The three functions Hubbub calls

- `fn command(ctx)`: someone typed a command. Has `ctx.command`, `ctx.args` (everything after the command's name) and `ctx.words` (a list of the words).
- `fn action(ctx)`: someone pressed something on a card. Has `ctx.action` (the id of the button, cell or line), `ctx.value` (what was typed, for input fields) and `ctx.state`.
- `fn message(ctx)`: someone picked the plugin from a message's menu. Has `ctx.action`, `ctx.text` and `ctx.author`.

Always there: `ctx.me` and `ctx.owner` (each with `id` and `name`), `ctx.is_owner`, `ctx.now` (milliseconds), `ctx.lang` (`"en"`, `"vi"`) and `ctx.chat` (`"direct"`, `"group"`, `"channel"`, `"saved"`, `"assistant"`).

`ctx.me` is whoever just pressed something, which may be someone else than the person who installed the plugin (`ctx.owner`).

## What to return

Return a string to send a message, or `#{ … }` with these fields and no others:

| Field | What happens |
| --- | --- |
| `text` | Sent as a message. Understands `**bold**`, `*italic*` and `` `code` `` |
| `card` | Sent as an interactive card. In `action` it redraws that same card |
| `state` | Data that stays with the card and comes back as `ctx.state` at the next press |
| `whisper` | A note only the caller sees, good for explaining how a command works |
| `draft` | Text to put in the message box without sending it |
| `toast` | A small notice that goes away by itself |

A plugin remembers nothing between two runs. Everything a card has to remember belongs in its `state`.

## Drawing cards

`card("Title", [block, block, …])`, where every block is one of these:

- `text("words")`, `text("words", tone)`
- `buttons([button("id", "Label"), button("id", "Label", tone)])`
- `meter("Label", value, max)`: a bar
- `meter("id", "Label", value, max, "detail", active)`: a bar that can be pressed
- `grid(columns, [cell("id", "X"), cell("id", "X", tone)])`: a board or calendar. A cell with the id `""` cannot be pressed
- `checklist([check("id", "Item", true)])`
- `input("id", "hint", "button label")`: an input field, what people type arrives in `ctx.value`
- `facts([fact("Label", "Value")])`: a table with two columns
- `divider()`

`tone` is one of `"normal"`, `"muted"`, `"accent"`, `"good"`, `"warn"`, `"bad"`. Limits: 40 blocks, 12 buttons in a row, 400 cells, 20 columns.

## Ready-made functions

- `random(1, 6)`, `pick(list)`, `shuffle(list)`, `join(list, ", ")`
- `day(ctx.now)` gives `31 Dec 2026`, `clock(ctx.now)` gives `19:30`, both in the caller's time zone
- `days_until("2027-01-01")` counts the days from the caller's today to a date, and goes below 0 once it has passed. `day("2027-01-01")` writes the date out
- `parse_money("$54.50")` gives `#{ amount: 5450, unit: "$" }`, or `()` when the text is not an amount. Amounts are whole numbers of the smallest unit: cents, or đồng
- `money(5450, "$")` gives `$54.50`
- `tr("Hello", #{ vi: "Xin chào" })` picks the text in the caller's language, and the first one when that language is missing. A card keeps the language it was made in
- `print(x)` writes to the log in the plugin studio

With a permission:

- `load("key")`, `load("key", default)`, `save("key", value)`: permission `storage`, up to 256 KB
- `ai("question")` gives the answer as a string: permission `ai`, uses the AI of whoever installed the plugin
- `history(20)` gives a list of `#{ author, text, at }`, oldest first: permission `history`, up to 50 messages
- `fetch("https://api.example.com/x")` gives JSON data or a string: permission `net:api.example.com`

`ai`, `history` and `fetch` only work when the person who installed the plugin is the one calling. When someone else presses something on the card they fail, so nobody spends another person's money or reads messages through them.

## The language

Scripts are written in [Rhai](https://rhai.rs/book/), which looks like JavaScript and Rust. What people often get wrong:

- Objects are written `#{ a: 1, b: "x" }`, lists `[1, 2]`. Reading a key that does not exist gives `()`.
- Declare variables with `let`. There is no `var`, `null`, `undefined`, `===`, `? :` or `=>` (except inside `switch`).
- Functions without a name are written `|x| x + 1`: `list.map(|x| x * 2)`, `list.filter(|x| x > 1)`.
- Put values into text with backticks: `` `Total ${total}` ``. Inside backticks, write a backtick as two. Line breaks written as `\n` only work in double quotes: `"one\ntwo"`.
- Loops: `for x in list`, `for (x, i) in list`, `for i in 0..10`, `while`.
- `if` gives a value: `let a = if x > 0 { "more" } else { "less" };`. `try { } catch { }` does not, so use `return` inside it.
- `string.trim()` changes the string itself and gives nothing back. `string.split(",")` gives a list. `string.sub_string(3)` starts at position 3.
- Length: `x.len()`. To a number: `parse_int("12")`, `parse_float("1.5")`. To a string: `x.to_string()`.
- Dividing two whole numbers gives a whole number. Use `x.to_float()` for fractions.
- These words cannot be names of variables or keys: `private`, `default`, `new`, `use`, `with`, `is`, `shared`, `match`, `case`, `null`, `package`, `super`, `exit`, `go`, `sync`, `async`.

## Limits of the sandbox

Every run may compute for about half a second and use 32 MB of memory. A run that goes beyond is stopped, and nothing else is affected. Scripts can be 32 KB at most.

## Rust and other languages

For speed or existing libraries, compile to WebAssembly and upload the `.wasm` file, up to 2 MB. See `crates/plugin-sdk` and the game in `examples/plugin-rust`. These plugins run in the same sandbox, with the same permissions.
