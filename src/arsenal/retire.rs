//! Takes the owner's skills out of the folders the agents read, and puts them back. Nothing is
//! deleted: each one goes whole to a folder of this app. The copy in the library stays.
use crate::{agentconfig::Environment, native::store};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

/// The folders where the owner keeps skills. Those of a plugin or of the account are not here.
fn folders(env: &Environment) -> [PathBuf; 3] {
    [env.claude_dir().join("skills"), env.agents_skills_dir(), env.codex_dir().join("skills")]
}

/// Where a skill of the owner is, a link included; none for one that came with something else.
pub fn places(env: &Environment, name: &str) -> Vec<PathBuf> {
    let plain = Path::new(name).file_name().is_some_and(|file| file == name) && !name.starts_with('.') && !name.contains(['/', '\\', ':']);
    if !plain { return Vec::new(); }
    folders(env).iter().map(|folder| folder.join(name)).filter(|place| fs::symlink_metadata(place).is_ok()).collect()
}

/// One folder that was moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Moves every copy of those skills under `kept`. All of them or none.
pub fn retire(env: &Environment, kept: &Path, names: &[String]) -> io::Result<Vec<Moved>> {
    let from: Vec<PathBuf> = names.iter().flat_map(|name| places(env, name)).collect();
    if from.is_empty() { return Err(io::ErrorKind::NotFound.into()); }
    store::private_dir(kept)?;
    let batch = kept.join(format!("{}-{}", store::now(), uuid::Uuid::new_v4().simple()));
    store::private_dir(&batch)?;
    let mut moved = Vec::new();
    for (number, from) in from.into_iter().enumerate() {
        let to = batch.join(format!("{number}-{}", from.file_name().unwrap_or_default().to_string_lossy()));
        match fs::rename(&from, &to) {
            Ok(()) => moved.push(Moved { from, to }),
            Err(failed) => {
                let _ = restore(&moved);
                return Err(failed);
            }
        }
    }
    Ok(moved)
}

/// Puts them back where they were. One installed again meanwhile is not written over, and one that
/// is already back is left alone, so it can be tried again.
pub fn restore(moved: &[Moved]) -> io::Result<()> {
    let mut result = Ok(());
    for Moved { from, to } in moved.iter().rev() {
        if fs::symlink_metadata(to).is_err() { continue; }
        let back = if fs::symlink_metadata(from).is_ok() { Err(io::ErrorKind::AlreadyExists.into()) } else { fs::rename(to, from) };
        if back.is_err() { result = back; }
    }
    if let Some(batch) = moved.first().and_then(|one| one.to.parent()) {
        let _ = fs::remove_dir(batch); // only when nothing is left in it
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> (PathBuf, Environment) {
        let root = std::env::temp_dir().join(format!("retire-{}", uuid::Uuid::new_v4().simple()));
        for skill in [".claude/skills/one", ".agents/skills/one", ".agents/skills/two", ".claude/plugins/p/skills/three"] {
            fs::create_dir_all(root.join(skill)).unwrap();
            fs::write(root.join(skill).join("SKILL.md"), skill).unwrap();
        }
        let env = Environment { home: root.clone(), claude_config_dir: None, codex_home: None, project: None, system: root.join("etc"), declared_writers: Vec::new() };
        (root, env)
    }

    #[test]
    fn a_skill_leaves_every_folder_and_comes_back_as_it_was() {
        let (root, env) = home();
        #[cfg(unix)]
        std::os::unix::fs::symlink("../../.agents/skills/two", root.join(".claude/skills/two")).unwrap();
        let copies = places(&env, "two").len();
        let moved = retire(&env, &root.join("kept"), &["one".into(), "two".into()]).unwrap();
        assert_eq!(moved.len(), 2 + copies);
        assert!(places(&env, "one").is_empty() && places(&env, "two").is_empty());
        restore(&moved).unwrap();
        assert_eq!((places(&env, "one").len(), places(&env, "two").len()), (2, copies));
        for place in places(&env, "one").into_iter().chain(places(&env, "two")) { assert!(place.join("SKILL.md").is_file(), "{place:?}"); }
        assert_eq!(fs::read_dir(root.join("kept")).unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn names_that_leave_the_folders_and_skills_of_others_are_not_touched() {
        let (root, env) = home();
        for name in ["three", "..", ".", "", "../skills/one", "one/SKILL.md", ".system", "C:one"] {
            assert!(places(&env, name).is_empty(), "{name}");
            assert!(retire(&env, &root.join("kept"), &[name.into()]).is_err(), "{name}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn what_was_installed_again_is_not_written_over_and_the_copy_stays() {
        let (root, env) = home();
        let moved = retire(&env, &root.join("kept"), &["one".into()]).unwrap();
        fs::create_dir(root.join(".claude/skills/one")).unwrap();
        fs::write(root.join(".claude/skills/one/SKILL.md"), "newer").unwrap();
        assert!(restore(&moved).is_err());
        assert_eq!(fs::read_to_string(root.join(".claude/skills/one/SKILL.md")).unwrap(), "newer");
        assert!(moved[0].to.join("SKILL.md").is_file());
        assert!(root.join(".agents/skills/one/SKILL.md").is_file(), "the other copy did come back");
        fs::remove_dir_all(root.join(".claude/skills/one")).unwrap();
        restore(&moved).unwrap();
        assert_eq!(fs::read_to_string(root.join(".claude/skills/one/SKILL.md")).unwrap(), ".claude/skills/one");
        fs::remove_dir_all(root).unwrap();
    }
}
