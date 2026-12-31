//! Reads message formatting (a small part of Markdown).
//!
//! The result is a tree, and the app draws every node with a real element. Nothing ever builds an HTML string,
//! so no message can inject code, whatever it says.

use crate::text::mention_at;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Paragraph(Vec<Inline>),
    Quote(Vec<Block>),
    Code { lang: String, text: String },
    List { ordered: bool, start: u64, items: Vec<Vec<Inline>> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Strike(Vec<Inline>),
    Code(String),
    Link {
        url: String,
        label: Vec<Inline>,
    },
    Mention(String),
    /// `[#128]`: the AI points at message number 128.
    MessageRef(i64),
    Break,
}

/// Deeper nesting is read as plain text, so a hostile message cannot overflow the stack.
const MAX_DEPTH: usize = 6;

pub fn parse(source: &str) -> Vec<Block> {
    parse_lines(&source.lines().collect::<Vec<_>>(), 0)
}

fn parse_lines(lines: &[&str], depth: usize) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph: Vec<&str> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if let Some(lang) = trimmed.strip_prefix("```") {
            flush(&mut paragraph, &mut blocks);
            let body_start = i + 1;
            let end = (body_start..lines.len()).find(|&j| lines[j].trim() == "```");
            let body = &lines[body_start..end.unwrap_or(lines.len())];
            // "```text```" on one line is a one-line code block.
            if let Some(inline) = lang.strip_suffix("```").filter(|s| !s.is_empty()) {
                blocks.push(Block::Code { lang: String::new(), text: inline.trim().to_owned() });
                i += 1;
                continue;
            }
            blocks.push(Block::Code { lang: lang.trim().to_owned(), text: body.join("\n") });
            i = end.map_or(lines.len(), |e| e + 1);
            continue;
        }

        if trimmed.starts_with('>') && depth < MAX_DEPTH {
            flush(&mut paragraph, &mut blocks);
            let mut quoted = Vec::new();
            while i < lines.len() {
                let Some(rest) = lines[i].trim_start().strip_prefix('>') else { break };
                quoted.push(rest.strip_prefix(' ').unwrap_or(rest));
                i += 1;
            }
            blocks.push(Block::Quote(parse_lines(&quoted, depth + 1)));
            continue;
        }

        if let Some((ordered, start, _)) = list_item(trimmed) {
            flush(&mut paragraph, &mut blocks);
            let mut items = Vec::new();
            while i < lines.len() {
                match list_item(lines[i].trim()) {
                    Some((o, _, text)) if o == ordered => items.push(parse_inline(text, 0)),
                    _ => break,
                }
                i += 1;
            }
            blocks.push(Block::List { ordered, start, items });
            continue;
        }

        if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
        } else if let Some(title) = heading(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Paragraph(vec![Inline::Bold(parse_inline(title, 1))]));
        } else {
            paragraph.push(line);
        }
        i += 1;
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn flush(paragraph: &mut Vec<&str>, blocks: &mut Vec<Block>) {
    if !paragraph.is_empty() {
        blocks.push(Block::Paragraph(parse_inline(paragraph.join("\n").trim(), 0)));
        paragraph.clear();
    }
}

fn heading(line: &str) -> Option<&str> {
    let hashes = line.bytes().take_while(|b| *b == b'#').count();
    if !(1..=6).contains(&hashes) {
        return None;
    }
    line[hashes..].strip_prefix(' ').map(str::trim).filter(|t| !t.is_empty())
}

/// `(numbered, first number, text)`
fn list_item(line: &str) -> Option<(bool, u64, &str)> {
    for bullet in ["- ", "* ", "• "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            return (!rest.trim().is_empty()).then_some((false, 1, rest.trim()));
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&digits) {
        return None;
    }
    let rest = line[digits..].strip_prefix(". ").or_else(|| line[digits..].strip_prefix(") "))?;
    (!rest.trim().is_empty()).then_some((true, line[..digits].parse().ok()?, rest.trim()))
}

fn parse_inline(text: &str, depth: usize) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    let mut plain = String::new();
    let mut i = 0;

    macro_rules! push {
        ($node:expr) => {{
            if !plain.is_empty() {
                out.push(Inline::Text(std::mem::take(&mut plain)));
            }
            out.push($node);
        }};
    }

    while i < text.len() {
        let rest = &text[i..];
        let c = rest.chars().next().expect("i always sits on a character boundary");

        match c {
            '\n' => {
                push!(Inline::Break);
                i += 1;
                continue;
            }
            '`' => {
                let ticks = rest.bytes().take_while(|b| *b == b'`').count();
                if let Some(len) = rest[ticks..].find(&rest[..ticks]) {
                    // Two or more backticks go around code that contains some. Spaces keep them apart.
                    let code = &rest[ticks..ticks + len];
                    let inner = code.strip_prefix(' ').and_then(|c| c.strip_suffix(' ')).filter(|_| ticks > 1);
                    push!(Inline::Code(inner.unwrap_or(code).to_owned()));
                    i += ticks + len + ticks;
                    continue;
                }
            }
            '*' | '~' | '_' if depth < MAX_DEPTH => {
                if let Some((node, used)) = emphasis(text, i, depth) {
                    push!(node);
                    i += used;
                    continue;
                }
            }
            '[' if depth < MAX_DEPTH => {
                if let Some((node, used)) = bracket(rest, depth) {
                    push!(node);
                    i += used;
                    continue;
                }
            }
            '@' => {
                if let Some(name) = mention_at(text, i) {
                    push!(Inline::Mention(name.to_owned()));
                    i += 1 + name.len();
                    continue;
                }
            }
            'h' if starts_link(text, i) => {
                let url = link_text(rest);
                push!(Inline::Link { url: url.to_owned(), label: vec![Inline::Text(url.to_owned())] });
                i += url.len();
                continue;
            }
            _ => {}
        }
        plain.push(c);
        i += c.len_utf8();
    }
    if !plain.is_empty() {
        out.push(Inline::Text(plain));
    }
    out
}

fn emphasis(text: &str, at: usize, depth: usize) -> Option<(Inline, usize)> {
    let rest = &text[at..];
    let (mark, wrap): (&str, fn(Vec<Inline>) -> Inline) = if rest.starts_with("**") {
        ("**", Inline::Bold)
    } else if rest.starts_with("~~") {
        ("~~", Inline::Strike)
    } else if rest.starts_with('*') {
        ("*", Inline::Italic)
    } else if rest.starts_with('_') {
        ("_", Inline::Italic)
    } else {
        return None;
    };

    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    // "a_long_name" and "5*6*7" are not italic.
    let single = mark.len() == 1;
    if single && word(text[..at].chars().next_back()) {
        return None;
    }
    let body = &rest[mark.len()..];
    if body.starts_with(char::is_whitespace) {
        return None;
    }
    let mut from = 0;
    while let Some(found) = body[from..].find(mark).map(|p| p + from) {
        let inner = &body[..found];
        let after = body[found + mark.len()..].chars().next();
        let closes = !inner.is_empty()
            && !inner.ends_with(char::is_whitespace)
            && !inner.contains('\n')
            && !(single && word(after))
            && !(mark == "*" && (after == Some('*') || inner.ends_with('*')));
        if closes {
            return Some((wrap(parse_inline(inner, depth + 1)), found + 2 * mark.len()));
        }
        from = found + mark.len();
    }
    None
}

fn bracket(rest: &str, depth: usize) -> Option<(Inline, usize)> {
    let close = rest.find(']')?;
    let label = &rest[1..close];
    if let Some(number) = label.strip_prefix('#') {
        return number.parse().ok().map(|n| (Inline::MessageRef(n), close + 1));
    }
    let target = rest[close + 1..].strip_prefix('(')?;
    let end = target.find(')')?;
    let url = target[..end].trim();
    (is_safe_url(url) && !label.trim().is_empty()).then(|| {
        (Inline::Link { url: url.to_owned(), label: parse_inline(label, depth + 1) }, close + 1 + 1 + end + 1)
    })
}

/// Only web and mail links open; no `javascript:` or `data:`.
pub fn is_safe_url(url: &str) -> bool {
    let lower = url.get(..8.min(url.len())).unwrap_or(url).to_ascii_lowercase();
    ["https://", "http://", "mailto:"].iter().any(|p| lower.starts_with(p))
        && !url.contains(|c: char| c.is_whitespace() || c.is_control())
}

fn starts_link(text: &str, at: usize) -> bool {
    let rest = &text[at..];
    let scheme = if rest.starts_with("https://") {
        8
    } else if rest.starts_with("http://") {
        7
    } else {
        return false;
    };
    rest.len() > scheme
        && rest[scheme..].starts_with(|c: char| c.is_alphanumeric())
        && !text[..at].chars().next_back().is_some_and(char::is_alphanumeric)
}

/// Drops punctuation at the end: "see https://example.com." does not include the full stop.
fn link_text(rest: &str) -> &str {
    let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`')).unwrap_or(rest.len());
    let mut url = &rest[..end];
    while let Some(last) = url.chars().next_back() {
        let unbalanced = last == ')' && url.matches('(').count() < url.matches(')').count();
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '…' | '”') || unbalanced {
            url = &url[..url.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    url
}

/// Strips all formatting, for previews and notifications.
pub fn plain(source: &str) -> String {
    let mut out = String::new();
    for block in parse(source) {
        if !out.is_empty() {
            out.push(' ');
        }
        plain_block(&block, &mut out);
    }
    out
}

fn plain_block(block: &Block, out: &mut String) {
    match block {
        Block::Paragraph(inline) => plain_inline(inline, out),
        Block::Quote(blocks) => blocks.iter().for_each(|b| {
            plain_block(b, out);
            out.push(' ');
        }),
        Block::Code { text, .. } => out.push_str(text),
        Block::List { items, .. } => {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                plain_inline(item, out);
            }
        }
    }
}

fn plain_inline(nodes: &[Inline], out: &mut String) {
    for node in nodes {
        match node {
            Inline::Text(t) | Inline::Code(t) => out.push_str(t),
            Inline::Bold(n) | Inline::Italic(n) | Inline::Strike(n) => plain_inline(n, out),
            Inline::Link { label, .. } => plain_inline(label, out),
            Inline::Mention(name) => {
                out.push('@');
                out.push_str(name);
            }
            Inline::MessageRef(_) => {}
            Inline::Break => out.push(' '),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(s: &str) -> Inline {
        Inline::Text(s.into())
    }

    fn inline(s: &str) -> Vec<Inline> {
        match parse(s).as_slice() {
            [Block::Paragraph(nodes)] => nodes.clone(),
            other => panic!("expected one paragraph, got {other:?}"),
        }
    }

    #[test]
    fn emphasis_and_code() {
        assert_eq!(
            inline("**bold** and *italic* `code *raw*`"),
            [
                Inline::Bold(vec![text("bold")]),
                text(" and "),
                Inline::Italic(vec![text("italic")]),
                text(" "),
                Inline::Code("code *raw*".into()),
            ]
        );
        assert_eq!(
            inline("~~old~~ _new_"),
            [Inline::Strike(vec![text("old")]), text(" "), Inline::Italic(vec![text("new")]),]
        );
    }

    #[test]
    fn ordinary_text_is_left_alone() {
        for s in ["a_long_name", "2 * 3 * 4 = 24", "**", "a ** b", "5*6*7", "_", "[not a link]"] {
            let plain_text: String = inline(s)
                .into_iter()
                .map(|n| match n {
                    Inline::Text(t) => t,
                    other => panic!("\"{s}\" was read as {other:?}"),
                })
                .collect();
            assert_eq!(plain_text, s);
        }
    }

    #[test]
    fn links_drop_trailing_punctuation_and_refuse_scripts() {
        assert_eq!(
            inline("see https://example.com/a_b."),
            [
                text("see "),
                Inline::Link {
                    url: "https://example.com/a_b".into(),
                    label: vec![text("https://example.com/a_b")]
                },
                text("."),
            ]
        );
        assert_eq!(
            inline("[page](https://example.com)"),
            [Inline::Link { url: "https://example.com".into(), label: vec![text("page")] }]
        );
        for bad in ["[x](javascript:alert(1))", "[x](data:text/html,hi)", "[x](JaVaScRiPt:1)"] {
            assert!(!inline(bad).iter().any(|n| matches!(n, Inline::Link { .. })), "{bad} must not become a link");
        }
    }

    #[test]
    fn mentions_and_message_references() {
        assert_eq!(
            inline("@lan see [#42] please"),
            [Inline::Mention("lan".into()), text(" see "), Inline::MessageRef(42), text(" please"),]
        );
    }

    #[test]
    fn blocks() {
        let blocks =
            parse("# Plan\n- one\n- **two**\n\n1. a\n2. b\n\n> quoted\n> more\n\n```rust\nlet x = 1;\n```\nend");
        assert_eq!(
            blocks,
            [
                Block::Paragraph(vec![Inline::Bold(vec![text("Plan")])]),
                Block::List {
                    ordered: false,
                    start: 1,
                    items: vec![vec![text("one")], vec![Inline::Bold(vec![text("two")])]],
                },
                Block::List { ordered: true, start: 1, items: vec![vec![text("a")], vec![text("b")]] },
                Block::Quote(vec![Block::Paragraph(vec![text("quoted"), Inline::Break, text("more")])]),
                Block::Code { lang: "rust".into(), text: "let x = 1;".into() },
                Block::Paragraph(vec![text("end")]),
            ]
        );
    }

    #[test]
    fn code_may_contain_backticks() {
        let line = |text| match parse(text).remove(0) {
            Block::Paragraph(line) => line,
            other => panic!("{other:?}"),
        };
        assert_eq!(line("`` `code` ``"), [Inline::Code("`code`".into())]);
        assert_eq!(line("``a`b``"), [Inline::Code("a`b".into())]);
        assert_eq!(line("` a `"), [Inline::Code(" a ".into())]);
        assert_eq!(line("``a`"), [Inline::Text("`".into()), Inline::Code("a".into())]);
        assert_eq!(line("just `` this"), [Inline::Text("just `` this".into())]);
    }

    #[test]
    fn unfinished_code_block_still_shows_while_streaming() {
        assert_eq!(parse("```js\nconst a"), [Block::Code { lang: "js".into(), text: "const a".into() }]);
    }

    #[test]
    fn hostile_input_does_not_blow_up() {
        for s in [
            ">".repeat(5_000),
            "*".repeat(5_000),
            "[".repeat(5_000),
            "**a ".repeat(2_000),
            "_a_ ".repeat(2_000),
            "🎉*".repeat(1_000),
        ] {
            let _ = plain(&s);
        }
    }

    #[test]
    fn plain_text_for_previews() {
        assert_eq!(plain("**Hi** @lan\nsee `x`"), "Hi @lan see x");
        assert_eq!(plain("- a\n- b"), "a, b");
    }
}
