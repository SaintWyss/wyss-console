//! The names of `nix` the Console uses, over Win32 and the NT file calls.
pub mod dir;
pub mod errno;
pub mod fcntl;
pub mod libc;
pub mod port;
pub mod sys;
pub mod unistd;
mod facts;
mod nt;

pub use errno::Errno;
pub type Result<T> = std::result::Result<T, Errno>;

/// UTF-16 with the final NUL Win32 asks for.
pub(crate) fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.as_ref().encode_wide().chain([0]).collect()
}
