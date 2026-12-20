//! Amber's state: the content-addressed objects under `objects/` and the SQLite WAL index in
//! `amber.db`, both in the state directory, outside the backing tree. See sections 4 and 5 of the spec.
//!
//! The order of publication is what makes history safe to read after a crash: an object is written to
//! a temp file in its final shard, synced, renamed into place without replacing anything, and its
//! directory synced, all before any metadata row names it. Every metadata change is one transaction.

use amber_blake3 as blake3;

use crate::sqlite::{self, blob_at, int_at, is_null_at, Db, DbError, Value};
use crate::sys;
use crate::zstd;

pub type Digest = [u8; 32];

/// The format of the state directory, and of the schema below. A state directory with another
/// version is refused, not changed.
pub const FORMAT: i64 = 1;

/// The largest file that Amber records, in bytes. A larger one is passed through, and its history
/// gets a gap that says why.
pub const MAX_CAPTURE: u64 = 64 << 20;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta (
    key BLOB PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS objects (
    digest BLOB PRIMARY KEY CHECK (length(digest) = 32),
    logical_size INTEGER NOT NULL CHECK (logical_size >= 0),
    stored_size INTEGER NOT NULL CHECK (stored_size >= 0),
    encoding INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS operations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind INTEGER NOT NULL,
    paths BLOB NOT NULL,
    stage INTEGER NOT NULL,
    outcome INTEGER,
    reason BLOB,
    time_ns INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS intent_refs (
    operation INTEGER NOT NULL REFERENCES operations(id) ON DELETE CASCADE,
    object BLOB NOT NULL REFERENCES objects(digest) ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS revisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    operation INTEGER NOT NULL REFERENCES operations(id) ON DELETE RESTRICT,
    kind INTEGER NOT NULL,
    path BLOB NOT NULL,
    time_ns INTEGER NOT NULL,
    source_path BLOB,
    object BLOB REFERENCES objects(digest) ON DELETE RESTRICT,
    comm BLOB,
    pid INTEGER
);
CREATE INDEX IF NOT EXISTS revisions_by_path ON revisions(path, time_ns, id);
CREATE INDEX IF NOT EXISTS revisions_by_time ON revisions(time_ns, id);
CREATE INDEX IF NOT EXISTS revisions_by_process ON revisions(comm, time_ns, id);
CREATE INDEX IF NOT EXISTS revisions_by_operation ON revisions(operation, id);
CREATE TABLE IF NOT EXISTS live_paths (
    path BLOB PRIMARY KEY,
    present INTEGER NOT NULL,
    revision INTEGER REFERENCES revisions(id) ON DELETE RESTRICT
);
CREATE TABLE IF NOT EXISTS deletion_queue (
    digest BLOB PRIMARY KEY
);
";

/// What a revision records. The numbers are stored, so they never change.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// A tracked batch's bytes, at sync, flush or release.
    Capture = 1,
    /// A file's bytes before its first tracked write or truncate.
    Preimage = 2,
    /// The bytes that an unlinked path held.
    Delete = 3,
    /// A rename's source, with its final bytes.
    Depart = 4,
    /// A rename's destination, with the bytes that arrived.
    Arrive = 5,
    /// A destination's bytes before a rename replaced them.
    Replaced = 6,
    /// A file's bytes after a truncate by path.
    Truncate = 7,
}

impl Kind {
    pub fn from_number(number: i64) -> Kind {
        match number {
            1 => Kind::Capture,
            2 => Kind::Preimage,
            3 => Kind::Delete,
            4 => Kind::Depart,
            5 => Kind::Arrive,
            6 => Kind::Replaced,
            _ => Kind::Truncate,
        }
    }

    /// Whether the revision ends what the path held, so the views list it under `deleted/`.
    pub fn is_deletion(self) -> bool {
        matches!(self, Kind::Delete | Kind::Replaced | Kind::Depart)
    }
}

/// What a tracked operation that an intent covers does.
#[derive(Clone, Copy)]
pub enum OperationKind {
    Write = 1,
    Unlink = 2,
    Rename = 3,
    Truncate = 4,
}

/// How an operation ended.
pub const OUTCOME_DONE: i64 = 1;
pub const OUTCOME_GAP: i64 = 2;

/// An object that is durable on disk and may now be named by metadata.
#[derive(Clone, Copy)]
pub struct Published {
    pub digest: Digest,
    pub logical: u64,
    pub stored: u64,
}

/// A revision to commit.
pub struct NewRevision {
    pub kind: Kind,
    pub path: Vec<u8>,
    pub source: Option<Vec<u8>>,
    pub object: Option<Digest>,
    pub comm: Option<Vec<u8>>,
    pub pid: Option<u32>,
    /// What the path holds now: `Some(true)` if present, `Some(false)` if absent, `None` to leave it.
    pub live: Option<bool>,
}

/// A committed revision.
#[derive(Clone)]
pub struct Revision {
    pub id: u64,
    pub kind: Kind,
    pub path: Vec<u8>,
    pub time_ns: i64,
    pub object: Option<Digest>,
    pub comm: Option<Vec<u8>>,
}

fn db_error(_: DbError) -> i32 {
    sys::EIO
}

fn digest_of(bytes: &[u8]) -> Option<Digest> {
    if bytes.len() != 32 {
        return None;
    }
    let mut digest = [0u8; 32];
    digest.copy_from_slice(bytes);
    Some(digest)
}

pub fn now_ns() -> i64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(it) => it.as_nanos() as i64,
        Err(_) => 0,
    }
}

/// The paths of an operation, as one blob: each path and a NUL.
fn joined(paths: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    for path in paths {
        out.extend_from_slice(path);
        out.push(0);
    }
    out
}

/// Reads all of an open file, up to `limit` bytes. More than that is `EFBIG`.
pub fn read_all(fd: u32, limit: u64) -> Result<Vec<u8>, i32> {
    let mut out = Vec::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let count = sys::pread(fd, &mut buffer, out.len() as u64)?;
        if count == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buffer[..count]);
        if out.len() as u64 > limit {
            return Err(EFBIG);
        }
    }
}

pub const EFBIG: i32 = 27;

/// Writes all of `bytes` at the start of a new file.
fn write_all(fd: u32, bytes: &[u8]) -> Result<(), i32> {
    let mut done = 0;
    while done < bytes.len() {
        let count = sys::pwrite(fd, &bytes[done..], done as u64)?;
        if count == 0 {
            return Err(sys::EIO);
        }
        done += count;
    }
    Ok(())
}

fn sync_dir(dir: u32, path: &[u8]) -> Result<(), i32> {
    let fd = sys::open_beneath(dir, path, sys::O_RDONLY | sys::O_DIRECTORY, 0)?;
    let result = sys::fsync(fd, false);
    sys::close(fd);
    result
}

fn hex(digest: &Digest) -> Vec<u8> {
    blake3::to_hex(digest).to_vec()
}

/// `objects/aa/bb`, for a digest that starts with the bytes 0xaa and 0xbb.
fn shard(digest: &Digest) -> Vec<u8> {
    let name = hex(digest);
    let mut path = b"objects/".to_vec();
    path.extend_from_slice(&name[0..2]);
    path.push(b'/');
    path.extend_from_slice(&name[2..4]);
    path
}

fn object_name(digest: &Digest) -> Vec<u8> {
    let mut name = hex(digest);
    name.extend_from_slice(b".zst");
    name
}

pub struct Store {
    db: Db,
    state_fd: u32,
    temps: u64,
}

impl Store {
    /// Opens the state directory, which the caller has locked, and its database, making both if new.
    pub fn open(state_fd: u32, state_path: &[u8]) -> Result<Store, String> {
        match sys::mkdir_at(state_fd, b"objects", 0o700) {
            Ok(()) => sync_dir(state_fd, b".").map_err(|_| "can't sync the state directory".to_string())?,
            Err(sys::EEXIST) => {}
            Err(_) => return Err("can't make the objects directory".to_string()),
        }
        let mut path = state_path.to_vec();
        path.extend_from_slice(b"/amber.db");
        let db = Db::open(&path).map_err(|error| format!("can't open amber.db (SQLite error {})", error.0))?;

        let mode = db.query("PRAGMA journal_mode=WAL", &[], 1).map_err(|_| "can't set WAL mode".to_string())?;
        let is_wal = mode.first().and_then(|row| blob_at(row, 0)).map(|it| it.eq_ignore_ascii_case(b"wal")).unwrap_or(false);
        if !is_wal {
            return Err("amber.db isn't in WAL mode, which Amber needs".to_string());
        }
        db.exec("PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;").map_err(|_| "can't set amber.db's pragmas".to_string())?;
        db.exec("BEGIN IMMEDIATE").map_err(|_| "can't lock amber.db".to_string())?;
        let setup = (|| -> Result<(), String> {
            db.exec(SCHEMA).map_err(|_| "can't make amber.db's tables".to_string())?;
            let found = db
                .query("SELECT value FROM meta WHERE key = ?1", &[Value::Blob(b"format".to_vec())], 1)
                .map_err(|_| "can't read amber.db's format".to_string())?;
            match found.first() {
                None => {
                    db.execute("INSERT INTO meta (key, value) VALUES (?1, ?2)", &[Value::Blob(b"format".to_vec()), Value::Int(FORMAT)])
                        .map_err(|_| "can't record amber.db's format".to_string())?;
                }
                Some(row) if int_at(row, 0) == FORMAT => {}
                Some(row) => return Err(format!("amber.db has format {}, and this version reads only {}", int_at(row, 0), FORMAT)),
            }
            Ok(())
        })();
        match setup {
            Ok(()) => db.exec("COMMIT").map_err(|_| "can't commit amber.db's setup".to_string())?,
            Err(message) => {
                let _ = db.exec("ROLLBACK");
                return Err(message);
            }
        }
        Ok(Store { db, state_fd, temps: 0 })
    }

    /// The backing tree that this state directory records history for, if a mount recorded one: its
    /// filesystem ID, its inode number and its path then.
    pub fn backing(&self) -> Result<Option<(u64, u64, Vec<u8>)>, i32> {
        let mut found = [None, None, None];
        for (at, key) in [&b"backing_fsid"[..], b"backing_ino", b"backing_path"].iter().enumerate() {
            let rows = self.db.query("SELECT value FROM meta WHERE key = ?1", &[Value::Blob(key.to_vec())], 1).map_err(db_error)?;
            found[at] = rows.first().cloned();
        }
        match found {
            [Some(fsid), Some(ino), Some(path)] => Ok(Some((int_at(&fsid, 0) as u64, int_at(&ino, 0) as u64, blob_at(&path, 0).unwrap_or_default()))),
            _ => Ok(None),
        }
    }

    /// Records the backing tree's identity and path, in one transaction.
    pub fn set_backing(&mut self, fsid: u64, ino: u64, path: &[u8]) -> Result<(), i32> {
        let path = path.to_vec();
        self.transaction(|store| {
            for (key, value) in [
                (&b"backing_fsid"[..], Value::Int(fsid as i64)),
                (b"backing_ino", Value::Int(ino as i64)),
                (b"backing_path", Value::Blob(path.clone())),
            ] {
                store.db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", &[Value::Blob(key.to_vec()), value]).map_err(db_error)?;
            }
            Ok(())
        })
    }

    fn begin(&self) -> Result<(), i32> {
        self.db.exec("BEGIN IMMEDIATE").map_err(db_error)
    }

    fn commit(&self) -> Result<(), i32> {
        self.db.exec("COMMIT").map_err(db_error)
    }

    fn rollback(&self) {
        let _ = self.db.exec("ROLLBACK");
    }

    /// Runs `body` in one transaction, which commits only if it succeeds.
    fn transaction<T>(&mut self, body: impl FnOnce(&mut Store) -> Result<T, i32>) -> Result<T, i32> {
        self.begin()?;
        match body(self) {
            Ok(value) => match self.commit() {
                Ok(()) => Ok(value),
                Err(errno) => {
                    self.rollback();
                    Err(errno)
                }
            },
            Err(errno) => {
                self.rollback();
                Err(errno)
            }
        }
    }

    // Objects.

    /// Makes `bytes` a durable object, if it isn't one already, and returns its name and sizes. No row
    /// names it yet.
    pub fn publish(&mut self, bytes: &[u8]) -> Result<Published, i32> {
        let digest = blake3::hash(bytes);
        let frame = zstd::compress(bytes).map_err(|_| sys::EIO)?;
        let published = Published { digest, logical: bytes.len() as u64, stored: frame.len() as u64 };

        let shard_path = shard(&digest);
        let created = self.make_shard(&shard_path)?;
        let shard_fd = sys::open_beneath(self.state_fd, &shard_path, sys::O_PATH | sys::O_DIRECTORY, 0)?;
        let result = self.publish_in(shard_fd, &shard_path, &digest, &frame, bytes.len() as u64);
        sys::close(shard_fd);
        result?;
        if created {
            // The new shard directories' entries have to be durable too.
            sync_dir(self.state_fd, b"objects")?;
            let mut first = b"objects/".to_vec();
            first.extend_from_slice(&hex(&digest)[0..2]);
            sync_dir(self.state_fd, &first)?;
        }
        Ok(published)
    }

    fn make_shard(&self, shard_path: &[u8]) -> Result<bool, i32> {
        let mut created = false;
        let first = &shard_path[..10];
        for path in [first, shard_path] {
            match sys::mkdir_at(self.state_fd, path, 0o700) {
                Ok(()) => created = true,
                Err(sys::EEXIST) => {}
                Err(errno) => return Err(errno),
            }
        }
        Ok(created)
    }

    fn publish_in(&mut self, shard_fd: u32, shard_path: &[u8], digest: &Digest, frame: &[u8], logical: u64) -> Result<(), i32> {
        let name = object_name(digest);
        if sys::stat_at(shard_fd, &name).is_ok() {
            // Reuse it only if it holds what its name says.
            self.read_frame(shard_fd, &name, digest, logical)?;
            return Ok(());
        }
        self.temps += 1;
        let mut temp = b".tmp-".to_vec();
        temp.extend_from_slice(&hex(digest));
        temp.push(b'-');
        temp.extend_from_slice(std::process::id().to_string().as_bytes());
        temp.push(b'-');
        temp.extend_from_slice(self.temps.to_string().as_bytes());

        let fd = sys::open_beneath(shard_fd, &temp, sys::O_WRONLY | sys::O_CREAT | sys::O_EXCL, 0o600)?;
        let written = write_all(fd, frame).and_then(|()| sys::fsync(fd, false));
        sys::close(fd);
        if let Err(errno) = written {
            let _ = sys::unlink_at(shard_fd, &temp, false);
            return Err(errno);
        }
        match sys::rename_at(shard_fd, &temp, shard_fd, &name, true) {
            Ok(()) => {}
            Err(sys::EEXIST) => {
                let _ = sys::unlink_at(shard_fd, &temp, false);
                self.read_frame(shard_fd, &name, digest, logical)?;
            }
            Err(errno) => {
                let _ = sys::unlink_at(shard_fd, &temp, false);
                return Err(errno);
            }
        }
        sync_dir(self.state_fd, shard_path)
    }

    /// Reads, decompresses and checks an object file. A missing or wrong object is an error, never
    /// an empty file.
    fn read_frame(&self, shard_fd: u32, name: &[u8], digest: &Digest, logical: u64) -> Result<Vec<u8>, i32> {
        let fd = sys::open_beneath(shard_fd, name, sys::O_RDONLY, 0)?;
        // A zstd frame of data that doesn't compress is a little larger than the data.
        let frame = read_all(fd, logical + logical / 128 + 1024);
        sys::close(fd);
        let bytes = zstd::decompress(&frame?, logical as usize).map_err(|_| sys::EIO)?;
        if blake3::hash(&bytes) != *digest {
            return Err(sys::EIO);
        }
        Ok(bytes)
    }

    /// The uncompressed size that the index records for an object.
    pub fn logical_size(&self, digest: &Digest) -> Option<u64> {
        let rows = self.db.query("SELECT logical_size FROM objects WHERE digest = ?1", &[Value::Blob(digest.to_vec())], 1).ok()?;
        rows.first().map(|row| int_at(row, 0) as u64)
    }

    /// An object's bytes, checked against its length and digest.
    pub fn read_object(&self, digest: &Digest) -> Result<Vec<u8>, i32> {
        let logical = self.logical_size(digest).ok_or(sys::EIO)?;
        if self.is_queued_for_deletion(digest) {
            return Err(sys::EIO);
        }
        let shard_path = shard(digest);
        let shard_fd = sys::open_beneath(self.state_fd, &shard_path, sys::O_PATH | sys::O_DIRECTORY, 0).map_err(|_| sys::EIO)?;
        let result = self.read_frame(shard_fd, &object_name(digest), digest, logical);
        sys::close(shard_fd);
        result.map_err(|_| sys::EIO)
    }

    fn is_queued_for_deletion(&self, digest: &Digest) -> bool {
        match self.db.query("SELECT 1 FROM deletion_queue WHERE digest = ?1", &[Value::Blob(digest.to_vec())], 1) {
            Ok(rows) => !rows.is_empty(),
            Err(_) => true,
        }
    }

    fn insert_object(&self, object: &Published) -> Result<(), i32> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO objects (digest, logical_size, stored_size, encoding) VALUES (?1, ?2, ?3, ?4)",
                &[Value::Blob(object.digest.to_vec()), Value::Int(object.logical as i64), Value::Int(object.stored as i64), Value::Int(zstd::ENCODING)],
            )
            .map_err(db_error)?;
        Ok(())
    }

    // Revisions and operations.

    /// The object of the latest content revision of a live path, if it has one.
    pub fn latest(&self, path: &[u8]) -> Option<Digest> {
        let rows = self
            .db
            .query(
                "SELECT revisions.object FROM live_paths JOIN revisions ON revisions.id = live_paths.revision
                 WHERE live_paths.path = ?1 AND live_paths.present = 1",
                &[Value::Blob(path.to_vec())],
                1,
            )
            .ok()?;
        rows.first().and_then(|row| blob_at(row, 0)).and_then(|bytes| digest_of(&bytes))
    }

    /// Durably records that a tracked destructive operation is about to change the backing tree,
    /// with the objects that its preimages are. Those objects are already published.
    pub fn begin_operation(&mut self, kind: OperationKind, paths: &[&[u8]], preimages: &[Published]) -> Result<i64, i32> {
        let paths = joined(paths);
        self.transaction(|store| {
            for object in preimages {
                store.insert_object(object)?;
            }
            store
                .db
                .execute(
                    "INSERT INTO operations (kind, paths, stage, time_ns) VALUES (?1, ?2, 0, ?3)",
                    &[Value::Int(kind as i64), Value::Blob(paths.clone()), Value::Int(now_ns())],
                )
                .map_err(db_error)?;
            let id = store.db.last_id();
            for object in preimages {
                store
                    .db
                    .execute("INSERT INTO intent_refs (operation, object) VALUES (?1, ?2)", &[Value::Int(id), Value::Blob(object.digest.to_vec())])
                    .map_err(db_error)?;
            }
            Ok(id)
        })
    }

    /// Commits an operation's revisions in one transaction, and marks the operation done. With no
    /// operation, it makes one that is done at once, as for a capture at sync.
    pub fn finish(&mut self, operation: Option<i64>, kind: OperationKind, objects: &[Published], revisions: &[NewRevision]) -> Result<Vec<Revision>, i32> {
        let time_ns = now_ns();
        self.transaction(|store| {
            let operation = match operation {
                Some(id) => id,
                None => {
                    let paths: Vec<&[u8]> = revisions.iter().map(|it| it.path.as_slice()).collect();
                    store
                        .db
                        .execute(
                            "INSERT INTO operations (kind, paths, stage, time_ns) VALUES (?1, ?2, 0, ?3)",
                            &[Value::Int(kind as i64), Value::Blob(joined(&paths)), Value::Int(time_ns)],
                        )
                        .map_err(db_error)?;
                    store.db.last_id()
                }
            };
            for object in objects {
                store.insert_object(object)?;
            }
            let mut committed = Vec::new();
            for revision in revisions {
                store
                    .db
                    .execute(
                        "INSERT INTO revisions (operation, kind, path, time_ns, source_path, object, comm, pid)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        &[
                            Value::Int(operation),
                            Value::Int(revision.kind as i64),
                            Value::Blob(revision.path.clone()),
                            Value::Int(time_ns),
                            revision.source.clone().map(Value::Blob).unwrap_or(Value::Null),
                            revision.object.map(|it| Value::Blob(it.to_vec())).unwrap_or(Value::Null),
                            revision.comm.clone().map(Value::Blob).unwrap_or(Value::Null),
                            revision.pid.map(|it| Value::Int(it as i64)).unwrap_or(Value::Null),
                        ],
                    )
                    .map_err(db_error)?;
                let id = store.db.last_id();
                match revision.live {
                    Some(true) => {
                        store
                            .db
                            .execute(
                                "INSERT INTO live_paths (path, present, revision) VALUES (?1, 1, ?2)
                                 ON CONFLICT (path) DO UPDATE SET present = 1, revision = excluded.revision",
                                &[Value::Blob(revision.path.clone()), Value::Int(id)],
                            )
                            .map_err(db_error)?;
                    }
                    Some(false) => {
                        store
                            .db
                            .execute(
                                "INSERT INTO live_paths (path, present, revision) VALUES (?1, 0, NULL)
                                 ON CONFLICT (path) DO UPDATE SET present = 0, revision = NULL",
                                &[Value::Blob(revision.path.clone())],
                            )
                            .map_err(db_error)?;
                    }
                    None => {}
                }
                committed.push(Revision {
                    id: id as u64,
                    kind: revision.kind,
                    path: revision.path.clone(),
                    time_ns,
                    object: revision.object,
                    comm: revision.comm.clone(),
                });
            }
            store
                .db
                .execute("UPDATE operations SET stage = 1, outcome = ?2 WHERE id = ?1", &[Value::Int(operation), Value::Int(OUTCOME_DONE)])
                .map_err(db_error)?;
            store.db.execute("DELETE FROM intent_refs WHERE operation = ?1", &[Value::Int(operation)]).map_err(db_error)?;
            Ok(committed)
        })
    }

    /// Records that history can't say what happened, with why. An operation that this settles keeps
    /// its preimages until collection, as a gap's evidence.
    pub fn record_gap(&mut self, operation: Option<i64>, kind: OperationKind, paths: &[&[u8]], reason: &str) -> Result<(), i32> {
        let paths = joined(paths);
        self.transaction(|store| {
            match operation {
                Some(id) => {
                    store
                        .db
                        .execute(
                            "UPDATE operations SET stage = 1, outcome = ?2, reason = ?3 WHERE id = ?1",
                            &[Value::Int(id), Value::Int(OUTCOME_GAP), Value::Blob(reason.as_bytes().to_vec())],
                        )
                        .map_err(db_error)?;
                }
                None => {
                    store
                        .db
                        .execute(
                            "INSERT INTO operations (kind, paths, stage, outcome, reason, time_ns) VALUES (?1, ?2, 1, ?3, ?4, ?5)",
                            &[Value::Int(kind as i64), Value::Blob(paths.clone()), Value::Int(OUTCOME_GAP), Value::Blob(reason.as_bytes().to_vec()), Value::Int(now_ns())],
                        )
                        .map_err(db_error)?;
                }
            }
            Ok(())
        })
    }

    /// Settles what a crash left. Each operation whose intent was recorded but never finished becomes
    /// a visible gap: Amber doesn't infer what happened from the backing tree's bytes alone. Then any
    /// queued deletion is finished, and temp files from before the crash are removed. Returns how many
    /// gaps it recorded.
    pub fn recover(&mut self) -> Result<u64, i32> {
        let pending = self.db.query("SELECT id FROM operations WHERE outcome IS NULL", &[], 1).map_err(db_error)?;
        let count = pending.len() as u64;
        for row in pending {
            self.record_gap(Some(int_at(&row, 0)), OperationKind::Write, &[], "interrupted before Amber could confirm the change")?;
        }
        self.replay_deletions()?;
        self.remove_temps(0)?;
        Ok(count)
    }

    /// Unlinks every object in the deletion queue, syncs its directory, and then clears its row. Safe
    /// to repeat after a crash at any point.
    pub fn replay_deletions(&mut self) -> Result<u64, i32> {
        let queued = self.db.query("SELECT digest FROM deletion_queue", &[], 1).map_err(db_error)?;
        let mut done = 0;
        for row in queued {
            let digest = match blob_at(&row, 0).and_then(|bytes| digest_of(&bytes)) {
                Some(it) => it,
                None => continue,
            };
            let shard_path = shard(&digest);
            if let Ok(shard_fd) = sys::open_beneath(self.state_fd, &shard_path, sys::O_PATH | sys::O_DIRECTORY, 0) {
                match sys::unlink_at(shard_fd, &object_name(&digest), false) {
                    Ok(()) | Err(sys::ENOENT) => {}
                    Err(errno) => {
                        sys::close(shard_fd);
                        return Err(errno);
                    }
                }
                sys::close(shard_fd);
                sync_dir(self.state_fd, &shard_path)?;
            }
            self.db.execute("DELETE FROM deletion_queue WHERE digest = ?1", &[Value::Blob(digest.to_vec())]).map_err(db_error)?;
            done += 1;
        }
        Ok(done)
    }

    /// Removes temp files older than `grace_seconds`. With the state lock held, nothing else is
    /// publishing, so no temp is in flight.
    pub fn remove_temps(&mut self, grace_seconds: u64) -> Result<u64, i32> {
        let now = now_ns() / 1_000_000_000;
        let mut removed = 0;
        for first in list_dir(self.state_fd, b"objects")? {
            let mut first_path = b"objects/".to_vec();
            first_path.extend_from_slice(&first);
            for second in list_dir(self.state_fd, &first_path)? {
                let mut shard_path = first_path.clone();
                shard_path.push(b'/');
                shard_path.extend_from_slice(&second);
                let shard_fd = match sys::open_beneath(self.state_fd, &shard_path, sys::O_PATH | sys::O_DIRECTORY, 0) {
                    Ok(fd) => fd,
                    Err(_) => continue,
                };
                for name in list_dir(self.state_fd, &shard_path)? {
                    if !name.starts_with(b".tmp-") {
                        continue;
                    }
                    let old_enough = match sys::stat_at(shard_fd, &name) {
                        Ok(stat) => (now as u64).saturating_sub(stat.mtime) >= grace_seconds,
                        Err(_) => false,
                    };
                    if old_enough && sys::unlink_at(shard_fd, &name, false).is_ok() {
                        removed += 1;
                    }
                }
                sys::close(shard_fd);
            }
        }
        Ok(removed)
    }

    /// Every committed revision.
    pub fn revisions(&self) -> Result<Vec<Revision>, i32> {
        let rows = self.db.query("SELECT id, kind, path, time_ns, object, comm FROM revisions ORDER BY id", &[], 6).map_err(db_error)?;
        Ok(rows
            .iter()
            .map(|row| Revision {
                id: int_at(row, 0) as u64,
                kind: Kind::from_number(int_at(row, 1)),
                path: blob_at(row, 2).unwrap_or_default(),
                time_ns: int_at(row, 3),
                object: blob_at(row, 4).and_then(|bytes| digest_of(&bytes)),
                comm: if is_null_at(row, 5) { None } else { blob_at(row, 5) },
            })
            .collect())
    }

    /// The revisions that live paths name as their latest content. Retention always keeps them.
    pub fn live_revisions(&self) -> Result<Vec<u64>, i32> {
        let rows = self.db.query("SELECT revision FROM live_paths WHERE present = 1 AND revision IS NOT NULL", &[], 1).map_err(db_error)?;
        Ok(rows.iter().map(|row| int_at(row, 0) as u64).collect())
    }

    /// The objects that unsettled operations hold as preimages.
    pub fn intent_objects(&self) -> Result<Vec<Digest>, i32> {
        let rows = self.db.query("SELECT object FROM intent_refs", &[], 1).map_err(db_error)?;
        Ok(rows.iter().filter_map(|row| blob_at(row, 0).and_then(|bytes| digest_of(&bytes))).collect())
    }

    /// Every object, with its stored size.
    pub fn objects(&self) -> Result<Vec<amber_core::gc::Object>, i32> {
        let rows = self.db.query("SELECT digest, stored_size FROM objects", &[], 2).map_err(db_error)?;
        Ok(rows
            .iter()
            .filter_map(|row| blob_at(row, 0).and_then(|bytes| digest_of(&bytes)).map(|digest| amber_core::gc::Object { digest, stored_bytes: int_at(row, 1) as u64 }))
            .collect())
    }

    /// Drops revisions and queues the objects that nothing references any more, in one transaction.
    /// `roots` are the objects that something outside the index pins, such as an open handle.
    pub fn drop_and_queue(&mut self, revisions: &[u64], roots: &[Digest]) -> Result<(u64, u64), i32> {
        let roots = roots.to_vec();
        self.transaction(|store| {
            for id in revisions {
                store.db.execute("DELETE FROM revisions WHERE id = ?1", &[Value::Int(*id as i64)]).map_err(db_error)?;
            }
            let mut referenced = store
                .db
                .query("SELECT object FROM revisions WHERE object IS NOT NULL UNION SELECT object FROM intent_refs", &[], 1)
                .map_err(db_error)?
                .iter()
                .filter_map(|row| blob_at(row, 0).and_then(|bytes| digest_of(&bytes)))
                .collect::<Vec<Digest>>();
            referenced.extend_from_slice(&roots);
            let objects = store.objects()?;
            let unreferenced = amber_core::gc::unreferenced(&objects, &referenced);
            let mut bytes = 0;
            for digest in &unreferenced {
                bytes += objects.iter().find(|it| it.digest == *digest).map(|it| it.stored_bytes).unwrap_or(0);
                store.db.execute("INSERT OR IGNORE INTO deletion_queue (digest) VALUES (?1)", &[Value::Blob(digest.to_vec())]).map_err(db_error)?;
                store.db.execute("DELETE FROM objects WHERE digest = ?1", &[Value::Blob(digest.to_vec())]).map_err(db_error)?;
            }
            Ok((unreferenced.len() as u64, bytes))
        })
    }

    /// Checks that every referenced object is on disk and intact. Returns the digests that aren't.
    pub fn verify(&self) -> Result<Vec<Digest>, i32> {
        let mut broken = Vec::new();
        let rows = self.db.query("SELECT DISTINCT object FROM revisions WHERE object IS NOT NULL", &[], 1).map_err(db_error)?;
        for row in rows {
            if let Some(digest) = blob_at(&row, 0).and_then(|bytes| digest_of(&bytes)) {
                if self.read_object(&digest).is_err() {
                    broken.push(digest);
                }
            }
        }
        Ok(broken)
    }

    /// Counts for `amber status`: revisions, objects, stored bytes, unsettled operations, gaps, and
    /// queued deletions.
    pub fn counts(&self) -> Result<[i64; 6], i32> {
        let one = |sql: &str| -> Result<i64, i32> {
            let rows = self.db.query(sql, &[], 1).map_err(db_error)?;
            Ok(rows.first().map(|row| int_at(row, 0)).unwrap_or(0))
        };
        Ok([
            one("SELECT count(*) FROM revisions")?,
            one("SELECT count(*) FROM objects")?,
            one("SELECT coalesce(sum(stored_size), 0) FROM objects")?,
            one("SELECT count(*) FROM operations WHERE outcome IS NULL")?,
            one("SELECT count(*) FROM operations WHERE outcome = 2")?,
            one("SELECT count(*) FROM deletion_queue")?,
        ])
    }

    /// The reasons of the latest gaps, newest first.
    pub fn gaps(&self, limit: i64) -> Result<Vec<(Vec<u8>, Vec<u8>)>, i32> {
        let rows = self
            .db
            .query("SELECT paths, reason FROM operations WHERE outcome = 2 ORDER BY id DESC LIMIT ?1", &[Value::Int(limit)], 2)
            .map_err(db_error)?;
        Ok(rows.iter().map(|row| (blob_at(row, 0).unwrap_or_default(), blob_at(row, 1).unwrap_or_default())).collect())
    }
}

/// The names in a directory below `dir`, other than `.` and `..`.
fn list_dir(dir: u32, path: &[u8]) -> Result<Vec<Vec<u8>>, i32> {
    let fd = match sys::open_beneath(dir, path, sys::O_RDONLY | sys::O_DIRECTORY, 0) {
        Ok(fd) => fd,
        Err(sys::ENOENT) => return Ok(Vec::new()),
        Err(errno) => return Err(errno),
    };
    let mut names = Vec::new();
    let mut buffer = [0u8; 32768];
    loop {
        let count = match sys::getdents(fd, &mut buffer) {
            Ok(count) => count,
            Err(errno) => {
                sys::close(fd);
                return Err(errno);
            }
        };
        if count == 0 {
            break;
        }
        let mut at = 0;
        while at + 19 <= count {
            let reclen = u16::from_le_bytes([buffer[at + 16], buffer[at + 17]]) as usize;
            if reclen < 20 || at + reclen > count {
                break;
            }
            let raw = &buffer[at + 19..at + reclen];
            let len = raw.iter().position(|byte| *byte == 0).unwrap_or(raw.len());
            let name = raw[..len].to_vec();
            if name != b"." && name != b".." {
                names.push(name);
            }
            at += reclen;
        }
    }
    sys::close(fd);
    Ok(names)
}

