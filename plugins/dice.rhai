//! name: Dice
//! name.vi: Xúc xắc
//! icon: 🎲
//! about: Roll dice, or let chance decide for the group
//! about.vi: Tung xúc xắc hoặc chọn ngẫu nhiên giúp cả nhóm
//! command: /roll [2d6] - Roll dice
//! command.vi: /roll [2d6] - Tung xúc xắc
//! command: /pick [pizza, sushi, tacos] - Pick one at random
//! command.vi: /pick [phở, bún, cơm] - Chọn ngẫu nhiên một thứ

fn command(ctx) {
    if ctx.command == "pick" {
        let options = [];
        for part in ctx.args.split(",") {
            part.trim();
            if part != "" { options.push(part); }
        }
        if options.len() < 2 {
            return #{ whisper: tr("Try `/pick pizza, sushi, tacos`", #{ vi: "Cách dùng: `/pick phở, bún chả, cơm tấm`" }) };
        }
        let choice = pick(options);
        return tr(`Picked **${choice}** out of ${options.len()}`, #{
            vi: `Chọn **${choice}** trong ${options.len()} lựa chọn`,
        });
    }

    let dice = 1;
    let sides = 6;
    if ctx.args != "" {
        let parts = ctx.args.split("d");
        try {
            dice = parse_int(parts[0]);
            if parts.len() > 1 { sides = parse_int(parts[1]); }
        } catch {
            return #{ whisper: tr("Try `/roll` or `/roll 2d6` (2 dice with 6 sides each)", #{
                vi: "Cách dùng: `/roll` hoặc `/roll 2d6` (2 viên, mỗi viên 6 mặt)",
            }) };
        }
    }
    if dice < 1 || dice > 20 || sides < 2 || sides > 1000 {
        return #{ whisper: tr("Roll 1 to 20 dice with 2 to 1000 sides each.", #{
            vi: "Tung từ 1 đến 20 viên, mỗi viên 2 đến 1000 mặt nhé.",
        }) };
    }
    let total = 0;
    let faces = [];
    for i in 0..dice {
        let face = random(1, sides);
        faces.push(face);
        total += face;
    }
    if dice > 1 { return `${join(faces, " + ")} = **${total}**`; }
    tr(`Rolled **${total}**`, #{ vi: `Tung ra **${total}**` })
}
