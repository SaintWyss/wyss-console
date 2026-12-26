//! Local sockets. Windows has `AF_UNIX`; the standard library does not offer it yet, so the socket
//! is made with Winsock and held in a `TcpStream`, whose reads, writes and time limits only use
//! the handle.
//!
//! One process listens on a path at a time: the listener holds `<path>.lock` open without sharing,
//! and the system lets go of it when the process ends however it ends. A socket file left behind by
//! a dead one can therefore be removed without racing a living one.
use crate::win::facts;
use std::{
    io::{self, Read, Write},
    net::{Shutdown, TcpStream},
    os::windows::{
        fs::OpenOptionsExt,
        io::{AsRawSocket, FromRawSocket},
    },
    path::Path,
    ptr::null_mut,
    sync::Once,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation},
    Networking::WinSock::{
        AF_UNIX, FIONBIO, INVALID_SOCKET, POLLRDNORM, SIO_AF_UNIX_GETPEERPID, SOCK_STREAM, SOCKADDR_UN, SOCKET, WSADATA, WSAGetLastError,
        WSAIoctl, WSAPOLLFD, WSAPoll, WSAStartup, accept, bind, closesocket, connect, ioctlsocket, listen, socket,
    },
};

fn last() -> io::Error {
    // SAFETY: reads this thread's last socket error.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
}

#[derive(Debug)]
struct Raw(SOCKET);
impl Drop for Raw {
    fn drop(&mut self) {
        // SAFETY: this value owns the socket.
        unsafe { closesocket(self.0) };
    }
}
impl Raw {
    fn new() -> io::Result<Self> {
        static START: Once = Once::new();
        START.call_once(|| {
            let mut data = WSADATA::default();
            // SAFETY: a local buffer.
            unsafe { WSAStartup(0x0202, &mut data) };
        });
        // SAFETY: plain numbers.
        Self::own(unsafe { socket(i32::from(AF_UNIX), SOCK_STREAM, 0) })
    }
    fn own(s: SOCKET) -> io::Result<Self> {
        if s == INVALID_SOCKET {
            return Err(last());
        }
        // The programs this process starts must not hold its connections open.
        // SAFETY: an open socket is a handle.
        unsafe { SetHandleInformation(s as _, HANDLE_FLAG_INHERIT, 0) };
        Ok(Self(s))
    }
    fn stream(self) -> UnixStream {
        // SAFETY: ownership moves to the stream.
        let stream = unsafe { TcpStream::from_raw_socket(self.0 as _) };
        std::mem::forget(self);
        UnixStream(stream)
    }
}

fn address(path: &Path) -> io::Result<SOCKADDR_UN> {
    let text = path.to_str().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "socket path is not Unicode"))?;
    let mut a = SOCKADDR_UN { sun_family: AF_UNIX, ..SOCKADDR_UN::default() };
    if text.len() >= a.sun_path.len() || text.contains('\0') {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "socket path is too long"));
    }
    for (to, from) in a.sun_path.iter_mut().zip(text.bytes()) {
        *to = from as i8;
    }
    Ok(a)
}

#[derive(Debug)]
pub struct UnixStream(TcpStream);
impl UnixStream {
    pub fn connect<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let (s, a) = (Raw::new()?, address(path.as_ref())?);
        // SAFETY: a local address and its size.
        if unsafe { connect(s.0, (&raw const a).cast(), size_of_val(&a) as i32) } != 0 {
            let error = last();
            // With nothing at that path Windows speaks of the network (WSAENETDOWN).
            let gone = std::fs::symlink_metadata(path.as_ref()).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
            return Err(if gone { io::ErrorKind::NotFound.into() } else { error });
        }
        Ok(s.stream())
    }
    /// Two ends joined to each other.
    pub fn pair() -> io::Result<(Self, Self)> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!("wyss-pair-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let listener = UnixListener::bind(&path)?;
        let one = Self::connect(&path)?;
        let (other, ()) = listener.accept()?;
        drop(listener);
        for name in [path.clone(), path.with_extension("lock")] {
            let _ = std::fs::remove_file(name);
        }
        Ok((one, other))
    }
    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }
    pub fn set_read_timeout(&self, limit: Option<Duration>) -> io::Result<()> {
        self.0.set_read_timeout(limit)
    }
    pub fn set_write_timeout(&self, limit: Option<Duration>) -> io::Result<()> {
        self.0.set_write_timeout(limit)
    }
    pub fn set_nonblocking(&self, on: bool) -> io::Result<()> {
        self.0.set_nonblocking(on)
    }
    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        self.0.shutdown(how)
    }
}
impl Read for UnixStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}
impl Write for UnixStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Read for &UnixStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (&self.0).read(buffer)
    }
}
impl Write for &UnixStream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        (&self.0).write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(Debug)]
pub struct UnixListener {
    socket: Raw,
    _lock: std::fs::File,
}
impl UnixListener {
    /// `AddrInUse` when another process listens there.
    pub fn bind<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let path = path.as_ref();
        let mut lock = path.as_os_str().to_owned();
        lock.push(".lock");
        let lock = std::fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(lock).map_err(|e| {
            // ERROR_SHARING_VIOLATION: somebody holds it.
            if e.raw_os_error() == Some(32) { io::ErrorKind::AddrInUse.into() } else { e }
        })?;
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let (s, a) = (Raw::new()?, address(path)?);
        // SAFETY: a local address and its size; then an open, bound socket.
        if unsafe { bind(s.0, (&raw const a).cast(), size_of_val(&a) as i32) != 0 || listen(s.0, 64) != 0 } {
            return Err(last());
        }
        Ok(Self { socket: s, _lock: lock })
    }
    pub fn accept(&self) -> io::Result<(UnixStream, ())> {
        // SAFETY: an open, listening socket; the peer's address is not asked for.
        let s = Raw::own(unsafe { accept(self.socket.0, null_mut(), null_mut()) })?;
        Ok((s.stream(), ()))
    }
    pub fn set_nonblocking(&self, on: bool) -> io::Result<()> {
        let mut value = u32::from(on);
        // SAFETY: an open socket and a local number.
        if unsafe { ioctlsocket(self.socket.0, FIONBIO, &mut value) } != 0 { Err(last()) } else { Ok(()) }
    }
}

/// Waits until somebody connects, `ms` at most.
pub fn wait_connection(listener: &UnixListener, ms: u16) {
    let mut ready = WSAPOLLFD { fd: listener.socket.0, events: POLLRDNORM, revents: 0 };
    // SAFETY: one local structure.
    if unsafe { WSAPoll(&mut ready, 1, i32::from(ms)) } < 0 {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The process at the other end runs as this user.
pub fn peer_is_me(stream: &UnixStream) -> bool {
    let (mut pid, mut n) = (0_u32, 0_u32);
    // SAFETY: an open socket and local buffers of the sizes passed.
    let ok = unsafe {
        WSAIoctl(stream.0.as_raw_socket() as SOCKET, SIO_AF_UNIX_GETPEERPID, null_mut(), 0, (&raw mut pid).cast(), 4, &mut n, null_mut(), None) == 0
    };
    ok && facts::process_is_mine(pid)
}
