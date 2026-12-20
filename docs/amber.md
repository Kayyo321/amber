# Amber v1 specification

Amber is a design for a Linux versioning filesystem built with [Rattle](https://github.com/anthropics/rattle). This document specifies v1. [Building and running](building.md) describes the proof boundary and test commands.

## 1. Overview, goals, and non-goals

Amber mounts a separate view of an existing backing directory. The backing filesystem owns the live bytes; Amber stores selected historical file contents in separate local state. History is visible through a read-only virtual `.amber/` tree. Amber records through-mount changes only. It is not a backup, a filesystem snapshot, or a tool for reconstructing the tree at an arbitrary time.

### Supported v1 scope

- One local x86-64 Linux daemon per backing tree and state directory, owned by one user; no `allow_other` or cross-user history access. Backing storage and state must use local filesystems with the required rename, locking, and sync semantics.
- Regular single-link files and directories; basic reads, writes, truncates, directory operations, and regular-file renames. Symlink traversal, hard links, special files, writable shared mappings, writeback caching, directory renames, rename exchange and cross-mount operations are not supported in v1. Return an explicit error for unsupported operations rather than claiming transparent POSIX passthrough.
- No versioning of pre-mount changes, direct writes through the backing path, or metadata-only changes; unrecorded file contents are captured only when needed by a supported through-mount operation. External mutation while mounted is unsupported. An advisory lock coordinates Amber instances, not ordinary writers. Refuse configurations that Amber can detect violate these assumptions.
- No distributed sync, encryption at rest, whole-tree restore, multi-user isolation policy, or macOS/Windows support in v1.

### Backing-directory safety invariant

Unmount must never require replaying or exporting the CAS to recover the live tree. All successful live writes go to the ordinary backing filesystem. State and mountpoint must be distinct from and outside the backing tree, with no overlaps among the three. Refuse a real root `.amber` rather than hiding it. Check the resolved parent of each missing state component before creating it, then sync that parent. State is private to the mounting user and must not be reachable through the mount. A lost or corrupt state directory can lose history, but must not make live files unreadable in the backing filesystem.

## 2. Language and verification boundary (Rattle)

Amber is written in Anthropic's Rattle:

- Source files: `.rt`
- Build: Bazel (`rattle_library`, `rattle_binary`), following the external-module layout in Rattle [`tests/outside`](https://github.com/anthropics/rattle/tree/main/rattle/tests/outside)
- Contracts: AnTT `requires` / `ensures` on core functions; specs in `specs/`; proofs in `proofs/`
- Standard library: minimal crates `core`, `os`, `alloc`, `std`, `heap` (and `access` / `global` as required by the allocator)
- Primary `--proved` target: x86-64 Linux
- No Cargo, no crates.io

Use the compiler and proof kernel from `RATTLE_COMMIT` on x86-64 Linux. The daemon and glob tables use Rattle’s Rust dialect with checked indexing. The syscall wrappers and planner contracts use plain Rattle. Local unproved builds are not proof evidence. CI must run the proved target and list the named contracts that passed.

### Proof scope and assumptions

| Component | Required evidence |
|---|---|
| Pure planners and wire decoder | Prove the stated properties of path classification, virtual routing, ignore matching, event classification, bounded decoding and GC reachability. Include malformed input and total success/error cases. |
| Physical filesystem boundary | Test the descriptor-relative syscall layer, confinement, lifetime and error propagation. Lexical path validation is not an OS confinement proof. |
| Native and persistent components | Audit each SQLite/zstd/mount-shim FFI contract and document which properties depend on the kernel, mount helper, compiler and filesystem. Prove the pure planner separately from effects unless the integration theorem is actually established. |

BLAKE3 is used as an established content identifier; a proof of the implementation would not prove collision resistance. Keep conformance to published test vectors separate from any claims about the filesystem.

The Rattle toolchain is a research preview. Confirm the pinned toolchain’s proved target and FFI boundary in CI; a proved build is not blanket evidence of crash durability, filesystem isolation, or correctness of native libraries. macOS development builds are not verified v1 deployments.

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
        ├── capture engine       sync / close / rename / unlink / truncate
        ├── CAS                  BLAKE3 objects, zstd
        └── SQLite WAL           revisions, blob refs, indexes
```

### Mount and wire protocol

Negotiate FUSE INIT major/minor and flags, require the v1 baseline of protocol 7.31, and use only the explicitly implemented subset of the negotiated version. Bound all frame and reply lengths. Define opcode error and no-reply behavior individually (including FORGET/BATCH_FORGET); implement reference accounting and stable directory cookies before declaring the mount usable. Keep FUSE node IDs separate from backing inode numbers. Treat `fusermount3` as an external helper executable, not an FFI data path. Pin and test helper FD handoff without granting the Amber daemon extra privilege. The daemon mounts with mount(2) through the audited `crates/mountshim` when it has `CAP_SYS_ADMIN`. Otherwise the shim runs `fusermount3` from a pinned path (never a `PATH` search) with a minimal environment and receives the mounted `/dev/fuse` descriptor over a socket pair. Both use `nosuid`, `nodev`, `noexec` and `default_permissions`, and list the state directory as the mount's source with type `fuse.amber`. The helper can't carry a state path with a comma or backslash, which is refused.

### Filesystem routing and namespace

Hold an open root directory descriptor and use a confined, descriptor-relative resolver for every backing operation. On Linux require `openat2` with beneath, no-symlink and no-mount-crossing restrictions for resolution, plus pinned parent descriptors for mutations; reject mount setups where the resolver is unavailable. Do not substitute canonical strings and ordinary `openat` for containment. The deployment assumption is exclusive mutation through Amber, including no external namespace relocation while mounted.

Intercept the root component `.amber` at lookup, directory enumeration, and every operation entry point, including both operands of rename/link and requests targeting an existing virtual handle or node ID. Mutations within or across the reserved namespace return `EROFS`, including mutation of a missing child. A failed virtual lookup never falls through to backing storage. Use kernel permission checking and preserve backing permission checks for the live view. Only capture files the daemon may read as well as mutate; if preimage access is denied, reject the tracked mutation before changing the backing tree. History may retain bytes after live permissions tighten; this is a private single-user archive, not a multi-user authorization boundary.

### Capture, ordering, and acknowledgment

- Serialize mutations and capture in v1. Allow at most one writable handle per eligible file and reject conflicting rename/unlink/truncate requests while it is open (except its own supported writes). Keep a stable descriptor for capture; never reopen a mutable name in a background job. Hash the bytes of the exact version being recorded. Nonmutating readers may continue subject to ordinary backing-file semantics.
- A dirty handle represents a batch, not one revision per write syscall. Successful `write` means the backing write succeeded, not that history or data reached stable storage. On `fsync`, sync backing bytes and publish that tracked batch before reporting success; repeated sync without new writes is idempotent. Capture at the first eligible `flush` and at `release` as a last resort; `release` errors cannot be relied on to reach the caller. Multiple flushes are possible, so use dirty generations. Honor sync-open flags or reject them explicitly until implemented. A nonreportable capture error must surface in `status` as degraded history, not disappear.
- Capture the actual preimage before a destructive operation: first tracked write or truncate to an existing file, unlink, and rename over an existing tracked destination. For replacement, record the destination preimage and resulting destination bytes as distinct transitions when they differ. An existing file may have no prior revision. An unchanged save may omit its duplicate content revision, but never omit an actual pathname change or deletion.
- For tracked destructive operations, durably record an operation intent (including required preimage refs) before backing mutation. A pre-mutation history failure blocks the operation. After success, publish only observed, stable postimages in an ordered metadata transaction; sync affected backing files/directories at the appropriate durable boundary. If a later step fails, do not claim the mutation was rolled back. Preserve the unresolved intent, report the failure where possible, and suspend further tracked mutations until recovery can settle it or explicitly record a gap.
- The backing tree, CAS, and SQLite are separate persistence domains. A tracked truncate syncs the file, creation and unlink sync the parent, and rename syncs the moved file and both affected parents before publishing history. A failed post-mutation sync or commit must remain visible as an intent or gap. After a crash, reconcile incomplete intents before mounting read-write; a proven completed outcome may be published idempotently, otherwise record a visible gap without inferring a historical event from current bytes alone. Never advance the history boundary on an unresolved operation. Document process-crash and sudden-power-loss guarantees separately against the supported storage assumptions.
- After process death, an open intent can survive even when the operation never reached the backing tree. After sudden power loss, unsynced live writes may also be lost. Durable acknowledgments depend on the storage stack honoring file and directory syncs and SQLite FULL commits.
- A batch with changes not yet captured is an open intent from its first change (or its creation) until its bytes are recorded. If the daemon stops in between, the next mount records a gap for that file instead of leaving history silently short.
- Capture reads at most 64 MiB of one file. A larger file's change goes through, and history records a gap that names it instead of its bytes; `amber status` lists recent gaps. Files that hit the limit stop being captured until they are reopened.

## 4. Content-addressed storage (CAS)

### Hash

Objects are named by **BLAKE3**, implemented in pure Rattle. The digest is 32 bytes, rendered as 64 lowercase hex characters.

### Layout

```
<amber-state>/
  lock
  control
  amber.db
  amber.db-wal
  amber.db-shm
  objects/
    aa/
      bb/
        <64-hex-blake3>.zst
```

`aa` and `bb` are the first two bytes of the digest. The daemon holds exclusive advisory locks on both the backing root directory and the state file `lock` for its lifetime. This also excludes a second daemon using a different state for the same backing directory. `control` is the mounted daemon's Unix socket, mode `0600`, which `amber gc`, `amber status` and `amber unmount` use while it runs; the daemon removes it when it exits, and the next daemon replaces a stale one under the lock. The mount's source in the mount table is the state directory, which is how `amber unmount --mountpoint` finds `control`. Default `<amber-state>` is `$XDG_STATE_HOME/amber/<id>` (or `$HOME/.local/state/amber/<id>`), where `<id>` is the first 32 hex characters of the BLAKE3 digest of the canonical backing path, with stored backing identity checked on every mount. That identity is the backing directory's filesystem ID from `statfs` and its inode number, kept in `meta` with the path it was mounted from. Another directory is refused, naming the tree that the state belongs to; the same directory at a new path is accepted and its path updated. The mount also refuses a backing tree or state on a network filesystem (NFS, SMB/CIFS, Ceph, AFS, Coda, 9p, NCP, OCFS2, GFS2, Lustre) or on FUSE, and makes a state directory that others can read private (`0700`), or refuses it if another user owns it. `--state DIR` overrides it. State never lives inside the backing tree.

### Object format and publication

Use one canonical encoding in v1: zstd level 3, including for already compressed inputs. Compression heuristics may be revisited only with a versioned, self-describing format; identical bytes must not acquire different encodings based on their filename. The `.zst` suffix therefore means zstd. Hash and size describe uncompressed content. Verify length and digest before exposing recovered content; bound decoding and never treat a missing or invalid object as an empty file.

Create a unique temp file in the final shard, write and sync it, publish without replacing an existing object, then sync the shard and any newly created ancestor directory entries. Before reusing an existing object, validate that it matches the referenced content. Publish the durable object before committing a new metadata reference. Initialization must durably establish the state directories. Under the state lock, recovery and GC queue canonical final objects absent from the index for durable deletion. The grace interval applies to abandoned temporary files only and defaults to 3,600 seconds. Refuse to initialize a new index over a nonempty object store. A queue entry that conflicts with an indexed object is an integrity error.

V1 uses whole-file objects. Set and document finite limits for capture size, staging space and decoder resources, including deterministic behavior when a limit is hit. Future chunk manifests require a new format and a reachability contract of their own; no compatibility is implied.

## 5. Metadata index (SQLite WAL)

Check that WAL is active; set `foreign_keys=ON` and `synchronous=FULL` on every write connection. WAL `NORMAL` does not satisfy the power-loss durability claim. Respect SQLite's database and WAL lifecycle; never copy only the live database file as a backup. Inspect an existing index read-only before setting WAL mode or writing schema. Only mount may initialize empty state. Status reads the index through a read-only connection. Refuse unsupported versions. See [SQLite's synchronous modes](https://sqlite.org/pragma.html#pragma_synchronous).

### Record model

This is the required data model, not a provisional SQL migration:

| Record | Required fields and constraints |
|---|---|
| Object | Unique 32-byte digest; nonnegative logical and stored sizes; encoding version. All content references are foreign keys with restrictive deletion. |
| Revision | Never-reused positive ID, operation, raw relative path bytes, observed UTC time, optional raw rename-source path, nullable content reference by operation, optional process observation. Append IDs in commit order. |
| Live path state | Present or absent as last observed, with latest eligible content revision when applicable. Do not infer liveness from older retained rows or digest equality. |
| Capture intent or gap | Never-reused operation ID, affected paths and stage, preimage references where present, and an explicit outcome or reason if recovery cannot establish it. |
| Deletion queue | Object digest awaiting physical deletion, represented durably even across a restart. |

Store names as BLOB, not as UTF-8 text: Linux names are byte strings except for NUL and component separators. Use UTC wall time for browsing only. Use IDs to break equal timestamps and to order recorded operations despite clock rollback. A deletion row directly references the pre-unlink bytes when a preimage exists; retained deletion rows are GC roots for those bytes. Index raw path and operation/process keys with time and ID to support stable range queries.

### Virtual inodes

Allocate FUSE IDs from disjoint ranges. Project backing identities into the low range using daemon-managed IDs, not raw `st_ino`; include device identity and lifetime. Reserve the FUSE root ID. Virtual nodes use the high-bit range with collision-free allocation keyed by logical node identity, not a truncated path hash. Stable IDs and reference accounting must hold across lookup, open and forget. An already open historical handle pins its object independently of retention. Frozen virtual directory listings pin their node IDs through release. A virtual ID other than the history root can be retired after its last lookup and pin are gone. Never recycle it during the mount.

## 6. Virtual read-only history layouts

All four views are derived from committed revisions. A directory open freezes its listing (with bounded storage or a stable cursor) for deterministic readdir cookies; a later open sees retention changes. The timestamp component is always UTC with nanoseconds followed by `.<revision-id>`, as `2026-12-20T14-30-05.123456789Z.42`. Never assign suffixes conditionally as history grows. These are per-file revision views, not reconstructable tree snapshots.

| View | Example / rule |
|---|---|
| `by-time/` | `by-time/2026/12/20/<time.id>/src/main.rt`. The event directory contains the recorded path for one content revision, not the whole tree. Deletions go under `deleted/`. |
| `by-file/` | `by-file/children/src/children/main.rt/revisions/<time.id>`. Within each logical path node, literal `children` holds original path components and `revisions` holds history. This keeps former files, later directories, and timestamp-like names distinct without expanding raw names. |
| `deleted/` | Same path structure as `by-file/`, with retained deletion entries exposing pre-unlink bytes, including when the name has since been recreated. An event with unavailable bytes is diagnostic metadata, not an empty historical file. |
| `by-proc/` | `by-proc/<encoded-comm>/2026/12/20/<time.id>/src/main.rt`. Encode raw process-name bytes without collisions using a tagged representation, reserving a disjoint key for unknown attribution: `n-<name>` when the name is only ASCII letters, digits, `.`, `_` and `-`, otherwise `x-<hex>`, and `unknown`. Exclude deletion entries here. |

History follows the recorded pathname. A rename records a source departure and destination arrival with a common operation identity; do not rewrite preexisting history or promise identity-following across renames. Do not replay historical setuid or executable permissions through the virtual tree; mount without device, setuid or execution privileges.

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

Classify both operands against the same mount-time ignore rules. Operations on ephemeral names follow the same visibility rules as ignored names.

| Source → destination | History |
|---|---|
| Tracked → tracked | Record source departure and destination arrival together; if overwriting, retain the actual destination preimage. Deduplicate content objects, not name changes. |
| Ignored → tracked | Treat as an atomic save: capture the tracked destination's preimage if it exists and the new destination bytes; no history under the ignored source name. |
| Tracked → ignored | Record departure and retain the tracked source's final bytes. Do not create history under the ignored destination. |
| Ignored → ignored | Pass through without version history. |

An ignored or ephemeral name is a capture policy, not permission to suppress an event at a tracked destination. Classify using the actual syscall result; a failed rename changes no committed history.

### Process attribution

Record a best-effort observation from the initiating FUSE request, not the later flush/release, a background worker, or an authenticated author. For multiple writers to one batch record unknown unless attribution is unambiguous. Bound reads and parse procfs names as bytes. Check process start time around the command read, avoid stale cached command names, and use unknown if the process exited, changed identity during observation, or is not visible. Even a consistent procfs pair cannot authenticate the original request after PID reuse; do not use these fields for authorization or audit claims.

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

Read rules once per mount; edits apply at the next mount. Specify precedence, anchoring, escaped characters and directory matching in tests; built-in defaults run first and user rules run in file order (last match wins). Evaluate descendants consistently with ignored parents. Force the root `.amberignore` to remain tracked. Treat rules as byte patterns over mount-relative components. Parse failures block mount with a diagnostic. Ignores are not secure deletion and do not erase previously retained versions.

### Retention

Use one sampled UTC evaluation time per run and fixed UTC bucket boundaries. Keep all revisions younger than 24 hours, the newest in each hourly bucket from 24 hours to 7 days, daily bucket from 7 to 30 days, and weekly bucket thereafter. Break ties with revision ID. Treat future timestamps as newest until the clock catches up. Always keep latest content for tracked live paths, references needed by pending recovery, and open-object pins. Retained deletion events keep their content refs. A byte cap is best effort; count unique object bytes, account for pending/unreclaimable files separately, and report when protected data makes the target impossible.

### Garbage collection

Route online GC through the daemon and serialize final mark/revalidation, metadata updates and physical unlink with publication and history opens. Offline GC must obtain the same exclusive state lock. Never use age as the mechanism to protect an active writer or reader.

1. Plan using all retained revision refs, deletion preimages, unresolved intent refs, and open-handle pins. Determine retention and byte-cap candidates without deleting them yet.
2. In an exclusive state section, revalidate against current roots, remove dropped history and commit a durable deletion queue for eligible zero-reference objects. Pending-delete objects cannot be opened or republished until deletion is resolved under that same coordinator.
3. Unlink eligible objects and sync their containing directories before clearing queue entries. Retry restart recovery idempotently. Apply the grace period to stale work only; do not wait in a transaction. Never delete an active temp file. Reconcile unreferenced final files that were published before a failed metadata commit.
4. Assert that every retained reference resolves to a valid object, after recovery as well as normal completion. Missing referenced objects are integrity errors, never ordinary cache misses.

## 9. CLI surface and v1 milestones

### CLI

```
amber mount   --backing DIR --mountpoint DIR [--state DIR] [--foreground]
amber unmount --mountpoint DIR [--state DIR]
amber status  --state DIR
amber gc      --state DIR [--max-bytes N] [--grace SECS]
```

| Command | Behavior |
|---|---|
| `amber mount` | Open `/dev/fuse`, attach the mount, enter the request loop. `--foreground` keeps the daemon in the foreground. |
| `amber unmount` | Drain tracked handles and pending capture before clean detach; report a busy or degraded state explicitly. Backing files remain in place. The daemon records every batch with unrecorded changes, then reports what is open. With anything open, the mount stays and the open files are listed (exit 1). After a capture failure, it detaches and exits 3. Require a matching `fuse.amber` mount in the mount table. An explicit `--state` must match its source. If no daemon answers, detach that Amber mount without draining and report it. |
| `amber status` | Print mount state, revision and object counts, stored bytes, pending recovery and known history gaps. While mounted, also print the daemon's open files and whether capture is suspended. Pending recovery or a known gap gives exit status 3. |
| `amber gc` | Request coordinated retention and collection. `--max-bytes` sets a best-effort target. Report reachable, reclaimed, and pending bytes separately. Use `unknown` if pending files cannot be measured. A partial deletion failure reports zero confirmed reclaimed bytes and exits nonzero. While mounted, the daemon runs it between requests, with open history handles pinning their objects; otherwise it runs in the command under the state lock. |

### Milestones

**M1 — Passthrough mount.**  
`/dev/fuse` session, protocol 7.31 handshake, passthrough of lookup/read/write/rename/unlink/setattr against the backing directory. `.amber` prefix reserved: writes return `EROFS`. Unmount leaves the backing tree intact.

**M2 — Version capture.**  
BLAKE3, CAS layout, crash-safe object writes, SQLite WAL schema, snapshot triggers (`fsync`/`flush`/`release`, `rename`, `unlink`, and truncate). zstd via the audited shim.

**M3 — History and attribution.**  
Virtual trees `by-time/`, `by-file/`, `deleted/`, `by-proc/`. Virtual inode tags. Atomic-save coalescing. Best-effort process attribution. `.amberignore` and built-in defaults.

**M4 — Retention, GC, proved core.**  
Tiered retention, mark-and-sweep planner, grace window, `amber status` / `amber gc`. `--proved` build of the verified core on x86-64 Linux.

### Release gates

- FUSE integration: reserved namespace, both operands, real `.amber` collision, unsupported entry types, closed/reused handles, and small-buffer directory enumeration.
- Capture: untouched preexisting files, truncate, overwrite, same-content rename, close after sync, sync failure, and a second writer or destructive operation against an open writer.
- Persistence: interrupt every transition between intent, backing mutation, object publication, SQLite commit, and deletion queue replay. Assert live backing bytes remain accessible and history exposes incomplete coverage instead of inventing entries.
- Retention and browsing: pinned objects, deletion preimages, concurrent collection and reuse, retention clock rollback, equal timestamps, non-UTF-8 names, and a file replaced by a directory. Exercise real kernel/FUSE mounts and filesystem sync behavior; pure planner proofs and SQLite tests do not substitute for these.

## 10. Cross-platform strategy

Core logic sits behind an internal `VfsBackend` trait: mount, request loop, backing syscalls, and unmount. v1 implements `VfsBackend` with Linux `/dev/fuse`. Keep pure planners portable where possible; each backend must qualify its own operation, namespace and durability semantics.

In v1 the seam is two traits in `crates/daemon/src/backend.rt`. `VfsBackend` is the kernel session: attach, receive a request, send a reply, detach. `Backing` is every call that the request handlers and capture make on the backing tree, with paths always relative to a directory descriptor that they must not leave. The handlers are generic over `Backing` and the request loop over `VfsBackend`. Requests and replies stay FUSE wire frames (protocol 7.31) with Linux error numbers, so a backend for a platform that speaks another protocol translates to them. FUSE-T, which serves FUSE frames over a local NFS server on macOS, is one way to get there. The state directory isn't behind the seam.

v2 macOS options:

| Option | Strengths | Limits |
|---|---|---|
| **Localhost NFSv3/v4 server** | No kexts; portable userspace; works in containers and VMs | Weaker Finder/Spotlight integration; NFS semantics differ from local VFS (locks, xattrs, mmap coherency) |
| **macOS FSKit** | Native Finder/Spotlight; system mount UI | Swift/Obj-C host extension; macOS 15.4+; no `--proved` ARM64 Rattle backend yet |

`rattle-mac` can compile Rattle on Apple Silicon for development. Those builds are unproved. A verified macOS Amber waits on a proved ARM64 backend.

## 11. References

- Amber: [https://github.com/Kayyo321/amber](https://github.com/Kayyo321/amber)
- Rattle: [https://github.com/anthropics/rattle](https://github.com/anthropics/rattle)
- Linux FUSE I/O: [kernel documentation](https://docs.kernel.org/filesystems/fuse/fuse-io.html)
- rattle-mac: [https://github.com/saadfikri/rattle-mac](https://github.com/saadfikri/rattle-mac)
