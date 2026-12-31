//! name: Chào hỏi
//! icon: 👋
//! about: Gửi một lời chào kèm nút chào lại
//! command: /hello [tên] - Chào ai đó

fn command(ctx) {
    let who = if ctx.args == "" { "cả nhà" } else { ctx.args };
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
    let blocks = [text("Chào " + who + "!")];
    if names.len() > 0 {
        blocks.push(text("Đã chào lại: " + join(names, ", "), "muted"));
    }
    blocks.push(buttons([button("hello", "Chào lại", "accent")]));
    #{ blocks: blocks }
}
