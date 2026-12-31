//! name: Vote
//! name.vi: Bỏ phiếu
//! icon: 🗳️
//! about: Asks a question and counts the answers
//! about.vi: Đặt câu hỏi, ai cũng chọn được và thấy ngay kết quả
//! command: /vote [note]
//! command.vi: /vote [ghi chú]

fn command(ctx) {
    let form = form();
    let state = #{
        note: heading(ctx),
        items: form.items,
        show_names: form.names,
        votes: #{},
        names: #{},
        by: ctx.me.id,
        closed: false,
    };
    #{ card: view(state), state: state }
}

// A widget has its title in the form. A command can bring one along.
fn heading(ctx) {
    if ctx.args == "" { form().title ?? "" } else { ctx.args }
}

fn action(ctx) {
    let state = ctx.state;
    if state.closed {
        return #{ toast: tr("This vote is closed", #{ vi: "Đã chốt phiếu rồi" }) };
    }
    if ctx.action == "close" {
        if ctx.me.id != state.by {
            return #{ toast: tr("Only the person who started the vote can close it", #{ vi: "Chỉ người mở phiếu mới chốt được" }) };
        }
        state.closed = true;
        return #{ card: view(state), state: state };
    }
    // Pressing your own choice again takes the vote back.
    let toast = tr("You took your vote back", #{ vi: "Đã rút phiếu của bạn" });
    if state.votes[ctx.me.id] == ctx.action {
        state.votes.remove(ctx.me.id);
    } else {
        state.votes[ctx.me.id] = ctx.action;
        state.names[ctx.me.id] = ctx.me.name;
        let choice = state.items[parse_int(ctx.action)];
        toast = tr(`You picked ${choice}`, #{ vi: `Bạn chọn ${choice}` });
    }
    #{ card: view(state), state: state, toast: toast }
}

fn view(state) {
    let total = state.votes.len();
    let voters = [];
    for item in state.items { voters.push([]); }
    for id in state.votes.keys() {
        voters[parse_int(state.votes[id])].push(state.names[id]);
    }
    let best = 0;
    for names in voters {
        if names.len() > best { best = names.len(); }
    }

    let blocks = [];
    for (item, i) in state.items {
        let names = voters[i];
        let count = names.len();
        let detail = if state.show_names && count > 0 && count < 5 { join(names, ", ") } else { count.to_string() };
        blocks.push(meter(i, item, count, if total == 0 { 1 } else { total }, detail,
            state.closed && count > 0 && count == best));
    }
    if state.closed {
        blocks.push(text(tr(if total == 1 { "Closed with 1 vote" } else { `Closed with ${total} votes` }, #{ vi: `Đã chốt với ${total} phiếu` }), "good"));
    } else {
        blocks.push(text(switch total {
            0 => tr("Nobody has voted yet", #{ vi: "Chưa ai bỏ phiếu" }),
            1 => tr("1 person has voted", #{ vi: "1 người đã chọn" }),
            _ => tr(`${total} people have voted`, #{ vi: `${total} người đã chọn` }),
        }, "muted"));
        blocks.push(buttons([button("close", tr("Close the vote", #{ vi: "Chốt phiếu" }))]));
    }
    if state.note == "" { card(blocks) } else { card(state.note, blocks) }
}
