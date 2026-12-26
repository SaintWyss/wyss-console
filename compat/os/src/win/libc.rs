//! The constants the Console names. The `O_` values here are what `OpenOptions::custom_flags`
//! takes on Windows; the ones with no meaning there are zero. `fcntl::OFlag` is a separate type.
#![allow(non_camel_case_types)]
pub type c_int = i32;

pub const ENOENT: i32 = 2;
pub const EACCES: i32 = 5;
pub const EBUSY: i32 = 32;
pub const EINVAL: i32 = 87;
pub const EEXIST: i32 = 183;
pub const ENOTEMPTY: i32 = 145;
pub const ENOTDIR: i32 = 267;
pub const EINTR: i32 = 995;
pub const EIO: i32 = 1117;
pub const ECHILD: i32 = 128;
pub const ELOOP: i32 = 1921;

pub const O_RDONLY: i32 = 0;
pub const O_CLOEXEC: i32 = 0;
pub const O_NONBLOCK: i32 = 0;
/// FILE_FLAG_OPEN_REPARSE_POINT: a link is opened itself, and is then neither a file nor a folder
/// for the metadata of the handle, so a caller that checks what it opened refuses it.
pub const O_NOFOLLOW: i32 = 0x0020_0000;
/// FILE_FLAG_BACKUP_SEMANTICS: what lets a folder be opened at all.
pub const O_DIRECTORY: i32 = 0x0200_0000;

/// Broken-down UTC time, the fields the Console fills.
#[derive(Debug, Clone, Copy, Default)]
pub struct tm {
    pub tm_sec: i32,
    pub tm_min: i32,
    pub tm_hour: i32,
    pub tm_mday: i32,
    pub tm_mon: i32,
    pub tm_year: i32,
    pub tm_wday: i32,
    pub tm_yday: i32,
    pub tm_isdst: i32,
}

/// Seconds since 1970 of a UTC date.
///
/// # Safety
/// `tm` points to a valid structure.
pub unsafe fn timegm(tm: *mut tm) -> i64 {
    // SAFETY: the caller's promise.
    let t = unsafe { &*tm };
    let month = i64::from(t.tm_mon);
    let year = i64::from(t.tm_year) + 1900 + month.div_euclid(12);
    // Days from the civil date, counting years from March.
    let m = month.rem_euclid(12) + 1;
    let y = if m <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(t.tm_mday) - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    days * 86_400 + i64::from(t.tm_hour) * 3600 + i64::from(t.tm_min) * 60 + i64::from(t.tm_sec)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates_become_seconds() {
        let at = |y, mo, d, h, mi, s| {
            let mut t = tm { tm_year: y - 1900, tm_mon: mo - 1, tm_mday: d, tm_hour: h, tm_min: mi, tm_sec: s, ..tm::default() };
            unsafe { timegm(&mut t) }
        };
        assert_eq!(at(1970, 1, 1, 0, 0, 0), 0);
        assert_eq!(at(2000, 2, 29, 12, 0, 0), 951_825_600);
        assert_eq!(at(2026, 12, 26, 3, 4, 5), 1_798_254_245);
    }
}
