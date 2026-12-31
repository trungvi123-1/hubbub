//! name: Checklist
//! name.vi: Danh sách việc
//! icon: ✅
//! about: Steps or things that everyone ticks off together
//! about.vi: Các bước hay món đồ để cả nhóm cùng đánh dấu
//! command: /steps [note]
//! command.vi: /steps [ghi chú]

fn command(ctx) {
    let steps = [];
    for item in form().items { steps.push(#{ text: item, by: "" }); }
    let state = #{ note: heading(ctx), steps: steps };
    #{ card: view(state), state: state }
}

// A widget has its title in the form. A command can bring one along.
fn heading(ctx) {
    if ctx.args == "" { form().title ?? "" } else { ctx.args }
}

fn action(ctx) {
    let state = ctx.state;
    let i = parse_int(ctx.action);
    state.steps[i].by = if state.steps[i].by == "" { ctx.me.name } else { "" };
    #{ card: view(state), state: state }
}

fn view(state) {
    let rows = [];
    let done = 0;
    for (step, i) in state.steps {
        if step.by != "" { done += 1; }
        rows.push(check(i, if step.by == "" { step.text } else { `${step.text} (${step.by})` }, step.by != ""));
    }
    let all = state.steps.len();
    let blocks = [checklist(rows)];
    if done == all {
        blocks.push(text(tr("All done! 🎉", #{ vi: "Xong hết rồi! 🎉" }), "good"));
    } else {
        blocks.push(text(tr(`${done} of ${all} done`, #{ vi: `Xong ${done}/${all}` }), "muted"));
    }
    if state.note == "" { card(blocks) } else { card(state.note, blocks) }
}
