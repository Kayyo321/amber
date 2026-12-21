# amber-gui

Amber's graphical client: workspaces and their overview, the activity timeline with server-side filters, session review and diffs, a three-way view for conflicts, guarded restoration with per-file choices, file history, checkpoints, sessions, experiments, coverage and privacy. It is written in Rust with [egui](https://github.com/emilk/egui) and lives outside Amber's Bazel build.

## Build and run

```sh
cd gui
cargo build --release
target/release/amber-gui                 # uses $AMBER_BIN, else `amber` beside it, else `amber` on PATH
target/release/amber-gui --amber /path/to/amber
```

Without Amber, run it against the scripted demonstration server:

```sh
cargo build --examples
target/debug/amber-gui --amber target/debug/examples/fake_amber
```

## Tests

```sh
cargo test                                   # protocol, launcher and interface tests (fake server)
AMBER_BIN=/path/to/amber cargo test --test acceptance -- --nocapture
```

The interface tests drive every screen through its accessible labels with `egui_kittest`. The acceptance test plays the acceptance scenario against the real binary: it needs FUSE (`/dev/fuse`, `fusermount3`) and Git, and works in a scratch HOME under `target/tmp`. Without `AMBER_BIN` it passes without doing anything. Nothing in it is skipped or faked. It lists the steps it checked, and any answer that contradicts the [protocol document](../docs/client-protocol.md); with `AMBER_STRICT` set, such a contradiction fails the test.

## Trust boundary

- It talks only to `amber client`, over its standard input and output ([client protocol 1](../docs/client-protocol.md)). It never opens Amber's state directory, index or control socket, and never writes a workspace's files.
- It shows protection, attribution, coverage and restoration decisions exactly as Amber gives them and never works them out itself. "Protected" appears only when Amber says `protected`.
- Every restoration starts as a preview. Applying it, forgetting a path, and deleting or discarding anything each need an explicit confirmation of that one action.
- It starts the processes Amber can't, in `src/launch.rs` only and never through a shell: `amber workspace open NAME` (the mount), `amber service install NAME` and `systemctl --user` (mounting at login, each command shown before it runs), the application that opens a folder (`xdg-open`, or a command you set, with the folder as one argument), and Git: read-only `git status` and `git show` (Git's output is labelled as Git's, not Amber's record) and `git worktree add --detach` when you ask for an experiment in a worktree. It never creates branches, commits, merges or pushes.
- It makes no network connections and sends no telemetry.

Apache 2.0, like the rest of Amber.
