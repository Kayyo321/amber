# Building and running Amber

Amber builds with Bazel against a checkout of [Rattle](https://github.com/anthropics/rattle). Rattle has no
registry release or prebuilt compiler, so you build its compiler first.

## Rattle

1. Clone `anthropics/rattle` and check out the commit in [`RATTLE_COMMIT`](../RATTLE_COMMIT).
2. In its `rattle/` folder, build the compiler as its README says (`./bootstrap.sh`). The result is
   `rattle/build/rattle`.
3. Install [Bazelisk](https://bazel.build/install/bazelisk) as `bazel`.

## Amber

Point Bazel at the Rattle checkout in a `user.bazelrc` at this repository's root. Git ignores that file.

```
common --override_module=rattle=/path/to/rattle/rattle
```

Run the proof and test targets on x86-64 Linux. The two integration suites need a disposable Linux host with FUSE, Python 3 (including SQLite and ctypes), util-linux and the setuid fusermount3 helper. Check the logs for any skipped helper tests.

```sh
bazel build //:amber                  # the command, with every crate's proofs
bazel test //crates/...               # each crate's #[test] functions
bazel test //tests:mount_test         # a real kernel mount (Linux, root, /dev/fuse)
bazel test //tests:release_gates      # the release gates it doesn't cover, including a killed daemon
```

## Proofs

Bazel uses the compiler in the pinned Rattle checkout. It checks the AnTT logic, the
standard library, Amber's contracts and proofs, and each test harness. The three
`rattle_test` targets run the unit tests in separate processes. The daemon uses
Rattle's Rust dialect in `.rt` modules and plain Rattle for the Linux syscall wrappers.

| Crate | What the contracts check |
|---|---|
| `amber_core` | Name validity, path splitting and non-overlap, disjoint node ID ranges, virtual routing, rename classification, ephemeral names and the root ignore-file exception, history root resolution, inclusion of protected revision IDs and exclusion of rooted digests from sweep |
| `amber_wire` | Reader consumption, header length, NUL-delimited names, INIT negotiation, batch-forget bounds, write payload size, reply structure sizes and directory buffer limits |
| `amber_blake3` | Mixing-function index preconditions and 64 lowercase hexadecimal output characters. Digest conformance is tested against published vectors. |
| `amber` | NUL termination, open flags, syscall buffer lengths, unanswered poll entries and the directory reply loop invariant |

The glob matching tables use checked indexing. The ignore contracts cover specific
policy decisions. They do not establish full gitignore equivalence. A GC proof
assumes the caller supplies every root. The integration tests exercise that assumption
with open files, deletion preimages, interrupted operations and queue replay.

The daemon verdict is conditional on the functions listed in
`bazel-bin/crates/daemon/amber.verdict.axioms`. Each imported symbol is listed
individually in [the daemon rule](../crates/daemon/BUILD.bazel). The proof applies
to the intermediate program under those assumptions. The native image, C ABI,
libraries, kernel, helper, storage ordering and power-loss behavior require separate
evidence. Review [the SQLite shim](../crates/native/sqlite_shim.c),
[the mount shim](../crates/mountshim/mount.c) and [zstd declarations](../crates/daemon/src/zstd.rt)
whenever those assumptions change.

## CI

`.github/workflows/ci.yml` compiles the C shims with every warning as an error on each push and pull request.
The full build, proofs and tests need a compiler that takes hours to bootstrap, so that job runs only when you
start it by hand (Actions, ci, Run workflow) on a runner you name. It caches the built Rattle by its commit, so
later runs skip the bootstrap. A green shim check alone gives no Rattle verdict. The manual job checks the pinned revision and lists the checked clauses and foreign assumptions.

## Running

```sh
bazel-bin/crates/daemon/amber mount --backing ~/src --mountpoint ~/mnt/src --foreground
bazel-bin/crates/daemon/amber unmount --mountpoint ~/mnt/src
```

As root, the daemon calls mount(2) itself through `crates/mountshim`. As anyone else, it mounts through
`fusermount3`, which the `fuse3` package installs. It always runs in the foreground. `amber gc`, `amber status`
and `amber unmount` reach a running daemon through the `control` socket in its state directory. The daemon
serves one control request at a time between FUSE requests, so the mount waits while a collection runs.
Building needs the libzstd and libsqlite3 development libraries.

## Layout

| Path | Contents |
|---|---|
| `crates/core` | Pure planners: names, the reserved namespace, node IDs, ignore rules, rename coalescing, layout checks, history views, timestamps, procfs parsing, retention and GC |
| `crates/wire` | The FUSE wire format: bounded request decoding and reply encoding |
| `crates/blake3` | BLAKE3 in pure Rattle, checked against the published test vectors' input pattern |
| `crates/daemon` | The `amber` command: CLI, the `VfsBackend` and `Backing` seam with its Linux implementations, the request loop, passthrough handlers with capture, the virtual `.amber` tree, the CAS and SQLite store, status, gc and the control socket |
| `crates/daemon/src/sys.rt` | Raw Linux syscall wrappers through `std::os::linux` |
| `crates/mountshim` | The audited C shim for mount(2) and umount2(2), and for running `fusermount3` without root |
| `crates/native` | libzstd, and the audited C shim over libsqlite3 |
| `tests/` | Kernel mount and recovery tests |
