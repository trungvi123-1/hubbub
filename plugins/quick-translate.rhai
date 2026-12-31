//! name: Quick translate
//! name.vi: Dịch nhanh
//! icon: 🌏
//! about: Translates what you type with your own AI and puts it in the message box
//! about.vi: Dịch câu bạn gõ bằng AI của bạn rồi điền sẵn vào ô soạn tin
//! command: /translate [fr See you tomorrow] - Translate into another language
//! command.vi: /translate [en Hẹn gặp lại bạn] - Dịch sang ngôn ngữ khác
//! allow: ai

fn command(ctx) {
    let names = #{
        en: "English", vi: "Vietnamese", es: "Spanish", fr: "French", de: "German", pt: "Portuguese",
        ja: "Japanese", ko: "Korean", zh: "Chinese", th: "Thai",
    };
    if ctx.words.len() < 2 {
        let codes = join(names.keys(), ", ");
        return #{ whisper: tr(`Try ``/translate fr See you tomorrow`` (${codes})`, #{
            vi: `Cách dùng: ``/translate en Hẹn gặp lại bạn`` (${codes})`,
        }) };
    }
    let target = names[ctx.words[0]];
    if target == () {
        return #{ whisper: tr(`I don’t know the language “${ctx.words[0]}”.`, #{
            vi: `Chưa biết ngôn ngữ “${ctx.words[0]}”.`,
        }) };
    }
    let text = ctx.args.sub_string(ctx.words[0].len());
    text.trim();
    let result = ai(`Translate this into ${target}. Return only the translation, no explanation.\n\n${text}`);
    #{ draft: result, toast: tr("Translated", #{ vi: "Đã dịch xong" }) }
}
