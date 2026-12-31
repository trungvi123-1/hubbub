//! name: Who’s in?
//! name.vi: Điểm danh
//! icon: 🙋
//! about: Invite the group and see at once who comes and who can’t
//! about.vi: Rủ cả nhóm và biết ngay ai đi, ai bận
//! command: /rsvp [tonight 7 pm at Luigi’s] - Invite everyone
//! command.vi: /rsvp [19h tối nay, cà phê Lặng] - Rủ mọi người

fn command(ctx) {
    if ctx.args == "" {
        return #{ whisper: tr("Try `/rsvp Tonight 7 pm at Luigi’s`", #{ vi: "Cách dùng: `/rsvp 19h tối nay, cà phê Lặng`" }) };
    }
    let state = #{ what: ctx.args, answers: #{}, names: #{} };
    #{ card: view(state), state: state }
}

fn action(ctx) {
    let state = ctx.state;
    if state.answers[ctx.me.id] == ctx.action {
        state.answers.remove(ctx.me.id);
    } else {
        state.answers[ctx.me.id] = ctx.action;
        state.names[ctx.me.id] = ctx.me.name;
    }
    #{ card: view(state), state: state }
}

fn row(state, answer, label) {
    let names = [];
    for id in state.answers.keys() {
        if state.answers[id] == answer { names.push(state.names[id]); }
    }
    let nobody = tr("nobody yet", #{ vi: "chưa có ai" });
    fact(`${label} (${names.len()})`, if names.is_empty() { nobody } else { join(names, ", ") })
}

fn view(state) {
    card(state.what, [
        facts([
            row(state, "yes", tr("Coming", #{ vi: "Đi" })),
            row(state, "maybe", tr("Maybe", #{ vi: "Chưa chắc" })),
            row(state, "no", tr("Can’t come", #{ vi: "Bận" })),
        ]),
        buttons([
            button("yes", tr("I’m in", #{ vi: "Mình đi" }), "accent"),
            button("maybe", tr("Maybe", #{ vi: "Chưa chắc" })),
            button("no", tr("Can’t make it", #{ vi: "Bận mất rồi" })),
        ]),
    ])
}
