//! name: Quiz
//! name.vi: Đố vui
//! icon: 🧠
//! about: The first right answer scores
//! about.vi: Ai trả lời đúng trước thì ghi điểm
//! command: /quiz

fn command(ctx) {
    let state = ask(#{ note: form().title ?? "", used: [], scores: #{}, names: #{} });
    #{ card: view(state), state: state }
}

// Draws a question that has not come up yet, and mixes wrong answers from the other lines with the right one.
fn ask(state) {
    let pairs = form().pairs;
    let left = [];
    for i in 0..pairs.len() {
        if !(i in state.used) { left.push(i); }
    }
    if left.is_empty() {
        state.used = [];
        for i in 0..pairs.len() { left.push(i); }
    }
    let at = pick(left);
    state.used.push(at);
    state.question = pairs[at][0];
    state.answer = pairs[at][1];
    let options = [state.answer];
    for pair in shuffle(pairs) {
        if options.len() < 4 && !(pair[1] in options) { options.push(pair[1]); }
    }
    state.options = shuffle(options);
    state.missed = [];
    state.winner = "";
    state.open = true;
    state
}

fn action(ctx) {
    let state = ctx.state;
    if ctx.action == "next" {
        if state.open { return #{}; }
        state = ask(state);
        return #{ card: view(state), state: state };
    }
    if !state.open {
        return #{ toast: tr("This question is over", #{ vi: "Câu này đã xong rồi" }) };
    }
    if ctx.action == "show" {
        state.open = false;
        return #{ card: view(state), state: state };
    }
    if ctx.me.id in state.missed {
        return #{ toast: tr("You only get one try per question", #{ vi: "Mỗi câu chỉ được đoán một lần" }) };
    }
    if state.options[parse_int(ctx.action)] != state.answer {
        state.missed.push(ctx.me.id);
        return #{ card: view(state), state: state, toast: tr("Not quite", #{ vi: "Chưa đúng rồi" }) };
    }
    state.open = false;
    state.winner = ctx.me.name;
    state.names[ctx.me.id] = ctx.me.name;
    state.scores[ctx.me.id] = (state.scores[ctx.me.id] ?? 0) + 1;
    #{ card: view(state), state: state }
}

fn view(state) {
    let blocks = if state.note == "" { [] } else { [text(`**${state.question}**`)] };
    if state.open {
        let choices = [];
        for (option, i) in state.options { choices.push(button(i, option)); }
        blocks.push(buttons(choices));
        let missed = state.missed.len();
        blocks.push(text(switch missed {
            0 => tr("The first right answer scores", #{ vi: "Ai đúng trước thì ghi điểm" }),
            1 => tr("1 wrong guess so far", #{ vi: "Đã có 1 người đoán sai" }),
            _ => tr(`${missed} wrong guesses so far`, #{ vi: `Đã có ${missed} người đoán sai` }),
        }, "muted"));
        blocks.push(buttons([button("show", tr("Show the answer", #{ vi: "Xem đáp án" }))]));
    } else {
        blocks.push(text(`**${state.answer}**`, "good"));
        if state.winner != "" {
            blocks.push(text(tr(`${state.winner} was first`, #{ vi: `${state.winner} trả lời đúng trước` }), "muted"));
        }
        blocks.push(buttons([button("next", tr("Next question", #{ vi: "Câu tiếp theo" }), "accent")]));
    }
    let table = [];
    for id in state.scores.keys() { table.push(#{ name: state.names[id], points: state.scores[id] }); }
    if !table.is_empty() {
        table.sort(|a, b| b.points - a.points);
        let rows = [];
        for one in table {
            if rows.len() < 20 { rows.push(fact(one.name, one.points)); }
        }
        blocks.push(divider());
        blocks.push(facts(rows));
    }
    card(if state.note == "" { state.question } else { state.note }, blocks)
}
