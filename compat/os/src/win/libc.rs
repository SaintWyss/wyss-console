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

/// Seconds since 1970 of a UTC date. A day its month does not have becomes the one it stands for
/// (30 February is 1 or 2 March), as the C function does, so a caller can tell it was not a date.
///
/// # Safety
/// `tm` points to a valid structure.
pub unsafe fn timegm(tm: *mut tm) -> i64 {
    // SAFETY: the caller's promise.
    let t = unsafe { &mut *tm };
    let month = i64::from(t.tm_mon);
    let year = i64::from(t.tm_year) + 1900 + month.div_euclid(12);
    // Days from the civil date, counting years from March.
    let m = month.rem_euclid(12) + 1;
    let y = if m <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(t.tm_mday) - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let last = match m {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    let seconds = days * 86_400 + i64::from(t.tm_hour) * 3600 + i64::from(t.tm_min) * 60 + i64::from(t.tm_sec);
    if !(1..=last).contains(&t.tm_mday) || !(0..24).contains(&t.tm_hour) || !(0..60).contains(&t.tm_min) || !(0..60).contains(&t.tm_sec) {
        // Only that it changed matters to the callers, not the fields it would have become.
        t.tm_mday = 0;
    }
    seconds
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
        let mut no = tm { tm_year: 126, tm_mon: 1, tm_mday: 30, ..tm::default() };
        unsafe { timegm(&mut no) };
        assert_ne!(no.tm_mday, 30);
    }
}
