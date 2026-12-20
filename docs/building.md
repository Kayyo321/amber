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

Then:

```sh
bazel build //:amber                  # the command, with every crate's proofs
bazel test //crates/...               # each crate's #[test] functions
bazel test //tests:mount_test         # a real kernel mount (Linux, root, /dev/fuse)
```

## Running

```sh
sudo bazel-bin/crates/daemon/amber mount --backing ~/src --mountpoint /mnt/src --foreground
sudo bazel-bin/crates/daemon/amber unmount --mountpoint /mnt/src
```

This version calls mount(2) itself through `crates/mountshim`, so it needs `CAP_SYS_ADMIN`. It always runs in
the foreground, and `amber gc` runs only while the state directory isn't mounted. Building needs the libzstd and
libsqlite3 development libraries.

## Layout

| Path | Contents |
|---|---|
| `crates/core` | Pure planners: names, the reserved namespace, node IDs, ignore rules, rename coalescing, layout checks, history views, timestamps, procfs parsing, retention and GC |
| `crates/wire` | The FUSE wire format: bounded request decoding and reply encoding |
| `crates/blake3` | BLAKE3 in pure Rattle, checked against the published test vectors' input pattern |
| `crates/daemon` | The `amber` command: CLI, `/dev/fuse` loop, passthrough handlers with capture, the virtual `.amber` tree, the CAS and SQLite store, status and offline gc |
| `crates/daemon/src/sys.rt` | The only module that makes system calls, through `std::os::linux` |
| `crates/mountshim` | The audited C shim for mount(2) and umount2(2) |
| `crates/native` | libzstd, and the audited C shim over libsqlite3 |
| `tests/` | The kernel mount test |
