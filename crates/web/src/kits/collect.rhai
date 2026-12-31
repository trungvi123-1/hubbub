//! name: Collect answers
//! name.vi: Gom câu trả lời
//! icon: 🧋
//! about: Everyone writes theirs, and it all ends up in one list
//! about.vi: Mỗi người ghi phần mình, tất cả gom về một danh sách
//! command: /collect [note]
//! command.vi: /collect [ghi chú]

const MOST = 50;

fn command(ctx) {
    let state = #{ note: heading(ctx), question: form().question, answers: [], by: ctx.me.id, closed: false };
    #{ card: view(state), state: state }
}

// A widget has its title in the form. A command can bring one along.
fn heading(ctx) {
    if ctx.args == "" { form().title ?? "" } else { ctx.args }
}

fn action(ctx) {
    let state = ctx.state;
    if state.closed {
        return #{ toast: tr("This list is closed", #{ vi: "Danh sách đã chốt" }) };
    }
    let at = -1;
    for (answer, i) in state.answers {
        if answer.id == ctx.me.id { at = i; }
    }
    switch ctx.action {
        "close" => {
            if ctx.me.id != state.by {
                return #{ toast: tr("Only the person who started the list can close it", #{ vi: "Chỉ người mở danh sách mới chốt được" }) };
            }
            state.closed = true;
        }
        "remove" => {
            if at < 0 { return #{ toast: tr("You have not written anything yet", #{ vi: "Bạn chưa ghi gì cả" }) }; }
            state.answers.remove(at);
        }
        _ => {
            let words = ctx.value;
            words.trim();
            if words == "" { return #{}; }
            if words.len() > 200 { words.truncate(200); }
            // Writing again replaces what you wrote before.
            if at >= 0 {
                state.answers[at].text = words;
            } else if state.answers.len() >= MOST {
                return #{ toast: tr("The list is full", #{ vi: "Danh sách đã đầy" }) };
            } else {
                state.answers.push(#{ id: ctx.me.id, name: ctx.me.name, text: words });
            }
        }
    }
    #{ card: view(state), state: state }
}

fn view(state) {
    let rows = [];
    let same = #{};
    for answer in state.answers {
        rows.push(fact(answer.name, answer.text));
        let key = answer.text.to_lower();
        if key in same { same[key].count += 1; } else { same[key] = #{ text: answer.text, count: 1 }; }
    }
    let count = rows.len();
    let blocks = [];
    if count == 0 {
        blocks.push(text(tr("Nothing here yet", #{ vi: "Chưa có gì cả" }), "muted"));
    } else {
        blocks.push(facts(rows));
    }
    if state.closed {
        // For whoever places the order: how often everything was asked for.
        let totals = [];
        for one in same.values() { totals.push(`${one.count} × ${one.text}`); }
        if totals.len() < count { blocks.push(text(join(totals, "\n"))); }
        blocks.push(text(if count == 1 {
            tr("Closed with 1 answer", #{ vi: "Đã chốt, 1 câu trả lời" })
        } else {
            tr(`Closed with ${count} answers`, #{ vi: `Đã chốt, ${count} câu trả lời` })
        }, "good"));
    } else {
        blocks.push(input("answer", state.question, tr("Add", #{ vi: "Thêm" })));
        blocks.push(buttons([
            button("remove", tr("Remove mine", #{ vi: "Xoá phần mình" })),
            button("close", tr("Close the list", #{ vi: "Chốt danh sách" })),
        ]));
    }
    if state.note == "" { card(blocks) } else { card(state.note, blocks) }
}
