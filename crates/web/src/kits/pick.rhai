//! name: Random pick
//! name.vi: Chọn ngẫu nhiên
//! icon: 🎯
//! about: Lets chance decide between your choices
//! about.vi: Để may rủi chọn giúp trong danh sách của bạn
//! command: /pick

fn command(ctx) {
    let items = form().items;
    let state = #{ note: form().title ?? "", items: items, choice: pick(items), by: ctx.me.name, times: 1 };
    #{ card: view(state), state: state }
}

fn action(ctx) {
    let state = ctx.state;
    // Something else than last time, as long as there is something else.
    let others = [];
    for item in state.items {
        if item != state.choice { others.push(item); }
    }
    if !others.is_empty() { state.choice = pick(others); }
    state.by = ctx.me.name;
    state.times += 1;
    #{ card: view(state), state: state }
}

fn view(state) {
    let count = state.items.len();
    let how = if state.times == 1 {
        tr(`One of ${count}, picked for ${state.by}`, #{ vi: `Một trong ${count}, chọn cho ${state.by}` })
    } else {
        tr(`Pick number ${state.times}, for ${state.by}`, #{ vi: `Lần chọn thứ ${state.times}, cho ${state.by}` })
    };
    let blocks = [text(how, "muted"), buttons([button("again", tr("Pick again", #{ vi: "Chọn lại" }))])];
    if state.note == "" { return card(state.choice, blocks); }
    blocks.insert(0, text(`**${state.choice}**`, "accent"));
    card(state.note, blocks)
}
