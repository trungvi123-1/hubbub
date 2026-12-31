//! Guides from the repository, shown in the app: to writing plugins, and to programs behind bots.

use leptos::prelude::*;

use crate::{dom, ui::Rich};

pub const PLUGINS: &str = include_str!("../../../../docs/plugins.md");
const BOTS: &str = include_str!("../../../../docs/bots.md");

/// The part about bots that is for programmers.
pub fn for_programs() -> &'static str {
    BOTS.split_once("## For programmers").map_or(BOTS, |(_, rest)| rest.trim())
}

#[derive(Debug, PartialEq)]
enum Part {
    Heading(usize, String),
    Table(Vec<Vec<String>>),
    Text(String),
}

/// Chat messages know no headings and no tables, so those are taken out and [`Rich`] draws the rest.
fn parts(source: &str) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    let mut in_code = false;
    for line in source.lines() {
        in_code ^= line.starts_with("```");
        let level = line.bytes().take_while(|b| *b == b'#').count();
        let title = line[level..].strip_prefix(' ').filter(|_| level > 0 && !in_code);
        let row = line.strip_prefix("| ").and_then(|l| l.strip_suffix(" |")).filter(|_| !in_code);
        if let Some(title) = title {
            parts.push(Part::Heading(level, title.to_owned()));
        } else if let Some(row) = row {
            if row.starts_with("---") {
                continue;
            }
            let row = row.split(" | ").map(str::to_owned).collect();
            match parts.last_mut() {
                Some(Part::Table(rows)) => rows.push(row),
                _ => parts.push(Part::Table(vec![row])),
            }
        } else {
            match parts.last_mut() {
                Some(Part::Text(text)) => {
                    text.push('\n');
                    text.push_str(line);
                }
                _ => parts.push(Part::Text(line.to_owned())),
            }
        }
    }
    parts.retain(|part| !matches!(part, Part::Text(text) if text.trim().is_empty()));
    parts
}

#[component]
pub fn Guide(source: &'static str) -> impl IntoView {
    let draw = |part| match part {
        Part::Heading(1, title) => view! { <h2>{title}</h2> }.into_any(),
        Part::Heading(_, title) => view! { <h3>{title}</h3> }.into_any(),
        Part::Text(text) => view! { <Rich text/> }.into_any(),
        Part::Table(rows) => {
            let mut rows = rows.into_iter();
            let head = rows.next().unwrap_or_default();
            view! {
                <table>
                    <thead><tr>{head.into_iter().map(|cell| view! { <th>{cell}</th> }).collect_view()}</tr></thead>
                    <tbody>
                        {rows.map(|row| view! {
                            <tr>{row.into_iter().map(|text| view! { <td><Rich text/></td> }).collect_view()}</tr>
                        }).collect_view()}
                    </tbody>
                </table>
            }
            .into_any()
        }
    };
    // GitHub colors the examples as Rust, for lack of Rhai. The examples here can be copied as they are.
    let guide = source.replace("```rust", "```rhai").replace("https://chat.example.com", &dom::origin());
    view! { <article class="guide" id="guide" lang="en">{parts(&guide).into_iter().map(draw).collect_view()}</article> }
}

#[cfg(test)]
mod tests {
    use hubbub_protocol::richtext;

    use super::*;

    #[test]
    fn nothing_in_the_guides_is_left_as_raw_markdown() {
        let plugins = parts(PLUGINS);
        assert_eq!(plugins[0], Part::Heading(1, "Writing plugins for Hubbub".into()));
        assert!(plugins.iter().filter(|p| matches!(p, Part::Heading(2, _))).count() > 5);
        check(&plugins, 2);
        let bots = parts(for_programs());
        assert!(matches!(&bots[0], Part::Text(text) if text.starts_with("A program of yours")));
        check(&bots, 2);
        check(&parts(BOTS), 2);
    }

    fn check(parts: &[Part], wanted: usize) {
        let mut texts = Vec::new();
        let mut tables = 0;
        for part in parts {
            match part {
                Part::Heading(_, title) => texts.push(title),
                Part::Text(text) => texts.push(text),
                Part::Table(rows) => {
                    tables += 1;
                    assert!(rows.len() > 2 && rows.iter().all(|row| row.len() == 2), "{rows:?}");
                    texts.extend(rows.iter().flatten());
                }
            }
        }
        assert_eq!(tables, wanted);
        for text in texts {
            for block in richtext::parse(text) {
                let richtext::Block::Paragraph(line) = block else { continue };
                for inline in line {
                    if let richtext::Inline::Text(text) = inline {
                        assert!(!text.contains(['`', '|', '#']), "{text}");
                    }
                }
            }
        }
    }
}
