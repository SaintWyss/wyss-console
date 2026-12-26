//! Listing a folder that is already open.
use super::{Result, nt, port::fd::{FromRawFd, OwnedFd, RawFd}};
use std::ffi::{CStr, CString};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    File,
    Directory,
    Symlink,
}
#[derive(Debug, Clone)]
pub struct Entry {
    name: CString,
    kind: Option<Type>,
}
impl Entry {
    pub fn file_name(&self) -> &CStr {
        &self.name
    }
    pub fn file_type(&self) -> Option<Type> {
        self.kind
    }
}
pub struct Dir(OwnedFd);
impl Dir {
    pub fn from_fd(fd: RawFd) -> Result<Self> {
        // SAFETY: the caller hands over a descriptor it owns, as `nix` asks.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
    }
    pub fn iter(&mut self) -> impl Iterator<Item = Result<Entry>> + '_ {
        // ponytail: listed through the path the handle has now; a folder renamed in between is
        // an error or an empty list, never another folder's names.
        let found = nt::path_of(nt::handle(super::port::fd::AsRawFd::as_raw_fd(&self.0)))
            .and_then(|path| Ok(std::fs::read_dir(path)?));
        let (entries, error) = match found {
            Ok(entries) => (Some(entries), None),
            Err(error) => (None, Some(Err(error))),
        };
        error.into_iter().chain(entries.into_iter().flatten().map(|entry| {
            let entry = entry?;
            let kind = entry.file_type().ok().and_then(|t| {
                if t.is_symlink() {
                    Some(Type::Symlink)
                } else if t.is_dir() {
                    Some(Type::Directory)
                } else if t.is_file() {
                    Some(Type::File)
                } else {
                    None
                }
            });
            let name = CString::new(entry.file_name().into_encoded_bytes()).map_err(|_| super::Errno::EINVAL)?;
            Ok(Entry { name, kind })
        }))
    }
}
