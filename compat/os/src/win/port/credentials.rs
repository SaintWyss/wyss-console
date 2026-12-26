//! The Windows Credential Manager: small secrets, encrypted by the system for this account.
use crate::win::wide;
use std::{io, ptr::null_mut};
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};

/// The secret stored under `name`, or `None` when there is none. The caller overwrites it.
pub fn load(name: &str) -> io::Result<Option<Vec<u8>>> {
    let name = wide(name);
    let mut found: *mut CREDENTIALW = null_mut();
    // SAFETY: a NUL-terminated name in; what comes out is overwritten and freed here.
    unsafe {
        if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
            let error = io::Error::last_os_error();
            // ERROR_NOT_FOUND
            return if error.raw_os_error() == Some(1168) { Ok(None) } else { Err(error) };
        }
        let (at, len) = ((*found).CredentialBlob, (*found).CredentialBlobSize as usize);
        let bytes = if len == 0 { Vec::new() } else { std::slice::from_raw_parts(at, len).to_vec() };
        for i in 0..len {
            at.add(i).write_volatile(0);
        }
        CredFree(found.cast());
        Ok(Some(bytes))
    }
}

pub fn store(name: &str, account: &str, secret: &[u8]) -> io::Result<()> {
    let (mut name, mut account) = (wide(name), wide(account));
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        CredentialBlobSize: secret.len() as u32,
        CredentialBlob: secret.as_ptr().cast_mut(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        UserName: account.as_mut_ptr(),
        ..CREDENTIALW::default()
    };
    // SAFETY: every pointer is to a local; the call only reads them.
    if unsafe { CredWriteW(&credential, 0) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

pub fn remove(name: &str) -> io::Result<()> {
    // SAFETY: a NUL-terminated name.
    if unsafe { CredDeleteW(wide(name).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}
