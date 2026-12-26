//! The terminal without a host exists for the tests of Linux; on Windows every terminal is the host's.
use std::{fs::File, io, sync::Arc};

pub enum Pty {}

pub struct Reader {
    pub file: File,
}

impl Reader {
    pub fn reap(self) {}
}

impl Pty {
    pub fn spawn(_: u16, _: u16, _: u16, _: u16, _: Option<&str>) -> io::Result<(Pty, Reader)> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn pid(&self) -> i32 {
        match *self {}
    }
    pub fn writer(&self) -> Arc<File> {
        match *self {}
    }
    pub fn resize(&self, _: u16, _: u16, _: u16, _: u16) {
        match *self {}
    }
}
