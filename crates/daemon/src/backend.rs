//! The seam between Amber's logic and the platform, section 10 of the spec. Two traits make it up:
//!
//! - `Backing` is every call that the request handlers and capture make on the backing tree.
//! - `VfsBackend` is the kernel session: attaching the mount, receiving requests, sending replies and
//!   detaching.
//!
//! v1 implements both for Linux: `LinuxBacking` over `sys`, and `LinuxFuse` over `/dev/fuse`. The
//! handlers in `fs` are generic over `Backing`, and the request loop in `main` over `VfsBackend`.
//!
//! Requests and replies are FUSE wire frames, protocol 7.31, which the handlers read and write with
//! `amber_wire`. A backend for a platform that speaks another protocol translates to these frames.
//! FUSE-T on macOS, for one, serves FUSE frames over a local NFS server. Errors are Linux error
//! numbers, which is what FUSE replies carry, so a backend elsewhere maps its own to them.
//!
//! The state directory (the CAS and SQLite) is not behind this seam: `store` uses `sys` directly.

use crate::mounting;
use crate::sys::{self, Stat, Statfs};

/// A directory entry: its name and its `DT_*` type.
pub struct DirEntry {
    pub name: Vec<u8>,
    pub kind: u32,
}

/// The backing tree's calls. Descriptors are numbers. Every path is relative to a directory
/// descriptor and must not leave it, through `..`, a symlink, a magic link or another mount.
pub trait Backing {
    fn open_beneath(dir: u32, path: &[u8], flags: u32, mode: u32) -> Result<u32, i32>;
    fn close(fd: u32);
    fn pread(fd: u32, buffer: &mut [u8], offset: u64) -> Result<usize, i32>;
    fn pwrite(fd: u32, bytes: &[u8], offset: u64) -> Result<usize, i32>;
    fn fsync(fd: u32, data_only: bool) -> Result<(), i32>;
    fn ftruncate(fd: u32, size: u64) -> Result<(), i32>;
    fn fstat(fd: u32) -> Result<Stat, i32>;
    /// Doesn't follow a final symlink. An empty `name` is `dir` itself.
    fn stat_at(dir: u32, name: &[u8]) -> Result<Stat, i32>;
    fn fstatfs(fd: u32) -> Result<Statfs, i32>;
    fn mkdir_at(dir: u32, name: &[u8], mode: u32) -> Result<(), i32>;
    fn unlink_at(dir: u32, name: &[u8], is_dir: bool) -> Result<(), i32>;
    /// With `no_replace`, fails with `EEXIST` rather than replace the destination.
    fn rename_at(from_dir: u32, from_name: &[u8], to_dir: u32, to_name: &[u8], no_replace: bool) -> Result<(), i32>;
    fn chmod_at(dir: u32, name: &[u8], mode: u32) -> Result<(), i32>;
    fn fchmod(fd: u32, mode: u32) -> Result<(), i32>;
    fn chown_at(dir: u32, name: &[u8], uid: u32, gid: u32) -> Result<(), i32>;
    /// Seconds and nanoseconds, or `sys::UTIME_NOW` or `sys::UTIME_OMIT` as the nanoseconds.
    fn set_times_at(dir: u32, name: &[u8], atime: (u64, u64), mtime: (u64, u64)) -> Result<(), i32>;
    /// Every entry of an open directory, apart from `.` and `..`.
    fn read_dir(fd: u32) -> Result<Vec<DirEntry>, i32>;

    /// All of an open file, up to `limit` bytes. More than that is `EFBIG`.
    fn read_all(fd: u32, limit: u64) -> Result<Vec<u8>, i32> {
        let mut out = Vec::new();
        let mut buffer = vec![0u8; 1 << 16];
        loop {
            let count = Self::pread(fd, &mut buffer, out.len() as u64)?;
            if count == 0 {
                return Ok(out);
            }
            out.extend_from_slice(&buffer[..count]);
            if out.len() as u64 > limit {
                return Err(crate::store::EFBIG);
            }
        }
    }
}

/// What one receive brought.
pub enum Received {
    /// A request of this many bytes, at the start of the buffer.
    Request(usize),
    /// Nothing to answer: the kernel dropped an interrupted request, or a signal arrived.
    Retry,
    /// The mount was detached.
    Gone,
}

/// The kernel session.
pub trait VfsBackend {
    type Backing: Backing;

    /// Attaches the session at `mountpoint`, for the user `uid` and group `gid`, listing `source` as
    /// the mount's source.
    fn mount(&mut self, source: &[u8], mountpoint: &[u8], uid: u32, gid: u32) -> Result<(), i32>;
    /// A descriptor that becomes readable when a request is waiting, or when the mount is gone.
    fn request_fd(&self) -> u32;
    fn receive(&mut self, buffer: &mut [u8]) -> Result<Received, i32>;
    /// Sends one reply. `Ok(false)` if the mount is gone.
    fn send(&mut self, frame: &[u8]) -> Result<bool, i32>;
    /// Detaches the mount at `mountpoint`. Fails with `EBUSY` while something there is open.
    fn unmount(mountpoint: &[u8]) -> Result<(), i32>;
}

pub struct LinuxBacking;

impl Backing for LinuxBacking {
    fn open_beneath(dir: u32, path: &[u8], flags: u32, mode: u32) -> Result<u32, i32> {
        sys::open_beneath(dir, path, flags, mode)
    }
    fn close(fd: u32) {
        sys::close(fd)
    }
    fn pread(fd: u32, buffer: &mut [u8], offset: u64) -> Result<usize, i32> {
        sys::pread(fd, buffer, offset)
    }
    fn pwrite(fd: u32, bytes: &[u8], offset: u64) -> Result<usize, i32> {
        sys::pwrite(fd, bytes, offset)
    }
    fn fsync(fd: u32, data_only: bool) -> Result<(), i32> {
        sys::fsync(fd, data_only)
    }
    fn ftruncate(fd: u32, size: u64) -> Result<(), i32> {
        sys::ftruncate(fd, size)
    }
    fn fstat(fd: u32) -> Result<Stat, i32> {
        sys::fstat(fd)
    }
    fn stat_at(dir: u32, name: &[u8]) -> Result<Stat, i32> {
        sys::stat_at(dir, name)
    }
    fn fstatfs(fd: u32) -> Result<Statfs, i32> {
        sys::fstatfs(fd)
    }
    fn mkdir_at(dir: u32, name: &[u8], mode: u32) -> Result<(), i32> {
        sys::mkdir_at(dir, name, mode)
    }
    fn unlink_at(dir: u32, name: &[u8], is_dir: bool) -> Result<(), i32> {
        sys::unlink_at(dir, name, is_dir)
    }
    fn rename_at(from_dir: u32, from_name: &[u8], to_dir: u32, to_name: &[u8], no_replace: bool) -> Result<(), i32> {
        sys::rename_at(from_dir, from_name, to_dir, to_name, no_replace)
    }
    fn chmod_at(dir: u32, name: &[u8], mode: u32) -> Result<(), i32> {
        sys::chmod_at(dir, name, mode)
    }
    fn fchmod(fd: u32, mode: u32) -> Result<(), i32> {
        sys::fchmod(fd, mode)
    }
    fn chown_at(dir: u32, name: &[u8], uid: u32, gid: u32) -> Result<(), i32> {
        sys::chown_at(dir, name, uid, gid)
    }
    fn set_times_at(dir: u32, name: &[u8], atime: (u64, u64), mtime: (u64, u64)) -> Result<(), i32> {
        sys::set_times_at(dir, name, atime, mtime)
    }

    /// Decodes `linux_dirent64` records from `getdents64`.
    fn read_dir(fd: u32) -> Result<Vec<DirEntry>, i32> {
        let mut entries = Vec::new();
        let mut buffer = [0u8; 32768];
        loop {
            let count = sys::getdents(fd, &mut buffer)?;
            if count == 0 {
                return Ok(entries);
            }
            let mut at = 0;
            while at + 19 <= count {
                let reclen = u16::from_le_bytes([buffer[at + 16], buffer[at + 17]]) as usize;
                if reclen < 20 || at + reclen > count {
                    return Err(sys::EIO);
                }
                let kind = buffer[at + 18] as u32;
                let raw = &buffer[at + 19..at + reclen];
                let len = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
                let name = raw[..len].to_vec();
                if name != b"." && name != b".." {
                    entries.push(DirEntry { name, kind });
                }
                at += reclen;
            }
        }
    }
}

/// `/dev/fuse`, mounted with mount(2) through the mount shim, or through the setuid helper
/// fusermount3 when the user can't open `/dev/fuse` or call mount(2).
pub struct LinuxFuse {
    fd: u32,
}

impl LinuxFuse {
    pub fn new() -> LinuxFuse {
        LinuxFuse { fd: u32::MAX }
    }
}

impl VfsBackend for LinuxFuse {
    type Backing = LinuxBacking;

    fn mount(&mut self, source: &[u8], mountpoint: &[u8], uid: u32, gid: u32) -> Result<(), i32> {
        let direct = sys::open_absolute(b"/dev/fuse", sys::O_RDWR, 0).and_then(|fd| match mounting::mount(source, mountpoint, fd, uid, gid) {
            Ok(()) => Ok(fd),
            Err(errno) => {
                sys::close(fd);
                Err(errno)
            }
        });
        self.fd = match direct {
            Ok(fd) => fd,
            // Without CAP_SYS_ADMIN, or without access to /dev/fuse, the helper opens it and hands it
            // back mounted.
            Err(sys::EPERM) | Err(sys::EACCES) => mounting::helper_mount(source, mountpoint)?,
            Err(errno) => return Err(errno),
        };
        Ok(())
    }

    fn request_fd(&self) -> u32 {
        self.fd
    }

    fn receive(&mut self, buffer: &mut [u8]) -> Result<Received, i32> {
        match sys::read(self.fd, buffer) {
            Ok(count) => Ok(Received::Request(count)),
            Err(sys::ENOENT) | Err(sys::EINTR) | Err(sys::EAGAIN) => Ok(Received::Retry),
            Err(sys::ENODEV) => Ok(Received::Gone),
            Err(errno) => Err(errno),
        }
    }

    fn send(&mut self, frame: &[u8]) -> Result<bool, i32> {
        match sys::write(self.fd, frame) {
            // The request was interrupted and is gone.
            Ok(_) | Err(sys::ENOENT) => Ok(true),
            Err(sys::ENODEV) => Ok(false),
            Err(errno) => Err(errno),
        }
    }

    fn unmount(mountpoint: &[u8]) -> Result<(), i32> {
        match mounting::unmount(mountpoint) {
            Err(sys::EPERM) => mounting::helper_unmount(mountpoint),
            other => other,
        }
    }
}
