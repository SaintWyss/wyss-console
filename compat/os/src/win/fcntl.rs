//! Opening and renaming relative to an open folder, and whole-file locks.
use super::{Errno, Result, nt, port::fd::RawFd, sys::stat::Mode};
use std::{ffi::OsString, fs::File, path::Path};
use windows_sys::Win32::{
    Foundation::ERROR_LOCK_VIOLATION,
    Storage::FileSystem::{LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx, UnlockFileEx},
    System::IO::OVERLAPPED,
};

bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct OFlag: i32 {
        const O_WRONLY = 0o1;
        const O_RDWR = 0o2;
        const O_CREAT = 0o100;
        const O_EXCL = 0o200;
        const O_NOCTTY = 0o400;
        const O_TRUNC = 0o1000;
        const O_NONBLOCK = 0o4000;
        const O_DIRECTORY = 0o200_000;
        const O_NOFOLLOW = 0o400_000;
        const O_CLOEXEC = 0o2_000_000;
    }
}
impl OFlag {
    pub const O_RDONLY: Self = Self::empty();
}
bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct AtFlags: i32 {
        const AT_SYMLINK_NOFOLLOW = 0x100;
    }
}
bitflags::bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct RenameFlags: u32 {
        const RENAME_NOREPLACE = 1;
    }
}

/// A name inside `dir`, or an absolute path when there is none.
pub(super) fn at(dir: Option<RawFd>, path: &Path) -> Result<nt::Place> {
    nt::Place::new(dir, path)
}

pub fn openat<P: AsRef<Path> + ?Sized>(dir: Option<RawFd>, path: &P, flags: OFlag, _: Mode) -> Result<RawFd> {
    let access = if flags.contains(OFlag::O_RDWR) {
        nt::READ | nt::WRITE
    } else if flags.contains(OFlag::O_WRONLY) {
        nt::WRITE | nt::READ_FACTS
    } else {
        nt::READ
    };
    let create = if flags.contains(OFlag::O_CREAT | OFlag::O_EXCL) {
        nt::Create::New
    } else if flags.contains(OFlag::O_CREAT) {
        nt::Create::Any
    } else {
        nt::Create::Open
    };
    let no_follow = flags.contains(OFlag::O_NOFOLLOW);
    let file = nt::open(&at(dir, path.as_ref())?, access, create, no_follow, flags.contains(OFlag::O_DIRECTORY))?;
    if no_follow && nt::link_tag(nt::handle(nt::raw(&file)))?.is_some() {
        return Err(Errno::ELOOP);
    }
    if flags.contains(OFlag::O_TRUNC) {
        file.set_len(0)?;
    }
    Ok(super::port::fd::IntoRawFd::into_raw_fd(file))
}
pub fn open<P: AsRef<Path> + ?Sized>(path: &P, flags: OFlag, mode: Mode) -> Result<RawFd> {
    openat(None, path, flags, mode)
}

pub fn readlinkat<P: AsRef<Path> + ?Sized>(dir: Option<RawFd>, path: &P) -> Result<OsString> {
    let base = match dir {
        Some(dir) => nt::path_of(nt::handle(dir))?,
        None => std::path::PathBuf::new(),
    };
    Ok(std::fs::read_link(base.join(path.as_ref()))?.into_os_string())
}

pub fn renameat<P: AsRef<Path> + ?Sized, Q: AsRef<Path> + ?Sized>(from: Option<RawFd>, old: &P, to: Option<RawFd>, new: &Q) -> Result<()> {
    nt::rename(&at(from, old.as_ref())?, &at(to, new.as_ref())?, true)
}
pub fn renameat2<P: AsRef<Path> + ?Sized, Q: AsRef<Path> + ?Sized>(from: Option<RawFd>, old: &P, to: Option<RawFd>, new: &Q, flags: RenameFlags) -> Result<()> {
    nt::rename(&at(from, old.as_ref())?, &at(to, new.as_ref())?, !flags.contains(RenameFlags::RENAME_NOREPLACE))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlockArg {
    LockShared,
    LockExclusive,
    LockSharedNonblock,
    LockExclusiveNonblock,
}
/// A lock held until dropped. Windows locks are mandatory, so what is locked is one byte far past
/// the end of any file: the contents stay readable to everybody.
#[derive(Debug)]
pub struct Flock<T = File>(File, std::marker::PhantomData<T>);
const FAR: u32 = 0x7FFF_FFFF;
fn far() -> OVERLAPPED {
    let mut place = OVERLAPPED::default();
    place.Anonymous.Anonymous.OffsetHigh = FAR;
    place
}
impl Flock<File> {
    pub fn lock(file: File, how: FlockArg) -> std::result::Result<Self, (File, Errno)> {
        let mut flags = 0;
        if matches!(how, FlockArg::LockExclusive | FlockArg::LockExclusiveNonblock) {
            flags |= LOCKFILE_EXCLUSIVE_LOCK;
        }
        if matches!(how, FlockArg::LockSharedNonblock | FlockArg::LockExclusiveNonblock) {
            flags |= LOCKFILE_FAIL_IMMEDIATELY;
        }
        // SAFETY: an open handle and a local structure that outlives this synchronous call.
        if unsafe { LockFileEx(nt::handle(nt::raw(&file)), flags, 0, 1, 0, &mut far()) } != 0 {
            return Ok(Self(file, std::marker::PhantomData));
        }
        let error = std::io::Error::last_os_error();
        let busy = error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32);
        Err((file, if busy { Errno::EBUSY } else { error.into() }))
    }
}
impl std::ops::Deref for Flock<File> {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0
    }
}
impl std::ops::DerefMut for Flock<File> {
    fn deref_mut(&mut self) -> &mut File {
        &mut self.0
    }
}
impl<T> Drop for Flock<T> {
    fn drop(&mut self) {
        // SAFETY: the handle is still open; closing it would release the lock too, later.
        unsafe { UnlockFileEx(nt::handle(nt::raw(&self.0)), 0, 1, 0, &mut far()) };
    }
}
