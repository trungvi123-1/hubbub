//! Keeps endless loops from freezing the widgets.
//!
//! Browsers tend to run all widgets of a page in one process. A loop that never ends freezes every one of them, and
//! nothing outside can stop it. So before each round a loop asks `__go()`, which gives up after a few seconds without a
//! pause, see `frame.html`. Loops over a list (`for … of`, `for … in`) end by themselves and stay as they are.

/// Lets every loop in the scripts of a page ask first. No line moves, so errors still name the right one.
pub fn guard(page: &str) -> String {
    let mut out = String::with_capacity(page.len() + 128);
    let mut rest = page;
    while let Some(tag) = find(rest, "<script") {
        let Some(open) = rest[tag..].find('>') else { break };
        let start = tag + open + 1;
        let end = find(&rest[start..], "</script").map_or(rest.len(), |at| start + at);
        let script = &rest[start..end];
        out.push_str(&rest[..start]);
        out.push_str(&guard_script(script).unwrap_or_else(|| script.to_owned()));
        rest = &rest[end..];
    }
    out + rest
}

/// `needle` is in lower case.
fn find(text: &str, needle: &str) -> Option<usize> {
    let needle = needle.as_bytes();
    text.as_bytes().windows(needle.len()).position(|part| part.eq_ignore_ascii_case(needle))
}

/// What stands before a slash decides whether it divides or begins a pattern like `/a+/`.
#[derive(Clone, Copy, PartialEq)]
enum Last {
    Value,
    Operator,
    Dot,
}

/// A bracket that has not been closed yet.
#[derive(PartialEq)]
enum Open {
    Round,
    /// The brackets after `if`, `with` or a `for` over a list: a statement follows, not an operator.
    Head,
    While,
    /// `for (…; …; …)`: how many semicolons there were, and where the condition begins.
    For {
        parts: usize,
        condition: usize,
    },
    Square,
    Curly,
    /// `${` inside a template.
    Template,
}

/// `None` when the brackets do not add up. Then the script had better run as it is.
fn guard_script(js: &str) -> Option<String> {
    let bytes = js.as_bytes();
    let mut out = String::with_capacity(js.len() + 64);
    let mut open = Vec::new();
    let mut last = Last::Operator;
    let mut word_before = "";
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let mut word = "";
        match bytes[i] {
            b'/' if bytes.get(i + 1) == Some(&b'/') => i += line_end(&bytes[i..]),
            b'/' if bytes.get(i + 1) == Some(&b'*') => i += js[i + 2..].find("*/")? + 4,
            c if c.is_ascii_whitespace() => i += 1,
            b'/' if last != Last::Value && pattern_end(&bytes[i..]).is_some() => {
                i += pattern_end(&bytes[i..])?;
                last = Last::Value;
            }
            quote @ (b'"' | b'\'') => {
                i += string_end(&bytes[i..], quote)?;
                last = Last::Value;
            }
            b'`' => {
                i += 1;
                (i, last) = template(bytes, i, &mut open)?;
            }
            c if is_word(c) => {
                i += bytes[i..].iter().take_while(|c| is_word(**c)).count();
                word = &js[start..i];
                last = match word {
                    _ if last == Last::Dot => {
                        word = "";
                        Last::Value
                    }
                    "return" | "typeof" | "case" | "in" | "of" | "delete" | "void" | "throw" | "new" | "else"
                    | "do" | "await" | "yield" | "instanceof" => Last::Operator,
                    _ => Last::Value,
                };
            }
            b'(' => {
                i += 1;
                last = Last::Operator;
                let condition = 0;
                open.push(match word_before {
                    "while" => Open::While,
                    "for" => Open::For { parts: 0, condition },
                    "if" | "with" => Open::Head,
                    _ => Open::Round,
                });
                if word_before == "while" {
                    out.push_str("(__go() && (");
                    word_before = "";
                    continue;
                }
            }
            b')' => {
                i += 1;
                last = Last::Operator;
                match open.pop()? {
                    Open::Round => last = Last::Value,
                    Open::Head | Open::For { parts: 0 | 2, .. } => {}
                    Open::While => out.push(')'),
                    _ => return None,
                }
            }
            b';' => {
                i += 1;
                last = Last::Operator;
                if let Some(Open::For { parts, condition }) = open.last_mut() {
                    *parts += 1;
                    if *parts == 1 {
                        *condition = out.len() + 1;
                    } else {
                        let asked = out.split_off(*condition);
                        out.push_str(" __go()");
                        if !is_blank(&asked) {
                            out.push_str(&format!(" && ({asked})"));
                        }
                    }
                }
            }
            b'[' => {
                i += 1;
                last = Last::Operator;
                open.push(Open::Square);
            }
            b']' => {
                i += 1;
                last = Last::Value;
                (open.pop()? == Open::Square).then_some(())?;
            }
            b'{' => {
                i += 1;
                last = Last::Operator;
                open.push(Open::Curly);
            }
            b'}' => {
                i += 1;
                match open.pop()? {
                    Open::Curly => last = Last::Operator,
                    Open::Template => (i, last) = template(bytes, i, &mut open)?,
                    _ => return None,
                }
            }
            b'.' => {
                i += 1;
                // `...` spreads a list.
                last = if last == Last::Dot { Last::Operator } else { Last::Dot };
            }
            // `i++ / 2` divides.
            c @ (b'+' | b'-') if bytes.get(i + 1) == Some(&c) => i += 2,
            _ => {
                i += 1;
                last = Last::Operator;
            }
        }
        let piece = &js[start..i];
        out.push_str(piece);
        // `for await (…)` is a `for` as well, and comments may stand anywhere.
        let nothing = piece.starts_with(|c: char| c.is_ascii_whitespace())
            || piece.starts_with("//")
            || piece.starts_with("/*")
            || (word == "await" && word_before == "for");
        if !nothing {
            word_before = word;
        }
    }
    open.is_empty().then_some(out)
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'$' | b'#') || c >= 0x80
}

/// Only spaces and comments.
fn is_blank(js: &str) -> bool {
    let js = js.trim_start();
    match (js.strip_prefix("/*"), js.strip_prefix("//")) {
        (Some(rest), _) => rest.split_once("*/").is_some_and(|(_, after)| is_blank(after)),
        (_, Some(rest)) => rest.split_once('\n').is_none_or(|(_, after)| is_blank(after)),
        _ => js.is_empty(),
    }
}

fn line_end(bytes: &[u8]) -> usize {
    bytes.iter().position(|c| *c == b'\n').unwrap_or(bytes.len())
}

/// The length of a text in quotes. It cannot run over the end of the line.
fn string_end(bytes: &[u8], quote: u8) -> Option<usize> {
    let mut i = 1;
    loop {
        match bytes.get(i)? {
            b'\\' => i += 2,
            b'\n' => return None,
            c if *c == quote => return Some(i + 1),
            _ => i += 1,
        }
    }
}

/// The length of a pattern without its flags, if this is one.
fn pattern_end(bytes: &[u8]) -> Option<usize> {
    let (mut i, mut in_class) = (1, false);
    loop {
        match bytes.get(i)? {
            b'\\' => i += 1,
            b'\n' => return None,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => return Some(i + 1),
            _ => {}
        }
        i += 1;
    }
}

/// Goes on inside a template, up to its end or to the next `${`.
fn template(bytes: &[u8], mut i: usize, open: &mut Vec<Open>) -> Option<(usize, Last)> {
    loop {
        match bytes.get(i)? {
            b'\\' => i += 2,
            b'`' => return Some((i + 1, Last::Value)),
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                open.push(Open::Template);
                return Some((i + 2, Last::Operator));
            }
            _ => i += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guarded(js: &str) -> String {
        guard_script(js).unwrap_or_else(|| panic!("does not add up: {js}"))
    }

    #[test]
    fn loops_ask_before_every_round() {
        assert_eq!(guarded("while (true) spin();"), "while (__go() && (true)) spin();");
        assert_eq!(guarded("do { i++ } while (i < 9)"), "do { i++ } while (__go() && (i < 9))");
        assert_eq!(guarded("while(a, b){}"), "while(__go() && (a, b)){}");
        assert_eq!(guarded("while ((a = next()) !== null);"), "while (__go() && ((a = next()) !== null));");
        assert_eq!(guarded("for (let i = 0; i < n; i++) {}"), "for (let i = 0; __go() && ( i < n); i++) {}");
        assert_eq!(guarded("for (;;) {}"), "for (; __go();) {}");
        assert_eq!(guarded("for (; /* forever */ ;) {}"), "for (; __go();) {}");
        let nested = guarded("for (let i = 0; i < f(() => { a; b; }); i++) while (x[(i)]) {}");
        assert_eq!(
            nested,
            "for (let i = 0; __go() && ( i < f(() => { a; b; })); i++) while (__go() && (x[(i)])) {}"
        );
    }

    #[test]
    fn everything_else_stays_as_it_is() {
        for js in [
            "for (const x of list) {}",
            "for (const key in thing) {}",
            "for await (const x of list) {}",
            "say('while (true) {}'); say(\"for (;;)\\\" while (1)\");",
            "// while (true)\n/* for (;;) */",
            "const pattern = /while (1)|[/(]+\\/for (;;)/g; pattern.test(x)",
            "if (x) /while (1)/.test(y)",
            "`while (true) ${f(`for (;;) ${1}`)} while (1)`",
            "thing.while(1); thing?.for(2)",
            "const a = i++ / 2, b = (c + d) / 2, e = f[0] / g / h;",
            "call(...list, ...more)",
            "const { a = 1, ...rest } = x;",
            "Übung(\"Tiếng Việt\", '🎡'); class A { #x = 1; y = this.#x / 2 / 3 }",
        ] {
            assert_eq!(guarded(js), js);
        }
    }

    #[test]
    fn loops_inside_templates_and_functions_are_found() {
        assert_eq!(
            guarded("`${(() => { while (1) {} })()}` + `}`"),
            "`${(() => { while (__go() && (1)) {} })()}` + `}`"
        );
        assert_eq!(guarded("x = a / b; while (y / 2) {}"), "x = a / b; while (__go() && (y / 2)) {}");
        assert_eq!(guarded("while // why\n (1) {}"), "while // why\n (__go() && (1)) {}");
    }

    #[test]
    fn what_does_not_add_up_stays_untouched() {
        for js in ["while (true) {", "say('open", "}", "(]", "`${", "/* open", "for (a; b) {}"] {
            assert_eq!(guard_script(js), None, "{js}");
            let page = format!("<script>{js}</script>");
            assert_eq!(guard(&page), page);
        }
    }

    #[test]
    fn only_scripts_change() {
        let page = "<p>while (you) wait</p><SCRIPT type=\"module\">while (1) {}</SCRIPT><p>for (;;)</p><script>x</script>";
        assert_eq!(guard(page), page.replace("while (1)", "while (__go() && (1))"));
        assert_eq!(guard("<p>No script</p>"), "<p>No script</p>");
        assert_eq!(guard("<script"), "<script");
        // Half a page, as it comes in while an AI is writing.
        assert_eq!(guard("<script>while (1) {}"), "<script>while (__go() && (1)) {}");
        for page in [
            include_str!("../../../../mock-llm/src/widget.html"),
            include_str!("../../../../../docs/starter.html"),
        ] {
            assert_eq!(guard(page).lines().count(), page.lines().count());
        }
    }
}
