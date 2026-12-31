//! Reads the source code of the whole app, collects every text inside `t!` and `tn!`, and makes sure that every
//! language file has exactly those texts with the right placeholders.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use hubbub_protocol::lang::Lang;
use proc_macro2::{TokenStream, TokenTree};
use serde_json::Value;

/// A text in the code: where it stands and which values it gets.
struct Text {
    place: String,
    values: BTreeSet<String>,
    counts: bool,
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn rust_files(folder: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn literal(tokens: &[TokenTree]) -> Option<String> {
    let [TokenTree::Literal(literal)] = tokens else { return None };
    syn::parse_str::<syn::LitStr>(&literal.to_string()).ok().map(|s| s.value())
}

fn placeholders(text: &str) -> BTreeSet<String> {
    text.split('{').skip(1).filter_map(|rest| rest.split_once('}')).map(|(name, _)| name.to_owned()).collect()
}

fn collect(stream: TokenStream, file: &str, found: &mut BTreeMap<String, Text>) {
    let tokens: Vec<TokenTree> = stream.into_iter().collect();
    for (i, token) in tokens.iter().enumerate() {
        let TokenTree::Group(group) = token else { continue };
        collect(group.stream(), file, found);
        let (Some(TokenTree::Ident(name)), Some(TokenTree::Punct(bang))) =
            (i.checked_sub(2).map(|i| &tokens[i]), i.checked_sub(1).map(|i| &tokens[i]))
        else {
            continue;
        };
        let counts = name == "tn";
        if bang.as_char() != '!' || !(counts || name == "t") {
            continue;
        }
        let place = format!("{file}:{}", group.span_open().start().line);
        let inside: Vec<TokenTree> = group.stream().into_iter().collect();
        let mut parts = inside.split(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == ','));
        let text = if counts {
            parts.next();
            let one = parts.next().and_then(literal).unwrap_or_else(|| panic!("{place}: the singular is missing"));
            assert!(!one.contains("{n}"), "{place}: write the singular with the word or digit \"1\"");
            parts.next()
        } else {
            parts.next()
        };
        let text = text.and_then(literal).unwrap_or_else(|| panic!("{place}: the text has to be a plain string"));
        let mut values: BTreeSet<String> = parts.filter_map(|p| Some(p.first()?.to_string())).collect();
        if counts {
            values.insert("n".into());
        }
        for name in placeholders(&text) {
            assert!(values.contains(&name), "{place}: {{{name}}} gets no value");
        }
        let used = placeholders(&text);
        for name in &values {
            assert!(name == "n" && counts || used.contains(name), "{place}: the value {name} is not in the text");
        }
        found.entry(text).or_insert(Text { place, values, counts });
    }
}

fn texts() -> BTreeMap<String, Text> {
    let mut found = BTreeMap::new();
    for krate in ["protocol", "server", "web"] {
        let mut files = Vec::new();
        rust_files(&root().join("crates").join(krate).join("src"), &mut files);
        for path in files.into_iter().filter(|p| !p.ends_with("protocol/src/lang.rs")) {
            let source = fs::read_to_string(&path).unwrap();
            let name = path.strip_prefix(root().join("crates")).unwrap().display().to_string().replace('\\', "/");
            let stream = source.parse().unwrap_or_else(|e| panic!("{name}: {e}"));
            collect(stream, &name, &mut found);
        }
    }
    found
}

#[test]
fn every_language_file_is_complete() {
    let texts = texts();
    assert!(texts.len() > 100, "only {} texts found, is the search broken?", texts.len());
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        let file = format!("locales/{}.json", lang.code());
        let table: BTreeMap<String, Value> = serde_json::from_str(
            &fs::read_to_string(root().join(&file)).unwrap_or_else(|e| panic!("{file}: {e}")),
        )
        .unwrap_or_else(|e| panic!("{file}: {e}"));

        let mut problems = Vec::new();
        for (text, info) in &texts {
            let Some(translation) = table.get(text) else {
                problems.push(format!("missing, from {}:\n  {}: \"\",", info.place, Value::from(text.as_str())));
                continue;
            };
            let forms: Vec<&str> = match translation {
                Value::String(text) => vec![text],
                Value::Object(forms) if info.counts && forms.contains_key("other") => {
                    forms.values().filter_map(Value::as_str).collect()
                }
                _ => {
                    problems.push(format!("neither a text nor plural forms: {text:?}"));
                    continue;
                }
            };
            for form in forms {
                if form.trim().is_empty() {
                    problems.push(format!("empty: {text:?}"));
                }
                for name in placeholders(form).difference(&info.values) {
                    problems.push(format!("{{{name}}} has no value in {text:?}"));
                }
                for name in placeholders(text).difference(&placeholders(form)) {
                    problems.push(format!("{{{name}}} is lost in the translation of {text:?}"));
                }
            }
        }
        for text in table.keys().filter(|text| !texts.contains_key(*text)) {
            problems.push(format!("no longer in the app: {text:?}"));
        }
        assert!(problems.is_empty(), "{file} has {} problems:\n{}", problems.len(), problems.join("\n"));
    }
}

/// The house style: typographic quotes, no dashes that connect sentences, no three dots.
#[test]
fn texts_follow_the_house_style() {
    let texts = texts();
    let mut all: Vec<(String, String)> = texts.iter().map(|(t, info)| (info.place.clone(), t.clone())).collect();
    for lang in Lang::ALL.into_iter().filter(|l| *l != Lang::En) {
        let file = format!("locales/{}.json", lang.code());
        let table: BTreeMap<String, Value> =
            serde_json::from_str(&fs::read_to_string(root().join(&file)).unwrap()).unwrap();
        for value in table.values() {
            match value {
                Value::Object(forms) => all.extend(forms.values().map(|v| (file.clone(), v.to_string()))),
                other => all.push((file.clone(), other.as_str().unwrap_or_default().to_owned())),
            }
        }
    }
    let bad: Vec<String> = all
        .into_iter()
        .filter(|(_, text)| [" - ", "–", "—", "...", "'"].iter().any(|b| text.contains(b)))
        .map(|(place, text)| format!("{place}: {text}"))
        .collect();
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
