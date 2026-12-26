//! Files opened relative to an open folder, through the calls Win32 itself is written on. Win32
//! has no `openat`: a path built from a folder's name can be swapped between two steps, a name
//! resolved under an open handle cannot.
use super::{Errno, Result, port::fd::{AsRawFd, RawFd}};
use std::{
    ffi::{OsString, c_void},
    fs::File,
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        io::FromRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{null, null_mut},
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_FOR_BACKUP_INTENT, FILE_OPEN_IF, FILE_OPEN_REPARSE_POINT,
            FILE_RENAME_INFORMATION, FILE_RENAME_POSIX_SEMANTICS, FILE_RENAME_REPLACE_IF_EXISTS, FILE_SYNCHRONOUS_IO_NONALERT,
            FileRenameInformation, FileRenameInformationEx, NtCreateFile, NtSetInformationFile,
        },
    },
    Win32::{
        Foundation::{HANDLE, OBJ_CASE_INSENSITIVE, RtlNtStatusToDosError, UNICODE_STRING},
        Storage::FileSystem::{
            DELETE, FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FILE_DISPOSITION_FLAG_DELETE,
            FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS, FILE_DISPOSITION_INFO,
            FILE_DISPOSITION_INFO_EX, FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, FileAttributeTagInfo, FileDispositionInfo, FileDispositionInfoEx,
            GetFileInformationByHandleEx, GetFinalPathNameByHandleW, READ_CONTROL, SYNCHRONIZE, SetFileInformationByHandle,
        },
        System::{
            IO::IO_STATUS_BLOCK,
            SystemServices::{IO_REPARSE_TAG_MOUNT_POINT, IO_REPARSE_TAG_SYMLINK},
        },
    },
};

/// Enough to ask who owns a file and who may write it.
pub(super) const READ_FACTS: u32 = FILE_READ_ATTRIBUTES | READ_CONTROL | SYNCHRONIZE;
pub(super) const READ: u32 = FILE_GENERIC_READ;
pub(super) const WRITE: u32 = FILE_GENERIC_WRITE;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Create {
    Open,
    New,
    Any,
}

/// Handles are small multiples of four, documented to fit 32 bits.
pub(super) fn handle(fd: RawFd) -> HANDLE {
    fd as isize as HANDLE
}
pub(super) fn raw(file: &File) -> RawFd {
    file.as_raw_fd()
}

/// One name under an open folder, or an absolute path of a local disk.
pub(super) struct Place {
    root: HANDLE,
    name: Vec<u16>,
}
impl Place {
    pub(super) fn new(dir: Option<RawFd>, path: &Path) -> Result<Self> {
        if let Some(dir) = dir {
            let name: Vec<u16> = path.as_os_str().encode_wide().collect();
            // One plain name: no separator, no stream of another file (`name:stream`), no parent.
            let bad = |c: &u16| matches!(*c, 0 | 0x22 | 0x2A | 0x2F | 0x3A | 0x3C | 0x3E | 0x3F | 0x5C | 0x7C);
            if name.is_empty() || name.iter().any(bad) || path == Path::new(".") || path == Path::new("..") {
                return Err(Errno::EINVAL);
            }
            return Ok(Self { root: handle(dir), name });
        }
        let mut parts = path.components();
        let (Some(Component::Prefix(prefix)), Some(Component::RootDir)) = (parts.next(), parts.next()) else {
            return Err(Errno::EINVAL);
        };
        let (Prefix::Disk(disk) | Prefix::VerbatimDisk(disk)) = prefix.kind() else {
            return Err(Errno::EINVAL);
        };
        let mut name: Vec<u16> = r"\??\".encode_utf16().chain([u16::from(disk), 0x3A]).collect();
        let mut any = false;
        for part in parts {
            let Component::Normal(part) = part else {
                return Err(Errno::EINVAL);
            };
            if part.encode_wide().any(|c| c == 0x3A || c == 0x2F) {
                return Err(Errno::EINVAL);
            }
            name.push(0x5C);
            name.extend(part.encode_wide());
            any = true;
        }
        if !any {
            name.push(0x5C);
        }
        Ok(Self { root: null_mut(), name })
    }
}

fn check(status: i32) -> Result<()> {
    if status >= 0 {
        return Ok(());
    }
    // SAFETY: a table lookup.
    Err(Errno::from_win32(unsafe { RtlNtStatusToDosError(status) }))
}

pub(super) fn open(place: &Place, access: u32, create: Create, no_follow: bool, directory: bool) -> Result<File> {
    let bytes = u16::try_from(place.name.len() * 2).map_err(|_| Errno::EINVAL)?;
    let name = UNICODE_STRING { Length: bytes, MaximumLength: bytes, Buffer: place.name.as_ptr().cast_mut() };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: place.root,
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE,
        ..OBJECT_ATTRIBUTES::default()
    };
    let mut options = FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_FOR_BACKUP_INTENT;
    // What is created is never created through a link either.
    if no_follow || create != Create::Open {
        options |= FILE_OPEN_REPARSE_POINT;
    }
    if directory {
        options |= FILE_DIRECTORY_FILE;
    }
    let how = match create {
        Create::Open => FILE_OPEN,
        Create::New => FILE_CREATE,
        Create::Any => FILE_OPEN_IF,
    };
    let mut out: HANDLE = null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: every pointer is to a local that outlives this synchronous call.
    check(unsafe {
        NtCreateFile(
            &mut out,
            access | SYNCHRONIZE,
            &attributes,
            &mut status,
            null(),
            FILE_ATTRIBUTE_NORMAL,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            how,
            options,
            null(),
            0,
        )
    })?;
    // SAFETY: the call just returned this handle and nothing else owns it.
    Ok(unsafe { File::from_raw_handle(out) })
}

/// The reparse tag when the handle is a symbolic link or a junction.
pub(super) fn link_tag(h: HANDLE) -> Result<Option<u32>> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    // SAFETY: a local buffer of the size passed.
    let ok = unsafe {
        GetFileInformationByHandleEx(h, FileAttributeTagInfo, (&raw mut info).cast(), size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32)
    };
    if ok == 0 {
        // A file system without reparse points has no links.
        return match Errno::last() {
            Errno::EINVAL => Ok(None),
            errno => Err(errno),
        };
    }
    let link = info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && matches!(info.ReparseTag, IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT);
    Ok(link.then_some(info.ReparseTag))
}

/// The path an open handle has now, without the `\\?\` prefix.
pub(super) fn path_of(h: HANDLE) -> Result<PathBuf> {
    let mut buffer = vec![0_u16; 512];
    loop {
        // SAFETY: the buffer and its length.
        let n = unsafe { GetFinalPathNameByHandleW(h, buffer.as_mut_ptr(), buffer.len() as u32, 0) } as usize;
        if n == 0 {
            return Err(Errno::last());
        }
        if n < buffer.len() {
            buffer.truncate(n);
            return Ok(plain(PathBuf::from(OsString::from_wide(&buffer))));
        }
        buffer.resize(n + 1, 0);
    }
}

/// `\\?\C:\x` as `C:\x`: the form programs, people and saved settings use. Anything else (a
/// network path, a name only the long form can say) is left as it is.
pub(super) fn plain(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    let Some(rest) = text.strip_prefix(r"\\?\") else {
        return path;
    };
    let bytes = rest.as_bytes();
    let disk = bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\';
    let odd = rest.split('\\').any(|name| name.ends_with(['.', ' ']));
    if disk && !odd && rest.encode_utf16().count() < 248 { PathBuf::from(rest) } else { path }
}

pub(super) fn unlink(place: &Place, directory: bool) -> Result<()> {
    let file = open(place, DELETE, Create::Open, true, directory)?;
    let h = handle(raw(&file));
    let set = |class, info: *const c_void, size: usize| {
        // SAFETY: `info` points to `size` bytes of the class passed.
        unsafe { SetFileInformationByHandle(h, class, info, size as u32) != 0 }
    };
    let ex = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    if set(FileDispositionInfoEx, (&raw const ex).cast(), size_of_val(&ex)) {
        return Ok(());
    }
    // A file system without that call (FAT, some network ones) takes the older one.
    if Errno::last() != Errno::EINVAL {
        return Err(Errno::last());
    }
    let old = FILE_DISPOSITION_INFO { DeleteFile: true };
    if set(FileDispositionInfo, (&raw const old).cast(), size_of_val(&old)) { Ok(()) } else { Err(Errno::last()) }
}

pub(super) fn rename(from: &Place, to: &Place, replace: bool) -> Result<()> {
    let file = open(from, DELETE, Create::Open, true, false)?;
    let head = std::mem::offset_of!(FILE_RENAME_INFORMATION, FileName);
    let size = head + to.name.len() * 2;
    // Eight-byte units: the structure holds a handle.
    let mut buffer = vec![0_u64; size.max(size_of::<FILE_RENAME_INFORMATION>()).div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    let go = |class, flags: u32| {
        let mut status = IO_STATUS_BLOCK::default();
        // SAFETY: `buffer` is aligned and long enough for the header and the name.
        check(unsafe {
            (*info).Anonymous.Flags = flags;
            (*info).RootDirectory = to.root;
            (*info).FileNameLength = (to.name.len() * 2) as u32;
            std::ptr::copy_nonoverlapping(to.name.as_ptr(), info.cast::<u8>().add(head).cast::<u16>(), to.name.len());
            NtSetInformationFile(handle(raw(&file)), &mut status, info.cast(), size as u32, class)
        })
    };
    let posix = FILE_RENAME_POSIX_SEMANTICS | if replace { FILE_RENAME_REPLACE_IF_EXISTS } else { 0 };
    match go(FileRenameInformationEx, posix) {
        Err(Errno::EINVAL | Errno::EIO) => go(FileRenameInformation, u32::from(replace)),
        done => done,
    }
}
