//! Sheets: the technical sheet an agent writes for each installed entry, read as untrusted data.
//! One file holds them all, keyed like the Arsenal's entries ("skill/name", "package/name").
//! Nothing here runs or follows what a sheet says; it is only text to show.
use std::{collections::BTreeMap, path::Path};

use serde::Deserialize;

use crate::native::store;

/// The sheets as first written, in the owner's language.
pub const FILE: &str = "arsenal-sheets.json";
/// The same sheets in English. A file of its own: an older console refuses a file with fields it
/// does not know and would show no sheet at all.
pub const FILE_EN: &str = "arsenal-sheets-en.json";
pub(super) const MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAX_TEXT: usize = 600;
const MAX_LIST: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    /// One line: what the entry is.
    pub title: String,
    /// The one group it belongs to, by its main purpose.
    pub group: String,
    pub sections: Vec<Section>,
}

/// A titled block. It carries one of: a paragraph, a list, numbered steps, or a table whose rows
/// have the same number of cells (the columns' count, or the first row's without columns); a row
/// with only its first cell set heads the rows below it. Text marks `code` and **bold**.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub heading: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub steps: Vec<String>,
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub rows: Vec<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    sheets: BTreeMap<String, Sheet>,
}

fn short(text: &str, most: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= most && !text.chars().any(|c| c.is_control() && c != '\n')
}

fn valid(sheet: &Sheet) -> bool {
    let cells = |rows: &[Vec<String>]| rows.iter().flatten().all(|cell| cell.is_empty() || short(cell, MAX_TEXT));
    short(&sheet.title, 120)
        && short(&sheet.group, 30)
        && sheet.sections.len() <= 20
        && sheet.sections.iter().all(|section| {
            let width = if section.columns.is_empty() { section.rows.first().map_or(0, Vec::len) } else { section.columns.len() };
            short(&section.heading, 60)
                && section.text.as_deref().is_none_or(|text| short(text, MAX_TEXT * 2))
                && [&section.items, &section.steps, &section.columns].iter().all(|list| list.len() <= MAX_LIST && list.iter().all(|t| short(t, MAX_TEXT)))
                && section.rows.len() <= MAX_LIST
                && section.rows.iter().all(|row| row.len() == width && row.first().is_some_and(|cell| !cell.trim().is_empty()))
                && cells(&section.rows)
        })
}

pub(super) fn valid_file(bytes: &[u8]) -> bool {
    serde_json::from_slice::<File>(bytes)
        .is_ok_and(|file| file.version == 1 && file.sheets.values().all(valid))
}

/// The sheets in `directory`. A missing or unreadable file, another version, or a sheet that
/// breaks the limits leaves those entries without one: the screen then shows what the entry's
/// own file says.
///
/// In English, an entry with no sheet of its own language keeps the one there is.
pub fn read(directory: &Path, english: bool) -> BTreeMap<String, Sheet> {
    let mut sheets = read_file(directory, FILE);
    if english {
        sheets.extend(read_file(directory, FILE_EN));
    }
    sheets
}

fn read_file(directory: &Path, name: &str) -> BTreeMap<String, Sheet> {
    let Some(bytes) = store::read_bounded(&directory.join(name), MAX_BYTES) else { return BTreeMap::new() };
    let Ok(file) = serde_json::from_slice::<File>(&bytes) else { return BTreeMap::new() };
    if file.version != 1 {
        return BTreeMap::new();
    }
    file.sheets.into_iter().filter(|(_, sheet)| valid(sheet)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("arsenal-sheet-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, text: &str) {
        std::fs::write(dir.join(FILE), text).unwrap();
    }

    #[test]
    fn reads_valid_sheets_and_drops_broken_ones() {
        let dir = scratch();
        write(&dir, r#"{"version":1,"sheets":{
            "skill/a":{"title":"A","group":"UX","sections":[{"heading":"Uses","columns":["When","Command"],"rows":[["Build",""],["Plan","/a shape"]]}]},
            "skill/b":{"title":"B","group":"UX","sections":[{"heading":"Uses","columns":["When","Command"],"rows":[["only one cell"]]}]},
            "skill/c":{"title":"","group":"UX","sections":[]}
        }}"#);
        let sheets = read(&dir, false);
        assert_eq!(sheets.keys().collect::<Vec<_>>(), ["skill/a"]);
        assert_eq!(sheets["skill/a"].sections[0].rows[1][1], "/a shape");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn another_version_or_unknown_fields_read_as_none() {
        let dir = scratch();
        write(&dir, r#"{"version":2,"sheets":{}}"#);
        assert!(read(&dir, false).is_empty());
        write(&dir, r#"{"version":1,"sheets":{"skill/a":{"title":"A","group":"UX","sections":[],"run":"x"}}}"#);
        assert!(read(&dir, false).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(read(Path::new("/nonexistent"), false).is_empty());
    }

    #[test]
    fn english_replaces_a_sheet_and_falls_back_to_the_one_there_is() {
        let dir = scratch();
        let file = |entries: &[(&str, &str)]| {
            let sheets: BTreeMap<_, _> = entries
                .iter()
                .map(|(key, title)| (*key, serde_json::json!({"title": title, "group": "UX", "sections": []})))
                .collect();
            serde_json::json!({"version": 1, "sheets": sheets}).to_string()
        };
        write(&dir, &file(&[("skill/a", "Diseño"), ("skill/b", "Pruebas")]));
        let titles = |english| read(&dir, english).into_values().map(|sheet| sheet.title).collect::<Vec<_>>();
        assert_eq!(titles(true), ["Diseño", "Pruebas"]);
        std::fs::write(dir.join(FILE_EN), file(&[("skill/a", "Design")])).unwrap();
        assert_eq!(titles(true), ["Design", "Pruebas"]);
        assert_eq!(titles(false), ["Diseño", "Pruebas"]);
        std::fs::write(dir.join(FILE_EN), "broken").unwrap();
        assert_eq!(titles(true), ["Diseño", "Pruebas"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
