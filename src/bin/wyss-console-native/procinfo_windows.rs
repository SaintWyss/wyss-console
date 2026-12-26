//! Processes as Windows shows them.
use nix::port::process;
use std::path::PathBuf;

pub fn vm_rss(pid: i32) -> Option<u64> {
    process::memory(pid as u32)
}

/// Windows has no foreground group: a terminal holds the agent it was opened with, or its shell.
pub fn in_foreground(pid: u32) -> bool {
    process::times(pid).is_some()
}

/// `root` and all its descendants, `None` when `root` is gone.
pub fn tree(root: i32) -> Option<Vec<i32>> {
    Some(process::tree(root as u32)?.into_iter().map(|pid| pid as i32).collect())
}

/// Resident memory of `root` and every process it started, in bytes; `None` when `root` is gone.
pub fn tree_rss(root: i32) -> Option<u64> {
    Some(tree(root)?.into_iter().filter_map(vm_rss).sum())
}

/// The current folder of a process.
pub fn cwd(pid: i32) -> Option<PathBuf> {
    process::cwd(pid as u32)
}
