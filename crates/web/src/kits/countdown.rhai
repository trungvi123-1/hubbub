//! name: Countdown
//! name.vi: Đếm ngược
//! icon: ⏳
//! about: Tells how many days are left until a date
//! about.vi: Cho biết còn bao nhiêu ngày nữa là tới hẹn
//! command: /countdown

fn command(ctx) {
    let form = form();
    let date = form.date;
    let days = days_until(date);
    if form.yearly {
        // On to the next time it comes around.
        let year = parse_int(date.sub_string(0, 4));
        while days < 0 {
            year += 1;
            date = `${year}${form.date.sub_string(4)}`;
            days = days_until(date);
        }
    }
    let left = if days > 1 {
        tr(`${days} days to go`, #{ vi: `Còn ${days} ngày nữa` })
    } else if days == 1 {
        tr("Tomorrow!", #{ vi: "Ngày mai!" })
    } else if days == 0 {
        if form.text == "" { tr("Today!", #{ vi: "Hôm nay!" }) } else { form.text }
    } else if days == -1 {
        tr("That was yesterday", #{ vi: "Mới hôm qua thôi" })
    } else {
        tr(`${-days} days ago`, #{ vi: `Đã qua ${-days} ngày` })
    };
    if (form.title ?? "") == "" { return #{ card: card(left, [text(day(date), "muted")]) }; }
    #{ card: card(form.title, [text(`**${left}**`, "accent"), text(day(date), "muted")]) }
}
