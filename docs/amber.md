# Amber v1 specification

Amber is a mountable versioning filesystem written in [Rattle](https://github.com/anthropics/rattle). This document is the canonical v1 project spec.

## 1. Overview, goals, and non-goals

Amber wraps any existing directory. A FUSE mount presents that directory as a normal read-write tree. Writes, renames, and deletes are recorded into a content-addressed store. History is visible as a read-only virtual tree under `.amber/`.

### Goals (v1)

- x86-64 Linux `/dev/fuse` passthrough of a backing directory
- Automatic versioning of file mutations
- Read-only history under `.amber/` (`by-time/`, `by-file/`, `deleted/`, `by-proc/`)
- Content-addressed blobs (BLAKE3) with optional zstd
- SQLite WAL metadata index
- CLI: `amber mount`, `amber unmount`, `amber status`, `amber gc`

### Non-goals (v1)

- Distributed sync or replication
- Multi-host locking
- Encryption at rest
- Kernel modules
- macOS or Windows mounts (see [§10](#10-cross-platform-strategy))
- Content-defined chunking (v2; see [§4](#4-content-addressed-storage-cas))

### Backing-directory safety invariant

The backing directory **must always remain a plain, intact filesystem tree**. Amber stores CAS objects and the SQLite index in a separate state directory. `.amber/` exists only in the mounted view. After `amber unmount`, every user file is still a regular path on the backing filesystem. Unmounting never traps data.

## 2. Language and verification boundary (Rattle)

Amber is written in Anthropic's Rattle:

- Source files: `.rt`
- Build: Bazel (`rattle_library`, `rattle_binary`), following the external-module layout in Rattle [`tests/outside`](https://github.com/anthropics/rattle/tree/main/rattle/tests/outside)
- Contracts: AnTT `requires` / `ensures` on core functions; specs in `specs/`; proofs in `proofs/`
- Standard library: minimal crates `core`, `os`, `alloc`, `std`, `heap` (and `access` / `global` as required by the allocator)
- Primary `--proved` target: x86-64 Linux
- No Cargo, no crates.io

A Bazel build of a proved crate also verifies it. `rattle build --unproved` is for iteration only and carries no Rattle guarantees.

### Trusted computing base

| Layer | Contents | Trust |
|---|---|---|
| **Verified core** | Path canonicalization, virtual `.amber/` resolution, ignore matching, atomic-save coalescing, GC mark-and-sweep reachability, `/dev/fuse` wire parser, BLAKE3 hashing | Pure Rattle with contracts; `--proved` on x86-64 Linux |
| **Trusted FFI** | `libzstd` (compress/decompress), `libsqlite3` (WAL index), optional `libfuse3` (`fusermount3` mount helper) | Narrow audited shims; each foreign contract is an axiom |
| **Trusted OS** | Linux `/dev/fuse`, backing-filesystem syscalls, `/proc/<pid>/comm`, `/proc/<pid>/stat` | Kernel and procfs behave as documented |

Foreign calls are isolated. The FUSE request path is parsed in Rattle from `/dev/fuse` frames. `libfuse3` is not on the data path.

### Example contract: virtual path resolution

```rattle
#![targets("x86_64-linux")]

pub enum Resolve {
    Backing,
    Virtual,
    NotFound,
    Reject,
}

/// Classify a mount-relative path. `path` is well-formed:
/// no NUL, bounded length, no leading `/`.
#[total]
pub fn resolve_virtual(path: &[u8]) -> Resolve
    requires { specs.well_formed path }
    ensures reject {
        specs.escapes_root path ⊎ specs.has_dotdot path
            → result ≡ Resolve::Reject
    }
    ensures amber {
        specs.canonical path × specs.is_amber path × specs.amber_exists path
            → result ≡ Resolve::Virtual
    }
    ensures missing {
        specs.canonical path × specs.is_amber path
            × specs.amber_exists path ≡ false
            → result ≡ Resolve::NotFound
    }
    ensures backing {
        specs.canonical path × specs.is_amber path ≡ false
            → result ≡ Resolve::Backing
    }
{
    // ...
}
```

Callers of mutating VFS ops additionally prove: a `Resolve::Virtual` target yields `EROFS`, and a `Resolve::Reject` target never opens a backing path.

### Caveats

- Rattle is a **research preview**. Anthropic does not maintain or security-audit it as a production toolchain.
- `--proved` is **x86-64 Linux only**. The backend theorem covers that target.
- [`rattle-mac`](https://github.com/saadfikri/rattle-mac) is an unproved ARM64/macOS development shim (`--baseline`, no `--proved`). Do not treat macOS builds as verified.
- Bootstrap: building the official compiler from source takes hours and needs a large x86-64 Linux machine. See [anthropics/rattle](https://github.com/anthropics/rattle).
- Verified FFI programs are proved down to MIR. Each foreign contract is trusted. A program that foreign code calls into needs `proved = False`.

## 3. System architecture

```
  userspace process
        │  VFS
        ▼
  Linux kernel  ──►  /dev/fuse  (protocol 7.31+)
        │
        ▼
  Amber daemon (Rattle)
        ├── wire parser          FUSE frames on /dev/fuse
        ├── mount helper         optional fusermount3
        ├── passthrough router   backing paths → host syscalls
        ├── .amber/ interceptor  virtual lookup; writes → EROFS
        ├── snapshot engine      release / rename / unlink / setattr
        ├── CAS                  BLAKE3 objects, optional zstd
        └── SQLite WAL           revisions, blob refs, indexes
```

### Mount and wire protocol

v1 speaks FUSE protocol **7.31+** by reading and writing `/dev/fuse` directly. Frame layout, opcode dispatch, and reply encoding live in the verified core.

Unprivileged mounts typically need the setuid helper. Amber may invoke a minimal `fusermount3` (from `libfuse3` or the `fuse3` package) solely to open `/dev/fuse` and attach the mount. After that, Amber owns the fd.

### Passthrough router

For every path that is not under `.amber/`:

1. Canonicalize the mount-relative path against the backing root.
2. Reject `..` escape, NUL, and overlong components.
3. Issue the corresponding syscall on the backing directory (`openat`, `read`, `write`, `renameat`, `unlinkat`, `ftruncate`, …).
4. Mirror success and errno to the FUSE reply.

The backing directory is the source of truth for current file contents. The CAS holds historical bytes.

### Snapshot capture

Amber records a revision when a mutation becomes durable on the backing tree:

| Trigger | Recorded op | Notes |
|---|---|---|
| `release` on a dirty write handle | `write` | Hash the closed file; skip if the BLAKE3 digest equals the previous revision |
| `rename` | `rename` or coalesced `write` | See [§7](#7-atomic-editor-saves-and-process-attribution) |
| `unlink` | `unlink` | Previous blob remains referenced by history |
| `setattr` truncation | `truncate` | Includes `O_TRUNC` opens that change size |

Directory creates and metadata-only `setattr` (mode, times) do not create content revisions in v1.

Capture may run synchronously on the FUSE thread or be queued to a worker. Either way, the CAS object is durable (`fsync` + `rename`) before the SQLite revision commits.

### `.amber/` interception

Any lookup whose first component is `.amber` is served from the virtual tree. Mutating operations (`write`, `create`, `mkdir`, `unlink`, `rename`, `setattr`, `link`, `symlink`, `mknod`, `fallocate`) return **`EROFS`**. Lookups never follow `.amber/` into the backing directory, and virtual resolution never escapes the mount root.

## 4. Content-addressed storage (CAS)

### Hash

Objects are named by **BLAKE3**, implemented in pure Rattle. The digest is 32 bytes, rendered as 64 lowercase hex characters.

### Layout

```
<amber-state>/
  amber.db
  amber.db-wal
  amber.db-shm
  objects/
    aa/
      bb/
        aabb…<64-hex-blake3>.zst
```

`aa` and `bb` are the first two bytes of the digest. Default `<amber-state>` is `$XDG_STATE_HOME/amber/<id>`, where `<id>` is derived from the canonical backing path. `--state DIR` overrides it. State never lives inside the backing tree.

### Compression

Payloads are compressed with **zstd level 3** via `libzstd`, except when the object is already compact:

- Extension skip list: `.png`, `.jpg`, `.zst`, `.gz`, `.mp4`, `.zip`
- Magic-byte skip: PNG, JPEG, zstd, gzip, ZIP/local-file, ISO BMFF `ftyp`

Skipped objects are stored as raw bytes. The on-disk suffix remains `.zst` for a uniform shard layout; the SQLite `blobs.codec` column records `0` (raw) or `1` (zstd).

### Crash-safe writes

1. Write the payload to `objects/aa/bb/<hex>.tmp.<pid>.<n>`
2. `fsync` the temp file
3. `rename` onto the final object path
4. `fsync` the shard directory

Readers open only the final name. A crash leaves a temp file that GC may delete after the grace window.

### v1 blobs and v2 chunking

v1 stores **whole-file blobs**. Identical contents share one object.

v2 may add **FastCDC** manifests: a file revision points at a manifest blob listing chunk hashes. The v1 schema reserves `blobs.kind` (`0` = whole file, `1` = chunk, `2` = manifest) so manifests can land without a rewrite.

## 5. Metadata index (SQLite WAL)

Open the database with:

```sql
PRAGMA journal_mode=WAL;
PRAGMA synchronous=NORMAL;
PRAGMA foreign_keys=ON;
```

### Schema

```sql
CREATE TABLE blobs (
    hash             BLOB PRIMARY KEY,          -- 32-byte BLAKE3
    size             INTEGER NOT NULL,          -- uncompressed bytes
    stored_size      INTEGER NOT NULL,          -- bytes on disk
    codec            INTEGER NOT NULL,          -- 0 = raw, 1 = zstd
    kind             INTEGER NOT NULL DEFAULT 0,-- 0 = file, 1 = chunk, 2 = manifest
    created_at       INTEGER NOT NULL           -- unix nanoseconds
);

CREATE TABLE revisions (
    id               INTEGER PRIMARY KEY,
    path             TEXT NOT NULL,             -- mount-relative, UTF-8
    ts               INTEGER NOT NULL,          -- unix nanoseconds
    op               TEXT NOT NULL,             -- write | rename | unlink | truncate
    blob_hash        BLOB,                      -- NULL for unlink
    prev_hash        BLOB,
    size             INTEGER,
    mode             INTEGER,
    pid              INTEGER,
    proc             TEXT,                      -- /proc/<pid>/comm
    proc_start       INTEGER,                   -- start_time ticks
    rename_from      TEXT,                      -- set when op = rename
    FOREIGN KEY (blob_hash) REFERENCES blobs(hash)
);

CREATE INDEX idx_rev_path_ts ON revisions(path, ts);
CREATE INDEX idx_rev_ts      ON revisions(ts);
CREATE INDEX idx_rev_proc    ON revisions(proc, ts);
CREATE INDEX idx_rev_op_ts   ON revisions(op, ts);
```

A revision insert and any new `blobs` row commit in one transaction, after the CAS object is durable.

### Virtual inodes

Backing files keep their host inode numbers. Virtual `.amber/` nodes use a deterministic tag:

```
virt_ino = (1 << 63) | stable_id
```

`stable_id` is derived from the virtual path (and revision id, when the node is a historical file). Host inode numbers on Linux stay below `1 << 63` for ordinary filesystems, so tagged ids never collide with backing inodes. The tag is stable across lookups for the life of a mount.

## 6. Virtual read-only history layouts

All four trees are generated from `revisions` at lookup time. Directory listings are snapshots of the index; they are not stored on disk.

Timestamps in path components use UTC `YYYY-MM-DDTHH:MM:SS.nnnnnnnnnZ`. If two revisions share a timestamp, the later path appends `.<revision-id>`.

### `.amber/by-time/`

Browse history by wall clock, then by the original path.

```
.amber/by-time/
  2026/
    12/
      20/
        2026-12-20T14:05:07.123456789Z/
          src/
            main.rt
        2026-12-20T14:06:01.000000000Z/
          src/
            main.rt
```

- Intermediate directories (`2026/`, `12/`, `20/`) exist when at least one revision falls in that range.
- The leaf tree under a timestamp directory mirrors the path of that revision.
- File contents are the blob recorded by that revision. `unlink` revisions are omitted from `by-time` file leaves and listed under `deleted/`.

Query: `SELECT … FROM revisions WHERE ts >= ? AND ts < ? ORDER BY ts`.

### `.amber/by-file/`

Browse every recorded revision of one path.

```
.amber/by-file/
  src/
    main.rt/
      2026-12-20T14:05:07.123456789Z
      2026-12-20T14:06:01.000000000Z
```

- Directories under `by-file/` mirror live and historical path prefixes.
- The final component is a directory named after the file; its children are revision timestamps.
- Each timestamp file contains that revision's bytes.

Query: `SELECT … FROM revisions WHERE path = ? ORDER BY ts` using `idx_rev_path_ts`.

### `.amber/deleted/`

Browse paths whose latest revision is `unlink`, plus earlier deletions that retention still holds.

```
.amber/deleted/
  src/
    old.rt/
      2026-12-20T14:10:00.000000000Z
```

- A path appears when a retained `unlink` revision exists for it.
- Children are deletion timestamps; content is the last blob before that unlink.

Query: `SELECT … FROM revisions WHERE op = 'unlink' ORDER BY ts` using `idx_rev_op_ts`, grouped by `path`.

### `.amber/by-proc/`

Browse revisions attributed to a process name.

```
.amber/by-proc/
  vim/
    2026-12-20T14:05:07.123456789Z/
      src/
        main.rt
  amber-unknown/
    …
```

- The first component is the sanitized `comm` (or `amber-unknown` when attribution failed).
- Under each process, layout matches `by-time` leaf trees keyed by revision timestamp.

Query: `SELECT … FROM revisions WHERE proc = ? ORDER BY ts` using `idx_rev_proc`.

## 7. Atomic editor saves and process attribution

### Ephemeral temp files

Editors write a temp file and rename it over the target. v1 does not record revisions for ephemeral names:

| Pattern | Typical producer |
|---|---|
| `*.tmp` | generic atomic save |
| `*.swp` | Vim swap |
| `.#file` (`.#*`) | Emacs lock |
| `4913` | Vim probe file |

Matching is on the final path component. Creates, writes, and unlinks of these names pass through to the backing directory and produce no `revisions` row.

### Rename coalescing

When Amber sees `rename(temp → target)`:

1. If `temp` matches an ephemeral pattern **or** `temp` is an ignored path, treat the rename as an atomic save of `target`.
2. Hash the new `target` contents with BLAKE3.
3. If the digest equals the previous revision of `target`, record nothing.
4. Otherwise record a single `write` revision for `target` (not a `rename` of the temp name).

A rename between two durable user paths records `op = 'rename'` with `rename_from` set, and updates `by-file` history under the new path. Content is unchanged, so no new blob is stored.

Coalescing is verified core: given the temp name, ignore set, and the two digests, the planner returns `Skip`, `Write`, or `Rename`.

### Process attribution

Each FUSE request carries `req.pid`. Amber maps that pid to a command name:

1. Read `/proc/<pid>/stat` field 22 (`start_time`) and `/proc/<pid>/comm`.
2. Cache the result under `(pid, start_time)` so pid reuse cannot attach the wrong `comm`.
3. Store `pid`, `proc`, and `proc_start` on the revision.

If `/proc` lookup fails, `proc` is `amber-unknown` and `pid` is still recorded.

## 8. Ignore rules, retention, and garbage collection

### Ignore rules

Amber reads `<backing>/.amberignore` if present. Syntax is gitignore-style globs: comments (`#`), negation (`!`), directory suffix (`/`), `*`, `**`, `?`.

Built-in defaults, applied even without a file:

- `.git/`
- `node_modules/`
- `target/`
- `bazel-*`
- `*.swp`
- `.DS_Store`

Ignored paths pass through to the backing directory and produce no revisions and no CAS objects. `.amberignore` itself is versioned. Matching is verified core.

### Retention

Default tiered policy, applied per path:

| Age | Keep |
|---|---|
| 0 – 24 h | every revision |
| 24 h – 7 d | one revision per hour (newest in the hour) |
| 7 d – 30 d | one revision per day |
| older | one revision per week |

The newest revision of each live path is always kept. An optional storage cap (`amber gc --max-bytes N`) drops oldest weekly (then daily, then hourly) revisions until CAS stored bytes fit, without deleting the newest revision of a live path.

### Garbage collection

GC is a verified Rattle mark-and-sweep planner plus a trusted unlink step:

1. **Plan (pure Rattle).** Load revision timestamps and blob refs. Apply retention. Mark every `blob_hash` still referenced by a kept revision. Sweep unmarked blobs whose `created_at` is older than the grace window.
2. **Commit.** In one SQLite transaction, delete dropped `revisions` rows and unreferenced `blobs` rows.
3. **Grace window.** Wait (default 1 hour) so in-flight snapshots and open virtual reads cannot race the unlink.
4. **Unlink.** Remove swept object files and leftover `*.tmp.*` files older than the grace window.

The planner's contract: every hash referenced by a kept revision is marked; every swept hash is unmarked and older than the grace window.

## 9. CLI surface and v1 milestones

### CLI

```
amber mount   --backing DIR --mountpoint DIR [--state DIR] [--foreground]
amber unmount --mountpoint DIR
amber status  [--state DIR]
amber gc      [--state DIR] [--max-bytes N] [--grace SECS]
```

| Command | Behavior |
|---|---|
| `amber mount` | Open `/dev/fuse`, attach the mount, enter the request loop. `--foreground` keeps the daemon in the foreground. |
| `amber unmount` | Detach the mount. Backing files remain in place. |
| `amber status` | Print mount state, revision counts, CAS object counts, stored bytes. |
| `amber gc` | Run retention + mark-and-sweep. `--max-bytes` enables the storage cap. |

### Milestones

**M1 — Passthrough mount.**  
`/dev/fuse` session, protocol 7.31 handshake, passthrough of lookup/read/write/rename/unlink/setattr against the backing directory. `.amber` prefix reserved: writes return `EROFS`. Unmount leaves the backing tree intact.

**M2 — Version capture.**  
BLAKE3, CAS layout, crash-safe object writes, SQLite WAL schema, snapshot triggers (`release`, `rename`, `unlink`, `setattr` truncate). zstd via the audited shim.

**M3 — History and attribution.**  
Virtual trees `by-time/`, `by-file/`, `deleted/`, `by-proc/`. Virtual inode tags. Atomic-save coalescing. Process attribution cache. `.amberignore` and built-in defaults.

**M4 — Retention, GC, proved core.**  
Tiered retention, mark-and-sweep planner, grace window, `amber status` / `amber gc`. `--proved` build of the verified core on x86-64 Linux.

## 10. Cross-platform strategy

Core logic sits behind an internal `VfsBackend` trait: mount, request loop, backing syscalls, and unmount. v1 implements `VfsBackend` with Linux `/dev/fuse`. CAS, SQLite, ignore, coalescing, and GC stay OS-agnostic Rattle.

v2 macOS options:

| Option | Strengths | Limits |
|---|---|---|
| **Localhost NFSv3/v4 server** | No kexts; portable userspace; works in containers and VMs | Weaker Finder/Spotlight integration; NFS semantics differ from local VFS (locks, xattrs, mmap coherency) |
| **macOS FSKit** | Native Finder/Spotlight; system mount UI | Swift/Obj-C host extension; macOS 15.4+; no `--proved` ARM64 Rattle backend yet |

`rattle-mac` can compile Rattle on Apple Silicon for development. Those builds are unproved. A verified macOS Amber waits on a proved ARM64 backend.

## 11. References

- Amber: [https://github.com/Kayyo321/amber](https://github.com/Kayyo321/amber)
- Rattle: [https://github.com/anthropics/rattle](https://github.com/anthropics/rattle)
- rattle-mac: [https://github.com/saadfikri/rattle-mac](https://github.com/saadfikri/rattle-mac)
