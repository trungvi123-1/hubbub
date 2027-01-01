//! Looks after the style sheets. They are plain CSS and share one space for names, so two screens can spoil each other.

use std::{collections::BTreeMap, fs, path::Path};

/// The classes that a sheet gives a look of their own, in rules such as `.name { … }`.
fn own_classes(css: &str) -> impl Iterator<Item = &str> {
    css.lines().filter_map(|line| {
        let name = line.strip_prefix('.')?.split_once(" {")?.0;
        name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-').then_some(name)
    })
}

#[test]
fn every_class_belongs_to_one_sheet() {
    let mut homes = BTreeMap::<String, Vec<String>>::new();
    for sheet in fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("style")).unwrap() {
        let path = sheet.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        // This one says how the things in all the others move.
        if name == "motion.css" {
            continue;
        }
        for class in own_classes(&fs::read_to_string(&path).unwrap()) {
            let home = homes.entry(class.to_owned()).or_default();
            if !home.contains(&name) {
                home.push(name.clone());
            }
        }
    }
    assert!(homes.len() > 200, "the sheets are written differently now, so this test sees nothing");
    let twice: Vec<_> = homes.iter().filter(|(_, sheets)| sheets.len() > 1).collect();
    assert!(twice.is_empty(), "two screens use the same name: {twice:?}");
}
