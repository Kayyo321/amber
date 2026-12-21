# Application compatibility

Observed behaviour of applications and environments against an Amber mount. Every cell comes from
a run of the scripts in [`tests/compat/`](../tests/compat/README.md); a cell that no run showed says
"not tested" and why. This is a record of what was seen on one machine on one day, not a promise
about other versions or set-ups.

## Runs

- First run: 2026-12-21, 00:55 to 01:31 UTC. Second run: the same day, 02:01 to 02:06 UTC, after
  the fixes that the first run led to: the Vim, nano, Kate, container, backing-directory, worktree,
  temporary-copy and login-service scripts again, on a build of the same branch with sha256
  `2cc8cb5a887d317ac49f6095408e556fac1a4811e18ed0b5e805a6ff7b20f5f1`. Their rows below are the second
  run's. Cursor and the command-line AI agents were not run again, so their rows are the first
  run's, on the build named next.
- Amber: the `bazel-bin/crates/daemon/amber` build of branch `amendment/gui-first-ai-integration`
  at 9f5ab5f, sha256 `4bf52fdc8d021d3791833ff7e23c679991a4d185d8deaa7f2ae496421e18848b`.
- Machine: Debian 13, kernel 7.1.13+deb13-amd64, x86-64. fuse3 3.17.2. Every mount was made by an
  ordinary user through `fusermount3`; the mount options were
  `rw,nosuid,nodev,noexec,relatime,default_permissions`, without `allow_other` (although
  `/etc/fuse.conf` sets `user_allow_other`).
- Each run used a made-up Git repository registered with `amber workspace add --git-exclude`, opened
  with `amber workspace open`, and scratch `HOME` and XDG directories for Amber.
- Applications: Vim 9.1 (patches 1-1230), GNU nano 8.4, Kate 25.04.3 with the Konsole part 25.04.2,
  Cursor 3.35.11 (its window calls itself "Grok Build"), Git 2.47.3, codex-cli 0.172.0, Claude Code
  2.1.339, Docker 29.10.2 (rootful), systemd 257.
- Vim and nano were driven through a pseudo-terminal, Kate and Cursor on a private Xvfb display with
  `xdotool`. None of them was operated by a person, so "manual" below means "made by the test
  script, standing in for a person".

## Capability matrix

What Amber's own output (`activity`, `history`, `review`, `undo` previews, `.amber/`) showed, with
the recorded bytes compared against the files the application left.

| Application | Capture | Preimage | Postimage | Application identified | AI task identified | Human and AI separable | Automatic undo eligible | Review required |
|---|---|---|---|---|---|---|---|---|
| Vim 9.1 | every save, create, rename, delete | correct | correct | as `process vim (observed)` | not applicable: no AI | not applicable | no: every file "who made these changes isn't confirmed" | yes |
| nano 8.4 | every save, create, emergency save | correct | correct | as `process nano (observed)` | not applicable | not applicable | no | yes |
| Kate 25.04.3 | every save, autosave, create, rename, delete | correct | correct | as `process kate (observed)`; its terminal's commands as `bash`, `git` or no process | not applicable | not applicable | no | yes |
| Cursor 3.35.11 | not tested: stops at a sign-in screen | not tested | not tested | not tested | not tested | not tested | not tested | not tested |
| codex 0.172.0, no integration | every write | correct | correct | no: its writes appear as `bash`, `python3`, `rm`, `mv` | no: three separate tasks fell into one `bash` group | no: a human's `python3` edit and codex's `python3` edits carry the same name | no | yes |
| codex 0.172.0, registered session | every write | correct | correct | as the integration's label (`codex-wrapper`), attribution "confirmed" | yes, one session per task | yes: edits by other processes during and between tasks stayed out of the session | yes for files unchanged since ("restores exactly") | only for files changed since (merge or conflict) |
| Claude Code 2.1.339 | not tested: every prompt was refused with "Credit balance is too low" | not tested | not tested | not tested | not tested | not tested | not tested | not tested |
| Git 2.47.3 inside the mount | every working-tree change | correct | correct | as `process git (observed)` | not applicable | not applicable | no | yes |

Inline-suggestion accept and reject rows apply to graphical AI editors; the only one here, Cursor,
was not tested, so they are not tested.

## Per-operation results

### Vim

Driven with no vimrc (so `defaults.vim`). Vim's default `backupskip` includes `/tmp/*`, where the
scratch area was, so one save was repeated with `backupskip` cleared to exercise the write-backup a
project outside `/tmp` gets.

| Operation | What Amber showed |
|---|---|
| Open the folder (netrw), browse | nothing recorded |
| `:w` on an existing file, backup skipped | one `captured` revision by `vim`; bytes match; earlier revision is the preimage |
| `:w` with write-backup | `words.txt` "moved away" (the old bytes), then `captured` (the new bytes), both by `vim`; nothing recorded for the backup copy `words.txt~`. The review sums it to one modification with the right before and after |
| Two `:w` in one session | two `captured` revisions, each matching |
| `:w` of a new file | `captured`, matching |
| `rename()` | "moved away" / "moved here from", by `vim` |
| `delete()` | "deleted", with the deleted bytes kept, by `vim` |
| `:vimgrep` across the tree | nothing recorded |
| `:!make build`, `:!make test` | `out/all.txt` (written by `cat` through a shell redirection) recorded with no observed process; tests wrote nothing |
| `:!git add/commit/stash/stash pop/checkout` | each checkout rewrote the file as delete and create, by `git`; `.git/` not recorded |
| Vim killed, reopened, "Edit anyway", `:w` | `.words.txt.swp` stayed in the backing directory, not recorded; the second session's swap file was not recorded either; the save was `captured` |
| Automatic saving | not applicable: Vim has none by default |
| Swap files | none recorded: `.swp`, `.swo`, `.swx` and `.swpx` are left out by the built-in ignore rules |
| Grouping | all Vim sessions of the run, minutes apart, form one group, titled "Editor changes" |

### nano

| Operation | What Amber showed |
|---|---|
| Ctrl+O on an existing file | one `captured` revision by `nano`, written in place; bytes match |
| Two saves in a session | two revisions, each matching |
| New file | `captured`, matching |
| Ctrl+W search | nothing recorded |
| SIGHUP with an unsaved change | nano's emergency file `words.txt.save` recorded as a new tracked file by `nano`; included in the group's undo plan as "delete" |
| Lock file `.words.txt.swp` | not recorded |
| Rename, delete, build, tests, source control | not applicable: nano has no such commands |

### Kate

Kate's window and panels were driven by coordinates in its default 800x533 window.

| Operation | What Amber showed |
|---|---|
| Open the repository through a file (project plugin, branch shown) | nothing recorded |
| Ctrl+S, twice | one `captured` revision per save by `kate`; bytes match |
| New file through the save dialog | `captured`, matching |
| Search in Files, scope "In Current Project" | nothing recorded |
| Rename in the Projects panel | "moved away" / "moved here from notes.txt", by `kate` |
| Delete in the Projects panel (confirmed) | "deleted" by `kate`, bytes kept; the file was deleted, not moved to a trash |
| Terminal panel: `make build && make test` | `out/all.txt` with no observed process |
| Terminal panel: `git stash`, `stash pop`, `checkout` | delete-and-create revisions by `git`, a change typed in by `bash` |
| Git panel: Stage All, Commit | commit made; no working-tree file changed, nothing recorded |
| Quit and restart, save | `captured` by `kate` |
| Autosave (`Auto Save=true`, 3 s) | the autosave wrote the edit; one `captured` revision by `kate`, matching |
| Swap file `.words.txt.kate-swp` | not recorded ("nothing is recorded for src/.words.txt.kate-swp"), nor the one of an unsaved `new.txt` |

### Cursor

Started with `--user-data-dir` and `--extensions-dir` in scratch, a scratch `HOME`, a private D-Bus
session and `--ozone-platform=x11` on Xvfb. It opened a "Log In / Sign Up" screen ("AI features
require you to be logged in") and a keyring password prompt. Nothing was signed in or accepted, so
no editing was possible. While it sat on that screen for 30 s with the workspace open, it wrote
nothing through the mount.

### Command-line AI agents

Eleven prompts were sent, within a limit of six per tool: six to codex, five to Claude. The prompts
and their order are in `tests/compat/ai_agents.sh` and `tests/compat/ai_interrupt.sh`. In
`ai_agents.sh` the codex "longer task" finished before its SIGINT arrived, so `ai_interrupt.sh`
repeats it with sleeps between the files.

| Operation | codex, no integration | codex, registered session |
|---|---|---|
| Edit one file | recorded as `process bash (observed)` (a `printf >>` it ran) | recorded as "session s1, process python3 (observed)" |
| Several files, create, delete, rename (one task) | `bash` (create, append), `rm` (delete), `mv` (rename): three groups | not tested registered |
| Longer task (12 files) | not tested unregistered | one session, 12 files, "confirmed" |
| Interrupting a task (SIGINT at 24 s) | not tested unregistered | 3 of 12 files written; the session stayed "in progress", "coverage complete", until the wrapper sent `task-failed`; then "failed", still "confirmed" and "complete"; undo "restores exactly" all 3 |
| Second task | its `bash` writes joined the first task's group | its own session |
| Manual edit during a task (another file) | not tested unregistered | outside the session |
| Manual edit between tasks (same file) | joined no codex group: the script's `printf` appeared under the script's name. A `python3` edit made by the script between the registered tasks appeared as `process python3`, the same name as codex's own `python3` writes | outside the session |
| Two agents at once | not tested: Claude refused every prompt | not tested |
| Undo preview | every file "Need your choice": "who made these changes isn't confirmed" or "someone else's change ... lies within these" | file unchanged since: "restores exactly"; file with a later adjacent edit: "changed since, and one place overlaps" (conflict, `--earlier` only) |
| Undo applied | not applied | applied `amber undo s1`: the untouched file was restored; the conflicting file was left alone; the manual edits made before, during and after the task all survived |

codex ran as `codex exec -s workspace-write`; its sandbox wrote through the mount without errors.
Claude Code ran as `claude -p` with `--allowedTools Read,Edit,Write,Glob,Grep,LS`; it is signed in
with an API key, and each prompt returned "Credit balance is too low" without touching a file, so
every Claude row is not tested.

## Remote and container cases

`amber coverage` prints a line for each place that can change the files. Its wording, and what was
observed for it:

| `amber coverage` says | Observed |
|---|---|
| Local workspace, opened at MNT: **protected** | Through-mount writes recorded. After `amber check` finds a change made past the mount, the same line says **partially observed** ("N files changed outside the mount since it was mounted") and `amber status` says "Protection degraded"; the mount keeps recording |
| Backing directory, written directly: **unobserved** | Writes while mounted are invisible until `amber check` or a checkpoint; `amber status` says "protected" in between. They are then recorded as "outside the mount", with the earlier content as preimage and no writer. Writes while unmounted are found the same way at the next mount, which stays "protected" |
| Git worktree PATH: **unregistered** (or "unobserved here; it is the workspace NAME, with its own history" once registered) | A worktree added outside the mount: its edits and commits were not seen; a later `git merge` in the mount was recorded as `git`. Because the worktree was added through the mount, its Git metadata lives in the mount's `.git/`, and its commit printed `warning: unable to unlink '.../mnt/.git/objects/maintenance.lock': Device or resource busy` |
| Container that binds the mounted workspace: **partially observed** ("What it changes through the mount is recorded; its processes can't be named from outside it. A runtime that runs as another user, as rootful Docker does, can't open the mount at all.") | Not observed: rootful Docker refused to start the container, as root and with `--user` set to the mounting user: `Error response from daemon: error while creating mount source path '.../mnt': mkdir .../mnt: file exists`. Nothing was written or recorded. Rootless Docker and Podman were not tested |
| Container that binds the backing directory: **unobserved** | Writes from inside succeeded; `amber check` reported them as changed outside the mount, writer unknown |
| Remote machine or cloud agent: **unobserved** | Not tested: no `ssh`, no remote host, no network filesystem on this machine. Remote SSH editing, remote and cloud agents and network-mounted directories are all not tested |

Other cases:

- IDE-style temporary copy: `cp -a` of the mounted tree also copied `.amber/` (84 KB of read-only
  history directories that `rm -rf` then can't remove without `chmod`). Edits in the copy were not
  seen. A file copied back into the backing directory was reported by `amber check` as changed
  outside the mount; one copied back through the mount was recorded as `cp`.
- Development containers (devcontainer tooling): not tested; nothing of the kind is installed.
- Executing a file from the mount fails, because the mount is `noexec`: `./tests/run.sh` gave
  "Permission denied" (exit 126), `sh tests/run.sh` worked.
- A file open for writing through the mount can't be unlinked or renamed by anyone else: `EBUSY`,
  also under ignored paths such as `.git/` (the `maintenance.lock` warning above).

### Login service

`amber service install compat` (with a scratch `XDG_CONFIG_HOME`) wrote `amber-compat.service`
(`Type=exec`, `ExecStart=amber workspace open compat`, `ExecStop=-amber workspace close compat`,
`Restart=on-failure`, `RestartSec=5`) and a `default.target.wants` link, and printed the
`systemctl --user` commands without running them. The unit was copied under a unique name into
`$XDG_RUNTIME_DIR/systemd/user/` with two added lines, `Environment=XDG_STATE_HOME=...` and
`Environment=XDG_DATA_HOME=...` (the scratch registry), and loaded with
`systemctl --user daemon-reload`.

- `systemctl --user start`: mounted; `amber status` "protected"; a write through the mount was
  recorded.
- `systemctl --user stop`: unmounted cleanly, `Result=success`, the backing file intact.
- `amber workspace close` while the unit runs: the daemon left with status 0 and the unit became
  inactive (`Result=success`, `NRestarts=0`); 8 s later the workspace was still not mounted. In the
  first run, with `ExecStop=` lacking its `-`, the stop command failed on the workspace that was
  already closed and `Restart=on-failure` mounted it again.
- The runtime unit was removed and systemd reloaded; no unit or mount remained.
