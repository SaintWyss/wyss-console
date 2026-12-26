//! What `std::os::unix` gives the Console, on Windows, and the few services of the system it needs
//! there: private folders, local sockets, contained child processes and the credential store.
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
