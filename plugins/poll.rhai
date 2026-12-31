//! name: Poll
//! name.vi: Bình chọn
//! icon: 📊
//! about: Ask the group. Everyone can vote and change their mind
//! about.vi: Hỏi ý cả nhóm, ai cũng bấm chọn và đổi ý được
//! command: /poll [question | option 1 | option 2] - Start a poll
//! command.vi: /poll [câu hỏi | lựa chọn 1 | lựa chọn 2] - Tạo bình chọn

fn command(ctx) {
    let parts = ctx.args.split("|").map(|p| { p.trim(); p }).filter(|p| p != "");
    if parts.len() < 3 {
        return #{ whisper: tr("Try `/poll What’s for lunch? | Pizza | Sushi | Tacos`", #{
            vi: "Cách dùng: `/poll Trưa ăn gì? | Phở | Bún chả | Cơm tấm`",
        }) };
    }
    if parts.len() > 11 {
        return #{ whisper: tr("A poll can have 10 options at most.", #{ vi: "Tối đa 10 lựa chọn thôi nhé." }) };
    }
    let state = #{
        question: parts[0],
        options: parts.extract(1),
        votes: #{},
        by: ctx.me.id,
        closed: false,
    };
    #{ card: view(state), state: state }
}

fn action(ctx) {
    let state = ctx.state;
    if ctx.action == "close" {
        if ctx.me.id != state.by {
            return #{ toast: tr("Only the person who started the poll can close it", #{ vi: "Chỉ người tạo mới chốt được" }) };
        }
        state.closed = true;
        return #{ card: view(state), state: state };
    }
    if state.closed {
        return #{ toast: tr("This poll is closed", #{ vi: "Bình chọn đã chốt" }) };
    }
    // Pressing your own choice again takes the vote back. Everyone shares the card, so only this toast shows you
    // what you picked.
    let toast = tr("You took your vote back", #{ vi: "Đã rút phiếu của bạn" });
    if state.votes[ctx.me.id] == ctx.action {
        state.votes.remove(ctx.me.id);
    } else {
        state.votes[ctx.me.id] = ctx.action;
        let choice = state.options[parse_int(ctx.action)];
        toast = tr(`You picked ${choice}`, #{ vi: `Bạn chọn ${choice}` });
    }
    #{ card: view(state), state: state, toast: toast }
}

fn votes(n) {
    tr(if n == 1 { "1 vote" } else { `${n} votes` }, #{ vi: `${n} phiếu` })
}

fn view(state) {
    let total = state.votes.len();
    let counts = [];
    let best = 0;
    for i in 0..state.options.len() {
        let count = 0;
        for choice in state.votes.values() {
            if choice == i.to_string() { count += 1; }
        }
        counts.push(count);
        if count > best { best = count; }
    }

    let blocks = [];
    for (option, i) in state.options {
        let count = counts[i];
        let percent = if total == 0 { 0 } else { count * 100 / total };
        blocks.push(meter(i, option, count, if total == 0 { 1 } else { total },
            `${votes(count)}, ${percent}%`, state.closed && count > 0 && count == best));
    }
    if state.closed {
        blocks.push(text(tr(`Closed with ${votes(total)}`, #{ vi: `Đã chốt với ${votes(total)}` }), "good"));
    } else {
        blocks.push(text(switch total {
            0 => tr("Nobody has voted yet", #{ vi: "Chưa ai bỏ phiếu" }),
            1 => tr("1 person has voted", #{ vi: "1 người đã chọn" }),
            _ => tr(`${total} people have voted`, #{ vi: `${total} người đã chọn` }),
        }, "muted"));
        blocks.push(buttons([button("close", tr("Close the poll", #{ vi: "Chốt kết quả" }))]));
    }
    card(state.question, blocks)
}
