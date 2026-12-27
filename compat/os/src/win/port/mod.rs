//! What `std::os::unix` gives the Console, on Windows, and the few services of the system it needs
//! there: private folders, local sockets, contained child processes and the credential store.
use std::path::{Path, PathBuf};

pub mod credentials;
pub mod fd;
pub mod ffi;
pub mod fs;
pub mod net;
pub mod notice;
pub mod process;

/// Gives the process the environment the rest of the Console reads: `HOME` is the profile folder
/// when nobody set it, as Git and the agents take it to be. Call it before any thread starts.
pub fn init() {
    let empty = |name: &str| std::env::var_os(name).is_none_or(|v| v.is_empty());
    if empty("HOME")
        && let Some(home) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty())
    {
        // SAFETY: called first thing in `main`, before any other thread exists.
        unsafe { std::env::set_var("HOME", home) };
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    for (base, usual, ours) in [
        ("XDG_CONFIG_HOME", Some(".config"), &["wyss-console"][..]),
        ("XDG_DATA_HOME", Some(".local/share"), &["wyss-console", "wyss-console-sync"]),
        ("XDG_STATE_HOME", Some(".local/state"), &["wyss-console", "gtk-term"]),
        ("LOCALAPPDATA", None, &["wyss-console"]),
    ] {
        let set = std::env::var_os(base).map(PathBuf::from).filter(|p| p.is_absolute());
        if let Some(base) = set.or_else(|| Some(home.as_ref()?.join(usual?))) {
            // Not fatal here: whoever reads a folder that stayed open refuses it and says so.
            for name in ours {
                let _ = keep_private(&base.join(name));
            }
        }
    }
}

/// Leaves `dir` and all it holds to this user, whatever the folders above pass down. Other programs
/// open the whole profile to accounts of theirs: the sandbox of Codex does, for one.
fn keep_private(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    if fs::lmeta(dir)?.is_dir() { fs::set_mode(dir, 0o700) } else { Ok(()) }
}

/// Says why the program cannot go on, for one that has no console to write in.
pub fn alert(title: &str, text: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(owner: *mut std::ffi::c_void, text: *const u16, title: *const u16, kind: u32) -> i32;
    }
    eprintln!("{title}: {text}");
    const ERROR: u32 = 0x10;
    let (text, title) = (crate::win::wide(text), crate::win::wide(title));
    // SAFETY: two texts ended in zero.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), ERROR) };
}

pub fn hostname() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::fs::lmeta;

    #[test]
    fn a_profile_opened_to_other_accounts_does_not_open_our_folder() {
        let profile = std::env::temp_dir().join(format!("wyss-private-{}", std::process::id()));
        let ours = profile.join("wyss-console");
        std::fs::create_dir_all(ours.join("inner")).unwrap();
        std::fs::write(ours.join("inner/old"), b"x").unwrap();
        // Users of this computer may read it all, from now on and from before.
        let grant = std::process::Command::new("icacls").arg(&profile).args(["/grant", "*S-1-5-32-545:(OI)(CI)RX"]).output().unwrap();
        assert!(grant.status.success(), "{grant:?}");
        let mode = |name: &str| lmeta(ours.join(name)).unwrap().mode() & 0o777;
        // The temporary folder may already be open to some account: only the bits of anybody.
        assert_eq!((mode("") & 7, mode("inner/old") & 7), (5, 4));
        super::keep_private(&ours).unwrap();
        std::fs::write(ours.join("inner/new"), b"x").unwrap();
        assert_eq!((mode(""), mode("inner"), mode("inner/old"), mode("inner/new")), (0o700, 0o700, 0o600, 0o600));
        std::fs::remove_dir_all(profile).unwrap();
    }
}
