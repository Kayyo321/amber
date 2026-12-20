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
the foreground.

## Layout

| Path | Contents |
|---|---|
| `crates/core` | Pure planners: names, the reserved namespace, node IDs, ignore rules, rename coalescing, layout checks |
| `crates/wire` | The FUSE wire format: bounded request decoding and reply encoding |
| `crates/blake3` | BLAKE3 in pure Rattle, checked against the published test vectors' input pattern |
| `crates/daemon` | The `amber` command: CLI, `/dev/fuse` loop, passthrough handlers, the virtual `.amber` tree |
| `crates/daemon/src/sys.rt` | The only module that makes system calls, through `std::os::linux` |
| `crates/mountshim` | The audited C shim for mount(2) and umount2(2) |
| `tests/` | The kernel mount test |
