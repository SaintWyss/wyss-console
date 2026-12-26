//! Accounts and names. Windows has no numeric user: `facts` maps an owner to three numbers, this
//! user (`ME`), the system and its administrators (0) and anybody else.
use super::{Result, facts, fcntl::at, nt, port::fd::RawFd};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uid(u32);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gid(u32);
impl Uid {
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
    pub const fn as_raw(self) -> u32 {
        self.0
    }
}
impl Gid {
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
    pub const fn as_raw(self) -> u32 {
        self.0
    }
}
pub fn geteuid() -> Uid {
    Uid(facts::ME)
}
pub fn getuid() -> Uid {
    geteuid()
}

/// Accounts are not named to the Console on Windows: no declared writer exists.
#[derive(Debug, Clone)]
pub struct User {
    pub uid: Uid,
}
impl User {
    pub fn from_name(_: &str) -> Result<Option<Self>> {
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlinkatFlags {
    RemoveDir,
    NoRemoveDir,
}
pub fn unlinkat<P: AsRef<Path> + ?Sized>(dir: Option<RawFd>, path: &P, flag: UnlinkatFlags) -> Result<()> {
    let root = at(dir, path.as_ref())?;
    nt::unlink(&root, flag == UnlinkatFlags::RemoveDir)
}
