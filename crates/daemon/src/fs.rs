//! The request handlers: passthrough to the backing tree, and the read-only `.amber` tree.
//!
//! Requests are handled one at a time, so mutations are serialized. Each backing node remembers its
//! path from the backing root and the device and inode that it had at lookup. Every operation opens
//! what it needs again with `sys::open_beneath` from the root's descriptor, so nothing escapes the
//! backing tree through a symlink, a magic link or another mount.

use std::collections::HashMap;

use amber_core::route::{self, Space};
use amber_core::{names, nodes};
use amber_wire::decode::{self, InHeader};
use amber_wire::encode::{self, Attr};
use amber_wire::opcode::{self, Opcode};
use amber_wire::{BUFFER_LEN, MAX_WRITE};

use crate::sys::{self, Stat};
use crate::virt;

/// How long the kernel may cache names and attributes, in seconds. Amber assumes that nothing else
/// changes the backing tree while it is mounted.
const VALID: u64 = 1;

/// `DT_DIR` and `DT_REG`, and `DT_UNKNOWN` for the rest.
const DT_DIR: u32 = 4;

/// A descriptor that is closed when it goes out of scope.
struct Fd(u32);

impl Drop for Fd {
    fn drop(&mut self) {
        sys::close(self.0);
    }
}

struct Node {
    /// From the backing root, without a leading `/`. The root's is `.`.
    path: Vec<u8>,
    dev: u64,
    ino: u64,
    lookups: u64,
}

struct Entry {
    name: Vec<u8>,
    kind: u32,
}

enum Handle {
    /// `pid` is the process that opened it, as the kernel reported it.
    File { fd: u32, node: u64, writable: bool, pid: u32 },
    Dir { entries: Vec<Entry> },
}

pub struct Fs {
    root_fd: u32,
    nodes: HashMap<u64, Node>,
    by_path: HashMap<Vec<u8>, u64>,
    next_index: u64,
    handles: HashMap<u64, Handle>,
    next_fh: u64,
    /// How many writable handles each node has. Amber allows one.
    writers: HashMap<u64, u64>,
    uid: u32,
    gid: u32,
    started: u64,
    initialized: bool,
}

type Reply = Result<Vec<u8>, i32>;

/// The path of `name` in the directory at `parent`.
fn child_path(parent: &[u8], name: &[u8]) -> Vec<u8> {
    if parent == b"." {
        return name.to_vec();
    }
    let mut path = parent.to_vec();
    path.push(b'/');
    path.extend_from_slice(name);
    path
}

fn check_name(name: &[u8]) -> Result<(), i32> {
    if name.len() > names::NAME_MAX {
        return Err(sys::ENAMETOOLONG);
    }
    if !names::is_valid_name(name) {
        return Err(sys::EINVAL);
    }
    Ok(())
}

fn is_dir(stat: &Stat) -> bool {
    stat.mode & sys::S_IFMT == sys::S_IFDIR
}

fn is_regular(stat: &Stat) -> bool {
    stat.mode & sys::S_IFMT == sys::S_IFREG
}

fn bad(_: decode::WireError) -> i32 {
    sys::EINVAL
}

fn attr_of(id: u64, stat: &Stat) -> Attr {
    Attr {
        ino: id,
        size: stat.size,
        blocks: stat.blocks,
        atime: stat.atime,
        mtime: stat.mtime,
        ctime: stat.ctime,
        atimensec: stat.atime_nsec as u32,
        mtimensec: stat.mtime_nsec as u32,
        ctimensec: stat.ctime_nsec as u32,
        mode: stat.mode,
        nlink: if stat.nlink > 0xffff_ffff { 0xffff_ffff } else { stat.nlink as u32 },
        uid: stat.uid,
        gid: stat.gid,
        rdev: 0,
        blksize: stat.blksize as u32,
    }
}

/// The unique ID of a frame whose header couldn't be read, if it has one.
fn unique_of(frame: &[u8]) -> Option<u64> {
    if frame.len() < 16 {
        return None;
    }
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&frame[8..16]);
    Some(u64::from_le_bytes(bytes))
}

impl Fs {
    pub fn new(root_fd: u32, root: &Stat, uid: u32, gid: u32, started: u64) -> Fs {
        let mut nodes = HashMap::new();
        nodes.insert(nodes::ROOT, Node { path: b".".to_vec(), dev: root.dev, ino: root.ino, lookups: 1 });
        let mut by_path = HashMap::new();
        by_path.insert(b".".to_vec(), nodes::ROOT);
        Fs {
            root_fd,
            nodes,
            by_path,
            next_index: 0,
            handles: HashMap::new(),
            next_fh: 1,
            writers: HashMap::new(),
            uid,
            gid,
            started,
            initialized: false,
        }
    }

    /// Handles one frame from `/dev/fuse`, and returns the reply to write, if the request has one.
    pub fn handle(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        let (header, body) = match decode::parse_header(frame) {
            Ok(it) => it,
            Err(_) => return unique_of(frame).map(|unique| encode::error(unique, sys::EIO)),
        };
        let op = opcode::from_number(header.opcode);
        if opcode::has_no_reply(op) {
            self.forget(op, &header, body);
            return None;
        }
        let unique = header.unique;
        let result = if !self.initialized && !matches!(op, Opcode::Init) {
            Err(sys::EIO)
        } else {
            self.dispatch(op, &header, body)
        };
        Some(match result {
            Ok(reply) => reply,
            Err(errno) => encode::error(unique, errno),
        })
    }

    fn dispatch(&mut self, op: Opcode, h: &InHeader, body: &[u8]) -> Reply {
        match op {
            Opcode::Init => self.init(h, body),
            Opcode::Destroy => Ok(encode::finish(encode::begin(h.unique))),
            Opcode::Lookup => self.lookup(h, body),
            Opcode::Getattr => self.getattr(h, body),
            Opcode::Setattr => self.setattr(h, body),
            Opcode::Mkdir => self.mkdir(h, body),
            Opcode::Create => self.create(h, body),
            Opcode::Unlink => self.remove(h, body, false),
            Opcode::Rmdir => self.remove(h, body, true),
            Opcode::Rename => self.rename(h, decode::parse_rename(body).map_err(bad)?),
            Opcode::Rename2 => self.rename(h, decode::parse_rename2(body).map_err(bad)?),
            Opcode::Open => self.open(h, body),
            Opcode::Read => self.read(h, body),
            Opcode::Write => self.write(h, body),
            Opcode::Flush => self.flush(h, body),
            Opcode::Fsync => self.fsync(h, body),
            Opcode::Release => self.release(h, body),
            Opcode::Opendir => self.opendir(h),
            Opcode::Readdir => self.readdir(h, body),
            Opcode::Releasedir => self.releasedir(h, body),
            Opcode::Fsyncdir => self.fsyncdir(h),
            Opcode::Statfs => self.statfs(h),
            // Symlinks, hard links, special files, extended attributes and preallocation aren't
            // supported in v1, so they fail plainly instead of passing through.
            Opcode::Symlink | Opcode::Link | Opcode::Mknod | Opcode::Readlink => self.refuse_unsupported(h),
            Opcode::Setxattr | Opcode::Removexattr | Opcode::Fallocate => self.refuse_unsupported(h),
            Opcode::Getxattr | Opcode::Listxattr => Err(sys::EOPNOTSUPP),
            // The kernel then checks access itself, and seeks and copies by itself.
            _ => Err(sys::ENOSYS),
        }
    }

    /// Unsupported, or read-only if the node is virtual.
    fn refuse_unsupported(&self, h: &InHeader) -> Reply {
        if nodes::is_virtual(h.nodeid) { Err(sys::EROFS) } else { Err(sys::EOPNOTSUPP) }
    }

    fn init(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let init = decode::parse_init(body).map_err(bad)?;
        let mut out = encode::begin(h.unique);
        match decode::negotiate(&init) {
            decode::Negotiation::Accept => {
                encode::push_init(&mut out, init.flags, init.max_readahead);
                self.initialized = true;
            }
            decode::Negotiation::OfferMajor => encode::push_init_major_only(&mut out),
            decode::Negotiation::TooOld => {
                eprintln!("amber: the kernel's FUSE protocol is {}.{}, older than the 7.31 that Amber needs", init.major, init.minor);
                return Err(sys::EPROTO);
            }
        }
        Ok(encode::finish(out))
    }

    fn forget(&mut self, op: Opcode, h: &InHeader, body: &[u8]) {
        match op {
            Opcode::Forget => {
                if let Ok(count) = decode::parse_forget(body) {
                    self.drop_lookups(h.nodeid, count);
                }
            }
            Opcode::BatchForget => {
                if let Ok(pairs) = decode::parse_batch_forget(body) {
                    for (node, count) in pairs {
                        self.drop_lookups(node, count);
                    }
                }
            }
            _ => {}
        }
    }

    fn drop_lookups(&mut self, id: u64, count: u64) {
        if id == nodes::ROOT || !nodes::is_backing(id) {
            return;
        }
        let gone = match self.nodes.get_mut(&id) {
            Some(node) => {
                node.lookups = node.lookups.saturating_sub(count);
                node.lookups == 0
            }
            None => false,
        };
        if gone {
            if let Some(node) = self.nodes.remove(&id) {
                if self.by_path.get(&node.path) == Some(&id) {
                    self.by_path.remove(&node.path);
                }
            }
        }
    }

    // Nodes and paths.

    fn node(&self, id: u64) -> Result<&Node, i32> {
        self.nodes.get(&id).ok_or(sys::ENOENT)
    }

    fn path_of(&self, id: u64) -> Result<Vec<u8>, i32> {
        Ok(self.node(id)?.path.clone())
    }

    /// Opens a backing node's path with the given flags.
    fn open_path(&self, path: &[u8], flags: u32, mode: u32) -> Result<Fd, i32> {
        Ok(Fd(sys::open_beneath(self.root_fd, path, flags, mode)?))
    }

    /// Opens a backing directory to use as the parent of a mutation.
    fn open_dir(&self, id: u64) -> Result<(Fd, Vec<u8>), i32> {
        let path = self.path_of(id)?;
        let fd = self.open_path(&path, sys::O_PATH | sys::O_DIRECTORY, 0)?;
        Ok((fd, path))
    }

    /// Records a lookup of the node at `path`, whose status is `stat`, and returns its ID. A path that
    /// now holds a different file gets a new ID.
    fn remember(&mut self, path: Vec<u8>, stat: &Stat) -> Result<u64, i32> {
        if let Some(&id) = self.by_path.get(&path) {
            if let Some(node) = self.nodes.get_mut(&id) {
                if node.dev == stat.dev && node.ino == stat.ino {
                    node.lookups += 1;
                    return Ok(id);
                }
            }
        }
        let id = nodes::backing_id(self.next_index).ok_or(sys::ENOSYS)?;
        self.next_index += 1;
        self.by_path.insert(path.clone(), id);
        self.nodes.insert(id, Node { path, dev: stat.dev, ino: stat.ino, lookups: 1 });
        Ok(id)
    }

    /// The node's current status, checked against the file it named at lookup.
    fn stat_node(&self, id: u64) -> Result<Stat, i32> {
        let node = self.node(id)?;
        let stat = if id == nodes::ROOT {
            sys::stat_at(self.root_fd, b"")?
        } else {
            let fd = self.open_path(&node.path, sys::O_PATH, 0)?;
            sys::fstat(fd.0)?
        };
        if stat.dev != node.dev || stat.ino != node.ino {
            return Err(sys::ESTALE);
        }
        Ok(stat)
    }

    fn has_writer(&self, id: u64) -> bool {
        self.writers.get(&id).copied().unwrap_or(0) > 0
    }

    fn entry_reply(&self, unique: u64, id: u64, attr: &Attr) -> Vec<u8> {
        let mut out = encode::begin(unique);
        encode::push_entry(&mut out, id, 0, VALID, attr);
        encode::finish(out)
    }

    fn virtual_attr(&self, id: u64) -> Attr {
        Attr {
            ino: id,
            size: 0,
            blocks: 0,
            atime: self.started,
            mtime: self.started,
            ctime: self.started,
            atimensec: 0,
            mtimensec: 0,
            ctimensec: 0,
            mode: sys::S_IFDIR | 0o555,
            nlink: 2,
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 4096,
        }
    }

    // Requests.

    fn lookup(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let name = decode::only_name(body).map_err(bad)?;
        let parent = h.nodeid;
        if let Space::Virtual = route::space_of_child(parent, name) {
            let id = virt::lookup(parent, name).ok_or(sys::ENOENT)?;
            return Ok(self.entry_reply(h.unique, id, &self.virtual_attr(id)));
        }
        check_name(name)?;
        let (dir, parent_path) = self.open_dir(parent)?;
        let stat = sys::stat_at(dir.0, name)?;
        let id = self.remember(child_path(&parent_path, name), &stat)?;
        Ok(self.entry_reply(h.unique, id, &attr_of(id, &stat)))
    }

    fn getattr(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let id = h.nodeid;
        let attr = if nodes::is_virtual(id) {
            if !virt::exists(id) {
                return Err(sys::ENOENT);
            }
            self.virtual_attr(id)
        } else {
            let stat = match decode::parse_getattr(body).map_err(bad)? {
                Some(fh) => match self.handles.get(&fh) {
                    Some(Handle::File { fd, .. }) => sys::fstat(*fd)?,
                    _ => self.stat_node(id)?,
                },
                None => self.stat_node(id)?,
            };
            attr_of(id, &stat)
        };
        let mut out = encode::begin(h.unique);
        encode::push_attr_out(&mut out, VALID, &attr);
        Ok(encode::finish(out))
    }

    fn setattr(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let id = h.nodeid;
        if !route::allows(route::check(route::space_of_node(id), route::Access::Mutate)) {
            return Err(sys::EROFS);
        }
        let set = decode::parse_setattr(body).map_err(bad)?;
        let stat = self.stat_node(id)?;
        let path = self.path_of(id)?;

        if set.valid & decode::FATTR_SIZE != 0 {
            if !is_regular(&stat) {
                return Err(if is_dir(&stat) { sys::EISDIR } else { sys::EOPNOTSUPP });
            }
            if stat.nlink > 1 {
                return Err(sys::EOPNOTSUPP);
            }
            // A truncate by the writer itself: through its handle, or from the process that opened
            // it, since the kernel doesn't always name the handle.
            let own = if set.valid & decode::FATTR_FH != 0 {
                match self.handles.get(&set.fh) {
                    Some(Handle::File { fd, node, writable: true, .. }) if *node == id => Some(*fd),
                    _ => None,
                }
            } else {
                self.handles.values().find_map(|handle| match handle {
                    Handle::File { fd, node, writable: true, pid } if *node == id && *pid == h.pid => Some(*fd),
                    _ => None,
                })
            };
            match own {
                Some(fd) => sys::ftruncate(fd, set.size)?,
                None => {
                    // A truncate by path can't cut under another process's writable handle.
                    if self.has_writer(id) {
                        return Err(sys::EBUSY);
                    }
                    let fd = self.open_path(&path, sys::O_WRONLY, 0)?;
                    sys::ftruncate(fd.0, set.size)?;
                }
            }
        }

        // The rest change metadata, which v1 doesn't version.
        let (dir, name) = if id == nodes::ROOT {
            (Fd(sys::open_beneath(self.root_fd, b".", sys::O_PATH | sys::O_DIRECTORY, 0)?), Vec::new())
        } else {
            let (parent, name) = split_parent(&path);
            (self.open_path(&parent, sys::O_PATH | sys::O_DIRECTORY, 0)?, name)
        };
        if set.valid & decode::FATTR_MODE != 0 {
            if id == nodes::ROOT {
                sys::fchmod(self.root_fd, set.mode & 0o7777)?;
            } else {
                sys::chmod_at(dir.0, &name, set.mode & 0o7777)?;
            }
        }
        if set.valid & (decode::FATTR_UID | decode::FATTR_GID) != 0 {
            let uid = if set.valid & decode::FATTR_UID != 0 { set.uid } else { 0xffff_ffff };
            let gid = if set.valid & decode::FATTR_GID != 0 { set.gid } else { 0xffff_ffff };
            sys::chown_at(dir.0, &name, uid, gid)?;
        }
        let times = decode::FATTR_ATIME | decode::FATTR_MTIME | decode::FATTR_ATIME_NOW | decode::FATTR_MTIME_NOW;
        if set.valid & times != 0 {
            let atime = if set.valid & decode::FATTR_ATIME_NOW != 0 {
                (0, sys::UTIME_NOW)
            } else if set.valid & decode::FATTR_ATIME != 0 {
                (set.atime, set.atimensec as u64)
            } else {
                (0, sys::UTIME_OMIT)
            };
            let mtime = if set.valid & decode::FATTR_MTIME_NOW != 0 {
                (0, sys::UTIME_NOW)
            } else if set.valid & decode::FATTR_MTIME != 0 {
                (set.mtime, set.mtimensec as u64)
            } else {
                (0, sys::UTIME_OMIT)
            };
            sys::set_times_at(dir.0, &name, atime, mtime)?;
        }

        let stat = self.stat_node(id)?;
        let mut out = encode::begin(h.unique);
        encode::push_attr_out(&mut out, VALID, &attr_of(id, &stat));
        Ok(encode::finish(out))
    }

    fn mkdir(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let (mode, _umask, name) = decode::parse_mkdir(body).map_err(bad)?;
        if !route::allows(route::check_child_mutation(h.nodeid, name)) {
            return Err(sys::EROFS);
        }
        check_name(name)?;
        let (dir, parent_path) = self.open_dir(h.nodeid)?;
        sys::mkdir_at(dir.0, name, mode & 0o7777)?;
        let stat = sys::stat_at(dir.0, name)?;
        let id = self.remember(child_path(&parent_path, name), &stat)?;
        Ok(self.entry_reply(h.unique, id, &attr_of(id, &stat)))
    }

    fn create(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let (create, name) = decode::parse_create(body).map_err(bad)?;
        if !route::allows(route::check_child_mutation(h.nodeid, name)) {
            return Err(sys::EROFS);
        }
        check_name(name)?;
        let parent_path = self.path_of(h.nodeid)?;
        let path = child_path(&parent_path, name);
        if let Some(&existing) = self.by_path.get(&path) {
            if self.has_writer(existing) && create.flags & sys::O_ACCMODE != sys::O_RDONLY {
                return Err(sys::EBUSY);
            }
        }
        let flags = sys::O_CREAT | (create.flags & (sys::O_ACCMODE | sys::O_EXCL | sys::O_TRUNC | sys::O_APPEND | sys::O_DSYNC | sys::O_SYNC | sys::O_NOATIME));
        let fd = sys::open_beneath(self.root_fd, &path, flags, create.mode & 0o7777)?;
        let stat = match sys::fstat(fd) {
            Ok(it) => it,
            Err(errno) => {
                sys::close(fd);
                return Err(errno);
            }
        };
        if !is_regular(&stat) || stat.nlink > 1 {
            sys::close(fd);
            return Err(sys::EOPNOTSUPP);
        }
        let id = self.remember(path, &stat)?;
        let writable = flags & sys::O_ACCMODE != sys::O_RDONLY;
        let fh = self.add_file_handle(fd, id, writable, h.pid);
        let mut out = encode::begin(h.unique);
        encode::push_entry(&mut out, id, 0, VALID, &attr_of(id, &stat));
        encode::push_open(&mut out, fh, 0);
        Ok(encode::finish(out))
    }

    fn add_file_handle(&mut self, fd: u32, node: u64, writable: bool, pid: u32) -> u64 {
        let fh = self.next_fh;
        self.next_fh += 1;
        if writable {
            *self.writers.entry(node).or_insert(0) += 1;
        }
        self.handles.insert(fh, Handle::File { fd, node, writable, pid });
        fh
    }

    fn remove(&mut self, h: &InHeader, body: &[u8], directory: bool) -> Reply {
        let name = decode::only_name(body).map_err(bad)?;
        if !route::allows(route::check_child_mutation(h.nodeid, name)) {
            return Err(sys::EROFS);
        }
        check_name(name)?;
        let (dir, parent_path) = self.open_dir(h.nodeid)?;
        let path = child_path(&parent_path, name);
        if let Some(&id) = self.by_path.get(&path) {
            if self.has_writer(id) {
                return Err(sys::EBUSY);
            }
        }
        sys::unlink_at(dir.0, name, directory)?;
        self.by_path.remove(&path);
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn rename(&mut self, h: &InHeader, rename: decode::RenameIn) -> Reply {
        const RENAME_NOREPLACE: u32 = 1;
        const RENAME_EXCHANGE: u32 = 2;
        if !route::allows(route::check_rename(h.nodeid, rename.old_name, rename.new_parent, rename.new_name)) {
            return Err(sys::EROFS);
        }
        if rename.flags & RENAME_EXCHANGE != 0 {
            return Err(sys::EOPNOTSUPP);
        }
        if rename.flags & !RENAME_NOREPLACE != 0 {
            return Err(sys::EINVAL);
        }
        check_name(rename.old_name)?;
        check_name(rename.new_name)?;
        let (from_dir, from_parent) = self.open_dir(h.nodeid)?;
        let (to_dir, to_parent) = self.open_dir(rename.new_parent)?;
        let source = sys::stat_at(from_dir.0, rename.old_name)?;
        if is_dir(&source) {
            // Directory renames aren't supported in v1.
            return Err(sys::EOPNOTSUPP);
        }
        if !is_regular(&source) || source.nlink > 1 {
            return Err(sys::EOPNOTSUPP);
        }
        let from_path = child_path(&from_parent, rename.old_name);
        let to_path = child_path(&to_parent, rename.new_name);
        for path in [&from_path, &to_path] {
            if let Some(&id) = self.by_path.get(path) {
                if self.has_writer(id) {
                    return Err(sys::EBUSY);
                }
            }
        }
        sys::rename_at(from_dir.0, rename.old_name, to_dir.0, rename.new_name, rename.flags & RENAME_NOREPLACE != 0)?;

        // The destination's old node, if any, no longer has a path. The source's node moves.
        self.by_path.remove(&to_path);
        if let Some(id) = self.by_path.remove(&from_path) {
            if let Some(node) = self.nodes.get_mut(&id) {
                node.path = to_path.clone();
            }
            self.by_path.insert(to_path, id);
        }
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn open(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let id = h.nodeid;
        let flags = decode::parse_open(body).map_err(bad)?;
        let writable = flags & sys::O_ACCMODE != sys::O_RDONLY;
        if nodes::is_virtual(id) {
            return Err(if writable { sys::EROFS } else { sys::EISDIR });
        }
        if writable && self.has_writer(id) {
            return Err(sys::EBUSY);
        }
        let path = self.path_of(id)?;
        let truncating = writable && flags & sys::O_TRUNC != 0;
        // Open without truncating first, so a file that turns out to be unsupported is left as it was.
        let kept = flags & (sys::O_ACCMODE | sys::O_APPEND | sys::O_DSYNC | sys::O_SYNC | sys::O_NOATIME | sys::O_NONBLOCK);
        let fd = sys::open_beneath(self.root_fd, &path, kept, 0)?;
        let stat = match sys::fstat(fd) {
            Ok(it) => it,
            Err(errno) => {
                sys::close(fd);
                return Err(errno);
            }
        };
        let node = self.node(id)?;
        let problem = if stat.dev != node.dev || stat.ino != node.ino {
            Some(sys::ESTALE)
        } else if is_dir(&stat) {
            Some(sys::EISDIR)
        } else if !is_regular(&stat) || (writable && stat.nlink > 1) {
            Some(sys::EOPNOTSUPP)
        } else {
            None
        };
        if let Some(errno) = problem {
            sys::close(fd);
            return Err(errno);
        }
        if truncating {
            if let Err(errno) = sys::ftruncate(fd, 0) {
                sys::close(fd);
                return Err(errno);
            }
        }
        let fh = self.add_file_handle(fd, id, writable, h.pid);
        let mut out = encode::begin(h.unique);
        encode::push_open(&mut out, fh, 0);
        Ok(encode::finish(out))
    }

    fn file_fd(&self, fh: u64) -> Result<(u32, bool), i32> {
        match self.handles.get(&fh) {
            Some(Handle::File { fd, writable, .. }) => Ok((*fd, *writable)),
            _ => Err(sys::EBADF),
        }
    }

    fn read(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let read = decode::parse_read(body).map_err(bad)?;
        let (fd, _) = self.file_fd(read.fh)?;
        let size = (read.size as usize).min(BUFFER_LEN);
        let mut data = vec![0u8; size];
        let count = sys::pread(fd, &mut data, read.offset)?;
        let mut out = encode::begin(h.unique);
        out.extend_from_slice(&data[..count]);
        Ok(encode::finish(out))
    }

    fn write(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let write = decode::parse_write(body).map_err(bad)?;
        let (fd, writable) = self.file_fd(write.fh)?;
        if !writable {
            return Err(sys::EBADF);
        }
        if write.data.len() > MAX_WRITE as usize {
            return Err(sys::EINVAL);
        }
        let mut done = 0;
        while done < write.data.len() {
            let count = sys::pwrite(fd, &write.data[done..], write.offset + done as u64)?;
            if count == 0 {
                break;
            }
            done += count;
        }
        let mut out = encode::begin(h.unique);
        encode::push_write(&mut out, done as u32);
        Ok(encode::finish(out))
    }

    fn flush(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let fh = decode::parse_flush(body).map_err(bad)?;
        self.file_fd(fh)?;
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn fsync(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let (fh, data_only) = decode::parse_fsync(body).map_err(bad)?;
        let (fd, _) = self.file_fd(fh)?;
        sys::fsync(fd, data_only)?;
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn release(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let fh = decode::parse_release(body).map_err(bad)?;
        if let Some(Handle::File { fd, node, writable, .. }) = self.handles.remove(&fh) {
            sys::close(fd);
            if writable {
                if let Some(count) = self.writers.get_mut(&node) {
                    *count = count.saturating_sub(1);
                    if *count == 0 {
                        self.writers.remove(&node);
                    }
                }
            }
        }
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn opendir(&mut self, h: &InHeader) -> Reply {
        let id = h.nodeid;
        let mut entries = vec![Entry { name: b".".to_vec(), kind: DT_DIR }, Entry { name: b"..".to_vec(), kind: DT_DIR }];
        if nodes::is_virtual(id) {
            if !virt::exists(id) {
                return Err(sys::ENOENT);
            }
            for (name, _) in virt::children(id) {
                entries.push(Entry { name, kind: DT_DIR });
            }
        } else {
            let path = self.path_of(id)?;
            let dir = self.open_path(&path, sys::O_RDONLY | sys::O_DIRECTORY, 0)?;
            read_entries(dir.0, &mut entries)?;
            if id == nodes::ROOT {
                entries.push(Entry { name: names::RESERVED.to_vec(), kind: DT_DIR });
            }
        }
        // The listing is frozen at open, so offsets stay stable.
        let fh = self.next_fh;
        self.next_fh += 1;
        self.handles.insert(fh, Handle::Dir { entries });
        let mut out = encode::begin(h.unique);
        encode::push_open(&mut out, fh, 0);
        Ok(encode::finish(out))
    }

    fn readdir(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let read = decode::parse_read(body).map_err(bad)?;
        let entries = match self.handles.get(&read.fh) {
            Some(Handle::Dir { entries }) => entries,
            _ => return Err(sys::EBADF),
        };
        let parent_path = if nodes::is_virtual(h.nodeid) { None } else { self.nodes.get(&h.nodeid).map(|node| node.path.clone()) };
        let mut out = encode::begin(h.unique);
        let start = out.len();
        let limit = (read.size as usize).min(BUFFER_LEN);
        let mut index = read.offset as usize;
        while index < entries.len() {
            let entry = &entries[index];
            let ino = self.entry_ino(h.nodeid, parent_path.as_deref(), &entry.name);
            if !encode::push_dirent(&mut out, start, limit, ino, index as u64 + 1, entry.kind, &entry.name) {
                break;
            }
            index += 1;
        }
        Ok(encode::finish(out))
    }

    /// The `d_ino` of a listed name: its node's ID if it has one, and otherwise a placeholder. A host
    /// inode number is never shown.
    fn entry_ino(&self, dir: u64, dir_path: Option<&[u8]>, name: &[u8]) -> u64 {
        if name == b"." {
            return dir;
        }
        if nodes::is_virtual(dir) || (dir == nodes::ROOT && name == names::RESERVED) {
            return virt::lookup(dir, name).unwrap_or(if name == b".." { virt::parent(dir) } else { u64::MAX });
        }
        match dir_path {
            Some(path) if name != b".." => self.by_path.get(&child_path(path, name)).copied().unwrap_or(u64::MAX),
            _ => u64::MAX,
        }
    }

    fn releasedir(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let fh = decode::parse_release(body).map_err(bad)?;
        self.handles.remove(&fh);
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn fsyncdir(&mut self, h: &InHeader) -> Reply {
        if !nodes::is_virtual(h.nodeid) {
            let path = self.path_of(h.nodeid)?;
            let dir = self.open_path(&path, sys::O_RDONLY | sys::O_DIRECTORY, 0)?;
            sys::fsync(dir.0, false)?;
        }
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn statfs(&mut self, h: &InHeader) -> Reply {
        let it = sys::fstatfs(self.root_fd)?;
        let mut out = encode::begin(h.unique);
        encode::push_statfs(
            &mut out,
            &encode::Statfs {
                blocks: it.blocks,
                bfree: it.bfree,
                bavail: it.bavail,
                files: it.files,
                ffree: it.ffree,
                bsize: it.bsize as u32,
                namelen: it.namelen as u32,
                frsize: it.frsize as u32,
            },
        );
        Ok(encode::finish(out))
    }
}

/// Splits a node's path into its parent's path and its own name.
fn split_parent(path: &[u8]) -> (Vec<u8>, Vec<u8>) {
    match path.iter().rposition(|byte| *byte == b'/') {
        Some(at) => (path[..at].to_vec(), path[at + 1..].to_vec()),
        None => (b".".to_vec(), path.to_vec()),
    }
}

/// Appends every entry of an open directory. The root's real `.amber` was refused at mount.
fn read_entries(fd: u32, entries: &mut Vec<Entry>) -> Result<(), i32> {
    let mut buffer = [0u8; 32768];
    loop {
        let count = sys::getdents(fd, &mut buffer)?;
        if count == 0 {
            return Ok(());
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
                entries.push(Entry { name, kind });
            }
            at += reclen;
        }
    }
}
