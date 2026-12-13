//! Which Arsenal themes the owner keeps in the tab row, and in what order. The rest go to «More».
use crate::native::store;
use std::path::Path;

const FILE: &str = "arsenal-themes.json";
const MAX_BYTES: u64 = 16 * 1024;
/// Without a saved choice, the first themes are shown, up to this many.
pub const DEFAULT_SHOWN: usize = 8;

/// The saved choice, or `None` if there is none or it is unreadable.
pub fn read(directory: &Path) -> Option<Vec<String>> {
    let bytes = store::read_bounded(&directory.join(FILE), MAX_BYTES)?;
    let names: Vec<String> = serde_json::from_slice(&bytes).ok()?;
    Some(names.into_iter().filter(|name| valid(name)).collect())
}

pub fn write(directory: &Path, names: &[String]) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(names).map_err(std::io::Error::other)?;
    store::write_atomic(&directory.join(FILE), &bytes)
}

fn valid(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 20 && !name.chars().any(char::is_control)
}

/// Every theme once, in display order, marked `true` if it goes in the tab row.
/// Saved names come first in their order; themes that no longer exist are dropped; new ones go to «More».
pub fn arrange(themes: &[String], saved: Option<&[String]>) -> Vec<(String, bool)> {
    let Some(saved) = saved else {
        return themes.iter().enumerate().map(|(index, name)| (name.clone(), index < DEFAULT_SHOWN)).collect();
    };
    let mut out: Vec<(String, bool)> = Vec::new();
    for name in saved {
        if themes.contains(name) && !out.iter().any(|(seen, _)| seen == name) {
            out.push((name.clone(), true));
        }
    }
    for name in themes {
        if !out.iter().any(|(seen, _)| seen == name) {
            out.push((name.clone(), false));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn default_shows_the_first_themes() {
        let themes = names(&["A", "B", "C", "D", "E", "F", "G", "H", "I"]);
        let arranged = arrange(&themes, None);
        assert_eq!(arranged.iter().filter(|(_, shown)| *shown).count(), DEFAULT_SHOWN);
        assert_eq!(arranged[8], ("I".to_owned(), false));
    }

    #[test]
    fn saved_order_wins_and_drops_missing_and_new_go_to_more() {
        let themes = names(&["UX", "Backend", "AI", "New"]);
        let saved = names(&["AI", "Gone", "UX", "AI"]);
        assert_eq!(
            arrange(&themes, Some(&saved)),
            vec![("AI".into(), true), ("UX".into(), true), ("Backend".into(), false), ("New".into(), false)]
        );
    }

    #[test]
    fn round_trip_and_broken_file() {
        let dir = std::env::temp_dir().join(format!("wyss-pinned-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir), None);
        write(&dir, &names(&["UX", "AI"])).unwrap();
        assert_eq!(read(&dir), Some(names(&["UX", "AI"])));
        std::fs::write(dir.join(FILE), b"{broken").unwrap();
        assert_eq!(read(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
