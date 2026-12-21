# Amber client protocol 1

`amber client` serves one user interface over its standard input and output. The graphical client in `gui/` is its only consumer today. The interface renders what it is given and sends requests; it never reads the state directory, the index or the control socket, and it never writes a file of a workspace. Every decision (protection, attribution, coverage, what a restoration may do) is made in Rattle, by the same code as the commands.

## Framing

- One JSON object per line, UTF-8, at most 4 MiB. A longer line gets a `parse` error and is skipped. Requests are answered in order.
- Request: `{"id": N, "method": "NAME", "params": {...}}`. `params` may be left out.
- Success: `{"id": N, "ok": true, "result": {...}}`.
- Failure: `{"id": N, "ok": false, "error": {"code": "CODE", "message": "TEXT"}}`.
- Codes: `usage` (bad request), `refused`, `failed`, `stale` (a plan token no longer matches), `unmounted` (the request needs the workspace's daemon), `busy` (another restoration is in progress), `unknown-method`, `parse`.
- A line that isn't a JSON object gets `{"id": null, "ok": false, "error": {"code": "parse", ...}}`. End of input ends the server.
- The first request is `hello`. Until then every other method is refused with `usage`.

A path is a string. A backslash is written `\\`, and each byte of anything that isn't a printable UTF-8 character (bytes that aren't UTF-8, control characters, characters that show nothing or turn the text's direction) is written `\xNN`. A client sends a path back exactly as it received it; a backslash that starts neither escape is a `usage` error. File content in a `DIFF` is escaped the same way only if it isn't UTF-8, and keeps its newlines and tabs. Times are `{"unix": SECONDS, "text": "2026-12-21 14:32"}`, local to the server's `--utc-offset` (default UTC). A `ref` is `s<N>`, `g<N>`, `c<N>`, `r<N>` or `v<N>`.

Every method but `hello` and the `workspaces.*` ones takes `"workspace": NAME`, a registered workspace.

## Methods

### Session

| Method | Params | Result |
|---|---|---|
| `hello` | `{"client": TEXT}` | `{"protocol": 1, "amber": VERSION}`; `VERSION` is `"1"` until Amber has release versions |

A client must stop if `protocol` isn't 1.

### Workspaces

| Method | Params | Result |
|---|---|---|
| `workspaces.list` | | `{"workspaces": [WORKSPACE]}` |
| `workspaces.add` | `{"dir", "name"?, "mountpoint"?, "automount"?: bool, "hide_history"?: bool, "application"?, "git_exclude"?: bool}` | `{"workspace": WORKSPACE, "lines": [TEXT]}` |
| `workspaces.remove` | `{"name"}` | `{"lines": [TEXT]}` |
| `workspaces.unmount` | `{"name"}` | `{"lines": [TEXT], "open_files": [PATH]}`; `busy` if files are open, with the error's `"open_files": [PATH]`; `unmounted` if it isn't mounted |

`WORKSPACE` is `{"name", "backing", "mountpoint", "state", "automount": bool, "hide_history": bool, "application": TEXT|null, "experiment_of": NAME|null, "mounted": bool, "protection": "protected"|"degraded"|"inactive", "notes": [TEXT], "git": {"branch": TEXT|null, "commit": TEXT|null}|null}`.

`protection` is `coverage::protection`'s answer. A client shows a workspace as protected only when this field says `protected`, and shows `notes` whenever it doesn't.

Mounting is not a method: Amber can't start a process. The client starts `amber workspace open NAME` as its own child, or enables the login service (`amber service install NAME`, then `systemctl --user daemon-reload` and `systemctl --user enable --now amber-NAME.service`).

### Timeline and review

| Method | Params | Result |
|---|---|---|
| `status` | `{"days"?: N, "limit"?: N}` (default: every day, 200 entries) | `{"workspace": WORKSPACE, "entries": [ENTRY], "proposals": [PROPOSAL]}` |
| `subject` | `{"ref"}` | `SUBJECT` |
| `diff` | `{"ref", "path"}` | `DIFF` |
| `history` | `{"path", "limit"?: N}` (default 50), newest first | `{"revisions": [REVISION]}` |
| `check` | `{"full"?: bool}` | `{"lines": [TEXT], "changed": N}` |

`ENTRY` is `{"ref": REF|null, "kind": "session"|"group"|"checkpoint"|"restoration"|"external"|"first-record"|"result"|"gap", "time": TIME, "who": TEXT, "title": TEXT, "summary": TEXT, "confidence": CONFIDENCE|null, "coverage": COVERAGE|null, "in_progress": bool, "lines": [TEXT], "actions": [ACTION]}`, newest first.

- `who` is a label ("You", a process name, an integration's name), never an identity.
- `CONFIDENCE` is `"confirmed"`, `"observed"`, `"mixed"` or `"unattributed"`. `COVERAGE` is `"complete"`, `"partial"` or `"none"`.
- `ACTION` is one of `"review"`, `"diff"`, `"undo"`, `"restore"`. A client offers only the listed actions.

`PROPOSAL` is `{"id": N, "ref": REF, "note": TEXT|null, "by": TEXT}`.

`SUBJECT` is `{"ref", "kind": "session"|"group"|"checkpoint"|"restoration"|"revision"|"experiment", "title", "who", "from": TIME, "to": TIME|null, "confidence": CONFIDENCE|null, "coverage": COVERAGE|null, "notes": [TEXT], "files": [FILE], "results": [RESULT], "pinned": bool|null}`. `confidence` is null for a checkpoint, a restoration and a revision; `coverage` is null for a restoration and a revision, and for a checkpoint says whether it is complete. `pinned` is a session's alone.

- `FILE` is `{"path", "change": "created"|"modified"|"deleted", "added": N, "removed": N, "revisions": N, "outside": bool, "writers": [TEXT]}`.
- `RESULT` is `{"kind": "tests"|"benchmark", "passed": bool|null, "name": TEXT|null, "value": TEXT|null, "summary": TEXT|null, "time": TIME}`.

`DIFF` is `{"path", "before": SIDE, "after": SIDE, "hunks": [HUNK]}`.

- `SIDE` is `{"state": "absent"|"present"|"unknown", "text": TEXT|null, "binary": bool, "bytes": N}`. `text` is null for binary content, unknown content, and content over 1 MiB.
- `HUNK` is `{"before_start": N, "after_start": N, "lines": [{"kind": " "|"-"|"+", "text": TEXT}]}`: up to 3 equal lines around each change, starts numbered as `diff -u` numbers them. A line's `text` has no newline.
- For a session or group, `before` is what the file held before its first change there and `after` what its last change left. For a checkpoint, `before` is the checkpoint and `after` the file now. For a revision, its own two sides.

`REVISION` is `{"ref": "v<N>", "time": TIME, "what": TEXT, "bytes": N|null, "writer": TEXT, "session": REF|null, "outside": bool, "held": bool}`.

### Restoration

| Method | Params | Result |
|---|---|---|
| `preview` | `{"kind": "undo"|"restore"|"import", "ref", "paths"?: [PATH]}` | `PREVIEW` |
| `apply` | `{"kind", "ref", "paths"?, "token", "select"?: [PATH], "earlier"?: [PATH], "theirs"?: [PATH], "keep"?: [PATH]}` | `APPLIED`, or error `stale` |
| `restores.list` | | `{"restorations": [{"ref": "r<N>", "time": TIME, "kind": TEXT, "source": TEXT, "state": TEXT, "applied": N, "steps": N, "checkpoint": REF|null}]}` |

For `import`, `ref` is an experiment's name and `workspace` is its parent. `undo` takes `s`, `g`, `r` and `v` refs; `restore` takes `c` and `v` refs. Undoing a revision reverses that revision's own change and merges it around what came later; restoring a revision puts the file back as that revision left it. Only a checkpoint's `restore` and an import take `paths`.

`PREVIEW` is `{"token": TEXT, "title": TEXT, "facts": [TEXT], "mounted": bool, "files": [PLANNED], "text": TEXT}`.

`PLANNED` is `{"path", "decision": "exact"|"review"|"merged"|"conflict"|"already-restored"|"missing-history", "note": TEXT, "added": N, "removed": N, "conflicts": N, "choices": [CHOICE], "default": CHOICE}`.

- `CHOICE` is `"keep"` (leave the file as it is), `"apply"` (the listed decision: the exact restore, the reviewed restore or the merge), or `"earlier"` (put the earlier state back over later changes; for an import, `"theirs"`).
- `choices` lists what `may_apply` could accept for the file. `default` is `"apply"` only for `exact`; otherwise `"keep"`.
- A preview changes nothing. `mounted: false` means `apply` would fail with `unmounted`.

`apply` sends the user's choices: a path in `select` takes `"apply"`, in `earlier` or `theirs` takes that, in `keep` is left alone. An `exact` file not in `keep` is applied. The server recomputes the plan; if `token` no longer matches, the error is `stale` and its `message` says so; the client asks for a new preview. `apply` is the user's approval at Amber's interface: a client sends it only after showing the preview that carried the token, on an explicit confirmation.

`APPLIED` is `{"restoration": "r<N>"|null, "checkpoint": REF|null, "applied": N, "total": N, "files": [{"path", "outcome": "restored"|"left", "reason": TEXT|null}], "lines": [TEXT]}`. When nothing was selected, nothing is changed: `restoration` is null and `applied` and `total` are 0.

Undoing a restoration (`preview` and `apply` with `kind: "undo"` and an `r` ref) reverses exactly what it applied: that is redo, and taking a restoration back.

### Checkpoints and sessions

| Method | Params | Result |
|---|---|---|
| `checkpoints.list` | | `{"checkpoints": [{"ref", "kind": TEXT, "name": TEXT|null, "time": TIME, "files": N, "complete": bool, "results": [RESULT]}]}` |
| `checkpoints.create` | `{"name"?}` | `{"ref", "complete": bool, "lines": [TEXT]}` |
| `checkpoints.rename` | `{"ref", "name"}` | `{}` |
| `checkpoints.delete` | `{"ref"}` | `{}` |
| `sessions.create` | `{"from": WHEN, "to"?: WHEN, "name", "process"?, "note"?}` | `{"ref"}` |
| `sessions.update` | `{"ref", "name"?, "note"?, "pinned"?: bool, "end"?: "completed"|"failed"}` | `{}` |
| `sessions.delete` | `{"ref"}` | `{}` |
| `proposals.dismiss` | `{"id": N}` | `{}` |

`WHEN` is what the commands take: `now`, `-15m`, `@SECONDS`, `HH:MM`, `YYYY-MM-DD HH:MM`.

### Experiments

| Method | Params | Result |
|---|---|---|
| `experiments.list` | | `{"experiments": [EXPERIMENT]}` |
| `experiments.new` | `{"name", "dir"?, "mountpoint"?}` | `{"experiment": EXPERIMENT, "lines": [TEXT]}` |
| `experiments.compare` | `{"names"?: [NAME]}` | `{"columns": [NAME], "rows": [{"label": TEXT, "cells": [TEXT]}], "files": [{"path", "cells": [TEXT]}]}` |
| `experiments.discard` | `{"name"}` | `{"lines": [TEXT]}` |

`EXPERIMENT` is `{"name", "dir", "mountpoint", "mounted": bool, "protection", "changed": N|null, "results": [RESULT]}`. An experiment's own timeline and review are the ordinary methods with `workspace` set to the experiment's name. `subject` and `diff` with `"ref": "experiment"` on the experiment describe everything it changed since its baseline.

### Coverage and privacy

| Method | Params | Result |
|---|---|---|
| `coverage` | | `{"places": [{"place": TEXT, "sight": "protected"|"partially observed"|"unregistered"|"unobserved", "notes": [TEXT]}]}`, as `amber coverage` prints them |
| `privacy` | | `{"revisions": N, "objects": N, "bytes": N, "state": PATH, "history_hidden": bool|null, "task_text": bool, "lines": [TEXT]}` |
| `privacy.set` | `{"task_text": bool}` | `{}` |
| `forget.preview` | `{"path"}` | `{"revisions": N, "checkpoints": N, "lines": [TEXT]}` |
| `forget` | `{"path"}` | `{"revisions": N, "objects": N, "bytes": N}` |
| `integrations.list` | | `{"integrations": [{"id": N, "name": TEXT, "capabilities": [TEXT], "connected": bool, "verified": bool}], "participants": [PARTICIPANT]}` |

`PARTICIPANT` is `{"id": TEXT, "label": TEXT, "kind": TEXT, "method": TEXT, "confidence": CONFIDENCE, "processes": [TEXT], "first_seen": TIME, "last_seen": TIME, "sessions": [REF], "revisions": N, "notes": [TEXT]}`. `label` is a profile's name, an integration's name or a process name, never an identity. `method` is `registered integration`, `observed process name`, `dedicated workspace`, `time window named by the user` or `none`.

## Rules for a client

1. Show protection, confidence and coverage exactly as given. Never derive them.
2. Never call `apply`, `forget`, `checkpoints.delete`, `sessions.delete`, `workspaces.remove` or `experiments.discard` without an explicit confirmation by the user for that one action.
3. Every restoration starts with `preview`. Show every file's decision and note before `apply`.
4. A version of the protocol that the client doesn't know ends the session with a message, not a guess.
