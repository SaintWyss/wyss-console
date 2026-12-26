//! What `std::os::unix` gives the Console, on Windows, and the few services of the system it needs
//! there: private folders, local sockets, contained child processes and the credential store.
pub mod credentials;
pub mod fd;
pub mod ffi;
pub mod fs;
pub mod net;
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
}

pub fn hostname() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}
