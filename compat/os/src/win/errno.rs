//! Error numbers with their Unix names; the values are the Win32 codes, so an `io::Error` made
//! from one has the right kind and compares equal to what the standard library reports.
use super::libc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum Errno {
    ENOENT = libc::ENOENT,
    EACCES = libc::EACCES,
    EBUSY = libc::EBUSY,
    EEXIST = libc::EEXIST,
    ENOTDIR = libc::ENOTDIR,
    ENOTEMPTY = libc::ENOTEMPTY,
    ELOOP = libc::ELOOP,
    EINVAL = libc::EINVAL,
    EINTR = libc::EINTR,
    EIO = libc::EIO,
    ECHILD = libc::ECHILD,
    EXDEV = 17,
}

impl Errno {
    /// The nearest name for a Win32 code.
    pub fn from_win32(code: u32) -> Self {
        match code {
            2 | 3 | 53 | 67 | 123 | 161 => Self::ENOENT,
            5 | 19 | 65 | 1307 | 1314 => Self::EACCES,
            32 | 33 | 170 => Self::EBUSY,
            80 | 183 => Self::EEXIST,
            267 => Self::ENOTDIR,
            17 => Self::EXDEV,
            145 => Self::ENOTEMPTY,
            87 => Self::EINVAL,
            995 => Self::EINTR,
            1920 | 1921 | 4390 | 4392 | 4393 | 4394 => Self::ELOOP,
            _ => Self::EIO,
        }
    }
    pub fn last() -> Self {
        // SAFETY: reads this thread's last error.
        Self::from_win32(unsafe { windows_sys::Win32::Foundation::GetLastError() })
    }
}
impl From<Errno> for std::io::Error {
    fn from(errno: Errno) -> Self {
        Self::from_raw_os_error(errno as i32)
    }
}
impl From<std::io::Error> for Errno {
    fn from(error: std::io::Error) -> Self {
        error.raw_os_error().map_or(Self::EIO, |code| Self::from_win32(code as u32))
    }
}
impl std::fmt::Display for Errno {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Errno {}
