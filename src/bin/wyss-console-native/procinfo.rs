//! What the window shows about a terminal's process, read from `/proc` and the files of a git
//! checkout: memory of the process and everything it started, its current folder, and the branch.
//! Nothing here runs a program (no `git`), and a process id is only an observation.

use std::path::Path;

#[cfg(unix)]
#[path = "procinfo_linux.rs"]
mod system;
#[cfg(windows)]
#[path = "procinfo_windows.rs"]
mod system;
pub use system::*;

/// What git says about a folder, without asking git.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Git {
    NoRepo,
    Branch(String),
    Detached(String),
}

/// Looks for `.git` from `dir` upwards and reads its `HEAD`. `.git` may be a folder or a file
/// (`gitdir: <path>`, worktrees and submodules).
pub fn git_state(dir: &Path) -> Git {
    use wyss_console::project::{self, Branch};
    for root in dir.ancestors() {
        if root.join(".git").symlink_metadata().is_ok_and(|meta| meta.is_dir() || meta.is_file()) {
            return match project::head_ref(root) {
                Some(Branch::Named(name)) => Git::Branch(name),
                Some(Branch::Detached(sha)) => Git::Detached(sha.chars().take(7).collect()),
                None => Git::NoRepo,
            };
        }
    }
    Git::NoRepo
}

/// `/home/me/x` -> `~/x`.
pub fn home_short(path: &str, home: Option<&str>) -> String {
    match home {
        #[cfg(windows)]
        Some(h) if path == h || path.starts_with(&format!("{h}\\")) => format!("~{}", path[h.len()..].replace('\\', "/")),
        Some(h) if !h.is_empty() && (path == h || path.starts_with(&format!("{h}/"))) => format!("~{}", &path[h.len()..]),
        _ => path.to_owned(),
    }
}

/// "11 MB" like the Console: whole megabytes (rounded), `—` when unknown.
pub fn mb(bytes: Option<u64>) -> String {
    match bytes {
        Some(b) => format!("{} MB", (b + (1 << 19)) >> 20),
        None => "—".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    fn me() -> i32 {
        std::process::id() as i32
    }

    #[test]
    fn rss_of_this_process_matches_status() {
        let own = vm_rss(me()).expect("VmRSS");
        let v: Vec<u8> = std::hint::black_box(vec![7; 32 << 20]);
        let after = vm_rss(me()).unwrap();
        assert!(after >= own, "{after} < {own}");
        assert_eq!(v[1 << 20], 7);
        assert!(own > 1 << 20, "a test process is bigger than 1 MB");
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn tree_includes_descendants_and_sums_their_memory() {
        // sh -> sleep: the tree of the shell holds both.
        let mut sh = Command::new("sh").args(["-c", "sleep 30 & wait"]).stdout(Stdio::null()).spawn().unwrap();
        let sh_pid = sh.id() as i32;
        let mut kids = Vec::new();
        for _ in 0..50 {
            kids = tree(sh_pid).unwrap_or_default();
            if kids.len() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(kids.len() >= 2, "tree of the shell: {kids:?}");
        let total = tree_rss(sh_pid).unwrap();
        let parts: u64 = kids.iter().filter_map(|p| vm_rss(*p)).sum();
        assert!(total.abs_diff(parts) < 1 << 20, "{total} vs {parts}");
        // Kill the sleep first, then the shell: only our own children.
        for p in kids.iter().skip(1) {
            let _ = Command::new("kill").arg(p.to_string()).status();
        }
        let _ = sh.kill();
        let _ = sh.wait();
        assert!(tree(sh_pid).is_none() || vm_rss(sh_pid).is_none());
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn cwd_follows_the_process() {
        let here = std::env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(cwd(me()).unwrap().canonicalize().unwrap(), here);
        let scratch = std::env::temp_dir().canonicalize().unwrap();
        let child = Command::new("sleep").arg("30").current_dir(&scratch).spawn();
        let mut child = child.unwrap();
        let got = cwd(child.id() as i32);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(got, Some(scratch));
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("procinfo-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn git_branch_is_read_from_head_going_up() {
        let d = scratch("git");
        fs::create_dir_all(d.join(".git")).unwrap();
        fs::create_dir_all(d.join("a/b")).unwrap();
        fs::write(d.join(".git/HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        assert_eq!(git_state(&d.join("a/b")), Git::Branch("feat/x".into()));
        fs::write(d.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git_state(&d), Git::Detached("0123456".into()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    #[cfg_attr(windows, ignore = "a fixture of Linux: a shell script, a POSIX path or permission bits")]
    fn a_real_worktree_shows_its_branch_and_a_loose_gitdir_pointer_does_not() {
        let d = scratch("gitfile");
        let git = |dir: &Path, args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "init.defaultBranch=main"])
                .args(args)
                .current_dir(dir)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        let main = d.join("main");
        fs::create_dir_all(&main).unwrap();
        git(&main, &["init", "-q"]);
        git(&main, &["commit", "-q", "--allow-empty", "-m", "x"]);
        git(&main, &["worktree", "add", "-qb", "linked", d.join("wt").to_str().unwrap()]);
        assert_eq!(git_state(&d.join("wt")), Git::Branch("linked".into()));
        // A `.git` file pointing at a folder that is not this checkout's worktree is not followed.
        fs::create_dir_all(d.join("loose")).unwrap();
        fs::create_dir_all(d.join("real")).unwrap();
        fs::write(d.join("real/HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(d.join("loose/.git"), format!("gitdir: {}\n", d.join("real").display())).unwrap();
        assert_eq!(git_state(&d.join("loose")), Git::NoRepo);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn no_git_when_there_is_none() {
        let d = scratch("nogit");
        // /tmp itself may sit inside nothing: the scratch folder has no `.git` above it.
        assert_eq!(git_state(&d), Git::NoRepo);
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn home_is_abbreviated_only_on_a_folder_boundary() {
        assert_eq!(home_short("/home/me", Some("/home/me")), "~");
        assert_eq!(home_short("/home/me/x", Some("/home/me")), "~/x");
        assert_eq!(home_short("/home/mex", Some("/home/me")), "/home/mex");
        assert_eq!(home_short("/tmp", Some("/home/me")), "/tmp");
        assert_eq!(home_short("/tmp", None), "/tmp");
    }

    #[test]
    fn megabytes_round_to_whole() {
        assert_eq!(mb(Some(11 << 20)), "11 MB");
        assert_eq!(mb(Some((11 << 20) + (600 << 10))), "12 MB");
        assert_eq!(mb(None), "—");
    }
}
