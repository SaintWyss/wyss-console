//! When each skill was last used. Claude Code keeps counters in its own state files; Codex keeps
//! none, so its day is the last one a command of a session of its named the skill's file. Read-only.
//! Days are those of the owner's clock: `offset` is how many seconds it is ahead of UTC.
use crate::native::store;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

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
pub fn read(home: &Path, base: &Path, offset: i64) -> BTreeMap<String, u64> {
    let mut files = vec![home.join(".claude.json")];
    files.extend(std::fs::read_dir(base.join("launch-homes")).into_iter().flatten().flatten().map(|dir| dir.path().join(".claude.json")));
    let mut latest = BTreeMap::new();
    for file in files {
        let Some(state) = store::read_bounded(&file, MAX_BYTES).and_then(|bytes| serde_json::from_slice::<State>(&bytes).ok()) else { continue };
        for (name, usage) in state.skills {
            let day = local_day(usage.last / 1000, offset);
            let entry = latest.entry(name).or_insert(day);
            *entry = day.max(*entry);
        }
    }
    latest
}

/// The day it was at that second of UTC.
pub fn local_day(second: u64, offset: i64) -> u64 {
    second.saturating_add_signed(offset) / 86_400
}

/// A session longer than this is not read.
const MAX_SESSION: u64 = 256 * 1024 * 1024;
type Days = BTreeMap<String, u64>;
/// The seconds each session said when it had that length: they only grow, and most never change again.
static SESSIONS: Mutex<Option<HashMap<PathBuf, (u64, Days)>>> = Mutex::new(None);

/// Skill name to the last day a Codex session named its `SKILL.md` in a command, in days since the epoch.
pub fn codex(env: &crate::agentconfig::Environment, offset: i64) -> Days {
    read_codex(&env.codex_dir()).into_iter().map(|(name, second)| (name, local_day(second, offset))).collect()
}

fn read_codex(codex: &Path) -> Days {
    let mut kept = SESSIONS.lock().unwrap_or_else(PoisonError::into_inner);
    let before = kept.take().unwrap_or_default();
    let (mut now, mut latest) = (HashMap::new(), Days::new());
    for (path, size) in sessions(&codex.join("sessions")) {
        let days = match before.get(&path) {
            Some((length, days)) if *length == size => days.clone(),
            _ => std::fs::read(&path).map(|bytes| opened(&String::from_utf8_lossy(&bytes))).unwrap_or_default(),
        };
        for (name, day) in &days {
            let entry = latest.entry(name.clone()).or_insert(*day);
            *entry = (*day).max(*entry);
        }
        now.insert(path, (size, days));
    }
    *kept = Some(now);
    latest
}

/// The session files, in folders by year, month and day.
fn sessions(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut folders = vec![root.to_path_buf()];
    for _ in 0..3 {
        folders = folders.iter().flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| entry.path()).collect();
    }
    folders.iter().flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten().flatten())
        .filter(|entry| entry.path().extension().is_some_and(|end| end == "jsonl"))
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok().filter(|meta| meta.is_file() && meta.len() <= MAX_SESSION)?.len())))
        .collect()
}

/// The skills whose file a command of this session names. What a command printed, and the list of
/// skills every session starts with, name them too and are not a use.
fn opened(text: &str) -> Days {
    let mut days = Days::new();
    for (at, _) in text.match_indices("SKILL.md") {
        let start = text[..at].rfind('\n').map_or(0, |end| end + 1);
        let line = &text[start..text[at..].find('\n').map_or(text.len(), |end| at + end)];
        if !["\"function_call\"", "\"custom_tool_call\"", "\"local_shell_call\""].iter().any(|kind| line.contains(&format!("\"type\":{kind}"))) { continue; }
        let separator = ['/', '\\'];
        let before = text[start..at].trim_end_matches(separator);
        let Some((rest, name)) = before.rsplit_once(separator) else { continue };
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')) { continue; }
        if !rest.trim_end_matches(separator).ends_with("skills") { continue; }
        let Some(day) = line.split_once("\"timestamp\":\"").and_then(|(_, stamp)| second(stamp)) else { continue };
        let entry = days.entry(name.to_owned()).or_insert(day);
        *entry = day.max(*entry);
    }
    days
}

/// Seconds since the epoch of a text that starts with `2026-12-30T10:00`, in UTC.
fn second(stamp: &str) -> Option<u64> {
    let (hour, minute) = (stamp.get(11..13)?.parse::<u64>().ok()?, stamp.get(14..16)?.parse::<u64>().ok()?);
    Some(day(stamp)? * 86_400 + hour * 3600 + minute * 60)
}

/// Days since the epoch of a text that starts with `2026-12-30`.
fn day(stamp: &str) -> Option<u64> {
    let (year, month, day) = (stamp.get(..4)?.parse::<u64>().ok()?, stamp.get(5..7)?.parse::<u64>().ok()?, stamp.get(8..10)?.parse::<u64>().ok()?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) { return None; }
    // The year starts in March: a leap day is then the last one.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    (year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day).checked_sub(719_469)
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
        let used = read(&root, &root, 0);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(used, BTreeMap::from([("p:y".to_owned(), 0), ("x".to_owned(), 10)]));
    }

    #[test]
    fn a_date_becomes_its_day() {
        for (text, days) in [("1970-01-01T00:00:00Z", 0), ("2000-02-29", 11_016), ("2000-03-01", 11_017), ("2026-12-30T10:00", 20_817)] {
            assert_eq!(day(text), Some(days), "{text}");
        }
        for text in ["", "2026", "2026-13-01", "ayer, tarde"] { assert_eq!(day(text), None, "{text}"); }
    }

    #[test]
    fn codex_used_what_a_command_opened_and_not_what_was_listed_or_printed() {
        let root = std::env::temp_dir().join(format!("used-{}", uuid::Uuid::new_v4().simple()));
        let folder = root.join("sessions/2026/12/30");
        std::fs::create_dir_all(&folder).unwrap();
        let line = |day: &str, kind: &str, text: &str| format!("{}\n", serde_json::json!({"timestamp": format!("{day}T10:00:00Z"), "type": "response_item", "payload": {"type": kind, "arguments": text}}));
        let file = folder.join("rollout-a.jsonl");
        std::fs::write(&file, [
            line("2026-12-29", "message", "r0/listed/SKILL.md ~/.agents/skills/listed/SKILL.md"),
            line("2026-12-29", "function_call_output", "/home/o/.agents/skills/printed/SKILL.md"),
            line("2026-12-29", "function_call", r#"{"cmd":"cat /home/o/.agents/skills/find-bugs/SKILL.md"}"#),
            line("2026-12-30", "custom_tool_call", r#"{"cmd":"cat ~/.agents/skills/find-bugs/SKILL.md docs/other/SKILL.md"}"#),
            line("2026-12-28", "function_call", r#"{"cmd":"type C:\\Users\\o\\.agents\\skills\\pdf\\SKILL.md"}"#),
        ].concat()).unwrap();
        let ten = |day: u64| day * 86_400 + 36_000;
        assert_eq!(read_codex(&root), BTreeMap::from([("find-bugs".to_owned(), ten(20_817)), ("pdf".to_owned(), ten(20_815))]));
        // Ten in the morning of UTC is still the day before eleven hours behind.
        assert_eq!((local_day(ten(20_817), 0), local_day(ten(20_817), -11 * 3600)), (20_817, 20_816));
        // It grew: read again.
        let more = line("2026-12-30", "local_shell_call", "cat skills/later/SKILL.md");
        std::io::Write::write_all(&mut std::fs::OpenOptions::new().append(true).open(&file).unwrap(), more.as_bytes()).unwrap();
        assert!(read_codex(&root).contains_key("later"));
        std::fs::remove_dir_all(&root).unwrap();
        assert!(read_codex(&root).is_empty());
    }
}
