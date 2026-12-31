//! name: AI button
//! name.vi: Nút AI của bạn
//! icon: ✨
//! about: Gives your AI the same instruction every time
//! about.vi: Giao cho AI của bạn đúng một việc quen thuộc
//! command: /ask [text]
//! command.vi: /ask [đoạn chữ]
//! action: run - AI button
//! action.vi: run - Nút AI
//! allow: ai

fn command(ctx) {
    if ctx.args == "" {
        let name = "`/" + ctx.command + "`";
        return #{ whisper: tr("Write the text right after " + name, #{ vi: "Viết đoạn chữ ngay sau " + name + " nhé" }) };
    }
    answer(ctx.args)
}

// Picked from the menu of a message.
fn message(ctx) {
    if ctx.text == "" { return #{ toast: tr("This message has no text", #{ vi: "Tin này không có chữ" }) }; }
    answer(ctx.text)
}

fn answer(words) {
    let form = form();
    let result = ai(form.text + "\n\nThe text:\n\"\"\"\n" + words + "\n\"\"\"");
    switch form.place {
        "me" => #{ whisper: result },
        "chat" => #{ text: result },
        _ => #{ draft: result },
    }
}
