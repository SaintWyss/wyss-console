//! Files with an owner, permission bits and an identity.
use super::fd::AsRawFd;
use crate::win::{facts, nt, sys::stat::FileStat};
use std::{
    fs::{DirBuilder, File, Metadata, OpenOptions},
    io,
    os::windows::fs::{FileExt as _, MetadataExt as _, OpenOptionsExt as Win},
    path::{Path, PathBuf},
};

/// Owner, permission bits and identity, read from the open file and its access list. The standard
/// library's own metadata has none of them on Windows.
#[derive(Debug, Clone, Copy)]
pub struct Meta(FileStat);
impl Meta {
    fn kind(&self) -> u32 {
        self.0.st_mode & 0o170_000
    }
    pub fn is_file(&self) -> bool {
        self.kind() == 0o100_000
    }
    pub fn is_dir(&self) -> bool {
        self.kind() == 0o040_000
    }
    pub fn is_symlink(&self) -> bool {
        self.kind() == 0o120_000
    }
    pub fn file_type(&self) -> Self {
        *self
    }
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> u64 {
        self.0.st_size.max(0) as u64
    }
    pub fn uid(&self) -> u32 {
        self.0.st_uid
    }
    pub fn gid(&self) -> u32 {
        self.0.st_gid
    }
    pub fn mode(&self) -> u32 {
        self.0.st_mode
    }
    pub fn dev(&self) -> u64 {
        self.0.st_dev
    }
    pub fn ino(&self) -> u64 {
        self.0.st_ino
    }
    pub fn nlink(&self) -> u64 {
        self.0.st_nlink
    }
    pub fn mtime(&self) -> i64 {
        self.0.st_mtime
    }
    pub fn mtime_nsec(&self) -> i64 {
        self.0.st_mtime_nsec
    }
    pub fn ctime(&self) -> i64 {
        self.0.st_ctime
    }
    pub fn ctime_nsec(&self) -> i64 {
        self.0.st_ctime_nsec
    }
    pub fn modified(&self) -> io::Result<std::time::SystemTime> {
        let since = std::time::Duration::new(self.0.st_mtime.max(0) as u64, self.0.st_mtime_nsec as u32);
        Ok(std::time::UNIX_EPOCH + since)
    }
}

pub fn fmeta(file: &File) -> io::Result<Meta> {
    Ok(Meta(facts::of(nt::handle(file.as_raw_fd()))?))
}
fn by_path(path: &Path, flags: u32) -> io::Result<Meta> {
    let file = Win::custom_flags(OpenOptions::new().access_mode(nt::READ_FACTS), BACKUP | flags).open(path)?;
    fmeta(&file)
}
const BACKUP: u32 = 0x0200_0000;
const OPEN_LINK: u32 = 0x0020_0000;
/// Without following a final link.
pub fn lmeta(path: impl AsRef<Path>) -> io::Result<Meta> {
    by_path(path.as_ref(), OPEN_LINK)
}
pub fn meta(path: impl AsRef<Path>) -> io::Result<Meta> {
    by_path(path.as_ref(), 0)
}

/// A mode with nothing for group and others closes the file to them; a wider one changes nothing.
pub fn set_mode(path: impl AsRef<Path>, mode: u32) -> io::Result<()> {
    const WRITE_DAC: u32 = 0x0004_0000;
    let file = Win::custom_flags(OpenOptions::new().access_mode(nt::READ_FACTS | WRITE_DAC), BACKUP | OPEN_LINK).open(path)?;
    Ok(facts::restrict(nt::handle(file.as_raw_fd()), mode)?)
}
pub fn set_file_mode(file: &File, mode: u32) -> io::Result<()> {
    set_mode(&fd_path(file), mode)
}

/// The real path, in the short form people and programs use.
pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    std::fs::canonicalize(path).map(nt::plain)
}

/// NTFS journals the rename itself, and a folder cannot be flushed without the right to write it.
pub fn sync_dir(_: &File) -> io::Result<()> {
    Ok(())
}

/// The path of what `fd` has open. A name that opens nothing when the handle has no path.
pub fn fd_path(fd: &impl AsRawFd) -> PathBuf {
    nt::path_of(nt::handle(fd.as_raw_fd())).unwrap_or_else(|_| PathBuf::from(r"\\?\C:\?"))
}

/// The root an absolute path hangs from (`C:\`), and the path below it.
pub fn split_root(path: &Path) -> Option<(PathBuf, &Path)> {
    let mut parts = path.components();
    let mut root = PathBuf::new();
    root.push(parts.next().filter(|p| matches!(p, std::path::Component::Prefix(_)))?);
    root.push(parts.next().filter(|p| matches!(p, std::path::Component::RootDir))?);
    Some((root, parts.as_path()))
}
/// A regular file with an extension Windows starts as a program.
pub fn executable(path: &Path) -> bool {
    meta(path).is_ok_and(|m| m.is_file() && m.mode() & 0o100 != 0)
}

/// A symbolic link, or a junction where the account may not make links and the target is a folder.
pub fn symlink<P: AsRef<Path>, Q: AsRef<Path>>(original: P, link: Q) -> io::Result<()> {
    let (original, link) = (original.as_ref(), link.as_ref());
    let real = if original.is_absolute() {
        original.to_path_buf()
    } else {
        link.parent().unwrap_or(Path::new("")).join(original)
    };
    if !real.is_dir() {
        return std::os::windows::fs::symlink_file(original, link);
    }
    std::os::windows::fs::symlink_dir(original, link).or_else(|_| junction(&real, link))
}

/// Write bits that make a folder on the way, or a file the owner edits, not to be believed.
///
/// An account named one by one does not count here: the sandbox of Codex gives its own the whole
/// profile, and refusing all of it would leave its users without the Console. What holds our
/// programs and our data is judged by every bit, and closes itself.
///
/// The limit: such an account can still edit in place a file of the owner that it was given, and
/// the owner does not change; and it can rename a folder on the way and put another there, with
/// another program inside. Nothing here notices either. Whoever gave the permission opened that
/// for every program installed below.
pub const STRANGERS_WRITE: u32 = 0o002;

/// Puts `from` in the place of `to`, which opens at every moment: as the old file or as the new.
/// `std::fs::rename` refuses readers for an instant while it replaces.
pub fn replace(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    Ok(crate::win::fcntl::renameat(None, from.as_ref(), None, to.as_ref())?)
}

/// Removes the link itself, never what it points at: one to a folder is a folder entry here.
pub fn remove_link(path: impl AsRef<Path>) -> io::Result<()> {
    let path = path.as_ref();
    std::fs::remove_file(path).or_else(|error| {
        if lmeta(path)?.is_symlink() { std::fs::remove_dir(path) } else { Err(error) }
    })
}

fn junction(target: &Path, link: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::{IO::DeviceIoControl, Ioctl::FSCTL_SET_REPARSE_POINT, SystemServices::IO_REPARSE_TAG_MOUNT_POINT};
    let target = canonicalize(target)?;
    let shown: Vec<u16> = target.as_os_str().encode_wide().collect();
    let real: Vec<u16> = r"\??\".encode_utf16().chain(shown.iter().copied()).collect();
    // The names end in a NUL that their lengths do not count.
    let names: Vec<u16> = real.iter().chain(&[0]).chain(&shown).chain(&[0]).copied().collect();
    let bytes = |v: &[u16]| (v.len() * 2) as u16;
    let mut data = Vec::new();
    data.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    for n in [8 + bytes(&names), 0, 0, bytes(&real), bytes(&real) + 2, bytes(&shown)] {
        data.extend(n.to_le_bytes());
    }
    data.extend(names.iter().flat_map(|c| c.to_le_bytes()));
    std::fs::create_dir(link)?;
    let done = (|| {
        let dir = Win::custom_flags(OpenOptions::new().write(true), BACKUP | OPEN_LINK).open(link)?;
        let mut n = 0;
        // SAFETY: an open folder, a local buffer and its length.
        let ok = unsafe {
            DeviceIoControl(nt::handle(dir.as_raw_fd()), FSCTL_SET_REPARSE_POINT, data.as_ptr().cast(), data.len() as u32, std::ptr::null_mut(), 0, &mut n, std::ptr::null_mut())
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    })();
    if done.is_err() {
        let _ = std::fs::remove_dir(link);
    }
    done
}

/// Times only: owner and identity come from [`Meta`].
pub trait MetadataExt {
    fn mtime(&self) -> i64;
    fn mtime_nsec(&self) -> i64;
}
impl MetadataExt for Metadata {
    fn mtime(&self) -> i64 {
        (self.last_write_time() as i64 - 116_444_736_000_000_000).div_euclid(10_000_000)
    }
    fn mtime_nsec(&self) -> i64 {
        (self.last_write_time() as i64 - 116_444_736_000_000_000).rem_euclid(10_000_000) * 100
    }
}

/// `mode` is accepted and has no effect: a new file takes the access list of its folder, and the
/// Console's folders are closed with [`set_mode`].
pub trait OpenOptionsExt {
    fn mode(&mut self, mode: u32) -> &mut Self;
    fn custom_flags(&mut self, flags: i32) -> &mut Self;
}
impl OpenOptionsExt for OpenOptions {
    fn mode(&mut self, _: u32) -> &mut Self {
        self
    }
    fn custom_flags(&mut self, flags: i32) -> &mut Self {
        Win::custom_flags(self, flags as u32)
    }
}
pub trait DirBuilderExt {
    fn mode(&mut self, mode: u32) -> &mut Self;
}
impl DirBuilderExt for DirBuilder {
    fn mode(&mut self, _: u32) -> &mut Self {
        self
    }
}

pub trait FileExt {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize>;
}
impl FileExt for File {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        match self.seek_read(buffer, offset) {
            // ERROR_HANDLE_EOF: past the end is zero bytes, not a failure.
            Err(error) if error.raw_os_error() == Some(38) => Ok(0),
            read => read,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path, sync::atomic::{AtomicBool, Ordering}, time::{Duration, Instant}};

    /// (times a file replaced over and over did not open, times it could not be replaced).
    fn refusals(replace: impl Fn(&Path, &Path) -> std::io::Result<()> + Sync) -> (usize, usize) {
        let dir = std::env::temp_dir().join(format!("wyss-replace-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("file");
        fs::write(&file, b"whole").unwrap();
        let stop = AtomicBool::new(false);
        let out = std::thread::scope(|s| {
            let readers: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| {
                        let mut refused = 0;
                        while !stop.load(Ordering::Relaxed) {
                            match fs::read(&file) {
                                Ok(bytes) => assert_eq!(bytes, b"whole"),
                                Err(_) => refused += 1,
                            }
                        }
                        refused
                    })
                })
                .collect();
            let (start, mut failed) = (Instant::now(), 0);
            while start.elapsed() < Duration::from_secs(1) {
                let new = dir.join("new");
                fs::write(&new, b"whole").unwrap();
                failed += usize::from(replace(&new, &file).is_err());
            }
            stop.store(true, Ordering::Relaxed);
            (readers.into_iter().map(|r| r.join().unwrap()).sum(), failed)
        });
        fs::remove_dir_all(dir).unwrap();
        out
    }

    #[test]
    fn a_file_opens_at_every_moment_of_its_replacement() {
        // With `std::fs::rename` here, some runs count thousands.
        assert_eq!(refusals(|a, b| super::replace(a, b)), (0, 0));
    }
}
