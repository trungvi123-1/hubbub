//! name: To-do list
//! name.vi: Việc cần làm
//! icon: ✅
//! about: A shared list that everyone can tick off
//! about.vi: Danh sách việc chung, cả nhóm cùng đánh dấu
//! command: /todo [buy milk | book a table] - Make a to-do list
//! command.vi: /todo [mua sữa | đặt bàn] - Tạo danh sách việc
//! action: todo - Turn into a to-do list
//! action.vi: todo - Biến thành việc cần làm

fn command(ctx) {
    let items = [];
    for part in ctx.args.split("|") {
        part.trim();
        if part != "" { items.push(#{ text: part, done: false, by: "" }); }
    }
    if items.is_empty() {
        return #{ whisper: tr("Try `/todo Buy drinks | Book a table | Ask Ben to come`", #{
            vi: "Cách dùng: `/todo Mua nước | Đặt bàn | Rủ thêm người`",
        }) };
    }
    if items.len() > 30 { return #{ whisper: tr("30 items at most, please.", #{ vi: "Tối đa 30 việc nhé." }) }; }
    let state = #{ title: tr("To do", #{ vi: "Việc cần làm" }), items: items };
    #{ card: view(state), state: state }
}

fn message(ctx) {
    let items = [];
    for line in ctx.text.split("\n") {
        line.trim();
        if line != "" && items.len() < 30 {
            if line.len() > 200 { line.truncate(200); }
            items.push(#{ text: line, done: false, by: "" });
        }
    }
    if items.is_empty() { return #{ toast: tr("This message has no text", #{ vi: "Tin này không có chữ" }) }; }
    let title = tr(`To do from ${ctx.author}`, #{ vi: `Việc từ tin của ${ctx.author}` });
    let state = #{ title: title, items: items };
    #{ card: view(state), state: state }
}

fn action(ctx) {
    let state = ctx.state;
    if ctx.action == "add" {
        let value = ctx.value;
        value.trim();
        if value == "" { return #{}; }
        if state.items.len() >= 30 { return #{ toast: tr("The list is full", #{ vi: "Danh sách đã đầy" }) }; }
        state.items.push(#{ text: value, done: false, by: "" });
    } else {
        let i = parse_int(ctx.action);
        state.items[i].done = !state.items[i].done;
        state.items[i].by = if state.items[i].done { ctx.me.name } else { "" };
    }
    #{ card: view(state), state: state }
}

fn view(state) {
    let rows = [];
    let done = 0;
    for (item, i) in state.items {
        if item.done { done += 1; }
        rows.push(check(i, if item.by == "" { item.text } else { `${item.text} (${item.by})` }, item.done));
    }
    let all = state.items.len();
    card(state.title, [
        checklist(rows),
        input("add", tr("Add something", #{ vi: "Thêm việc" }), tr("Add", #{ vi: "Thêm" })),
        if done == all {
            text(tr("All done! 🎉", #{ vi: "Xong hết rồi! 🎉" }), "good")
        } else {
            text(tr(`${done} of ${all} done`, #{ vi: `Xong ${done}/${all}` }), "muted")
        },
    ])
}
