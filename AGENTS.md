# Agents contributing to Amber

Amber is a design for a mountable versioning filesystem. The canonical spec is [`docs/amber.md`](docs/amber.md). Read it before changing behavior.

## Language and toolchain

- Write Amber in **Anthropic's Rattle**. Source files are `.rt`.
- Build with Bazel (`rattle_library` / `rattle_binary`). Follow Rattle's [`tests/outside`](https://github.com/anthropics/rattle/tree/main/rattle/tests/outside) pattern for an external Bazel module.
- Put AnTT `requires` / `ensures` contracts on core functions. Specs live in `specs/`; proofs live in `proofs/`.
- Depend only on Rattle's minimal stdlib: `core`, `os`, `alloc`, `std`, `heap` (plus `access` / `global` when the allocator requires them).
- `--proved` builds target **x86-64 Linux**. That is the primary verification target.
- Do not add Cargo, `Cargo.toml`, crates.io dependencies, or a Rust package manager workflow, except in `gui/` (below).

### The graphical client (`gui/`)

By the owner's decision, the graphical client is written in Rust, built with Cargo, and lives in `gui/` in this repository. It is outside the trusted computing base, and it stays there:

- It talks only to `amber client` ([`docs/client-protocol.md`](docs/client-protocol.md)). It never opens the state directory, the index or the control socket, and never writes a workspace's files.
- It renders what the protocol gives it. Protection, attribution, coverage and what a restoration may do are decided in Rattle; do not recompute them in the client.
- It may start processes that Rattle can't: the `amber` binary, `systemctl --user`, `git worktree add` when the user asks for a worktree, `git status` and `git show` to read Git's state, and the application that opens a folder. It never changes the Git index, commits, branches or remotes.
- Nothing under `crates/` may depend on `gui/`, and the Bazel build does not build it.

Iterate with `rattle build --unproved` or Bazel `proved = False` only for local speed. Before claiming a verified-core change, run the pinned proved target, name the checked contracts, and separately test the Linux/FFI behaviors those contracts assume.

## Verification boundary (TCB)

Keep these in **pure Rattle** with contracts:

- Path canonicalization
- Virtual `.amber/` resolution
- Ignore matching
- Atomic-save coalescing
- GC mark-and-sweep reachability
- Attribution, coverage and restore planning (`crates/plan`)
- `/dev/fuse` wire parser
- BLAKE3 hashing

Isolate C FFI behind **narrow, explicitly audited shims**:

| Library | Role |
|---|---|
| `libzstd` | Compress / decompress object payloads |
| `libsqlite3` | WAL metadata index |
| `crates/mountshim` (libc) | mount(2) and umount2(2), and running `fusermount3` and receiving its descriptor, which Rattle's std lacks |

`fusermount3` is an external mount helper, not a linked FFI data path. The daemon tries mount(2) first, which needs `CAP_SYS_ADMIN`. When that is refused, the mount shim runs `fusermount3` from a pinned path and receives the mounted `/dev/fuse` descriptor over a socket pair, because Rattle's std can't yet start a process or receive a descriptor. Move both into Rattle when it can. All other system calls go through `std::os::linux`, from `crates/daemon/src/sys.rt` only. The one exception is the control socket in `crates/daemon/src/control.rt`, which uses std's own `UnixListener` and `UnixStream`. The FUSE data path is Rattle framing on `/dev/fuse`. Do not route request parsing through `libfuse3`. Each foreign function needs a written contract; a false FFI axiom voids the proof.

## Hard invariants

1. **The backing directory owns live data.** After `amber unmount`, the backing directory is an ordinary filesystem tree with the user's files intact. Amber state (CAS objects, SQLite) lives outside that tree. Unmount must not require replaying Amber state to recover live bytes.
2. **`.amber/` is virtual and read-only.** Reject mutations against virtual nodes and both operands of cross-namespace operations with `EROFS`; lexical normalization is not proof of backing-root confinement.
3. **Virtual inodes are tagged.** Allocate low-range backing FUSE identities and high-range virtual identities; do not forward raw host inode numbers.

4. **Only the user applies a restoration.** Every restoration starts as a preview, and no integration, MCP tool or process tied to a registered session can apply one. Attribution labels, process names and timing never decide what is restored without review; `crates/plan` does.

Reject any change that weakens these invariants. For capture and GC changes, test crash recovery, durable reference publication, deletion preimages and open-handle pins. Do not describe v1 as POSIX-transparent, crash-atomic across stores, or a backup.

## Spec and doc hygiene

- [`docs/amber.md`](docs/amber.md) is the canonical project spec. Update it in the same change that alters v1 behavior, on-disk layout, CLI, or invariants.
- Keep docs crisp and direct. No status dashboards, roadmap essays, or "where things stand" sections in `README.md`.
- `README.md` stays a short pointer: what Amber is, how it works, links here and to the spec, Apache 2.0.
