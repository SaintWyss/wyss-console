//! What Wyss Console asks of the operating system, under one set of names.
//!
//! On Unix this crate *is* `nix`, plus `port`: `std::os::unix` and a few helpers whose Unix body is
//! one call. On Windows the same names are written over Win32 and the NT file calls, with the same
//! promises: a handle opened relative to a directory handle, a link that is never followed when it
//! must not be, and owner and permission facts read from the real access list. Only what the
//! Console uses is here.
#[cfg(unix)]
pub use nix::*;
#[cfg(unix)]
#[path = "port_unix.rs"]
pub mod port;

#[cfg(windows)]
mod win;
#[cfg(windows)]
pub use win::*;
