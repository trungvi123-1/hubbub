//! name: Sign-up list
//! name.vi: Danh sách đăng ký
//! icon: ⚽
//! about: Shows who is in and how many places are left
//! about.vi: Cho biết ai tham gia và còn bao nhiêu chỗ
//! command: /signup [when and where]
//! command.vi: /signup [khi nào, ở đâu]

const MOST = 60;

fn command(ctx) {
    let state = #{ note: heading(ctx), places: form().places, people: [] };
    #{ card: view(state), state: state }
}

// A widget has its title in the form. A command can bring one along.
fn heading(ctx) {
    if ctx.args == "" { form().title ?? "" } else { ctx.args }
}

fn action(ctx) {
    let state = ctx.state;
    let at = -1;
    for (person, i) in state.people {
        if person.id == ctx.me.id { at = i; }
    }
    if ctx.action == "in" {
        if at >= 0 { return #{ toast: tr("You are on the list already", #{ vi: "Bạn có tên trong danh sách rồi" }) }; }
        if state.people.len() >= MOST { return #{ toast: tr("The list is full", #{ vi: "Danh sách đã đầy" }) }; }
        state.people.push(#{ id: ctx.me.id, name: ctx.me.name });
    } else {
        if at < 0 { return #{ toast: tr("You are not on the list", #{ vi: "Bạn chưa có tên trong danh sách" }) }; }
        state.people.remove(at);
    }
    #{ card: view(state), state: state }
}

fn view(state) {
    let inside = [];
    let waiting = [];
    for (person, i) in state.people {
        if state.places == 0 || i < state.places {
            inside.push(`${i + 1}. ${person.name}`);
        } else {
            waiting.push(person.name);
        }
    }
    let blocks = [];
    if inside.is_empty() {
        blocks.push(text(tr("Nobody yet. Will you be the first?", #{ vi: "Chưa có ai. Bạn mở hàng nhé?" }), "muted"));
    } else {
        blocks.push(text(join(inside, "\n")));
    }
    if state.places > 0 {
        let left = state.places - inside.len();
        blocks.push(meter(
            tr(`${inside.len()} of ${state.places} places taken`, #{ vi: `Đã có ${inside.len()}/${state.places} chỗ` }),
            inside.len(), state.places));
        if !waiting.is_empty() {
            blocks.push(text(tr(`Waiting for a place: ${join(waiting, ", ")}`, #{ vi: `Đang chờ chỗ: ${join(waiting, ", ")}` }), "warn"));
        } else if left == 0 {
            blocks.push(text(tr("Full. New names go on the waiting list", #{ vi: "Đã đủ. Ai đăng ký thêm sẽ vào danh sách chờ" }), "good"));
        }
    }
    blocks.push(buttons([
        button("in", tr("I’m in", #{ vi: "Mình tham gia" }), "accent"),
        button("out", tr("Take me off", #{ vi: "Bỏ tên mình" })),
    ]));
    if state.note == "" { card(blocks) } else { card(state.note, blocks) }
}
