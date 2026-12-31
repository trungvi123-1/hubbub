//! name: Split the bill
//! name.vi: Chia tiền
//! icon: 🧾
//! about: Share a bill evenly and keep track of who has paid
//! about.vi: Chia hoá đơn đều cho mọi người và theo dõi ai đã trả
//! command: /split [$54 Ann, Ben, Chloe] - Share an amount evenly
//! command.vi: /split [540k Lan, Minh, Vĩ] - Chia đều một khoản tiền

fn command(ctx) {
    let usage = tr("Try `/split $54 Ann, Ben, Chloe` or `/split $54 4 people`", #{
        vi: "Cách dùng: `/split 540k Lan, Minh, Vĩ` hoặc `/split 1tr2 4 người`",
    });
    if ctx.words.is_empty() { return #{ whisper: usage }; }
    let bill = parse_money(ctx.words[0]);
    if bill == () || bill.amount <= 0 { return #{ whisper: usage }; }

    let rest = ctx.args.sub_string(ctx.words[0].len());
    rest.trim();
    let people = [];
    // "4 people": no names yet, so number them.
    let count = 0;
    if !rest.contains(",") {
        for word in ctx.words.extract(1) {
            if count == 0 {
                try { count = parse_int(word); } catch {}
            }
        }
    }
    if count > 30 { return #{ whisper: tr("30 people at most, please.", #{ vi: "Tối đa 30 người nhé." }) }; }
    if count > 0 {
        for i in 1..=count { people.push(tr(`Person ${i}`, #{ vi: `Người ${i}` })); }
    } else {
        for name in rest.split(",") {
            name.trim();
            if name != "" { people.push(name); }
        }
    }
    if people.len() < 2 { return #{ whisper: usage }; }
    if people.len() > 30 { return #{ whisper: tr("30 people at most, please.", #{ vi: "Tối đa 30 người nhé." }) }; }

    // Amounts are whole cents, so nothing gets lost. Round up, and to full thousands in đồng: nobody has smaller notes.
    let share = (bill.amount + people.len() - 1) / people.len();
    if bill.unit == "đ" && share >= 1000 { share = (share + 999) / 1000 * 1000; }
    // Whoever typed the command has paid the bill, so their share is settled.
    let paid = [];
    let me = " " + ctx.me.name + " ";
    for (name, i) in people {
        if paid.is_empty() && me.contains(" " + name + " ") { paid.push(i); }
    }
    let state = #{ total: bill.amount, unit: bill.unit, share: share, people: people, paid: paid, by: ctx.me.name };
    #{ card: view(state), state: state }
}

fn action(ctx) {
    let state = ctx.state;
    let who = parse_int(ctx.action);
    if state.paid.contains(who) {
        state.paid.retain(|p| p != who);
    } else {
        state.paid.push(who);
    }
    #{ card: view(state), state: state }
}

fn view(state) {
    let items = [];
    for (name, i) in state.people {
        items.push(check(i, `${name}: ${money(state.share, state.unit)}`, state.paid.contains(i)));
    }
    let paid = state.paid.len();
    let everyone = state.people.len();
    let status = if paid == everyone {
        text(tr("All paid, thank you! 🎉", #{ vi: "Đủ tiền rồi, cảm ơn cả nhà! 🎉" }), "good")
    } else {
        let missing = money((everyone - paid) * state.share, state.unit);
        text(tr(`${missing} still missing`, #{ vi: `Còn thiếu ${missing}` }), "warn")
    };
    let total = money(state.total, state.unit);
    card(tr(`Split ${total}`, #{ vi: `Chia ${total}` }), [
        text(tr(`${state.by} paid the bill. Tick a name once their share has arrived.`, #{
            vi: `${state.by} đã trả trước. Bấm vào tên khi ai đó chuyển khoản xong.`,
        }), "muted"),
        checklist(items),
        meter(tr(`${paid} of ${everyone} shares collected`, #{ vi: `Đã gom ${paid}/${everyone} phần` }), paid, everyone),
        status,
    ])
}
