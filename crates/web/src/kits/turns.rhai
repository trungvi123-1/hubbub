//! name: Take turns
//! name.vi: Luân phiên
//! icon: 🔁
//! about: Knows whose turn it is, and who comes next
//! about.vi: Biết đang tới lượt ai và ai kế tiếp
//! command: /turn

const DAY = 86400000;

fn command(ctx) {
    let form = form();
    let people = form.items;
    let step = if form.every == "week" { 7 } else { 1 };
    let since = -days_until(form.date);
    let turn = if since < 0 { 0 } else { since / step };
    // How many days from today the turn after this one starts.
    let ahead = (turn + 1) * step - since;

    let now = people[turn % people.len()];
    let title = if since < 0 {
        tr(`${now} starts on ${day(form.date)}`, #{ vi: `${now} bắt đầu từ ${day(form.date)}` })
    } else if step == 7 {
        tr(`This week: ${now}`, #{ vi: `Tuần này: ${now}` })
    } else {
        tr(`Today: ${now}`, #{ vi: `Hôm nay: ${now}` })
    };
    let rows = [];
    for i in 0..4 {
        if i + 1 < people.len() {
            rows.push(fact(day(ctx.now + (ahead + i * step) * DAY), people[(turn + 1 + i) % people.len()]));
        }
    }
    #{ card: card(title, [text(tr("Up next", #{ vi: "Sau đó" }), "muted"), facts(rows)]) }
}
