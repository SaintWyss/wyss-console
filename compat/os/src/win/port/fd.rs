//! Descriptors: a Win32 handle under the names and types of the Unix ones. A handle is documented
//! to fit 32 bits, so it travels as an `i32` like a descriptor does.
use std::{
    fs::File,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle, RawHandle},
};

pub type RawFd = i32;

fn number(handle: RawHandle) -> RawFd {
    handle as isize as RawFd
}
fn handle(fd: RawFd) -> RawHandle {
    fd as isize as RawHandle
}

pub trait AsRawFd {
    fn as_raw_fd(&self) -> RawFd;
}
pub trait IntoRawFd {
    fn into_raw_fd(self) -> RawFd;
}
pub trait FromRawFd: Sized {
    /// # Safety
    /// `fd` is an open handle the caller owns and gives away.
    unsafe fn from_raw_fd(fd: RawFd) -> Self;
}

#[derive(Debug)]
pub struct OwnedFd(OwnedHandle);
impl OwnedFd {
    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }
}
impl AsRawFd for OwnedFd {
    fn as_raw_fd(&self) -> RawFd {
        number(self.0.as_raw_handle())
    }
}
impl AsRawFd for File {
    fn as_raw_fd(&self) -> RawFd {
        number(self.as_raw_handle())
    }
}
impl<T: AsRawFd + ?Sized> AsRawFd for &T {
    fn as_raw_fd(&self) -> RawFd {
        (**self).as_raw_fd()
    }
}
impl IntoRawFd for OwnedFd {
    fn into_raw_fd(self) -> RawFd {
        number(self.0.into_raw_handle())
    }
}
impl IntoRawFd for File {
    fn into_raw_fd(self) -> RawFd {
        number(self.into_raw_handle())
    }
}
impl FromRawFd for OwnedFd {
    unsafe fn from_raw_fd(fd: RawFd) -> Self {
        // SAFETY: the caller's promise.
        Self(unsafe { OwnedHandle::from_raw_handle(handle(fd)) })
    }
}
impl FromRawFd for File {
    unsafe fn from_raw_fd(fd: RawFd) -> Self {
        // SAFETY: the caller's promise.
        unsafe { File::from_raw_handle(handle(fd)) }
    }
}
impl From<File> for OwnedFd {
    fn from(file: File) -> Self {
        Self(file.into())
    }
}
impl From<OwnedFd> for File {
    fn from(fd: OwnedFd) -> Self {
        fd.0.into()
    }
}
