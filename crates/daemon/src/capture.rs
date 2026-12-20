//! The capture engine's shared state: the store, the mount's ignore rules, process attribution, pins
//! on objects that open history handles read, and whether tracked mutations are suspended.

use std::collections::HashMap;

use amber_core::{ignore::Rules, procfs};

use crate::backend::Backing;
use crate::store::{self, Digest, Kind, NewRevision, OperationKind, Published, Revision, Store};
use crate::sys;

/// Who changed something, as procfs said at the request. This is an observation for browsing, never
/// an authenticated author.
#[derive(Clone)]
pub struct Attribution {
    pub comm: Option<Vec<u8>>,
    pub pid: Option<u32>,
}

impl Attribution {
    pub fn unknown() -> Attribution {
        Attribution { comm: None, pid: None }
    }
}

fn read_proc(pid: u32, file: &[u8]) -> Option<Vec<u8>> {
    let mut path = b"/proc/".to_vec();
    path.extend_from_slice(pid.to_string().as_bytes());
    path.push(b'/');
    path.extend_from_slice(file);
    let fd = sys::open_absolute(&path, sys::O_RDONLY, 0).ok()?;
    let mut buffer = [0u8; 1024];
    let count = sys::read(fd, &mut buffer).ok();
    sys::close(fd);
    Some(buffer[..count?].to_vec())
}

/// Reads the requesting process's name, checking its start time before and after, so a process that
/// exited or was replaced in between reads as unknown.
pub fn observe(pid: u32) -> Attribution {
    if pid == 0 {
        return Attribution::unknown();
    }
    let before = read_proc(pid, b"stat").and_then(|stat| procfs::start_time(&stat));
    let comm = read_proc(pid, b"comm").map(|bytes| procfs::comm(&bytes));
    let after = read_proc(pid, b"stat").and_then(|stat| procfs::start_time(&stat));
    match (before, comm, after) {
        (Some(a), Some(comm), Some(b)) if a == b => Attribution { comm: Some(comm), pid: Some(pid) },
        _ => Attribution::unknown(),
    }
}

/// A path's components, for the ignore rules.
pub fn components(path: &[u8]) -> Vec<Vec<u8>> {
    path.split(|byte| *byte == b'/').map(|part| part.to_vec()).collect()
}

pub struct Capture {
    pub store: Store,
    rules: Rules,
    /// Set when a tracked mutation changed the backing tree but its history couldn't be committed.
    /// Further tracked mutations fail with `EIO` until a remount recovers.
    pub suspended: bool,
    pins: HashMap<Digest, u64>,
}

impl Capture {
    pub fn new(store: Store, rules: Rules) -> Capture {
        Capture { store, rules, suspended: false, pins: HashMap::new() }
    }

    pub fn is_tracked(&self, path: &[u8], is_dir: bool) -> bool {
        path != b"." && self.rules.is_tracked(&components(path), is_dir)
    }

    /// Fails while tracked mutations are suspended.
    pub fn check_open(&self) -> Result<(), i32> {
        if self.suspended { Err(sys::EIO) } else { Ok(()) }
    }

    /// Publishes `bytes` and records them at `path` as `kind`, unless they are what the path's latest
    /// revision already holds. Settles `operation`, the batch's intent, either way. Returns what it
    /// committed.
    pub fn record_content(&mut self, operation: Option<i64>, path: &[u8], bytes: &[u8], kind: Kind, who: &Attribution) -> Result<Vec<Revision>, i32> {
        let published = self.store.publish(bytes)?;
        if self.store.latest(path) == Some(published.digest) {
            if operation.is_some() {
                self.store.finish(operation, OperationKind::Write, &[], &[])?;
            }
            return Ok(Vec::new());
        }
        self.store.finish(
            operation,
            OperationKind::Write,
            &[published],
            &[NewRevision {
                kind,
                path: path.to_vec(),
                source: None,
                object: Some(published.digest),
                comm: who.comm.clone(),
                pid: who.pid,
                live: Some(true),
            }],
        )
    }

    /// Reads a file's bytes for history, within the capture limit.
    pub fn snapshot<B: Backing>(fd: u32) -> Result<Vec<u8>, i32> {
        B::read_all(fd, store::MAX_CAPTURE)
    }

    /// Reads and publishes the bytes of `path` below the backing root, for a preimage.
    pub fn publish_path<B: Backing>(&mut self, root_fd: u32, path: &[u8]) -> Result<(Published, Vec<u8>), i32> {
        let fd = B::open_beneath(root_fd, path, sys::O_RDONLY, 0)?;
        let bytes = Capture::snapshot::<B>(fd);
        B::close(fd);
        let bytes = bytes?;
        let published = self.store.publish(&bytes)?;
        Ok((published, bytes))
    }

    /// Records a gap, and suspends tracked mutations if the backing tree may now differ from what
    /// history says.
    pub fn fail_after_mutation(&mut self, operation: Option<i64>, kind: OperationKind, paths: &[&[u8]], reason: &str) {
        self.suspended = true;
        let _ = self.store.record_gap(operation, kind, paths, reason);
        eprintln!("amber: {}; tracked changes are suspended until the next mount", reason);
    }

    /// Records a gap that leaves the backing tree as history says. `operation` is the intent that the
    /// gap settles, if there is one.
    pub fn gap(&mut self, operation: Option<i64>, paths: &[&[u8]], reason: &str) {
        if self.store.record_gap(operation, OperationKind::Write, paths, reason).is_err() {
            self.suspended = true;
        }
    }

    /// Settles an intent whose batch changed nothing that history needs.
    pub fn settle(&mut self, operation: Option<i64>) {
        if let Some(id) = operation {
            if self.store.finish(Some(id), OperationKind::Write, &[], &[]).is_err() {
                self.suspended = true;
            }
        }
    }

    pub fn pin(&mut self, digest: Digest) {
        *self.pins.entry(digest).or_insert(0) += 1;
    }

    /// The objects that open history handles read.
    pub fn pinned(&self) -> Vec<Digest> {
        self.pins.keys().copied().collect()
    }

    pub fn unpin(&mut self, digest: &Digest) {
        if let Some(count) = self.pins.get_mut(digest) {
            *count -= 1;
            if *count == 0 {
                self.pins.remove(digest);
            }
        }
    }
}
