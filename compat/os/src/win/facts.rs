//! Who owns a file and who else may read or write it, from its access list, said in the owner and
//! permission-bit terms the rest of the Console judges places with.
//!
//! Owner: this user is `ME`; SYSTEM, the administrators and the installer service are 0; anybody
//! else is `OTHER`. Bits: the owner's are always set; the group's stand for accounts somebody named
//! one by one (the sandbox of an agent, another person) and the others' for whoever comes: Everyone,
//! Users, no list at all. Denials are ignored, which can only make a place look less private than it is.
use super::{Errno, Result, nt, sys::stat::FileStat, wide};
use std::{ffi::c_void, ptr::null_mut, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
        Authorization::{ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT, SetSecurityInfo},
        DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, GetSecurityDescriptorDacl, GetTokenInformation, INHERIT_ONLY_ACE,
        OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, TOKEN_GROUPS, TOKEN_QUERY, TOKEN_USER,
        TokenGroups, TokenUser,
    },
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_DIRECTORY, FILE_BASIC_INFO, FILE_DELETE_CHILD,
        FILE_READ_DATA, FILE_STANDARD_INFO, FILE_WRITE_DATA, FileBasicInfo, FileStandardInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx, WRITE_DAC, WRITE_OWNER,
    },
    System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
};

pub(super) const ME: u32 = 1000;
const OTHER: u32 = 65_534;

const SYSTEM: &str = "S-1-5-18";
const ADMINISTRATORS: &str = "S-1-5-32-544";
const INSTALLER: &str = "S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
/// CREATOR OWNER and OWNER RIGHTS: whoever owns the file, judged by the owner itself.
const OWNER_WORDS: [&str; 2] = ["S-1-3-0", "S-1-3-4"];
const EVERYONE: &str = "S-1-1-0";
/// An account or a group of this computer or its domain, except the group of every account.
fn is_named(sid: &str) -> bool {
    sid.starts_with("S-1-5-21-") && !sid.ends_with("-513") && !sid.ends_with("-514")
}

const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_READ: u32 = 0x8000_0000;

fn sid_text(sid: PSID) -> Option<String> {
    let mut text: *mut u16 = null_mut();
    // SAFETY: a valid SID in, a string this frees out.
    unsafe {
        if ConvertSidToStringSidW(sid, &mut text) == 0 {
            return None;
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let out = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Some(out)
    }
}

struct Me {
    sid: String,
    /// The user is one of the administrators, elevated or not: what they create elevated can
    /// belong to that group instead of to them.
    administrator: bool,
}

fn token_of(process: HANDLE) -> Option<Me> {
    let mut token: HANDLE = null_mut();
    // SAFETY: a process handle; the token is closed below.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let read = |class| {
        let mut size = 0;
        // SAFETY: asks for the size, then fills a buffer of that size, aligned for pointers.
        unsafe {
            GetTokenInformation(token, class, null_mut(), 0, &mut size);
            let mut buffer = vec![0_u64; (size as usize).div_ceil(8)];
            (size > 0 && GetTokenInformation(token, class, buffer.as_mut_ptr().cast(), size, &mut size) != 0).then_some(buffer)
        }
    };
    let me = (|| {
        let user = read(TokenUser)?;
        let groups = read(TokenGroups)?;
        // SAFETY: the buffers hold the structures their classes document.
        unsafe {
            let sid = sid_text((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid)?;
            let list = groups.as_ptr().cast::<TOKEN_GROUPS>();
            let first = (&raw const (*list).Groups).cast::<windows_sys::Win32::Security::SID_AND_ATTRIBUTES>();
            let administrator =
                (0..(*list).GroupCount as usize).any(|i| sid_text((*first.add(i)).Sid).as_deref() == Some(ADMINISTRATORS));
            Some(Me { sid, administrator })
        }
    })();
    // SAFETY: opened above.
    unsafe { CloseHandle(token) };
    me
}

fn me() -> Option<&'static Me> {
    static CACHED: OnceLock<Option<Me>> = OnceLock::new();
    // SAFETY: a pseudo handle that needs no closing.
    CACHED.get_or_init(|| token_of(unsafe { GetCurrentProcess() })).as_ref()
}

/// Whether process `pid` runs as this user.
pub(super) fn process_is_mine(pid: u32) -> bool {
    // SAFETY: the handle is closed before returning.
    let theirs = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let theirs = token_of(process);
        CloseHandle(process);
        theirs
    };
    matches!((theirs, me()), (Some(a), Some(b)) if a.sid == b.sid)
}

/// The descriptor `GetSecurityInfo` allocates.
struct Descriptor(PSECURITY_DESCRIPTOR);
impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by the system for this caller.
        unsafe { LocalFree(self.0) };
    }
}

/// (owner number, bits for others and group).
fn access(h: HANDLE, directory: bool) -> Result<(u32, u32)> {
    let (mut owner, mut dacl, mut descriptor): (PSID, *mut ACL, PSECURITY_DESCRIPTOR) = (null_mut(), null_mut(), null_mut());
    // SAFETY: out pointers to locals; `owner` and `dacl` point inside `descriptor`.
    let code = unsafe {
        GetSecurityInfo(h, SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION, &mut owner, null_mut(), &mut dacl, null_mut(), &mut descriptor)
    };
    if code != 0 {
        return Err(Errno::from_win32(code));
    }
    let _keep = Descriptor(descriptor);
    let me = me().ok_or(Errno::EACCES)?;
    let uid = match sid_text(owner) {
        Some(sid) if sid == me.sid => ME,
        Some(sid) if sid == ADMINISTRATORS && me.administrator => ME,
        Some(sid) if [SYSTEM, ADMINISTRATORS, INSTALLER].contains(&sid.as_str()) => 0,
        _ => OTHER,
    };
    if dacl.is_null() {
        // No list: everything to everybody.
        return Ok((uid, 0o077));
    }
    let mut size = ACL_SIZE_INFORMATION::default();
    // SAFETY: a valid list and a local buffer.
    if unsafe { GetAclInformation(dacl, (&raw mut size).cast(), size_of_val(&size) as u32, AclSizeInformation) } == 0 {
        return Err(Errno::last());
    }
    // In a folder, adding a subfolder alone replaces nothing that is there: that is what every
    // account can do at the root of a disk, as in a sticky `/tmp`.
    let write = GENERIC_ALL | GENERIC_WRITE | FILE_WRITE_DATA | FILE_DELETE_CHILD | DELETE | WRITE_DAC | WRITE_OWNER
        | if directory { 0 } else { FILE_ADD_SUBDIRECTORY };
    let read = GENERIC_ALL | GENERIC_READ | FILE_READ_DATA;
    let mut bits = 0;
    for i in 0..size.AceCount {
        let mut ace: *mut c_void = null_mut();
        // SAFETY: an index below the count; the entry lives in the descriptor.
        let (kind, flags) = unsafe {
            if GetAce(dacl, i, &mut ace) == 0 {
                return Err(Errno::last());
            }
            let head = &*ace.cast::<ACE_HEADER>();
            (head.AceType, head.AceFlags)
        };
        if u32::from(flags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        let (mask, sid) = match kind {
            // SAFETY: a plain allow entry, or an allow entry with a condition: same start.
            0 | 9 => unsafe {
                let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
                ((*ace).Mask, sid_text((&raw mut (*ace).SidStart).cast()))
            },
            // Denials and audits give nothing.
            1..=3 | 6 | 10 => continue,
            // Not an entry this understands: assume the worst.
            _ => (GENERIC_ALL, None),
        };
        let who = sid.as_deref().unwrap_or(EVERYONE);
        if who == me.sid || [SYSTEM, ADMINISTRATORS, INSTALLER].contains(&who) || OWNER_WORDS.contains(&who) {
            continue;
        }
        let triple = u32::from(mask & read != 0) * 4 + u32::from(mask & write != 0) * 2 + u32::from(directory && mask & read != 0);
        bits |= if is_named(who) { triple << 3 } else { triple | triple << 3 };
    }
    Ok((uid, bits))
}

/// 100 ns units since 1601 as seconds and nanoseconds since 1970.
fn time(ticks: i64) -> (i64, i64) {
    let ticks = ticks - 116_444_736_000_000_000;
    (ticks.div_euclid(10_000_000), ticks.rem_euclid(10_000_000) * 100)
}

fn runs(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["exe", "com", "cmd", "bat"].iter().any(|known| e.eq_ignore_ascii_case(known)))
}

pub(super) fn of(h: HANDLE) -> Result<FileStat> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    let mut basic = FILE_BASIC_INFO::default();
    let mut standard = FILE_STANDARD_INFO::default();
    // SAFETY: local buffers of the sizes passed.
    let ok = unsafe {
        GetFileInformationByHandle(h, &mut info) != 0
            && GetFileInformationByHandleEx(h, FileBasicInfo, (&raw mut basic).cast(), size_of_val(&basic) as u32) != 0
            && GetFileInformationByHandleEx(h, FileStandardInfo, (&raw mut standard).cast(), size_of_val(&standard) as u32) != 0
    };
    if !ok {
        return Err(Errno::last());
    }
    let directory = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    let link = nt::link_tag(h)?.is_some();
    let (uid, others) = access(h, directory)?;
    let (kind, own) = if link {
        (0o120_000, 0o700)
    } else if directory {
        (0o040_000, 0o700)
    } else {
        (0o100_000, if nt::path_of(h).is_ok_and(|p| runs(&p)) { 0o700 } else { 0o600 })
    };
    let pair = |high: u32, low: u32| u64::from(high) << 32 | u64::from(low);
    let (st_mtime, st_mtime_nsec) = time(basic.LastWriteTime);
    let (st_ctime, st_ctime_nsec) = time(basic.ChangeTime);
    Ok(FileStat {
        st_dev: u64::from(info.dwVolumeSerialNumber),
        st_ino: pair(info.nFileIndexHigh, info.nFileIndexLow),
        st_nlink: if standard.DeletePending { 0 } else { u64::from(info.nNumberOfLinks) },
        st_mode: kind | own | others,
        st_uid: uid,
        st_gid: OTHER,
        st_size: if directory { 0 } else { pair(info.nFileSizeHigh, info.nFileSizeLow) as i64 },
        st_mtime,
        st_mtime_nsec,
        st_ctime,
        st_ctime_nsec,
    })
}

/// Lets the account `sid` read and run the file, on top of what its list says. Nothing changes when
/// the list already names that account.
pub(super) fn let_read(h: HANDLE, sid: PSID) -> Result<()> {
    use windows_sys::Win32::Security::Authorization::{
        EXPLICIT_ACCESS_W, GRANT_ACCESS, SetEntriesInAclW, TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
    };
    use windows_sys::Win32::Security::GetAce;
    let wanted = sid_text(sid).ok_or(Errno::EINVAL)?;
    let (mut old, mut new, mut descriptor): (*mut ACL, *mut ACL, PSECURITY_DESCRIPTOR) = (null_mut(), null_mut(), null_mut());
    // SAFETY: out pointers to locals; `old` lives inside `descriptor`, `new` is freed here.
    unsafe {
        let code = GetSecurityInfo(h, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), &mut old, null_mut(), &mut descriptor);
        if code != 0 {
            return Err(Errno::from_win32(code));
        }
        let _keep = Descriptor(descriptor);
        for i in 0..if old.is_null() { 0 } else { u32::from((*old).AceCount) } {
            let mut ace: *mut c_void = null_mut();
            if GetAce(old, i, &mut ace) != 0
                && (*ace.cast::<ACE_HEADER>()).AceType == 0
                && sid_text((&raw mut (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast()).as_ref() == Some(&wanted)
            {
                return Ok(());
            }
        }
        const READ_AND_RUN: u32 = 0x0012_00A9;
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: READ_AND_RUN,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: 0,
            Trustee: TRUSTEE_W { TrusteeForm: TRUSTEE_IS_SID, TrusteeType: TRUSTEE_IS_UNKNOWN, ptstrName: sid.cast(), ..Default::default() },
        };
        match SetEntriesInAclW(1, &entry, old, &mut new) {
            0 => {}
            code => return Err(Errno::from_win32(code)),
        }
        let code = SetSecurityInfo(h, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null_mut(), null_mut(), new, null_mut());
        LocalFree(new.cast());
        if code == 0 { Ok(()) } else { Err(Errno::from_win32(code)) }
    }
}

/// Leaves the file to this user, SYSTEM and the administrators when `mode` gives nothing to group
/// and others and it is open to them now. A wider mode changes nothing: Windows inherits it.
pub(super) fn restrict(h: HANDLE, mode: u32) -> Result<()> {
    let stat = of(h)?;
    if mode & 0o077 != 0 || stat.st_mode & 0o077 == 0 {
        return Ok(());
    }
    let me = me().ok_or(Errno::EACCES)?;
    let inherit = if stat.st_mode & 0o170_000 == 0o040_000 { "OICI" } else { "" };
    let text = wide(format!("D:P(A;{inherit};FA;;;SY)(A;{inherit};FA;;;BA)(A;{inherit};FA;;;{})", me.sid));
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: a NUL-terminated string in, a descriptor this frees out; the list lives inside it.
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(text.as_ptr(), 1, &mut descriptor, null_mut()) == 0 {
            return Err(Errno::last());
        }
        let _keep = Descriptor(descriptor);
        let (mut present, mut defaulted, mut dacl): (i32, i32, *mut ACL) = (0, 0, null_mut());
        if GetSecurityDescriptorDacl(descriptor, &mut present, &mut dacl, &mut defaulted) == 0 {
            return Err(Errno::last());
        }
        match SetSecurityInfo(h, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION, null_mut(), null_mut(), dacl, null_mut()) {
            0 => Ok(()),
            code => Err(Errno::from_win32(code)),
        }
    }
}
