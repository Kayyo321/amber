# Amber v1 specification

Amber is a design for a Linux versioning filesystem built with [Rattle](https://github.com/anthropics/rattle). This document specifies v1. [Building and running](building.md) describes the proof boundary and test commands.

## 1. Overview, goals, and non-goals

Amber mounts a separate view of an existing backing directory. The backing filesystem owns the live bytes; Amber stores selected historical file contents in separate local state. History is visible through a read-only virtual `.amber/` tree. Amber records through-mount changes only. It is not a backup, a filesystem snapshot, or a tool for reconstructing the tree at an arbitrary time.

### Supported v1 scope

- One local x86-64 Linux daemon per backing tree and state directory, owned by one user; no `allow_other` or cross-user history access. Backing storage and state must use local filesystems with the required rename, locking, and sync semantics.
- Regular single-link files and directories; basic reads, writes, truncates, directory operations, and regular-file renames. Symlink traversal, hard links, special files, writable shared mappings, writeback caching, directory renames, rename exchange and cross-mount operations are not supported in v1. Return an explicit error for unsupported operations rather than claiming transparent POSIX passthrough. A file that is open for writing through the mount has one writer: a second writable open, an unlink or a rename of it fails with `EBUSY` until it is closed, also under ignored paths such as `.git/`. The mount is `noexec`.
- No versioning of metadata-only changes. A change made past the mount, in the backing directory or while nothing is mounted, isn't captured as it happens: a reconcile walk finds it afterwards and records the file's new content as an external change, without its writer or the states in between (section 10). An advisory lock coordinates Amber instances, not ordinary writers. Refuse configurations that Amber can detect violate these assumptions.
- No distributed sync, encryption at rest, multi-user isolation policy, or macOS/Windows support in v1. Restoring is guarded and per file (section 12); it is not a snapshot rollback.
- The graphical client in `gui/` is outside the trusted computing base: it renders what `amber client` gives it ([client protocol 1](client-protocol.md)) and decides nothing. [GUI feasibility](gui.md) holds the evaluation and the decision. Every operation is also a command.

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

### Review and restore planner

`crates/plan` (`amber_plan`) is plain Rattle with proofs. It decides what Amber may say about attribution, coverage and protection, and what a restoration may do. The daemon and the commands compute the inputs and call it; no other code makes these decisions.

| Property | Contracts |
|---|---|
| Grouping can't upgrade uncertain attribution | `evidence::join` (`confirmed`, `left`, `right`), `evidence::group` (`confirmed`) |
| Closeness in time, a process name or an application label never gives more than "observed" | `evidence::classify` (`confirmed`) |
| A participant is confirmed only by a registration or a dedicated workspace; a profile, a process name or a user's window never confirms it | `evidence::attribute` (`confirmed`, `labels`) |
| Only a confirmed, fully covered, unchanged file is restored without review | `restore::decide` (`exact`, `later_changes`), `restore::may_apply` (`reviewed`, `untouched`) |
| A conflict is applied only with the earlier state or the user's edited text; a merge only as merged, earlier or edited | `restore::may_apply` (`conflict`, `merged`) |
| Edited text is taken only for a merged or conflicting file, never in place of an exact or reviewed restore | `restore::may_apply` (`edited`) |
| A workspace's own mount is called protected only while its protection is | `coverage::mount_sight` (`local`) |
| A retrospective session gets the coverage that its revisions have | `session::window` (`complete`, `inactive`), `evidence::inherit` |
| A missing or inferred integration event is never a registration | `integration::boundary` (`registered`, `missing`, `inferred`) |
| A disconnected integration is served nothing, and no integration applies a restoration | `integration::serves` (`connected`, `declared`, `never_applies`) |
| A session belongs to one workspace | `session::in_scope` |
| A restoration changes only tracked, relative paths of its own workspace | `restore::may_target`, `restore::decide` (`workspace`, `history`) |
| Only the user approves, at Amber's own interface, after a preview, and with a durable checkpoint | `restore::approval` (`user`, `not_itself`), `restore::may_apply` (`approved`, `checkpoint`) |
| The daemon swaps a file only for the plan's staged file, onto the content that the plan expected | `restore::may_swap` |
| "Protected" needs the registered mount, an answering daemon, capture on, nothing pending and nothing changed outside | `coverage::protection` (`protected`, `inactive`) |
| Remote and unknown places are never observed | `coverage::sight` (`local`, `remote`, `unknown`) |
| The current file is compared with a transition's two sides by content | `restore::relate` (`before`, `after`) |

The proofs cover these functions, not their callers. The callers assume, and the mount tests check:

- `judge` passes `same_workspace = true`, because a plan is built from one index and applied beneath one root descriptor. `restore-begin` checks every step with `may_target`.
- The restore commands pass `Party::User` as both proposer and confirmer. The daemon refuses `restore-begin` from a process that a registered session is tied to. A process of the same user outside every registered session is indistinguishable from the user: the control socket is not an isolation boundary.
- "Confirmed" means that a connected integration with a valid token registered its own process or one of its ancestors, as the kernel named the peer and procfs gave its ancestors and their start times. A session of any other process is kept and tied, and is only observed. Amber doesn't check what the integration is, and any process of the user can register one.
- `amber coverage` passes "registered, or mounted by hand and answering" as `sight`'s `registered`.
- Content equality is BLAKE3 equality.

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

### Control socket and client protocol

The daemon listens on a Unix socket in its state directory. Only the mounting user's processes may ask; the kernel names the peer. A request has two seconds to arrive and its reply five seconds to be taken, so a stalled client can't hold up the filesystem.

Protocol 1 carries `status`, `drain` and `gc`. Protocol 2 is the client protocol that every other command, the MCP server and any later interface use: `amber2 N VERB` and escaped words on one line, then N escaped lines; the reply is lines and an exit code. A line is at most 64 KiB. Each command resolves its workspace, sends requests, and renders the replies and what it reads from the index; a client never writes the index or the backing tree itself, except that a restoration's files are written through the mount (section 12).

With no daemon, a command that only needs the index or the tree runs in the command under the state lock, and first ends the registered sessions and disconnects the integrations that a killed daemon left open. `adapter-register`, `adapter-disconnect`, `session-register`, `restore-begin` and `restore-end` need the daemon, and exit 6 without one.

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

### Format 2

On startup Amber waits up to one second for readers to release the index while enabling WAL. Normal filesystem operations retain fail-fast locking.

Format 2 adds the records below. A writable open upgrades format 1 in one transaction and says so; format 1 readers refuse format 2.

| Record | What it holds |
|---|---|
| Revision, extended | What the path held before (`prior`: absent, an object, or unknown), the writer's process start time, the registered session that covered the writer, the restoration that made it, whether it was found outside the mount, and the Git branch (below). A recorded `prior` is a GC reference. |
| Live path, extended | Size and modification time when last recorded, so the reconcile walk can skip unchanged files. |
| Mount | Start, end, and whether it ended cleanly. A window is covered only by mounts. |
| Adapter | An integration's label, token, declared capabilities, peer and whether it is connected. |
| Session | A registered session (integration, process, start time) or a window that the user named. Name, optional task text, note, outcome, pin. |
| Checkpoint | Kind, name, time, the newest revision then, whether it is scoped to some paths, whether it is complete, the Git branch (below). One row per file: present with an object, absent, or not held with the reason. Its objects are GC references. |
| Restoration | Kind, source, state (prepared, applied, interrupted, failed), its pre-restore checkpoint, and one step per file: the expected current state, the target state, and whether it was applied. |
| Restore stage | A writable open adds `restore_stages` to format 2 if absent. Each exclusive stage creation records the restoration and step, random relative name, device and inode. A missing record never authorizes removal. |
| Result | A test or benchmark outcome, with its session, integration and checkpoint if any. |
| Proposal | A restoration that an integration or a tool proposed, and whether the user dismissed or applied it. |
| Participant | A never-reused number and the key it is kept under: a session, a process instance (name, PID and start time), changes with no observed writer, or changes found outside the mount. The daemon numbers a participant when it records its first change or its session; everything else about it is derived (section 11). |

**Branch.** A revision and a checkpoint hold, as bytes, what the backing directory's Git `HEAD` named when Amber recorded them: a branch's name under `refs/heads/`, another ref's whole name, or `detached:` and the first 12 hex digits of the commit. It is null when there is no Git directory, `HEAD` can't be read, or the row predates it (format 1 and its upgrade): not recorded, never guessed. It is a label, not an object reference: collection ignores it, and `amber forget` drops it with the revisions it removes. The daemon reads `HEAD` through the backing directory's descriptor, or the Git directory that a worktree's `.git` file names, and keeps what it read under the identity (device, inode, size, times) of `.git` and `HEAD`; Git replaces `HEAD` by a rename, so a switch made through the mount or straight in the backing directory is seen at the next recorded change. A read that fails records nothing and never fails or delays the write. Amber reads only `HEAD` and a `.git` file, never the index, objects or refs, and never writes in `.git`.

`meta` also holds the backing tree's identity, whether every tracked file has been recorded (`baselined`), the newest revision when the current mount finished its first walk (`mount_base`), and whether integrations' text is stored (`task_text`).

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

Matching is on the final path component. Creates, writes, and unlinks of these names pass through to the backing directory and produce no `revisions` row. Editors' other working files are left out by the built-in ignore rules of section 8, which a user rule can negate: Vim's other swap names and probes (`.*.sw?`, `.sw?`, `*.swpx`), Kate's swap (`*.kate-swp`) and backup copies (`*~`). nano's emergency `*.save` holds unsaved work and stays tracked.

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

- `.git` as a file or directory at any depth. User rules cannot override this exclusion, which also applies to historical experiment copies, overlays and restorations.
- `node_modules/`
- `target/`
- `bazel-*`
- `*.swp`, `.*.sw?`, `.sw?`, `*.swpx`
- `*.kate-swp`
- `*~`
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

## 9. Workspaces and persistent mounting

A workspace is a backing directory with a name, a mountpoint and a state directory. The registry is the file `workspaces` in `$XDG_STATE_HOME/amber` (default `~/.local/state/amber`), changed only under a lock and replaced by a rename; a registry that doesn't parse is reported and never written over. The default mountpoint is `~/Amber/NAME`, and the default state directory is beside the registry. Applications open the mountpoint. The backing directory stays an ordinary tree.

`amber workspace add DIR` refuses a backing directory that is already registered, overlaps another workspace's backing directory, mountpoint or state, holds a real `.amber`, or is on a filesystem that fails the mount's checks. It reports the Git branch or detached commit by reading `.git` (also for a linked worktree), and with `--git-exclude` adds `/.amber/` to the repository's `info/exclude`; it never writes there unasked. A registered workspace's first mount records every tracked file and makes a baseline checkpoint.

`amber workspace open NAME` mounts it and serves it in the foreground; a second open of a mounted workspace is refused. `amber service install` writes a systemd user unit per chosen workspace (`amber-NAME.service`, `Restart=on-failure`, stopped with `amber workspace close`; a workspace closed by hand stays closed) and its enabling link under the user's configuration directory. Nothing runs as root. Amber can't start a process, so it prints the `systemctl --user` command that makes systemd read the units rather than running it.

`amber status` and `amber workspace status` say **protected** only when `coverage::protection` does: the workspace is mounted at its registered mountpoint with its own state, its daemon answers, capture isn't suspended, nothing awaits recovery, and no tracked file is known to have changed outside the mount since it was mounted. Otherwise they say **inactive** or **degraded** with the reasons, and exit 3. A missing backing directory, a mount of another directory, and a daemon that doesn't answer are each reported; nothing falls back to recording a different directory.

## 10. Changes outside the mount

A reconcile walk compares the backing tree with the index. It runs when a mount begins, on `amber check`, and before every checkpoint. A normal check may skip matching size and modification time. Baselines, checkpoints and `check --full` always read the content. A directory or stat failure aborts the walk. The virtual views keep every batch already committed, including when a later batch fails.

- A tracked file whose content differs from the index, or that is gone, is recorded as an external change: the new content, the content that the index held before, no writer. The states in between and the time of the change aren't known.
- Once every tracked file has been recorded (a registered workspace's first mount, or any checkpoint), a tracked file that the index has never seen is also an external change, with an unknown earlier state. Before that, such files are counted as unrecorded and left alone.
- A file that is open for writing through the mount is skipped; its release records it.

External changes are never attributed to a session or a process. A session or group whose window holds one has partial coverage, and a file that changed outside the mount is never restored without review. External changes found while a mount is up make the status degraded for that mount; what the mount's first walk finds happened before it and doesn't.

## 11. Activity, sessions and attribution

Amber records history without any application's cooperation. Everything else in this section is presentation and labels; none of it decides what may be restored (section 12 does).

**Automatic groups.** `amber status` and `amber activity` group a workspace's revisions for review: changes by one observed process name, or with no observed writer, that are at most 5 minutes apart, for at most 2 hours; changes within 30 seconds are one burst. The thresholds are presentation only. A group is named `g` and its first revision's ID. A file's first record, with no earlier state, is listed as first recorded and belongs to no group.

**Branches.** An entry's summary says which branches its changes were recorded on (`on branch main`, `on detached HEAD 0123456789ab`), and `amber history` adds a branch column when a revision has one. It is the branch that `HEAD` named when Amber recorded the change, not when the change was written: `git checkout` and `git switch` write the working files before they move `HEAD`, so a checkout's own writes through the mount are recorded on the branch it left. A change found outside the mount carries the branch when Amber found it, and says so (`found while HEAD named …`, `… when found`). `--branch NAME` on `amber status` and `amber activity` lists only entries with a change or a checkpoint recorded on that branch; an entry is listed whole, with its own attribution, coverage and counts, and names every branch it spans.

**Confidence.** Each group and session shows one of: *confirmed*, *observed, not confirmed*, *mixed: more than one writer*, *no writer observed*. `evidence::classify` allows *confirmed* only for a connected integration's verified registration, or for a workspace dedicated to one attempt (an experiment). A process name, an application label and closeness in time give *observed* at most. Combining changes never raises confidence. Amber has no table of trusted process names: the few it knows only title groups ("looks like a coding agent"), and the user's profiles label and group; neither is identity.

**Participants.** A participant is who changed files, as far as the evidence goes, and is not a process. Each session is one: registered, over a window the user named, or an experiment's. Outside sessions, each process instance that wrote (name, PID and start time, so a reused PID is another instance) is one, all changes with no observed writer are one, and all changes found outside the mount are one. One participant may have many processes, and one process may serve several participants, as when a session in its tree ends and another begins. `amber participant list` and `show` give each one's application, application instance (the registered or writing process), session, execution context (a registered session's process tree, or an experiment's workspace), the processes observed, its revisions, when it was first and last seen, its attribution method (`registered integration`, `observed process name`, `dedicated workspace`, `time window named by the user` or `none`) and its confidence, from `evidence::attribute` per change and `evidence::group` over them.

**Application profiles.** `amber profile add NAME --type TYPE` records the user's label for an application in the file `profiles` beside the workspace registry, in the registry's format and under its lock: its type (`agent`, `editor`, `ide`, `terminal`, `tool` or `other`), the process names it may have, the integration that registers its sessions, whether its changes are grouped automatically (with `--no-grouping`, each burst of saves is a group), and a title and colour for presentation. A profile names applications and groups; it is an argument of `evidence::attribute`, so a matching name gives at most *observed*, and it never makes a restoration exact.

**Sessions.** A registered session ties a process and what it starts, from registration until it ends, to an integration's task (section 14); the capture engine tags each revision whose writer is in that tree. `amber session create --from WHEN [--to WHEN] --name NAME` makes a session over a time window after the fact, optionally of one process name. It claims nothing about who made the changes, and its coverage is what `session::window` gives its revisions: partial if the window began before capture, holds a gap, a suspension or an unclean mount end, or touches a file that changed outside the mount. Sessions can be renamed, annotated, pinned (retention keeps a pinned session's revisions), ended and deleted; deleting one removes the record and leaves its revisions. A registered session that the index holds open while no daemon answers is shown as interrupted; the views read the index without changing it, and the next command that writes to it ends the session.

**Shared processes.** When an editor writes both the user's and an assistant's changes, both revisions are kept in order under the same observed writer. Amber doesn't separate them, says so in the confidence, and requires review before reversing them. A process instance that wrote a file both for a registered session and outside it is shared: its automatic group and its participant are *mixed*, and the session's participant says so.

## 12. Checkpoints and guarded restoration

A whole-workspace checkpoint holds the files read successfully by its own walk. It excludes stale live rows for ignored paths. A file with an open writer or a change of identity, size or timestamps during the read is recorded as unheld. The walk samples files individually. An incomplete checkpoint cannot imply deletions. Even for a complete checkpoint a deletion requires evidence of absence at the checkpoint or creation afterwards. `amber checkpoint create` makes one of the whole workspace; a restoration makes one scoped to the files it will change; an experiment and a baseline make their own kinds. A file that couldn't be read, is larger than the capture limit, or isn't a single-link regular file is listed as not held, and the checkpoint is then incomplete. A checkpoint's objects are GC references until it is deleted.

`amber undo REF` reverses a session, a group or an earlier restoration. Session and group undo reverse separate runs newest first so the intervening work of other writers survives a clean merge. `amber undo vN [vM]...` reverses exactly those revisions, each from its recorded earlier state to the content it recorded, and keeps later changes to the same files: revisions of a file that follow each other are reversed together, and runs apart are reversed one at a time, newest first, each merged onto the result; `--earlier PATH` takes what the file held before the oldest. A revision without a recorded earlier state is missing history, and each file is as confident as its revisions together (a registered session's, else observed or no writer). `amber restore cN` returns files to a checkpoint; `amber restore vN` returns one file to a revision. Each starts as a preview and changes nothing. Per file, the preview compares the live file, by content and without following a symlink, with the transition to reverse:

| Decision | When | To apply |
|---|---|---|
| Exact | The file still holds what the change left, attribution is confirmed, coverage is complete and nothing changed outside the mount | Applied unless `--keep PATH` |
| Review | The same, without one of those conditions; every file of a checkpoint restore | `--select PATH` or `--all` |
| Merged | The file changed since, and a three-way merge of the reversal applies cleanly | `--select PATH`; `--earlier PATH` takes the earlier state instead |
| Conflict | The file changed since and the merge overlaps, or the file isn't mergeable text | Only `--earlier PATH`, which discards the later changes to that file, or the user's edited text |
| Already restored | The file already holds the earlier state | Nothing |
| Missing history | The earlier state isn't recorded, or its object is gone | Nothing; never guessed |

`amber restore vN --hunks` prints a base token and numbers the changes between the file now and that revision; `amber restore vN --base TOKEN --hunk N...` plans only those, and the result is the file now with those changes taken from the revision. It needs review, has a token of its own, and is a restoration like any other, undone with `amber undo rN`. Taking every change is the whole restore. A part of a revision is never exact, because the file it leaves was never recorded.

A merged or conflicting file whose three versions are text can instead take text that the user edited from the merge, through a client (`apply` with `edited`, [client protocol](client-protocol.md)); `may_apply` accepts that choice (`TakeEdited`) for those two decisions only. The edited text is written like every other step: under the plan's token, which covers the versions it was made against, behind the same `restore-begin` that refuses a process of a registered session, after the pre-restore checkpoint, and through `may_swap`, so a file changed since the preview is stale or left as it is.

The preview ends with a plan token: a hash of the backing and state directory identities of the destination and any import source, the source reference and each file’s states, decision, mode and merged content. The client pins one mount descriptor for the duration of application. The daemon checks the destination identity before arming the restoration. `--apply TOKEN` recomputes the plan and refuses a token that no longer matches (exit 5), printing the new preview. Applying needs the workspace mounted (exit 6 otherwise). Undoing a restoration (`amber undo rN`) reverses exactly the steps it applied, and is how a restoration is redone or taken back.

Applying goes through the mount, so the restoration's writes are themselves recorded:

1. `restore-begin` re-reads every file's current content, checks each step with `may_target`, takes the scoped pre-restore checkpoint, journals the restoration and its steps, and arms a guard per path. One restoration runs at a time. A process tied to a registered session is refused.
2. The command exclusively creates a random staging file and writes the new content to it in the file's directory, syncs it, and renames it over the file. The daemon lets a rename or unlink of a guarded path through only if `may_swap` holds: the staged file is the plan's and holds the plan's target, and the live file still holds what the plan expected. Anything else gets `EBUSY`, and that file is left as it is.
3. `restore-end` reports the outcomes and disarms the guards. The live revision and applied step commit in one transaction. A failed commit after a backing change leaves a gap and the pre-restore checkpoint for recovery.

A restoration never touches the Git index, `HEAD` or branches: `.git/` is always excluded, including a linked worktree’s pointer file.

If the command dies, the next `restore-begin`, unmount or mount ends the restoration as interrupted, with its applied steps recorded, and removes its staged files. After a crash, Amber removes a stage only when its journaled name, device and inode still match. A crash before ownership was recorded can leave a temporary file for manual inspection. Older unfinished restorations without ownership records receive the same treatment. In both cases every file holds either its content from before the restoration or the plan's target, and the pre-restore checkpoint holds the former. A restoration is not atomic across files.

## 13. Experiments

`amber experiment new NAME` gives one attempt a workspace of its own: it checkpoints the parent, copies that checkpoint's files (with the parent's modes) into a new directory outside the parent's trees, registers it with the parent's name and the filesystem and inode identities of its backing and state directories, and takes its baseline checkpoint. It has its own mountpoint, state and history. Amber can't start a process, so opening the experiment in an application, or making it a Git worktree, is the user's step.

`--from cN` starts it from that checkpoint of the parent instead of taking a new one; a checkpoint scoped to a restoration is refused. `--dir DIR` may name a directory that already holds files, which is registered as it is. With `--overlay`, the starting checkpoint's files are written over such a directory, which has to be one of the other Git worktrees of the parent's repository; each file goes to a staged name and is renamed over the one there, nothing is deleted, and the files there that the checkpoint doesn't have are named. `--application LABEL` records the application the user means to open it in.

`review`, `diff` and `compare` describe what the experiment changed against its baseline; `compare` puts several experiments side by side with their recorded test and benchmark results, and reports none that weren't recorded. They take a checkpoint of the experiment to read it and delete it afterwards, so they aren't read-only on the experiment's state. `import` is a guarded restoration into the parent: a three-way merge per file with the baseline as base, the same decisions, token and guards as section 12, and `--theirs PATH` to take the experiment's version over a conflict. The parent's independent changes are never overwritten unasked. Amber refuses to remove a parent with registered experiments or import an experiment whose original parent cannot be verified, including a legacy registration without a parent identity. `discard` removes only the registration. It reports the retained history location and preserves the backing files and mountpoint. Re-registering the same directory with the same state can reuse its history. A legacy experiment can still be unregistered by name from the CLI.

## 14. Integrations and MCP

An integration is optional. `amber adapter register NAME` gives it a token and a list of declared capabilities; the name is a label. With the token it can open and end sessions (confirmed only for the process tree that the integration itself runs in), report test and benchmark results, ask for a checkpoint and propose a restoration (`amber notify ...`, or the same requests on the control socket). Each request is served only while the integration is connected and declared the capability (`integration::serves`); every integration is disconnected and its open sessions end without an outcome when the mount ends. No capability applies a restoration.

`amber mcp` is a Model Context Protocol server on standard input and output for one workspace. Its read tools return the status, activity, a session, a diff, a file's history and a restoration preview; its other tools open and end the server's own session (tied to the process that started the server), ask for a checkpoint, report a result and propose a restoration. There is no tool that applies, undoes, deletes or configures anything. A proposal is listed by `amber proposals`; only the user applies it, with `amber undo` or `amber restore`, after the preview.

`amber client` serves a user interface on standard input and output: [client protocol 1](client-protocol.md), one JSON request and one answer per line. Every answer comes from the code that the commands use; a restoration it applies goes through the same plan, token, approval and mount as `amber undo --apply`. It also filters the timeline, compares any two versions of a file, and exports a revision's content or a set of changes as a patch to a new file (`O_EXCL`, mode 0600) outside every workspace's backing directory, mountpoint and state, compared after resolving symlinks.

A process that a registered session is tied to can't begin a restoration, remove history, delete or edit sessions and checkpoints, settle proposals, or end a session without its integration's token. This is a check on the control socket's peer, not isolation: see the assumptions in section 2.

## 15. Privacy

History holds earlier versions of tracked files, including deleted ones, in a state directory that only the user can read and that is never reachable through the mount.

- `.amber/` is read-only, and readable: an application that indexes the mounted folder can read history there. Mount with `--hide-history` (a workspace option) for a view without `.amber/`; `--git-exclude` keeps it out of Git only.
- `.amberignore` and the built-in rules keep paths out of capture. A rule added later removes nothing already stored.
- `amber forget PATH` removes a path's revisions and the versions that checkpoints hold of it, and deletes the objects that nothing else references. A file that still exists keeps the one revision that records its current content. Preview first, then use `--yes TOKEN` with the returned token. The token binds the workspace, path, live state, revision set and checkpoint references. A writer or stale live state blocks removal. Run `amber check --full` after an offline edit and preview again. Reference removal and deletion queue publication commit together.
- `amber privacy task-text off` stops storing the names, task descriptions, summaries and notes that integrations send. A session is then kept without them.
- The MCP server serves one workspace's history and nothing else.

None of this is access control. Any program running as the user can read the state directory; Amber doesn't claim otherwise.

## 16. Coverage

Amber records only what passes through its mount on this machine. `amber coverage` prints, from `coverage::mount_sight` and `coverage::sight`:

| Place | What Amber says |
|---|---|
| The mounted workspace, registered and protected | protected |
| The mounted workspace while its protection is degraded | partially observed: what comes through the mount is still recorded |
| The backing directory, written directly | unobserved; found afterwards as external changes (section 10) |
| Another Git worktree of the repository | unregistered, or a workspace of its own with separate history |
| A container that binds the mounted workspace | partially observed: what it changes through the mount is recorded, its processes can't be named. A runtime that runs as another user, as rootful Docker does, can't open the mount at all |
| A container that binds the backing directory | unobserved |
| A remote machine, a cloud agent, a network copy | unobserved |

Remote SSH editing, development containers, rootless container runtimes and network filesystems as backing storage haven't been tested. A network filesystem is outside the supported scope of section 1.

### Application compatibility

[Application compatibility](compatibility.md) holds what was observed of editors, command-line AI agents, containers, worktrees and the login service against a real mount, and says "not tested" for the rest. Add to it only from observed runs of `tests/compat/`. What the tests in `tests/` establish is application-independent: capture, grouping, registered sessions and guarded restoration for processes that write through the mount with ordinary system calls, including atomic-save renames.

## 17. CLI surface and v1 milestones

### CLI

```
amber mount   --backing DIR --mountpoint DIR [--state DIR] [--foreground] [--hide-history] [--baseline]
amber unmount --mountpoint DIR [--state DIR]
amber status  --state DIR
amber gc      --state DIR [--max-bytes N] [--grace SECS]

amber workspace add DIR [--name NAME] [--mountpoint DIR] [--state DIR] [--automount]
                        [--hide-history] [--application LABEL] [--git-exclude]
amber workspace list | status [NAME] | open NAME | close NAME | remove NAME
amber service install [NAME...] | remove [NAME...]

amber status [NAME] [--limit N] [--days N] [--all] [--branch NAME]
amber activity [--since WHEN] [--until WHEN] [--limit N] [--branch NAME]
amber history PATH [--limit N]
amber check [--full]
amber coverage

amber session list | show REF | end REF [--failed] | rename REF NAME | note REF TEXT
amber session pin REF | unpin REF | delete REF
amber session create --from WHEN [--to WHEN] --name NAME [--process NAME] [--note TEXT]
amber checkpoint create [NAME] | list | show REF | rename REF NAME | delete REF
amber result tests (--pass | --fail) [--name TEXT] [--summary TEXT] [--session REF] [--checkpoint]
amber result benchmark --name TEXT --value TEXT [--summary TEXT] [--session REF]

amber review REF
amber diff REF [PATH] [--stat]
amber undo REF [--apply TOKEN] [--all] [--select PATH]... [--earlier PATH]... [--keep PATH]...
amber undo vN [vM]... [--apply TOKEN] [--all] [--select PATH]... [--earlier PATH]... [--keep PATH]...
amber restore REF [PATH]... [--apply TOKEN] [--all] [--select PATH]... [--keep PATH]...
amber restore vN --hunks
amber restore vN --base TOKEN --hunk N... [--apply TOKEN] [--select PATH]
amber restores
amber proposals
amber proposal dismiss N

amber experiment new NAME [--dir DIR] [--mountpoint DIR] [--from cN] [--overlay] [--application LABEL]
amber experiment list | review NAME | diff NAME [PATH]... | compare [NAME]... | discard NAME
amber experiment import NAME [PATH]... [--apply TOKEN] [--all] [--select PATH]... [--theirs PATH]... [--keep PATH]...

amber participant list | show ID
amber profile list | remove NAME
amber profile add NAME --type TYPE [--executable NAME]... [--integration NAME] [--no-grouping] [--title TEXT] [--color WORD]

amber privacy [task-text on|off]
amber forget PATH [--yes TOKEN]

amber adapter register NAME [--capabilities LIST] | list | disconnect --token T
amber notify task-started --token T --name NAME [--task TEXT] [--pid PID]
amber notify task-completed | task-failed --token T --session REF
amber notify test-result --token T (--pass | --fail) [--name TEXT] [--summary TEXT] [--session REF]
amber notify benchmark-result --token T --name TEXT --value TEXT [--summary TEXT] [--session REF]
amber notify checkpoint --token T [NAME]
amber notify propose-restore --token T REF [--note TEXT]
amber mcp
amber client [--utc-offset +HH:MM]
```

The commands after `gc` take `--workspace NAME` or `--state DIR`; without either, the workspace is the registered one that holds the current directory. `REF` is `s<N>` for a session, `g<N>` for an automatic group, `c<N>` for a checkpoint, `r<N>` for a restoration and `v<N>` for a revision; a participant is `p<N>`. `WHEN` is `now`, `-15m`, `-2h`, `-1d`, `@SECONDS`, `HH:MM`, `YYYY-MM-DD` or `"YYYY-MM-DD HH:MM"`.

Exit codes: 0 done; 1 refused or failed; 2 usage; 3 degraded, inactive, or a check that found changes; 5 a stale plan token; 6 the workspace isn't mounted and the command needs its daemon; 16 busy, as when another restoration is in progress; 141 standard output was closed under the command, as `amber status | head -3` does. Such a command ends at once and prints nothing more; a restoration prints nothing between `restore-begin` and `restore-end`, so it is never cut short. The runtime ignores `SIGPIPE`, so the daemon, `amber mcp` and the control socket see a closed reader as an error and carry on.

| Command | Behavior |
|---|---|
| `amber mount` | Open `/dev/fuse`, attach the mount, enter the request loop. `--foreground` keeps the daemon in the foreground. `--hide-history` serves the tree without `.amber/`. `--baseline` records every tracked file and makes a baseline checkpoint, as a registered workspace's mount does. |
| `amber unmount` | Drain tracked handles and pending capture before clean detach; report a busy or degraded state explicitly. Backing files remain in place. The daemon records every batch with unrecorded changes, then reports what is open. With anything open, the mount stays and the open files are listed (exit 1). After a capture failure, it detaches and exits 3. Require a matching `fuse.amber` mount in the mount table. An explicit `--state` must match its source. If no daemon answers, detach that Amber mount without draining and report it. A copy of the mount in another mount namespace, as a container or a sandboxed application keeps one, outlives the detach: the daemon is then asked to end, and does unless a file is open through that copy, which is reported (exit 16). |
| `amber status` | Print mount state, revision and object counts, stored bytes, pending recovery and known history gaps. While mounted, also print the daemon's open files and whether capture is suspended. Pending recovery or a known gap gives exit status 3. |
| `amber status [NAME]` | The workspace's protection, Git branch, and its activity as a timeline of sessions, groups, checkpoints and restorations, each with the commands that act on it. Exit 3 unless protected. `amber status --state DIR` with nothing else keeps the form above. |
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

**Review and guarded restoration (the GUI-first amendment).**
Format 2, protocol 2, the planner crate with its proofs, workspace registration and the login service, reconcile, sessions, checkpoints, the status timeline, undo, restore, experiments, integrations and the MCP server, privacy and coverage commands. Against the amendment's own milestones: its M1, M2 and M4 to M7 are implemented as commands, and M9's results, last-passing checkpoints and experiment comparison are too. Its M3 is the graphical client in `gui/`, over `amber client`; its acceptance scenario runs through that client against real mounts (`gui/tests/acceptance.rs`). Its M8 is covered as sections 11 and 12 say: single revisions are undone by guarded inverse merges, and edits that share a process aren't separated and need review. [Application compatibility](compatibility.md) holds the observed matrix; graphical AI editors, remote hosts and network filesystems are untested there.

### Release gates

- FUSE integration: reserved namespace, both operands, real `.amber` collision, unsupported entry types, closed/reused handles, and small-buffer directory enumeration.
- Capture: untouched preexisting files, truncate, overwrite, same-content rename, close after sync, sync failure, and a second writer or destructive operation against an open writer.
- Persistence: interrupt every transition between intent, backing mutation, object publication, SQLite commit, and deletion queue replay. Assert live backing bytes remain accessible and history exposes incomplete coverage instead of inventing entries.
- Review and restoration: a format 1 state upgrades; a stale token, a changed file, a symlink in a path and a second restoration are refused; a restoration whose command or daemon dies leaves each file at one of its two states and no still-identifiable journaled stage after the next mount; a stalled control client doesn't stall the mount; a registered session's process can't apply a restoration or remove history; the Git index, `HEAD` and branch are unchanged by a restoration; after unmount the backing directory holds the user's files.
- Retention and browsing: pinned objects, deletion preimages, concurrent collection and reuse, retention clock rollback, equal timestamps, non-UTF-8 names, and a file replaced by a directory. Exercise real kernel/FUSE mounts and filesystem sync behavior; pure planner proofs and SQLite tests do not substitute for these.

## 18. Cross-platform strategy

Core logic sits behind an internal `VfsBackend` trait: mount, request loop, backing syscalls, and unmount. v1 implements `VfsBackend` with Linux `/dev/fuse`. Keep pure planners portable where possible; each backend must qualify its own operation, namespace and durability semantics.

In v1 the seam is two traits in `crates/daemon/src/backend.rt`. `VfsBackend` is the kernel session: attach, receive a request, send a reply, detach. `Backing` is every call that the request handlers and capture make on the backing tree, with paths always relative to a directory descriptor that they must not leave. The handlers are generic over `Backing` and the request loop over `VfsBackend`. Requests and replies stay FUSE wire frames (protocol 7.31) with Linux error numbers, so a backend for a platform that speaks another protocol translates to them. FUSE-T, which serves FUSE frames over a local NFS server on macOS, is one way to get there. The state directory isn't behind the seam.

v2 macOS options:

| Option | Strengths | Limits |
|---|---|---|
| **Localhost NFSv3/v4 server** | No kexts; portable userspace; works in containers and VMs | Weaker Finder/Spotlight integration; NFS semantics differ from local VFS (locks, xattrs, mmap coherency) |
| **macOS FSKit** | Native Finder/Spotlight; system mount UI | Swift/Obj-C host extension; macOS 15.4+; no `--proved` ARM64 Rattle backend yet |

`rattle-mac` can compile Rattle on Apple Silicon for development. Those builds are unproved. A verified macOS Amber waits on a proved ARM64 backend.

## 19. References

- Amber: [https://github.com/Kayyo321/amber](https://github.com/Kayyo321/amber)
- Rattle: [https://github.com/anthropics/rattle](https://github.com/anthropics/rattle)
- Linux FUSE I/O: [kernel documentation](https://docs.kernel.org/filesystems/fuse/fuse-io.html)
- rattle-mac: [https://github.com/saadfikri/rattle-mac](https://github.com/saadfikri/rattle-mac)
