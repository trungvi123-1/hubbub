//! name: Greeting
//! icon: 👋
//! about: Say hello with a button to say hello back
//! command: /hello [name] - Greet someone

fn command(ctx) {
    let who = if ctx.args == "" { "everyone" } else { ctx.args };
    #{ card: view(who, []), state: #{ who: who, names: [] } }
}

fn action(ctx) {
    let state = ctx.state;
    if !(ctx.me.name in state.names) {
        state.names.push(ctx.me.name);
    }
    #{ card: view(state.who, state.names), state: state }
}

fn view(who, names) {
    let blocks = [text("Hello " + who + "!")];
    if names.len() > 0 {
        blocks.push(text("Said hello back: " + join(names, ", "), "muted"));
    }
    blocks.push(buttons([button("hello", "Say hello back", "accent")]));
    #{ blocks: blocks }
}
