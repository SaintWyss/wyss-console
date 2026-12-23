//! When Claude Code last loaded each skill, from the counters it keeps in its own state files.
//! Read-only. Codex keeps no such record.
use crate::native::store;
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

const MAX_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct State {
    #[serde(rename = "skillUsage", default)]
    skills: BTreeMap<String, Usage>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(rename = "lastUsedAt")]
    last: u64,
}

/// Skill name (`skill`, or `plugin:skill`) to the last day it was used, in days since the epoch.
/// `base` holds the launch homes. A new home starts as a copy of the owner's file, so the latest
/// date counts and the numbers of uses, which would repeat, are left out.
pub fn read(home: &Path, base: &Path) -> BTreeMap<String, u64> {
    let mut files = vec![home.join(".claude.json")];
    files.extend(std::fs::read_dir(base.join("launch-homes")).into_iter().flatten().flatten().map(|dir| dir.path().join(".claude.json")));
    let mut latest = BTreeMap::new();
    for file in files {
        let Some(state) = store::read_bounded(&file, MAX_BYTES).and_then(|bytes| serde_json::from_slice::<State>(&bytes).ok()) else { continue };
        for (name, usage) in state.skills {
            let day = usage.last / 86_400_000;
            let entry = latest.entry(name).or_insert(day);
            *entry = day.max(*entry);
        }
    }
    latest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_latest_use_of_any_home_counts_and_a_broken_file_is_skipped() {
        let root = std::env::temp_dir().join(format!("used-{}", uuid::Uuid::new_v4().simple()));
        for home in ["a", "b"] {
            std::fs::create_dir_all(root.join("launch-homes").join(home)).unwrap();
        }
        let write = |path: &str, text: &str| std::fs::write(root.join(path), text).unwrap();
        write(".claude.json", r#"{"other":1,"skillUsage":{"x":{"usageCount":3,"lastUsedAt":86400000}}}"#);
        write("launch-homes/a/.claude.json", r#"{"skillUsage":{"x":{"usageCount":4,"lastUsedAt":864000001},"p:y":{"usageCount":1,"lastUsedAt":0}}}"#);
        write("launch-homes/b/.claude.json", "{");
        let used = read(&root, &root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(used, BTreeMap::from([("p:y".to_owned(), 0), ("x".to_owned(), 10)]));
    }
}
