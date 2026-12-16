//! Which installed skills the owner has already been told about, by agent. Names are only added,
//! so two PCs converge whatever order they write in.

use std::collections::{BTreeMap, BTreeSet};
use std::{io, path::Path};

pub const FILE: &str = "skills-seen.json";

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Seen {
    version: u32,
    seen: BTreeMap<String, BTreeSet<String>>,
}

fn read(directory: &Path) -> io::Result<Seen> {
    match std::fs::read(directory.join(FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Seen::default()),
        Err(error) => Err(error),
    }
}

pub fn valid_file(bytes: &[u8]) -> bool {
    serde_json::from_slice::<Seen>(bytes).is_ok_and(|file| file.version == 1)
}

/// The skills of `installed` never announced for `agent`. The first look at an agent announces
/// nothing: what is there already is not new.
pub fn unseen(directory: &Path, agent: &str, installed: &BTreeSet<String>) -> io::Result<BTreeSet<String>> {
    match read(directory)?.seen.get(agent) {
        Some(seen) => Ok(installed.difference(seen).cloned().collect()),
        None => mark(directory, agent, installed).map(|()| BTreeSet::new()),
    }
}

pub fn mark(directory: &Path, agent: &str, names: &BTreeSet<String>) -> io::Result<()> {
    let mut file = read(directory)?;
    file.version = 1;
    file.seen.entry(agent.to_owned()).or_default().extend(names.iter().cloned());
    let bytes = serde_json::to_vec_pretty(&file).map_err(io::Error::other)?;
    crate::native::store::private_dir(directory)?;
    crate::native::store::write_atomic(&directory.join(FILE), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_arrives_after_the_first_look_is_new() {
        let directory = std::env::temp_dir().join(format!("wyss-seen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        let set = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<BTreeSet<_>>();
        assert!(unseen(&directory, "claude_code", &set(&["a"])).unwrap().is_empty());
        assert_eq!(unseen(&directory, "claude_code", &set(&["a", "b"])).unwrap(), set(&["b"]));
        mark(&directory, "claude_code", &set(&["b"])).unwrap();
        assert!(unseen(&directory, "claude_code", &set(&["a", "b"])).unwrap().is_empty());
        assert!(valid_file(&std::fs::read(directory.join(FILE)).unwrap()));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
