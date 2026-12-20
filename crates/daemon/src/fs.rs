//! The request handlers: passthrough to the backing tree with history capture, and the read-only
//! `.amber` tree.
//!
//! Requests are handled one at a time, so mutations and capture are serialized. Each backing node
//! remembers its path from the backing root and the device and inode that it had at lookup. Every
//! operation opens what it needs again with `sys::open_beneath` from the root's descriptor, so nothing
//! escapes the backing tree through a symlink, a magic link or another mount.
//!
//! Capture follows section 3 of the spec. A writable handle on a tracked file is a batch: its first
//! write or truncate first records the file's preimage, and its bytes are recorded at `fsync`, at the
//! first `flush`, and at `release` as a last resort. Unlink, rename and truncate by path record an
//! intent with their preimages before they touch the backing tree, and their revisions after.

use std::collections::HashMap;
use std::marker::PhantomData;

use amber_core::coalesce::{self, RenamePlan};
use amber_core::route::{self, Space};
use amber_core::views::Lookup;
use amber_core::{names, nodes};
use amber_wire::decode::{self, InHeader};
use amber_wire::encode::{self, Attr};
use amber_wire::opcode::{self, Opcode};
use amber_wire::{BUFFER_LEN, MAX_WRITE};

use crate::backend::{Backing, DirEntry};
use crate::capture::{self, Attribution, Capture};
use crate::collection;
use crate::history::History;
use crate::store::{Digest, Kind, NewRevision, OperationKind, Published};
use crate::sys::{self, Stat};

/// How long the kernel may cache names and attributes, in seconds. Amber assumes that nothing else
/// changes the backing tree while it is mounted.
const VALID: u64 = 1;

/// `DT_DIR` and `DT_REG`.
const DT_DIR: u32 = 4;
const DT_REG: u32 = 8;

/// A descriptor that is closed when it goes out of scope.
struct Fd<B: Backing>(u32, PhantomData<B>);

impl<B: Backing> Fd<B> {
    fn new(fd: u32) -> Fd<B> {
        Fd(fd, PhantomData)
    }
}

impl<B: Backing> Drop for Fd<B> {
    fn drop(&mut self) {
        B::close(self.0);
    }
}

struct Node {
    /// From the backing root, without a leading `/`. The root's is `.`.
    path: Vec<u8>,
    dev: u64,
    ino: u64,
    lookups: u64,
}


/// A writable handle's batch, for a tracked file.
struct Batch {
    /// The file's path when it was opened. A writer's file can't be renamed or unlinked.
    path: Vec<u8>,
    tracked: bool,
    /// Whether the preimage is recorded, or there was none.
    preimage_done: bool,
    /// Whether bytes changed since the last capture.
    dirty: bool,
    /// Whether the handle has written. A `flush` before any write, such as the one that `dup2` makes
    /// right after a shell's open, isn't an eligible capture point.
    wrote: bool,
    who: Attribution,
    /// The batch's intent, open from its first change until its bytes are captured. If Amber stops in
    /// between, the next mount turns it into a gap, so history never claims more than it holds.
    operation: Option<i64>,
}

enum Handle {
    /// `pid` is the process that opened it, as the kernel reported it.
    File { fd: u32, node: u64, writable: bool, pid: u32, batch: Option<Batch> },
    Dir { entries: Vec<DirEntry> },
    /// A historical file's bytes, read and checked at open. Its object is pinned while it is open.
    Past { bytes: Vec<u8>, digest: Digest },
}

pub struct Fs<B: Backing> {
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
    capture: Capture,
    history: History,
    backing: PhantomData<B>,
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

impl<B: Backing> Fs<B> {
    pub fn new(root_fd: u32, root: &Stat, uid: u32, gid: u32, started: u64, capture: Capture, history: History) -> Fs<B> {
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
            capture,
            history,
            backing: PhantomData,
        }
    }

    /// Handles one frame from `/dev/fuse`, and returns the reply to write, if the request has one.
    /// Records every batch that changed since its last capture, as `fsync` would. Returns the paths
    /// whose bytes couldn't be recorded. Each of those is also a gap.
    pub fn capture_pending(&mut self, reason: &str) -> Vec<Vec<u8>> {
        let mut fhs: Vec<u64> = self
            .handles
            .iter()
            .filter_map(|(fh, handle)| match handle {
                Handle::File { batch: Some(batch), .. } if batch.tracked && (batch.dirty || batch.operation.is_some()) => Some(*fh),
                _ => None,
            })
            .collect();
        fhs.sort();
        let mut failed = Vec::new();
        for fh in fhs {
            if self.capture_batch(fh).is_err() {
                let (path, operation) = self.batch_intent(fh);
                self.capture.gap(operation, &[&path], reason);
                self.clear_intent(fh);
                failed.push(path);
            }
        }
        failed
    }

    /// What the kernel still holds open: the path of each open backing file, sorted, then how many
    /// directories and history files are open.
    pub fn open_handles(&self) -> (Vec<Vec<u8>>, u64, u64) {
        let mut files = Vec::new();
        let mut dirs = 0;
        let mut past = 0;
        for handle in self.handles.values() {
            match handle {
                Handle::File { node, .. } => files.push(self.path_of(*node).unwrap_or_default()),
                Handle::Dir { .. } => dirs += 1,
                Handle::Past { .. } => past += 1,
            }
        }
        files.sort();
        (files, dirs, past)
    }

    /// Whether a failed commit suspended tracked changes until the next mount.
    pub fn is_suspended(&self) -> bool {
        self.capture.suspended
    }

    /// Runs retention and collection between two requests, and takes what it dropped out of `.amber`.
    /// Open history handles hold their bytes already, and their objects stay pinned.
    pub fn collect(&mut self, max_bytes: Option<u64>, grace: u64) -> Result<collection::Report, i32> {
        let pinned = self.capture.pinned();
        let report = collection::run(&mut self.capture.store, max_bytes, grace, &pinned)?;
        self.history.remove(&report.dropped);
        Ok(report)
    }

    /// After the kernel detached the mount, as a lazy unmount can while files are open: records each
    /// pending batch as its release would have, and closes every handle.
    pub fn shutdown(&mut self) {
        self.capture_pending("a file's last changes couldn't be recorded when the mount went away");
        let fhs: Vec<u64> = self.handles.keys().copied().collect();
        for fh in fhs {
            self.close_handle(fh);
        }
    }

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
    fn open_path(&self, path: &[u8], flags: u32, mode: u32) -> Result<Fd<B>, i32> {
        Ok(Fd::new(B::open_beneath(self.root_fd, path, flags, mode)?))
    }

    /// Opens a backing directory to use as the parent of a mutation.
    fn open_dir(&self, id: u64) -> Result<(Fd<B>, Vec<u8>), i32> {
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
            B::stat_at(self.root_fd, b"")?
        } else {
            let fd = self.open_path(&node.path, sys::O_PATH, 0)?;
            B::fstat(fd.0)?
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

    /// The attributes of a node of `.amber`: a read-only directory, or a read-only file with a
    /// revision's bytes. Historical permissions are never replayed, and nothing here is executable.
    fn past_attr(&self, id: u64, found: Lookup) -> Option<Attr> {
        match found {
            Lookup::Missing => None,
            Lookup::Dir => Some(self.virtual_attr(id)),
            Lookup::File(revision) => {
                let mut attr = self.virtual_attr(id);
                let seconds = self.history.time(revision).div_euclid(1_000_000_000);
                let nanos = self.history.time(revision).rem_euclid(1_000_000_000) as u32;
                attr.mode = sys::S_IFREG | 0o444;
                attr.nlink = 1;
                attr.size = self.history.size(revision);
                attr.blocks = (attr.size + 511) / 512;
                attr.mtime = seconds as u64;
                attr.ctime = seconds as u64;
                attr.mtimensec = nanos;
                attr.ctimensec = nanos;
                Some(attr)
            }
        }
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
            let (id, found) = self.history.lookup(parent, name).ok_or(sys::ENOENT)?;
            let attr = self.past_attr(id, found).ok_or(sys::ENOENT)?;
            return Ok(self.entry_reply(h.unique, id, &attr));
        }
        check_name(name)?;
        let (dir, parent_path) = self.open_dir(parent)?;
        let stat = B::stat_at(dir.0, name)?;
        let id = self.remember(child_path(&parent_path, name), &stat)?;
        Ok(self.entry_reply(h.unique, id, &attr_of(id, &stat)))
    }

    fn getattr(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let id = h.nodeid;
        let attr = if nodes::is_virtual(id) {
            let found = self.history.resolve(id);
            self.past_attr(id, found).ok_or(sys::ENOENT)?
        } else {
            let stat = match decode::parse_getattr(body).map_err(bad)? {
                Some(fh) => match self.handles.get(&fh) {
                    Some(Handle::File { fd, .. }) => B::fstat(*fd)?,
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
                    Some(Handle::File { node, writable: true, .. }) if *node == id => Some(set.fh),
                    _ => None,
                }
            } else {
                self.handles.iter().find_map(|(fh, handle)| match handle {
                    Handle::File { node, writable: true, pid, .. } if *node == id && *pid == h.pid => Some(*fh),
                    _ => None,
                })
            };
            match own {
                Some(fh) => {
                    // Part of the writer's batch, like a write.
                    self.before_change(fh)?;
                    let (fd, _) = self.file_fd(fh)?;
                    B::ftruncate(fd, set.size)?;
                    self.mark_dirty(fh, h.pid);
                }
                None => {
                    // A truncate by path can't cut under another process's writable handle.
                    if self.has_writer(id) {
                        return Err(sys::EBUSY);
                    }
                    self.truncate_by_path(&path, set.size, h.pid)?;
                }
            }
        }

        // The rest change metadata, which v1 doesn't version.
        let (dir, name) = if id == nodes::ROOT {
            (Fd::new(B::open_beneath(self.root_fd, b".", sys::O_PATH | sys::O_DIRECTORY, 0)?), Vec::new())
        } else {
            let (parent, name) = split_parent(&path);
            (self.open_path(&parent, sys::O_PATH | sys::O_DIRECTORY, 0)?, name)
        };
        if set.valid & decode::FATTR_MODE != 0 {
            if id == nodes::ROOT {
                B::fchmod(self.root_fd, set.mode & 0o7777)?;
            } else {
                B::chmod_at(dir.0, &name, set.mode & 0o7777)?;
            }
        }
        if set.valid & (decode::FATTR_UID | decode::FATTR_GID) != 0 {
            let uid = if set.valid & decode::FATTR_UID != 0 { set.uid } else { 0xffff_ffff };
            let gid = if set.valid & decode::FATTR_GID != 0 { set.gid } else { 0xffff_ffff };
            B::chown_at(dir.0, &name, uid, gid)?;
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
            B::set_times_at(dir.0, &name, atime, mtime)?;
        }

        let stat = self.stat_node(id)?;
        let mut out = encode::begin(h.unique);
        encode::push_attr_out(&mut out, VALID, &attr_of(id, &stat));
        Ok(encode::finish(out))
    }

    /// A truncate by path of a file with no writer: an intent with the preimage, the truncate, and
    /// then the postimage.
    fn truncate_by_path(&mut self, path: &[u8], size: u64, pid: u32) -> Result<(), i32> {
        if !self.capture.is_tracked(path, false) {
            let fd = self.open_path(path, sys::O_WRONLY, 0)?;
            return B::ftruncate(fd.0, size);
        }
        self.capture.check_open()?;
        let who = capture::observe(pid);
        let (preimage, _) = self.capture.publish_path::<B>(self.root_fd, path)?;
        let operation = self.capture.store.begin_operation(OperationKind::Truncate, &[path], &[preimage]).map_err(|_| sys::EIO)?;
        let fd = match self.open_path(path, sys::O_RDWR, 0) {
            Ok(fd) => fd,
            Err(errno) => {
                let _ = self.capture.store.finish(Some(operation), OperationKind::Truncate, &[], &[]);
                return Err(errno);
            }
        };
        if let Err(errno) = B::ftruncate(fd.0, size) {
            let _ = self.capture.store.finish(Some(operation), OperationKind::Truncate, &[], &[]);
            return Err(errno);
        }
        let after = Capture::snapshot::<B>(fd.0).and_then(|bytes| self.capture.store.publish(&bytes));
        let result = match after {
            Ok(postimage) => {
                let mut revisions = Vec::new();
                if self.capture.store.latest(path) != Some(preimage.digest) {
                    revisions.push(revision(Kind::Preimage, path, Some(preimage.digest), &who, Some(true)));
                }
                revisions.push(revision(Kind::Truncate, path, Some(postimage.digest), &who, Some(true)));
                self.commit(Some(operation), OperationKind::Truncate, &[preimage, postimage], &revisions)
            }
            Err(errno) => Err(errno),
        };
        if result.is_err() {
            self.capture.fail_after_mutation(Some(operation), OperationKind::Truncate, &[path], "a truncate's history couldn't be recorded");
            return Err(sys::EIO);
        }
        Ok(())
    }

    /// Commits revisions, and shows them in the views.
    fn commit(&mut self, operation: Option<i64>, kind: OperationKind, objects: &[Published], revisions: &[NewRevision]) -> Result<(), i32> {
        let committed = self.capture.store.finish(operation, kind, objects, revisions)?;
        let store = &self.capture.store;
        self.history.add(&committed, |digest| store.logical_size(digest));
        Ok(())
    }

    /// Before each change through a tracked batch: checks that tracked mutations aren't suspended,
    /// records the file's preimage the first time, and opens the batch's intent if none is open.
    fn before_change(&mut self, fh: u64) -> Result<(), i32> {
        let (fd, path, who, preimage_done, open) = match self.handles.get(&fh) {
            Some(Handle::File { fd, batch: Some(batch), .. }) if batch.tracked => {
                (*fd, batch.path.clone(), batch.who.clone(), batch.preimage_done, batch.operation.is_some())
            }
            _ => return Ok(()),
        };
        self.capture.check_open()?;
        if !preimage_done {
            let bytes = match Capture::snapshot::<B>(fd) {
                Ok(bytes) => bytes,
                Err(crate::store::EFBIG) => {
                    // Too large to record: the change goes through, and history says why it lacks it.
                    self.capture.gap(None, &[&path], "a file was larger than the capture limit");
                    self.untrack(fh);
                    return Ok(());
                }
                Err(errno) => return Err(errno),
            };
            let committed = self.capture.record_content(None, &path, &bytes, Kind::Preimage, &who).map_err(|_| sys::EIO)?;
            let store = &self.capture.store;
            self.history.add(&committed, |digest| store.logical_size(digest));
            if let Some(Handle::File { batch: Some(batch), .. }) = self.handles.get_mut(&fh) {
                batch.preimage_done = true;
            }
        }
        if !open {
            let id = self.capture.store.begin_operation(OperationKind::Write, &[&path], &[]).map_err(|_| sys::EIO)?;
            if let Some(Handle::File { batch: Some(batch), .. }) = self.handles.get_mut(&fh) {
                batch.operation = Some(id);
            }
        }
        Ok(())
    }

    /// A batch's path and open intent.
    fn batch_intent(&self, fh: u64) -> (Vec<u8>, Option<i64>) {
        match self.handles.get(&fh) {
            Some(Handle::File { batch: Some(batch), .. }) => (batch.path.clone(), batch.operation),
            _ => (Vec::new(), None),
        }
    }

    fn clear_intent(&mut self, fh: u64) {
        if let Some(Handle::File { batch: Some(batch), .. }) = self.handles.get_mut(&fh) {
            batch.operation = None;
        }
    }

    fn untrack(&mut self, fh: u64) {
        if let Some(Handle::File { batch: Some(batch), .. }) = self.handles.get_mut(&fh) {
            batch.tracked = false;
        }
    }

    /// After a change through the handle. A change from another process makes the batch's author
    /// unknown.
    fn mark_dirty(&mut self, fh: u64, pid: u32) {
        if let Some(Handle::File { batch: Some(batch), .. }) = self.handles.get_mut(&fh) {
            batch.dirty = true;
            if batch.who.pid.is_some() && batch.who.pid != Some(pid) {
                batch.who = Attribution::unknown();
            }
        }
    }

    /// Records a dirty batch's bytes and settles its intent. A clean batch's open intent, left by a
    /// change that failed, is settled with nothing to record. Returns an error if the bytes couldn't
    /// be recorded; the intent then stays open for the caller to turn into a gap.
    fn capture_batch(&mut self, fh: u64) -> Result<(), i32> {
        let (fd, path, who, operation) = match self.handles.get(&fh) {
            Some(Handle::File { fd, batch: Some(batch), .. }) if batch.tracked && batch.dirty => {
                (*fd, batch.path.clone(), batch.who.clone(), batch.operation)
            }
            Some(Handle::File { batch: Some(batch), .. }) if batch.operation.is_some() => {
                let operation = batch.operation;
                self.capture.settle(operation);
                self.clear_intent(fh);
                return Ok(());
            }
            _ => return Ok(()),
        };
        let bytes = match Capture::snapshot::<B>(fd) {
            Ok(bytes) => bytes,
            Err(crate::store::EFBIG) => {
                self.capture.gap(operation, &[&path], "a file was larger than the capture limit");
                self.clear_intent(fh);
                self.untrack(fh);
                return Ok(());
            }
            Err(errno) => return Err(errno),
        };
        let committed = self.capture.record_content(operation, &path, &bytes, Kind::Capture, &who)?;
        let store = &self.capture.store;
        self.history.add(&committed, |digest| store.logical_size(digest));
        if let Some(Handle::File { batch: Some(batch), .. }) = self.handles.get_mut(&fh) {
            batch.dirty = false;
            batch.operation = None;
        }
        Ok(())
    }

    fn mkdir(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let (mode, _umask, name) = decode::parse_mkdir(body).map_err(bad)?;
        if !route::allows(route::check_child_mutation(h.nodeid, name)) {
            return Err(sys::EROFS);
        }
        check_name(name)?;
        let (dir, parent_path) = self.open_dir(h.nodeid)?;
        B::mkdir_at(dir.0, name, mode & 0o7777)?;
        let stat = B::stat_at(dir.0, name)?;
        let id = self.remember(child_path(&parent_path, name), &stat)?;
        Ok(self.entry_reply(h.unique, id, &attr_of(id, &stat)))
    }

    fn create(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let (create, name) = decode::parse_create(body).map_err(bad)?;
        if !route::allows(route::check_child_mutation(h.nodeid, name)) {
            return Err(sys::EROFS);
        }
        check_name(name)?;
        let (dir, parent_path) = self.open_dir(h.nodeid)?;
        let path = child_path(&parent_path, name);
        let writable = create.flags & sys::O_ACCMODE != sys::O_RDONLY;
        if let Some(&existing) = self.by_path.get(&path) {
            if self.has_writer(existing) && writable {
                return Err(sys::EBUSY);
            }
        }
        let tracked = self.capture.is_tracked(&path, false);
        let existed = match B::stat_at(dir.0, name) {
            Ok(stat) => {
                if !is_regular(&stat) || stat.nlink > 1 {
                    return Err(sys::EOPNOTSUPP);
                }
                true
            }
            Err(sys::ENOENT) => false,
            Err(errno) => return Err(errno),
        };
        let truncating = existed && writable && create.flags & sys::O_TRUNC != 0;
        if tracked {
            self.capture.check_open()?;
        }
        let who = if tracked { capture::observe(h.pid) } else { Attribution::unknown() };
        if tracked && truncating {
            // The existing bytes are the preimage of this truncate.
            let (preimage, bytes) = self.capture.publish_path::<B>(self.root_fd, &path)?;
            let _ = preimage;
            let committed = self.capture.record_content(None, &path, &bytes, Kind::Preimage, &who).map_err(|_| sys::EIO)?;
            let store = &self.capture.store;
            self.history.add(&committed, |digest| store.logical_size(digest));
        }
        // Creating or truncating changes the file, so the batch's intent opens before the backing
        // tree changes.
        let operation = if tracked && writable && (!existed || truncating) {
            Some(self.capture.store.begin_operation(OperationKind::Write, &[&path], &[]).map_err(|_| sys::EIO)?)
        } else {
            None
        };
        // A tracked writer reads its own bytes for capture.
        let mut access = create.flags & sys::O_ACCMODE;
        if tracked && access == sys::O_WRONLY {
            access = sys::O_RDWR;
        }
        let flags = sys::O_CREAT | access | (create.flags & (sys::O_EXCL | sys::O_TRUNC | sys::O_APPEND | sys::O_DSYNC | sys::O_SYNC | sys::O_NOATIME));
        let opened = B::open_beneath(self.root_fd, &path, flags, create.mode & 0o7777).and_then(|fd| match B::fstat(fd) {
            Ok(stat) if is_regular(&stat) && stat.nlink <= 1 => Ok((fd, stat)),
            Ok(_) => {
                B::close(fd);
                Err(sys::EOPNOTSUPP)
            }
            Err(errno) => {
                B::close(fd);
                Err(errno)
            }
        });
        let (fd, stat) = match opened {
            Ok(it) => it,
            Err(errno) => {
                // Nothing that history needs changed, or the kernel reports the failure.
                self.capture.settle(operation);
                return Err(errno);
            }
        };
        let id = self.remember(path.clone(), &stat)?;
        let batch = if writable {
            Some(Batch { path, tracked, preimage_done: !existed || truncating, dirty: !existed || truncating, wrote: false, who, operation })
        } else {
            None
        };
        let fh = self.add_file_handle(fd, id, writable, h.pid, batch);
        let mut out = encode::begin(h.unique);
        encode::push_entry(&mut out, id, 0, VALID, &attr_of(id, &stat));
        encode::push_open(&mut out, fh, 0);
        Ok(encode::finish(out))
    }

    fn add_file_handle(&mut self, fd: u32, node: u64, writable: bool, pid: u32, batch: Option<Batch>) -> u64 {
        let fh = self.next_fh;
        self.next_fh += 1;
        if writable {
            *self.writers.entry(node).or_insert(0) += 1;
        }
        self.handles.insert(fh, Handle::File { fd, node, writable, pid, batch });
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
        let tracked_file = !directory
            && match B::stat_at(dir.0, name) {
                Ok(stat) => is_regular(&stat) && self.capture.is_tracked(&path, false),
                Err(errno) => return Err(errno),
            };
        if !tracked_file {
            B::unlink_at(dir.0, name, directory)?;
            self.by_path.remove(&path);
            return Ok(encode::finish(encode::begin(h.unique)));
        }

        // A tracked unlink: the intent and its preimage are durable before the backing tree changes.
        self.capture.check_open()?;
        let who = capture::observe(h.pid);
        let (preimage, _) = self.capture.publish_path::<B>(self.root_fd, &path)?;
        let operation = self.capture.store.begin_operation(OperationKind::Unlink, &[&path], &[preimage]).map_err(|_| sys::EIO)?;
        if let Err(errno) = B::unlink_at(dir.0, name, false) {
            let _ = self.capture.store.finish(Some(operation), OperationKind::Unlink, &[], &[]);
            return Err(errno);
        }
        self.by_path.remove(&path);
        let _ = B::fsync(dir.0, false);
        let deletion = revision(Kind::Delete, &path, Some(preimage.digest), &who, Some(false));
        if self.commit(Some(operation), OperationKind::Unlink, &[preimage], &[deletion]).is_err() {
            self.capture.fail_after_mutation(Some(operation), OperationKind::Unlink, &[&path], "an unlink's history couldn't be recorded");
        }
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
        let source = B::stat_at(from_dir.0, rename.old_name)?;
        if is_dir(&source) {
            // Directory renames aren't supported in v1.
            return Err(sys::EOPNOTSUPP);
        }
        if !is_regular(&source) || source.nlink > 1 {
            return Err(sys::EOPNOTSUPP);
        }
        let destination = match B::stat_at(to_dir.0, rename.new_name) {
            Ok(stat) if is_regular(&stat) && stat.nlink == 1 => true,
            Ok(stat) if is_dir(&stat) => return Err(sys::EISDIR),
            Ok(_) => return Err(sys::EOPNOTSUPP),
            Err(sys::ENOENT) => false,
            Err(errno) => return Err(errno),
        };
        let from_path = child_path(&from_parent, rename.old_name);
        let to_path = child_path(&to_parent, rename.new_name);
        for path in [&from_path, &to_path] {
            if let Some(&id) = self.by_path.get(path) {
                if self.has_writer(id) {
                    return Err(sys::EBUSY);
                }
            }
        }

        let plan = coalesce::plan_rename(self.capture.is_tracked(&from_path, false), self.capture.is_tracked(&to_path, false));
        let operation = match plan {
            RenamePlan::Untracked => None,
            _ => {
                self.capture.check_open()?;
                Some(self.prepare_rename(plan, &from_path, &to_path, destination, h.pid)?)
            }
        };

        if let Err(errno) = B::rename_at(from_dir.0, rename.old_name, to_dir.0, rename.new_name, rename.flags & RENAME_NOREPLACE != 0) {
            if let Some((operation, _, _)) = operation {
                let _ = self.capture.store.finish(Some(operation), OperationKind::Rename, &[], &[]);
            }
            return Err(errno);
        }
        let _ = B::fsync(from_dir.0, false);
        let _ = B::fsync(to_dir.0, false);

        // The destination's old node, if any, no longer has a path. The source's node moves.
        self.by_path.remove(&to_path);
        if let Some(id) = self.by_path.remove(&from_path) {
            if let Some(node) = self.nodes.get_mut(&id) {
                node.path = to_path.clone();
            }
            self.by_path.insert(to_path.clone(), id);
        }

        if let Some((operation, objects, revisions)) = operation {
            if self.commit(Some(operation), OperationKind::Rename, &objects, &revisions).is_err() {
                self.capture.fail_after_mutation(Some(operation), OperationKind::Rename, &[&from_path, &to_path], "a rename's history couldn't be recorded");
            }
        }
        Ok(encode::finish(encode::begin(h.unique)))
    }

    /// Publishes a tracked rename's bytes, records its intent, and plans its revisions, per section 7
    /// of the spec.
    fn prepare_rename(&mut self, plan: RenamePlan, from: &[u8], to: &[u8], destination: bool, pid: u32) -> Result<(i64, Vec<Published>, Vec<NewRevision>), i32> {
        let who = capture::observe(pid);
        let (moved, _) = self.capture.publish_path::<B>(self.root_fd, from)?;
        let mut objects = vec![moved];
        let mut revisions = Vec::new();
        let replaced = if destination && coalesce::records_destination(plan) {
            let (preimage, _) = self.capture.publish_path::<B>(self.root_fd, to)?;
            objects.push(preimage);
            Some(preimage)
        } else {
            None
        };
        if let Some(preimage) = replaced {
            revisions.push(revision(Kind::Replaced, to, Some(preimage.digest), &who, None));
        }
        match plan {
            RenamePlan::Move => {
                revisions.push(revision(Kind::Depart, from, Some(moved.digest), &who, Some(false)));
                let mut arrival = revision(Kind::Arrive, to, Some(moved.digest), &who, Some(true));
                arrival.source = Some(from.to_vec());
                revisions.push(arrival);
            }
            RenamePlan::AtomicSave => revisions.push(revision(Kind::Capture, to, Some(moved.digest), &who, Some(true))),
            RenamePlan::Departure => revisions.push(revision(Kind::Depart, from, Some(moved.digest), &who, Some(false))),
            RenamePlan::Untracked => {}
        }
        let operation = self.capture.store.begin_operation(OperationKind::Rename, &[from, to], &objects).map_err(|_| sys::EIO)?;
        Ok((operation, objects, revisions))
    }

    fn open(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let id = h.nodeid;
        let flags = decode::parse_open(body).map_err(bad)?;
        let writable = flags & sys::O_ACCMODE != sys::O_RDONLY;
        if nodes::is_virtual(id) {
            return self.open_past(h, writable);
        }
        if writable && self.has_writer(id) {
            return Err(sys::EBUSY);
        }
        let path = self.path_of(id)?;
        let tracked = writable && self.capture.is_tracked(&path, false);
        let truncating = writable && flags & sys::O_TRUNC != 0;
        // A tracked writer reads its own bytes for capture, so it opens for reading too. If that is
        // denied, the change is refused before it happens.
        let mut access = flags & sys::O_ACCMODE;
        if tracked && access == sys::O_WRONLY {
            access = sys::O_RDWR;
        }
        // Open without truncating first, so a file that turns out to be unsupported is left as it was.
        let kept = access | (flags & (sys::O_APPEND | sys::O_DSYNC | sys::O_SYNC | sys::O_NOATIME | sys::O_NONBLOCK));
        let fd = B::open_beneath(self.root_fd, &path, kept, 0)?;
        let stat = match B::fstat(fd) {
            Ok(it) => it,
            Err(errno) => {
                B::close(fd);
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
            B::close(fd);
            return Err(errno);
        }
        let batch = if writable {
            let who = if tracked { capture::observe(h.pid) } else { Attribution::unknown() };
            Some(Batch { path, tracked, preimage_done: false, dirty: false, wrote: false, who, operation: None })
        } else {
            None
        };
        let fh = self.add_file_handle(fd, id, writable, h.pid, batch);
        if truncating {
            let truncated = self.before_change(fh).and_then(|()| B::ftruncate(fd, 0));
            if let Err(errno) = truncated {
                self.close_handle(fh);
                return Err(errno);
            }
            self.mark_dirty(fh, h.pid);
        }
        let mut out = encode::begin(h.unique);
        encode::push_open(&mut out, fh, 0);
        Ok(encode::finish(out))
    }

    /// Opens a historical file: reads its object, checked against its length and digest, and pins it.
    fn open_past(&mut self, h: &InHeader, writable: bool) -> Reply {
        let revision = match self.history.resolve(h.nodeid) {
            Lookup::File(revision) => revision,
            Lookup::Dir => return Err(if writable { sys::EROFS } else { sys::EISDIR }),
            Lookup::Missing => return Err(sys::ENOENT),
        };
        if writable {
            return Err(sys::EROFS);
        }
        let digest = self.history.object(revision).ok_or(sys::EIO)?;
        let bytes = self.capture.store.read_object(&digest)?;
        self.capture.pin(digest);
        let fh = self.next_fh;
        self.next_fh += 1;
        self.handles.insert(fh, Handle::Past { bytes, digest });
        let mut out = encode::begin(h.unique);
        // FOPEN_KEEP_CACHE: a revision's bytes never change.
        encode::push_open(&mut out, fh, 2);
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
        let size = (read.size as usize).min(BUFFER_LEN);
        let mut out = encode::begin(h.unique);
        match self.handles.get(&read.fh) {
            Some(Handle::Past { bytes, .. }) => {
                let start = (read.offset as usize).min(bytes.len());
                let end = start.saturating_add(size).min(bytes.len());
                out.extend_from_slice(&bytes[start..end]);
            }
            Some(Handle::File { fd, .. }) => {
                let mut data = vec![0u8; size];
                let count = B::pread(*fd, &mut data, read.offset)?;
                out.extend_from_slice(&data[..count]);
            }
            _ => return Err(sys::EBADF),
        }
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
        // A pre-mutation history failure blocks the write.
        self.before_change(write.fh)?;
        let mut done = 0;
        while done < write.data.len() {
            let count = match B::pwrite(fd, &write.data[done..], write.offset + done as u64) {
                Ok(count) => count,
                Err(errno) if done == 0 => return Err(errno),
                Err(_) => break,
            };
            if count == 0 {
                break;
            }
            done += count;
        }
        self.mark_dirty(write.fh, h.pid);
        if let Some(Handle::File { batch: Some(batch), .. }) = self.handles.get_mut(&write.fh) {
            batch.wrote = true;
        }
        let mut out = encode::begin(h.unique);
        encode::push_write(&mut out, done as u32);
        Ok(encode::finish(out))
    }

    /// The first `flush` after a batch's writes records it. A later one finds it clean.
    fn flush(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let fh = decode::parse_flush(body).map_err(bad)?;
        match self.handles.get(&fh) {
            Some(Handle::File { batch: Some(batch), .. }) if batch.wrote => self.capture_batch(fh).map_err(|_| sys::EIO)?,
            Some(_) => {}
            None => return Err(sys::EBADF),
        }
        Ok(encode::finish(encode::begin(h.unique)))
    }

    /// Syncs the backing bytes, then publishes the batch, before reporting success. A repeated sync
    /// with no new writes finds the batch clean.
    fn fsync(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let (fh, data_only) = decode::parse_fsync(body).map_err(bad)?;
        let (fd, _) = self.file_fd(fh)?;
        B::fsync(fd, data_only)?;
        self.capture_batch(fh).map_err(|_| sys::EIO)?;
        Ok(encode::finish(encode::begin(h.unique)))
    }

    /// The last chance to record a batch. The kernel doesn't report an error here, so a failure
    /// becomes a gap that `amber status` shows.
    fn release(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let fh = decode::parse_release(body).map_err(bad)?;
        if self.capture_batch(fh).is_err() {
            let (path, operation) = self.batch_intent(fh);
            self.capture.gap(operation, &[&path], "a file's last changes couldn't be recorded when it was closed");
        }
        self.close_handle(fh);
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn close_handle(&mut self, fh: u64) {
        match self.handles.remove(&fh) {
            Some(Handle::File { fd, node, writable, .. }) => {
                B::close(fd);
                if writable {
                    if let Some(count) = self.writers.get_mut(&node) {
                        *count = count.saturating_sub(1);
                        if *count == 0 {
                            self.writers.remove(&node);
                        }
                    }
                }
            }
            Some(Handle::Past { digest, .. }) => self.capture.unpin(&digest),
            _ => {}
        }
    }

    fn opendir(&mut self, h: &InHeader) -> Reply {
        let id = h.nodeid;
        let mut entries = vec![DirEntry { name: b".".to_vec(), kind: DT_DIR }, DirEntry { name: b"..".to_vec(), kind: DT_DIR }];
        if nodes::is_virtual(id) {
            match self.history.resolve(id) {
                Lookup::Dir => {}
                Lookup::File(_) => return Err(sys::ENOTDIR),
                Lookup::Missing => return Err(sys::ENOENT),
            }
            for (name, _, is_dir) in self.history.list(id) {
                entries.push(DirEntry { name, kind: if is_dir { DT_DIR } else { DT_REG } });
            }
        } else {
            let path = self.path_of(id)?;
            let dir = self.open_path(&path, sys::O_RDONLY | sys::O_DIRECTORY, 0)?;
            entries.extend(B::read_dir(dir.0)?);
            if id == nodes::ROOT {
                entries.push(DirEntry { name: names::RESERVED.to_vec(), kind: DT_DIR });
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
        let names: Vec<(Vec<u8>, u32)> = match self.handles.get(&read.fh) {
            Some(Handle::Dir { entries }) => entries.iter().map(|entry| (entry.name.clone(), entry.kind)).collect(),
            _ => return Err(sys::EBADF),
        };
        let parent_path = if nodes::is_virtual(h.nodeid) { None } else { self.nodes.get(&h.nodeid).map(|node| node.path.clone()) };
        let mut out = encode::begin(h.unique);
        let start = out.len();
        let limit = (read.size as usize).min(BUFFER_LEN);
        let mut index = read.offset as usize;
        while index < names.len() {
            let (name, kind) = &names[index];
            let ino = self.entry_ino(h.nodeid, parent_path.as_deref(), name);
            if !encode::push_dirent(&mut out, start, limit, ino, index as u64 + 1, *kind, name) {
                break;
            }
            index += 1;
        }
        Ok(encode::finish(out))
    }

    /// The `d_ino` of a listed name: its node's ID if it has one, and otherwise a placeholder. A host
    /// inode number is never shown.
    fn entry_ino(&mut self, dir: u64, dir_path: Option<&[u8]>, name: &[u8]) -> u64 {
        if name == b"." {
            return dir;
        }
        if name == b".." {
            return if nodes::is_virtual(dir) { self.history.parent(dir) } else { u64::MAX };
        }
        if nodes::is_virtual(dir) || (dir == nodes::ROOT && name == names::RESERVED) {
            return self.history.lookup(dir, name).map(|(id, _)| id).unwrap_or(u64::MAX);
        }
        match dir_path {
            Some(path) => self.by_path.get(&child_path(path, name)).copied().unwrap_or(u64::MAX),
            None => u64::MAX,
        }
    }

    fn releasedir(&mut self, h: &InHeader, body: &[u8]) -> Reply {
        let fh = decode::parse_release(body).map_err(bad)?;
        self.close_handle(fh);
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn fsyncdir(&mut self, h: &InHeader) -> Reply {
        if !nodes::is_virtual(h.nodeid) {
            let path = self.path_of(h.nodeid)?;
            let dir = self.open_path(&path, sys::O_RDONLY | sys::O_DIRECTORY, 0)?;
            B::fsync(dir.0, false)?;
        }
        Ok(encode::finish(encode::begin(h.unique)))
    }

    fn statfs(&mut self, h: &InHeader) -> Reply {
        let it = B::fstatfs(self.root_fd)?;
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

/// A revision to commit at `path`.
fn revision(kind: Kind, path: &[u8], object: Option<Digest>, who: &Attribution, live: Option<bool>) -> NewRevision {
    NewRevision { kind, path: path.to_vec(), source: None, object, comm: who.comm.clone(), pid: who.pid, live }
}

/// Splits a node's path into its parent's path and its own name.
fn split_parent(path: &[u8]) -> (Vec<u8>, Vec<u8>) {
    match path.iter().rposition(|byte| *byte == b'/') {
        Some(at) => (path[..at].to_vec(), path[at + 1..].to_vec()),
        None => (b".".to_vec(), path.to_vec()),
    }
}
