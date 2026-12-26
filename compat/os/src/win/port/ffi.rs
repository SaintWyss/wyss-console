//! The bytes of a name. On Windows they are UTF-8 with unpaired surrogates kept, which is all the
//! callers rely on: ASCII means itself and equal names have equal bytes.
use std::ffi::{OsStr, OsString};

pub trait OsStrExt {
    fn as_bytes(&self) -> &[u8];
    fn from_bytes(bytes: &[u8]) -> &Self;
}
impl OsStrExt for OsStr {
    fn as_bytes(&self) -> &[u8] {
        self.as_encoded_bytes()
    }
    /// Bytes that are not text name nothing here: they give the empty name, which opens no file.
    fn from_bytes(bytes: &[u8]) -> &Self {
        Self::new(std::str::from_utf8(bytes).unwrap_or(""))
    }
}
pub trait OsStringExt {
    fn from_vec(bytes: Vec<u8>) -> Self;
    fn into_vec(self) -> Vec<u8>;
}
impl OsStringExt for OsString {
    fn from_vec(bytes: Vec<u8>) -> Self {
        String::from_utf8(bytes).unwrap_or_default().into()
    }
    fn into_vec(self) -> Vec<u8> {
        self.into_encoded_bytes()
    }
}
