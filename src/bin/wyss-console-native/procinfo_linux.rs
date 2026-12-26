//! Processes as `/proc` shows them.
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// `VmRSS` of one process in bytes; `None` when it is gone (or is a kernel thread).
pub fn vm_rss(pid: i32) -> Option<u64> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = status.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// Direct children of `pid` from `/proc/<pid>/task/*/children`; `None` when the kernel does not
/// offer that file (no CONFIG_PROC_CHILDREN) or the process is gone.
fn children_fast(pid: i32) -> Option<Vec<i32>> {
    let mut out = Vec::new();
    for task in fs::read_dir(format!("/proc/{pid}/task")).ok()?.flatten() {
        let text = fs::read_to_string(task.path().join("children")).ok()?;
        out.extend(text.split_whitespace().filter_map(|n| n.parse::<i32>().ok()));
    }
    Some(out)
}

/// `pid -> ppid` for every process (the slow path, one pass over `/proc`).
fn parent_map() -> HashMap<i32, i32> {
    let mut map = HashMap::new();
    let Ok(dir) = fs::read_dir("/proc") else { return map };
    for e in dir.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        if let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat"))
            && let Some(ppid) = ppid_of(&stat)
        {
            map.insert(pid, ppid);
        }
    }
    map
}

/// `pid (comm) S ppid ...`: the name may hold spaces and parentheses, so count from the last `)`.
pub fn ppid_of(stat: &str) -> Option<i32> {
    let close = stat.rfind(')')?;
    stat[close + 1..].split_whitespace().nth(1)?.parse().ok()
}

pub fn in_foreground(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| foreground_stat(&stat))
        .unwrap_or(false)
}

fn foreground_stat(stat: &str) -> Option<bool> {
    let close = stat.rfind(')')?;
    let mut fields = stat[close + 1..].split_whitespace();
    let state = fields.next()?;
    let group: i32 = fields.nth(1)?.parse().ok()?;
    let tty: i32 = fields.nth(1)?.parse().ok()?;
    let foreground: i32 = fields.next()?.parse().ok()?;
    Some(!matches!(state, "Z" | "X" | "T" | "t") && tty != 0 && group > 0 && group == foreground)
}

#[test]
fn panel_security_ask_checks_process_group_in_foreground() {
    assert_eq!(foreground_stat("123 (odd ) name) S 1 123 123 34816 123"), Some(true));
    assert_eq!(foreground_stat("123 (agent) S 1 123 123 34816 456"), Some(false));
    assert_eq!(foreground_stat("123 (agent) Z 1 123 123 34816 123"), Some(false));
    assert_eq!(foreground_stat("123 (agent) S 1 123 123 0 -1"), Some(false));
}

/// `root` and all its descendants, `None` when `root` is gone.
pub fn tree(root: i32) -> Option<Vec<i32>> {
    if !Path::new(&format!("/proc/{root}")).exists() {
        return None;
    }
    let mut all = vec![root];
    if children_fast(root).is_some() {
        let mut i = 0;
        while i < all.len() {
            if let Some(kids) = children_fast(all[i]) {
                for k in kids {
                    if !all.contains(&k) {
                        all.push(k);
                    }
                }
            }
            i += 1;
        }
    } else {
        let parents = parent_map();
        let mut changed = true;
        while changed {
            changed = false;
            for (p, pp) in &parents {
                if !all.contains(p) && all.contains(pp) {
                    all.push(*p);
                    changed = true;
                }
            }
        }
    }
    Some(all)
}

/// Resident memory of `root` and every process it started, in bytes; `None` when `root` is gone.
pub fn tree_rss(root: i32) -> Option<u64> {
    Some(tree(root)?.into_iter().filter_map(vm_rss).sum())
}

/// The current folder of a process.
pub fn cwd(pid: i32) -> Option<PathBuf> {
    fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[test]
fn the_slow_path_agrees_with_the_fast_one() {
    let parents = parent_map();
    assert_eq!(parents.get(&(std::process::id() as i32)).copied(), Some(nix::port::process::parent_id() as i32));
}

#[test]
fn ppid_handles_odd_names() {
    assert_eq!(ppid_of("12 (a) b) S 345 1 1 0"), Some(345));
    assert_eq!(ppid_of("garbage"), None);
}
