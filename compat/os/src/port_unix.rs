//! `std::os::unix`, and the operations whose Windows body is different.
pub use std::os::{fd, unix::ffi};

/// Nothing to prepare: `HOME` and the rest come from the session.
pub fn init() {}

/// Says why the program cannot go on.
pub fn alert(program: &str, text: &str) {
    eprintln!("{program}: {text}");
}

/// This computer's name, as the system reports it.
pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_owned()
}

pub mod fs {
    pub use std::os::unix::fs::*;
    use std::{
        fs::{File, Metadata, Permissions},
        io,
        os::fd::AsRawFd,
        path::{Path, PathBuf},
    };

    /// Owner, permission bits and identity of a file.
    pub type Meta = Metadata;

    pub fn fmeta(file: &File) -> io::Result<Meta> {
        file.metadata()
    }
    /// Without following a final link.
    pub fn lmeta(path: impl AsRef<Path>) -> io::Result<Meta> {
        std::fs::symlink_metadata(path)
    }
    pub fn meta(path: impl AsRef<Path>) -> io::Result<Meta> {
        std::fs::metadata(path)
    }
    pub fn set_mode(path: impl AsRef<Path>, mode: u32) -> io::Result<()> {
        std::fs::set_permissions(path, Permissions::from_mode(mode))
    }
    pub fn set_file_mode(file: &File, mode: u32) -> io::Result<()> {
        file.set_permissions(Permissions::from_mode(mode))
    }
    pub fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }
    /// Write bits that make a folder on the way, or a file the owner edits, not to be believed.
    pub const STRANGERS_WRITE: u32 = 0o022;
    pub use std::fs::{remove_file as remove_link, rename as replace};
    /// Makes a rename inside `dir` durable.
    pub fn sync_dir(dir: &File) -> io::Result<()> {
        dir.sync_all()
    }
    /// A path that names what `fd` has open, whatever its name does afterwards.
    pub fn fd_path(fd: &impl AsRawFd) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", fd.as_raw_fd()))
    }
    /// The root an absolute path hangs from, and the path below it.
    pub fn split_root(path: &Path) -> Option<(PathBuf, &Path)> {
        Some((PathBuf::from("/"), path.strip_prefix("/").ok()?))
    }
    /// Whether the file can be started as a program.
    pub fn executable(path: &Path) -> bool {
        path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
}

pub mod process {
    pub use std::os::unix::process::*;
    use std::{
        io,
        path::{Path, PathBuf},
        process::{Child, Command},
    };

    /// A command that runs behind the window: on Windows it must not open a console of its own.
    pub fn quiet(command: &mut Command) -> &mut Command {
        command
    }

    /// Everything one command started, to be ended together.
    pub struct Group(nix::unistd::Pid);
    impl Group {
        pub fn kill(&self) {
            let _ = nix::sys::signal::killpg(self.0, nix::sys::signal::Signal::SIGKILL);
        }
    }
    pub fn spawn_group(command: &mut Command) -> io::Result<(Child, Group)> {
        let child = command.process_group(0).spawn()?;
        let group = Group(nix::unistd::Pid::from_raw(child.id() as i32));
        Ok((child, group))
    }
    /// Starts `command` so that it outlives this process.
    pub fn spawn_detached(command: &mut Command) -> io::Result<Child> {
        command.process_group(0).spawn()
    }
    /// Scripts that only start another program exist on Windows.
    pub fn unshim(program: &Path, args: Vec<String>) -> io::Result<(PathBuf, Vec<String>)> {
        Ok((program.to_owned(), args))
    }
}

pub mod net {
    pub use std::os::unix::net::*;
    use nix::poll::{PollFd, PollFlags, poll};
    use std::os::fd::AsFd;

    /// Waits until somebody connects, `ms` at most.
    pub fn wait_connection(listener: &UnixListener, ms: u16) {
        let mut ready = [PollFd::new(listener.as_fd(), PollFlags::POLLIN)];
        let _ = poll(&mut ready, ms);
    }
    /// The process at the other end runs as this user.
    pub fn peer_is_me(stream: &UnixStream) -> bool {
        use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
        getsockopt(stream, PeerCredentials)
            .is_ok_and(|credentials| credentials.uid() == nix::unistd::geteuid().as_raw())
    }
}
