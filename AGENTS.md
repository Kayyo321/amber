# Agents contributing to Amber

Amber is a mountable versioning filesystem. The canonical spec is [`docs/amber.md`](docs/amber.md). Read it before changing behavior.

## Language and toolchain

- Write Amber in **Anthropic's Rattle**. Source files are `.rt`.
- Build with Bazel (`rattle_library` / `rattle_binary`). Follow Rattle's [`tests/outside`](https://github.com/anthropics/rattle/tree/main/rattle/tests/outside) pattern for an external Bazel module.
- Put AnTT `requires` / `ensures` contracts on core functions. Specs live in `specs/`; proofs live in `proofs/`.
- Depend only on Rattle's minimal stdlib: `core`, `os`, `alloc`, `std`, `heap` (plus `access` / `global` when the allocator requires them).
- `--proved` builds target **x86-64 Linux**. That is the primary verification target.
- Do not add Cargo, `Cargo.toml`, crates.io dependencies, or a Rust package manager workflow.

Iterate with `rattle build --unproved` or Bazel `proved = False` only for local speed. A change to verified core is done when a `--proved` build checks.

## Verification boundary (TCB)

Keep these in **pure Rattle** with contracts:

- Path canonicalization
- Virtual `.amber/` resolution
- Ignore matching
- Atomic-save coalescing
- GC mark-and-sweep reachability
- `/dev/fuse` wire parser
- BLAKE3 hashing

Isolate C FFI behind **narrow, explicitly audited shims**:

| Library | Role |
|---|---|
| `libzstd` | Compress / decompress object payloads |
| `libsqlite3` | WAL metadata index |
| `libfuse3` (optional) | `fusermount3` mount helper only |

The FUSE data path is Rattle framing on `/dev/fuse`. Do not route request parsing through `libfuse3`. Each foreign function needs a written contract; a false FFI axiom voids the proof.

## Hard invariants

1. **Backing directory stays a plain tree.** After `amber unmount`, the backing directory is an ordinary filesystem tree with the user's files intact. Amber state (CAS objects, SQLite) lives outside that tree. Unmounting never traps data.
2. **`.amber/` is virtual and read-only.** Every mutating operation on a `.amber/` path returns `EROFS`. Resolution never escapes the mount root.
3. **Virtual inodes are tagged.** Virtual inode numbers set the `1 << 63` high bit so they never collide with backing inodes.

Reject any change that weakens these invariants.

## Spec and doc hygiene

- [`docs/amber.md`](docs/amber.md) is the canonical project spec. Update it in the same change that alters v1 behavior, on-disk layout, CLI, or invariants.
- Keep docs crisp and direct. No status dashboards, roadmap essays, or "where things stand" sections in `README.md`.
- `README.md` stays a short pointer: what Amber is, how it works, links here and to the spec, Apache 2.0.
