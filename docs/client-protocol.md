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
| `overview` | | `OVERVIEW` |
| `status` | `{"days"?: N, "limit"?: N, "filter"?: FILTER}` (default: every day, 200 entries) | `{"workspace": WORKSPACE, "entries": [ENTRY], "proposals": [PROPOSAL]}` |
| `subject` | `{"ref"}` | `SUBJECT` |
| `revisions` | `{"ref"}`, an `s` or `g` ref | `{"revisions": [REVISION]}`, oldest first: each change of the session or group |
| `diff` | `{"ref", "path"}`, or `{"path", "from": END, "to": END}` | `DIFF` |
| `history` | `{"path", "limit"?: N, "follow"?: bool}` (default 50), newest first | `{"revisions": [REVISION]}` |
| `export` | `{"ref", "to": PATH, "format"?: "content"\|"patch"}` | `{"bytes": N, "lines": [TEXT]}` |
| `check` | `{"full"?: bool}` | `{"lines": [TEXT], "changed": N}` |

`OVERVIEW` is `{"workspace": WORKSPACE, "branches": [BRANCH], "applications": [{"label": TEXT, "connected": bool|null, "last_seen": TIME}], "recent": {"since": TIME, "modified": N, "created": N, "deleted": N}, "storage": {"logical": N, "physical": N}, "exclusions": [TEXT]}`. `applications` are the participants seen in the last day, newest first, and every connected integration; `connected` is null for one that is only an observed process name. `recent` counts files changed in the last day. `logical` is the bytes of every recorded version, `physical` what the object store holds for them. `exclusions` are the patterns in effect that keep files out of history: the built-in rules first, then editors' temporary names (`*.tmp`, `.#*`, `4913`), then the lines of `.amberignore` as the file reads now. A mount reads `.amberignore` when it starts, so an edit since then takes effect at the next mount. `branches` are the branches that history has changes on, most recent first: what a branch filter can offer.

`FILTER` is `{"participant"?: "p<N>", "application"?: TEXT, "session"?: REF, "path"?: PATH, "change"?: "created"|"modified"|"deleted"|"renamed", "confidence"?: CONFIDENCE, "coverage"?: COVERAGE, "result"?: "passed"|"failed", "branch"?: TEXT, "from"?: WHEN, "to"?: WHEN}`. An entry is listed when it matches every field given: `path` is a file, or a directory and everything under it; `application` is a participant's label; `result` keeps entries with a recorded result of that outcome. `branch` keeps entries with a change or a checkpoint recorded on that branch.

`ENTRY` is `{"ref": REF|null, "kind": "session"|"group"|"checkpoint"|"restoration"|"external"|"first-record"|"result"|"gap", "time": TIME, "who": TEXT, "title": TEXT, "summary": TEXT, "confidence": CONFIDENCE|null, "coverage": COVERAGE|null, "in_progress": bool, "branches": [BRANCH], "lines": [TEXT], "actions": [ACTION]}`, newest first.

- `BRANCH` is the Git branch that the workspace's `HEAD` named when Amber recorded a change or took a checkpoint, or `detached:` and the start of the commit when `HEAD` named none. It is escaped like a path. `branches` lists each one that an entry's changes were recorded on, and is empty where none was recorded: no Git repository, or history from before Amber recorded it. For a change found outside the mount it is the branch when Amber found it. A checkout's own writes are recorded on the branch it left.

- `who` is a label ("You", a process name, an integration's name), never an identity.
- `CONFIDENCE` is `"confirmed"`, `"observed"`, `"mixed"` or `"unattributed"`. `COVERAGE` is `"complete"`, `"partial"` or `"none"`.
- `ACTION` is one of `"review"`, `"diff"`, `"undo"`, `"restore"`. A client offers only the listed actions.

`PROPOSAL` is `{"id": N, "ref": REF, "note": TEXT|null, "by": TEXT}`.

`SUBJECT` is `{"ref", "kind": "session"|"group"|"checkpoint"|"restoration"|"revision"|"experiment", "title", "who", "from": TIME, "to": TIME|null, "confidence": CONFIDENCE|null, "coverage": COVERAGE|null, "notes": [TEXT], "files": [FILE], "results": [RESULT], "pinned": bool|null}`. `confidence` is null for a checkpoint, a restoration and a revision; `coverage` is null for a restoration and a revision, and for a checkpoint says whether it is complete. `pinned` is a session's alone. A session's or group's `SUBJECT` also has `"counts": {"modified": N, "created": N, "deleted": N, "revisions": N}` and `"attribution": {"confirmed": N, "observed": N, "mixed": N, "unattributed": N}`, the files by the confidence of their changes. How many files would restore exactly, merge or conflict is what `preview` answers.

- `FILE` is `{"path", "change": "created"|"modified"|"deleted", "added": N, "removed": N, "revisions": N, "outside": bool, "writers": [TEXT], "confidence": CONFIDENCE|null, "renamed_from": PATH|null}`.
- `RESULT` is `{"kind": "tests"|"benchmark", "passed": bool|null, "name": TEXT|null, "value": TEXT|null, "summary": TEXT|null, "time": TIME}`.

`DIFF` is `{"path", "before": SIDE, "after": SIDE, "hunks": [HUNK]}`.

- `SIDE` is `{"state": "absent"|"present"|"unknown", "text": TEXT|null, "binary": bool, "bytes": N}`. `text` is null for binary content, unknown content, and content over 1 MiB.
- `HUNK` is `{"before_start": N, "after_start": N, "lines": [{"kind": " "|"-"|"+", "text": TEXT}]}`: up to 3 equal lines around each change, starts numbered as `diff -u` numbers them. A line's `text` has no newline.
- For a session or group, `before` is what the file held before its first change there and `after` what its last change left. For a checkpoint, `before` is the checkpoint and `after` the file now. For a revision, its own two sides.

`REVISION` is `{"ref": "v<N>", "path": PATH, "time": TIME, "what": TEXT, "bytes": N|null, "writer": TEXT, "session": REF|null, "outside": bool, "held": bool, "renamed_from": PATH|null, "branch": BRANCH|null}`. With `follow`, `history` also lists what was recorded, before a rename, under the name the file was renamed from; each revision's `path` says which name it was recorded under. Every revision that `history` lists without `follow` is listed with it: a save that renames a temporary file over the path hides nothing that the path held before.

`END` names one side of a comparison of `path`: `"v<N>"` (what that revision left), `"before:v<N>"` (what it replaced), `"c<N>"` (the checkpoint's version), `"start:s<N>"` (what the file held when the session began), `"current"` (the file now), or `{"text": TEXT}` (content the client supplies, such as Git's version of the file). A revision named in an `END` may be one recorded under an earlier name of the file.

`export` writes a new file outside every workspace. With `content` (the default), `ref` is a `v` ref and the file is what that revision left. With `patch`, `ref` is an `s`, `g`, `c` or `v` ref, or `"experiment"`, and the file is its changes as a unified diff that `git apply` takes; a binary file's change, or one whose content history no longer holds, is named in a `# not carried: PATH (why)` line before the first file's diff, which `git apply` passes over, and in `lines`, and is not carried. `export` is `refused` if `to` exists, isn't absolute, or is inside a workspace's backing directory, mountpoint or state.

### Restoration

| Method | Params | Result |
|---|---|---|
| `preview` | `{"kind": "undo"|"restore"|"import", "ref", "paths"?: [PATH], "hunks"?: [N], "base_token"?: TEXT}` | `PREVIEW` |
| `preview.file` | `{"kind", "ref", "paths"?, "hunks"?, "base_token"?, "token", "path"}` | `DETAIL` |
| `apply` | `{"kind", "ref", "paths"?, "hunks"?, "base_token"?, "token", "select"?: [PATH], "earlier"?: [PATH], "theirs"?: [PATH], "keep"?: [PATH], "edited"?: {PATH: TEXT}}` | `APPLIED`, or error `stale` |
| `restores.list` | | `{"restorations": [{"ref": "r<N>", "time": TIME, "kind": TEXT, "source": TEXT, "state": TEXT, "applied": N, "steps": N, "checkpoint": REF|null}]}` |

For `import`, `ref` is an experiment's name and `workspace` is its parent. `undo` takes `s`, `g`, `r` and `v` refs; `restore` takes `c` and `v` refs. Undoing a revision reverses that revision's own change and merges it around what came later; restoring a revision puts the file back as that revision left it. Only a checkpoint's `restore` and an import take `paths`.

`PREVIEW` is `{"token": TEXT, "title": TEXT, "facts": [TEXT], "mounted": bool, "files": [PLANNED], "text": TEXT}`.

`PLANNED` is `{"path", "decision": "exact"|"review"|"merged"|"conflict"|"already-restored"|"missing-history", "note": TEXT, "added": N, "removed": N, "conflicts": N, "choices": [CHOICE], "default": CHOICE}`.

- `CHOICE` is `"keep"` (leave the file as it is), `"apply"` (the listed decision: the exact restore, the reviewed restore or the merge), `"earlier"` (put the earlier state back over later changes; for an import, `"theirs"`), or `"edited"` (the user's own text for the file, offered for a `merged` or `conflict` file whose three versions are text).
- `choices` lists what `may_apply` could accept for the file. `default` is `"apply"` only for `exact`; otherwise `"keep"`.
- A preview changes nothing. `mounted: false` means `apply` would fail with `unmounted`.

The restore of a `v` ref can take part of the change. Its `PLANNED` has `"hunks": [HUNK]`: the changes from the file now to that revision, numbered from 0. To select hunks, send `preview` with `hunks` and the whole-file preview token as `base_token`. The result has its own `token`. Include the same `hunks` and `base_token` in partial `preview.file` and `apply` requests. All `preview.file` requests also require the displayed plan’s `token`. A stale token requires a fresh preview and fresh choices.

`DETAIL` is `{"path", "decision", "note", "before": SIDE, "after": SIDE, "current": SIDE, "proposed": SIDE|null, "marked": TEXT|null, "conflicts": N}`: the three versions that the plan weighs for one of its files, and what it would write. For an undo, `before` is the file before the changes being undone and `after` what they left; for an import, `before` is the experiment's baseline and `after` the experiment's version; `current` is the file now. `proposed` is the planned result, null for a conflict. `marked` is the merge as text with each overlap between `<<<<<<<`, `=======` and `>>>>>>>` lines (the file now first, the restored side second), null when a version isn't text: it is where a user starts an edit.

`apply` sends the user's choices: a path in `select` takes `"apply"`, in `earlier` or `theirs` takes that, in `keep` is left alone, and a path in `edited` is written with the text given there, which the user wrote or approved in the client's editor. The token covers the versions that the edit was made against, not the edit: it is the user's own content, guarded like every other step and recorded in the restoration. An `exact` file not in `keep` is applied. The server recomputes the plan; if `token` no longer matches, the error is `stale` and its `message` says so; the client asks for a new preview. `apply` is the user's approval at Amber's interface: a client sends it only after showing the preview that carried the token, on an explicit confirmation.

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
| `experiments.new` | `{"name", "dir"?, "mountpoint"?, "from"?: "c<N>", "overlay"?: bool, "application"?: TEXT}` | `{"experiment": EXPERIMENT, "lines": [TEXT]}` |
| `experiments.compare` | `{"names"?: [NAME]}` | `{"columns": [NAME], "rows": [{"label": TEXT, "cells": [TEXT]}], "files": [{"path", "cells": [TEXT]}]}` |
| `experiments.discard` | `{"name"}` | `{"lines": [TEXT]}` |

`EXPERIMENT` is `{"name", "dir", "mountpoint", "mounted": bool, "protection", "application": TEXT|null, "started": TIME|null, "changed": N|null, "results": [RESULT]}`.

`experiments.discard` requires the matching parent workspace. It drops the registration and retains both files and history.

An experiment starts from the workspace's files as they are, uncommitted changes included, or with `from` from a checkpoint. `dir` may be a directory that already holds files, such as a Git worktree that the client made with `git worktree add`; it is then registered as it is. With `overlay`, the starting checkpoint's files are also written over such a directory, which must be a Git worktree of the workspace's repository; files there that the checkpoint doesn't have are left, and `lines` names them. `application` is the label of the application the user means to open it in. An experiment's own timeline and review are the ordinary methods with `workspace` set to the experiment's name. `subject` and `diff` with `"ref": "experiment"` on the experiment describe everything it changed since its baseline.

### Coverage and privacy

| Method | Params | Result |
|---|---|---|
| `coverage` | | `{"places": [{"place": TEXT, "sight": "protected"|"partially observed"|"unregistered"|"unobserved", "notes": [TEXT]}]}`, as `amber coverage` prints them |
| `privacy` | | `{"revisions": N, "objects": N, "bytes": N, "state": PATH, "history_hidden": bool|null, "task_text": bool, "lines": [TEXT]}` |
| `privacy.set` | `{"task_text": bool}` | `{}` |
| `forget.preview` | `{"path"}` | `{"token": TEXT, "revisions": N, "checkpoints": N, "lines": [TEXT]}` |
| `forget` | `{"path", "token"}` | `{"revisions": N, "objects": N, "bytes": N}` |
| `integrations.list` | | `{"integrations": [{"id": N, "name": TEXT, "capabilities": [TEXT], "connected": bool, "verified": bool}], "participants": [PARTICIPANT]}` |

`forget` requires the token from `forget.preview`. If the file or its history changed, review again before confirming.

`PARTICIPANT` is `{"id": TEXT, "label": TEXT, "kind": TEXT, "method": TEXT, "confidence": CONFIDENCE, "processes": [TEXT], "first_seen": TIME, "last_seen": TIME, "sessions": [REF], "revisions": N, "notes": [TEXT]}`. `label` is a profile's name, an integration's name or a process name, never an identity. `kind` is the type that an application profile gives, and empty when no profile names the participant. `method` is `registered integration`, `observed process name`, `dedicated workspace`, `time window named by the user` or `none`.

## Rules for a client

1. Show protection, confidence and coverage exactly as given. Never derive them.
2. Never call `apply`, `forget`, `checkpoints.delete`, `sessions.delete`, `workspaces.remove` or `experiments.discard` without an explicit confirmation by the user for that one action. Never send `edited` text that the user hasn't seen in full.
3. Every restoration starts with `preview`. Show every file's decision and note before `apply`.
4. Run Git only to read (`git status`, `git show`), and to make a worktree the user asked for. Leave the index, commits, branches and remotes to the user.
5. A version of the protocol that the client doesn't know ends the session with a message, not a guess.
