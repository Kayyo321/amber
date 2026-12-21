# Compatibility runs

Scripts that reproduce the observations in [`docs/compatibility.md`](../../docs/compatibility.md).
Each one drives one application or one case against a real Amber mount, records every Amber
command and its output in `RESULTS/log.txt`, and cleans up after itself. None needs root: mounts go
through `fusermount3`.

```
tests/compat/SCRIPT.sh PATH/TO/amber RESULTS-DIR
```

| Script | What it runs | Needs |
|---|---|---|
| `vim.sh` | Vim through a pseudo-terminal: `:w`, write-backup, new file, `rename()`, `delete()`, `:vimgrep`, `:!make`, `:!git`, a killed session and its swap file | `vim`, `python3` |
| `nano.sh` | nano through a pseudo-terminal: save, new file, search, the emergency `.save` on SIGHUP | `nano`, `python3` |
| `kate.sh` | Kate on a private Xvfb display with `xdotool`: save, new file, Search in Files, rename and delete in the Projects panel, the terminal panel, the Git panel's commit, restart, autosave | `kate`, `konsole` part, `Xvfb`, `xdotool`, ImageMagick `import` |
| `cursor.sh` | Cursor started on the workspace with an isolated profile; records what it shows and what it wrote | `/usr/share/cursor`, `Xvfb`, `xdotool` |
| `ai_agents.sh` | `codex exec` and `claude -p`, unregistered and as registered sessions; undo previews and one applied undo | signed-in `codex` and `claude`; `--run-ai-agents` |
| `ai_interrupt.sh` | a registered `codex` task interrupted part-way | signed-in `codex`; `--run-ai-agents` |
| `containers.sh` | Docker containers that bind the mount or the backing directory | Docker and an image already present (`--pull never`); optional third argument names it |
| `backing.sh` | writes in the backing directory while mounted and while unmounted | |
| `worktree.sh` | a Git worktree outside the mount | `git` |
| `tempcopy.sh` | an IDE-style copy of the tree, edited and copied back | |
| `service.sh` | the generated systemd user unit, run for real as a runtime unit and removed | `systemctl --user` |

`lib.sh` holds the shared set-up: a scratch directory from `mktemp -d` (under `$TMPDIR`), a made-up
Git repository, and Amber with its own `HOME`, `XDG_STATE_HOME`, `XDG_DATA_HOME` and
`XDG_CONFIG_HOME` inside it. `pty_drive.py` types into terminal programs.

Graphical applications run only on a private Xvfb display. Their environment has the user's
`WAYLAND_DISPLAY` and D-Bus session removed, and their `HOME` is scratch, so no window reaches the
real screen and no setting of the user's is read or written. Screenshots of each step land in the
results directory.

`ai_agents.sh` and `ai_interrupt.sh` send prompts to hosted AI services under the signed-in
accounts of whoever runs them, so they refuse to run without `--run-ai-agents`. The prompts are
fixed in the scripts and written to `RESULTS/prompts.txt`; they concern only the made-up files.
`codex` runs with `-s workspace-write`, and `claude` with `--allowedTools` limited to file tools.
No flag that skips permissions or a sandbox is used.

`service.sh` reloads the user's systemd manager twice: once to load a uniquely named runtime unit
from `$XDG_RUNTIME_DIR/systemd/user`, and once after removing it.

A script's exit status is not a verdict: the log is the evidence. The results directory holds raw logs and screenshots, which can contain the machine's host name and
paths; keep them out of the repository.
