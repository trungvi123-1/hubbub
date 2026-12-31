//! name: Scoreboard
//! name.vi: Bảng điểm
//! icon: 🏆
//! about: Press a name to give a point
//! about.vi: Bấm vào tên để cộng một điểm
//! command: /score [note]
//! command.vi: /score [ghi chú]

fn command(ctx) {
    let items = form().items;
    let points = [];
    for item in items { points.push(0); }
    let state = #{ note: heading(ctx), items: items, points: points, last: [] };
    #{ card: view(state), state: state }
}

// A widget has its title in the form. A command can bring one along.
fn heading(ctx) {
    if ctx.args == "" { form().title ?? "" } else { ctx.args }
}

fn action(ctx) {
    let state = ctx.state;
    if ctx.action == "undo" {
        if state.last.is_empty() { return #{ toast: tr("There is nothing to take back", #{ vi: "Chưa có điểm nào để rút lại" }) }; }
        let i = state.last.pop();
        state.points[i] -= 1;
    } else {
        let i = parse_int(ctx.action);
        state.points[i] += 1;
        state.last.push(i);
        if state.last.len() > 100 { state.last.remove(0); }
    }
    #{ card: view(state), state: state }
}

fn view(state) {
    let best = 0;
    for points in state.points {
        if points > best { best = points; }
    }
    let blocks = [];
    for (item, i) in state.items {
        let points = state.points[i];
        let ahead = points > 0 && points == best;
        blocks.push(meter(i, if ahead { `👑 ${item}` } else { item }, points, if best == 0 { 1 } else { best }, points, false));
    }
    if state.last.is_empty() {
        blocks.push(text(tr("Press a name to give a point", #{ vi: "Bấm vào tên để cộng một điểm" }), "muted"));
    } else {
        blocks.push(buttons([button("undo", tr("Take the last point back", #{ vi: "Rút lại điểm vừa cộng" }))]));
    }
    if state.note == "" { card(blocks) } else { card(state.note, blocks) }
}
