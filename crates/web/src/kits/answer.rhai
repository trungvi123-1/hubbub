//! name: Saved answer
//! name.vi: Câu trả lời có sẵn
//! icon: 📌
//! about: Posts a text you keep having to type
//! about.vi: Gửi ngay đoạn chữ bạn cứ phải gõ đi gõ lại
//! command: /answer

fn command(ctx) {
    #{ card: card([text(form().text)]) }
}
