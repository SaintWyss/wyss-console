pub mod stat {
    //! `fstat` and its family, from the handle and its access list.
    use crate::win::{
        Result, facts,
        fcntl::{AtFlags, at},
        nt,
        port::fd::RawFd,
    };
    use std::path::Path;

    bitflags::bitflags! {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct Mode: u32 {
            const S_IRUSR = 0o400;
            const S_IWUSR = 0o200;
            const S_IXUSR = 0o100;
            const S_IRWXU = 0o700;
            const S_IRWXG = 0o070;
            const S_IRWXO = 0o007;
        }
    }
    /// A kind of file. Not flags: `S_IFLNK` shares bits with `S_IFREG`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SFlag(u32);
    impl SFlag {
        pub const S_IFMT: Self = Self(0o170_000);
        pub const S_IFREG: Self = Self(0o100_000);
        pub const S_IFDIR: Self = Self(0o040_000);
        pub const S_IFLNK: Self = Self(0o120_000);
        pub const fn from_bits_truncate(bits: u32) -> Self {
            Self(bits & Self::S_IFMT.0)
        }
        pub const fn bits(self) -> u32 {
            self.0
        }
    }
    impl std::ops::BitAnd for SFlag {
        type Output = Self;
        fn bitand(self, other: Self) -> Self {
            Self(self.0 & other.0)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct FileStat {
        pub st_dev: u64,
        pub st_ino: u64,
        pub st_nlink: u64,
        pub st_mode: u32,
        pub st_uid: u32,
        pub st_gid: u32,
        pub st_size: i64,
        pub st_mtime: i64,
        pub st_mtime_nsec: i64,
        pub st_ctime: i64,
        pub st_ctime_nsec: i64,
    }

    pub fn fstat(fd: RawFd) -> Result<FileStat> {
        facts::of(nt::handle(fd))
    }
    pub fn fstatat<P: AsRef<Path> + ?Sized>(dir: Option<RawFd>, path: &P, flags: AtFlags) -> Result<FileStat> {
        let place = at(dir, path.as_ref())?;
        let file = nt::open(&place, nt::READ_FACTS, nt::Create::Open, flags.contains(AtFlags::AT_SYMLINK_NOFOLLOW), false)?;
        fstat(nt::raw(&file))
    }
    pub fn mkdirat<P: AsRef<Path> + ?Sized>(dir: Option<RawFd>, path: &P, _: Mode) -> Result<()> {
        nt::open(&at(dir, path.as_ref())?, nt::READ_FACTS, nt::Create::New, true, true).map(drop)
    }
    pub fn fchmod(fd: RawFd, mode: Mode) -> Result<()> {
        facts::restrict(nt::handle(fd), mode.bits())
    }
}
