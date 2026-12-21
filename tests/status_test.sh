#!/bin/bash
# Drives the status view, activity, sessions, checkpoints, file history, checks, results and proposals
# against a real kernel FUSE mount, and checks what each command prints and how it exits.
#
# Needs Linux, /dev/fuse, python3, and CAP_SYS_ADMIN or fusermount3:
#   bazel test //tests:status_test --test_tag_filters=  or  tests/status_test.sh PATH/TO/amber
set -euo pipefail

amber=$(realpath "$1")
work=$(mktemp -d)
# The registry and the default state live under HOME, and the box is drawn for a UTF-8 terminal.
export HOME=$work/home XDG_STATE_HOME=$work/home/state LC_ALL=C.UTF-8
unset AMBER_UTC_OFFSET NO_COLOR
backing=$work/backing
mnt=$work/mnt
state=$work/state
mkdir -p "$HOME" "$backing/src" "$backing/.git" "$mnt"
printf 'ref: refs/heads/feature/status\n' > "$backing/.git/HEAD"
printf 'old\n' > "$backing/old.txt"

failures=0
check() {
    local name=$1
    shift
    if "$@"; then
        echo "ok   $name"
    else
        echo "FAIL $name"
        failures=$((failures + 1))
    fi
}

# What the last command printed, on both streams, and how it exited.
out=
code=0
# Runs amber on the scratch state directory.
run() {
    set +e
    out=$("$amber" "$@" --state "$state" 2>&1)
    code=$?
    set -e
}
# Runs amber in a directory, with no --state unless the arguments give one.
run_at() {
    local dir=$1
    shift
    set +e
    out=$(cd "$dir" && "$amber" "$@" 2>&1)
    code=$?
    set -e
}
has() { [[ $out == *"$1"* ]]; }
lacks() { [[ $out != *"$1"* ]]; }
exits() { [ "$code" -eq "$1" ]; }
# Whether a line of the output matches a pattern.
line() { grep -Eq -- "$1" <<<"$out"; }
# Waits until a command's output has `text`: a capture lands when its writer's last close is served.
wait_for() {
    local text=$1
    shift
    for _ in $(seq 50); do
        run "$@"
        has "$text" && return 0
        sleep 0.1
    done
    return 1
}

esc=$'\033'
bidi=$'\xe2\x80\xae'
# Whether the output is safe to show: no escape byte, no bidirectional override, and no line that a
# name's own newline began.
is_safe() { lacks "$esc" && lacks "$bidi" && ! grep -q '^line2' <<<"$out"; }
is_ascii() { [ -z "$(printf '%s' "$out" | LC_ALL=C tr -d '\n -~')" ]; }
# Runs a command as it is and with --ascii, and checks that neither prints anything raw.
safely() {
    local name=$1
    shift
    run "$@"
    check "$name prints no raw escape, override or injected line" is_safe
    run "$@" --ascii
    check "$name --ascii is pure ASCII" is_ascii
    check "$name --ascii prints nothing raw either" is_safe
}

daemon=
cleanup() {
    "$amber" unmount --mountpoint "$mnt" 2>/dev/null || fusermount3 -u -z "$mnt" 2>/dev/null || umount -l "$mnt" 2>/dev/null || true
    wait "$daemon" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

# A workspace that was never mounted has a standing to show, and no history.
mkdir -m 700 "$state"
run status --width 80
check "shows a workspace that was never mounted" has "never mounted"
check "says that it isn't recording" has "Not protected"
check "draws the box without an index" has "No recorded activity yet."
check "exits 3 for a workspace that was never mounted" exits 3
run activity
check "has no activity to list without an index" exits 1
rmdir "$state"

"$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground 2>"$work/daemon.log" &
daemon=$!
for _ in $(seq 50); do
    mountpoint -q "$mnt" && break
    sleep 0.1
done
check "it mounts" mountpoint -q "$mnt"
mountpoint -q "$mnt" || exit 1

# A whole second that began after the mount did, so a window from it starts while mounted.
sleep 1.1
began=$(date +%s)
bash -c "printf 'one\n' > '$mnt/src/a.txt'"
cp "$mnt/src/a.txt" "$mnt/src/b.txt"
sed -i 's/one/two/' "$mnt/src/a.txt"
python3 -c "open('$mnt/notes.txt', 'w').write('py\n')"
check "records what python3 wrote" wait_for "process python3 (observed)" activity
# And a whole second between those writes and the next.
sleep 1.1
middle=$(date +%s)
sleep 1.1
bash -c "printf 'late\n' > '$mnt/late.txt'"
check "records the later write" wait_for "captured" history late.txt

# The status view.
run status --width 80
check "status exits 0 when mounted and clean" exits 0
check "says that the working directory is protected" has "Working directory protected"
check "names the Git branch" has "feature/status"
check "draws a box" has "┌"
check "shows sed's group" line 'sed .* Tool activity .*\[g[0-9]+\]'
check "shows python3's group" line 'python3 .* Tool activity'
check "shows what a group changed" has "1 file changed"
check "says that a process name is an observation" has "attribution observed, not confirmed"
check "explains the review button" has "Review: amber review REF"
check "explains the checkpoint button" has "Create checkpoint: amber checkpoint create"
check "shows every entry by default" lacks "not shown here"
run status --width 80 --limit 1
check "limits the entries" has "more entries are not shown here; \`amber activity\` lists them."
check "shows one entry with --limit 1" test "$(grep -c 'attribution' <<<"$out")" = 1
run status --width 80 --all
check "shows everything with --all" lacks "not shown here"
run status --width 80 --days 1
check "takes --days" exits 0
run status --width 80 --utc-offset +02:00
check "names the zone that it shows times in" has "Today (UTC+02:00)"
run status --limit none
check "refuses a limit that isn't a number" exits 2
check "prints the usage for bad arguments" has "usage:"
run status --frobnicate
check "refuses an unknown option" exits 2
run status one two
check "refuses two workspace names" exits 2
run status
check "keeps the first version's status for --state alone" has "revisions: "
check "which says that it is mounted" has "mounted: yes"
check "and exits 0 with no gaps" exits 0

# Activity.
run activity
for name in bash cp sed python3; do
    check "labels $name as an observed process name" has "process $name (observed)"
done
check "lists activity under headers" line '^TIME +REF +WHO +WHAT +DETAIL$'
check "names the zone once" test "$(grep -c 'UTC' <<<"$out")" = 1
check "puts the newest entry first" test "$(sed -n 3p <<<"$out" | grep -c 'process bash')" = 1
sed_group=$(awk '/process sed \(observed\)/ { print $3; exit }' <<<"$out")
check "names sed's group" test "${sed_group:0:1}" = g
run activity --utc-offset -05:30
check "lists activity in the offset asked for" has "Times are in UTC-05:30."
run activity --limit 1
check "limits the activity" has "older entries are not shown"
check "to one row" test "$(wc -l <<<"$out")" = 4
run activity --until @0
check "has nothing before 1970" has "No recorded activity in that time."
run activity --since "@$((middle + 1))"
check "leaves out what is older than --since" lacks "process python3"
run activity --since soon
check "refuses a time that it can't read" exits 2
run activity --since -1h --until -2h
check "refuses an --until before --since" exits 1

# An automatic group.
run session show "$sed_group"
check "shows a group" exits 0
check "says that a group is automatic" has "automatic group"
check "labels the group's process name" has "who:         process sed (observed)"
check "claims no more than an observation for a group" has "attribution: observed, not confirmed"
check "lists what the group changed" line '^modified +src/a\.txt'
check "leaves other writers' files out of a group" lacks "notes.txt"

# Sessions over a time window.
run session create --from "@$began" --to "@$middle" --name "first batch" --note "three tools"
check "creates a session over a window" exits 0
check "says that a window claims nothing about who wrote" has "It claims nothing about who made the changes."
check "attributes a bare window to nobody" has "attribution: no writer observed"
check "covers a window inside a mount completely" has "coverage:    complete"
first=$(sed -n 's/^Created session \(s[0-9]*\) .*/\1/p' <<<"$out")
run session show "$first"
check "covers the revisions inside the window" bash -c "grep -q 'src/a.txt' <<<\"\$1\" && grep -q 'src/b.txt' <<<\"\$1\" && grep -q 'notes.txt' <<<\"\$1\"" _ "$out"
check "leaves out a revision after the window" lacks "late.txt"
check "tags a file that the window created" line '^created +notes\.txt'
check "shows the session's note" has "note:        three tools"
check "shows the session's kind" has "kind:        time window"
check "shows the session's window in its zone" line '^window: +[0-9-]+ [0-9:]+ to [0-9-]+ [0-9:]+ \(UTC\)$'
check "sums up the session" line '^[0-9]+ files changed . [0-9]+ revisions . on branch feature/status$'

run session create --from "@$((began - 3600))" --name "since before the mount"
check "reports partial coverage for a window that starts before the first mount" has "coverage:    partial"
check "and says why" has "it starts while nothing was mounted"
early=$(sed -n 's/^Created session \(s[0-9]*\) .*/\1/p' <<<"$out")
run session show "$early"
check "covers the later revision in a window that is still open at its end" has "late.txt"

run session create --from "@$began" --process sed --name "sed's work"
check "narrows a window to a process name" has "under the process name sed"
check "calls a named window observed" has "attribution: observed, not confirmed"
named=$(sed -n 's/^Created session \(s[0-9]*\) .*/\1/p' <<<"$out")
run session show "$named"
check "covers only that name's revisions" bash -c "grep -q 'src/a.txt' <<<\"\$1\" && ! grep -q 'notes.txt' <<<\"\$1\"" _ "$out"
check "labels the session's process name" has "who:         process sed (observed)"

run session list
before=$out
check "lists the sessions" bash -c "grep -q 'first batch' <<<\"\$1\" && grep -q 'since before the mount' <<<\"\$1\" && grep -q \"sed's work\" <<<\"\$1\"" _ "$out"
run session create --from now --to -1h --name backwards
check "refuses a window that ends before it starts" exits 1
run session create --name "no start"
check "needs --from" exits 2
run session create --from now
check "needs --name" exits 2
run session create --from now --name long --process a-name-longer-than-procfs-gives
check "refuses a process name longer than procfs gives" exits 1
run session show s999
check "fails for an unknown session" exits 1
check "and names it" has "no session s999"
run session rename s999 nothing
check "fails to rename an unknown session" exits 1
run session pin "$sed_group"
check "refuses to pin an automatic group" exits 1
run session delete c1
check "refuses a checkpoint where a session goes" exits 1
run session end nonsense
check "refuses a word that isn't a reference" exits 1
run session rename "$first"
check "needs a new name" exits 2
run session frobnicate
check "refuses an unknown session command" exits 2
run session
check "needs a session command" exits 2
run session list
check "changes nothing when it refuses" test "$out" = "$before"

run session rename "$first" "morning batch"
check "renames a session" exits 0
run session note "$first" "reviewed by hand"
check "sets a session's note" exits 0
run session pin "$first"
check "pins a session" has "retention keeps its revisions"
run session show "$first"
check "shows the new name" has "morning batch"
check "shows the new note" has "note:        reviewed by hand"
check "shows that it is pinned" has "pinned:      yes"
run session list
check "lists that it is pinned" line "^$first .*, pinned +morning batch$"
run session unpin "$first"
run session show "$first"
check "unpins a session" has "pinned:      no"
run session end "$named" --failed
check "ends a session as failed" exits 0
run session show "$named"
check "shows the failure" has "outcome:     failed"
run session end "$early"
run session show "$early"
check "ends a session as completed" has "outcome:     completed"
run session delete "$named"
check "deletes a session" exits 0
check "says that the history stays" has "The history itself stays"
run session list
check "no longer lists a deleted session" lacks "sed's work"
run history src/a.txt
check "keeps the revisions of a deleted session" has "process sed (observed)"

# One file's history.
check "lists a file's revisions" line '^v[0-9]+ +[0-9-]+ [0-9:]+ +captured +[0-9]+ B +process bash \(observed\) +feature/status$'
check "says where a rename came from" has "moved here from src/sed"
check "puts the newest revision first" test "$(sed -n 3p <<<"$out" | grep -c 'process sed')" = 1
check "names the path and the zone" has "History of src/a.txt, newest first. Times are in UTC."
run history "$mnt/src/a.txt"
check "takes a path through the mountpoint" has "History of src/a.txt"
run history "$backing/src/b.txt"
check "takes a path in the backing directory" has "History of src/b.txt"
check "labels cp as an observed process name" has "process cp (observed)"
run_at "$mnt/src" history a.txt --state "$state"
check "takes a path from the current directory" has "History of src/a.txt"
run_at "$mnt/src" history src/b.txt --state "$state"
check "falls back to the workspace's root" has "History of src/b.txt"
run history src/a.txt --limit 1
check "limits the revisions" has "older revisions are not shown"
run history missing.txt
check "fails for a file with no history" exits 1
check "and says that nothing is recorded" has "nothing is recorded for missing.txt"
run history /etc/hostname
check "fails for a path outside the workspace" exits 1
run history
check "needs a path" exits 2

# Checkpoints.
run checkpoint create "before the refactor"
check "creates a checkpoint" exits 0
check "prints the daemon's reply" has "complete: yes"
point=c$(sed -n 's/^checkpoint: //p' <<<"$out")
check "names the new checkpoint" has "Created checkpoint $point."
run checkpoint list
check "lists the checkpoint" line "^$point +[0-9-]+ [0-9:]+ +manual +before the refactor +[0-9]+ +complete$"
run checkpoint show "$point"
check "shows a checkpoint's facts" has "kind:        manual"
check "says that it is complete" has "held:        complete"
check "shows what it holds" line '^present +src/a\.txt$'
check "holds the file that was there before the first mount" line '^present +old\.txt$'
run checkpoint show "$point" --limit 1
check "limits a checkpoint's files" has "more files are not shown"
run checkpoint rename "$point" "renamed point"
check "renames a checkpoint" exits 0
run checkpoint list
check "lists the new name" has "renamed point"
check "and not the old one" lacks "before the refactor"
run checkpoint create
check "creates a checkpoint with no name" exits 0
second=c$(sed -n 's/^checkpoint: //p' <<<"$out")
run checkpoint delete "$second"
check "deletes a checkpoint" exits 0
run checkpoint list
check "no longer lists a deleted checkpoint" bash -c "! grep -q '^$second ' <<<\"\$1\"" _ "$out"
before=$out
run checkpoint show c999
check "fails for an unknown checkpoint" exits 1
run checkpoint delete c999
check "fails to delete an unknown checkpoint" exits 1
run checkpoint rename c999 nothing
check "fails to rename an unknown checkpoint" exits 1
run checkpoint show "$first"
check "refuses a session where a checkpoint goes" exits 1
run checkpoint show
check "needs a checkpoint" exits 2
run checkpoint
check "needs a checkpoint command" exits 2
run status --width 80
check "stays clean after checkpoints" exits 0
check "shows a checkpoint in the status view" line "renamed point .*\[$point\]"

# Results.
run result tests
check "needs --pass or --fail" exits 2
run result tests --pass --fail
check "refuses both --pass and --fail" exits 2
run result tests --fail --checkpoint
check "refuses a checkpoint of failing tests" exits 2
run result tests --pass --checkpoint --session s999
check "refuses a result for an unknown session" exits 1
run result benchmark --name parse
check "needs a benchmark's value" exits 2
run result benchmark --name parse --value 1 --pass
check "refuses --pass for a benchmark" exits 2
run result lint --pass
check "refuses an unknown kind of result" exits 2
run checkpoint list
check "leaves no checkpoint behind a refused result" test "$out" = "$before"
run result tests --pass --checkpoint --name "unit suite" --summary "41 passed" --session "$first"
check "records passing tests with a checkpoint" exits 0
check "says what it recorded" has "Recorded that the tests passed, for $first."
check "names the checkpoint" has "holds the files as they were then"
run status --width 80
check "titles the checkpoint as passing tests" line 'All tests passed .*\[c[0-9]+\]'
check "shows the result's name" has "unit suite"
check "stays clean after a result" exits 0
run checkpoint list
check "lists the checkpoint's kind" line 'tests passed +unit suite'
run result tests --fail --summary "2 broke"
check "records failing tests" exits 0
run result benchmark --name parse --value "12 ms"
check "records a benchmark" has "Recorded the benchmark parse: 12 ms."
run status --width 80
check "shows failing tests" has "Tests failed"
check "shows their summary" has "2 broke"
check "shows the benchmark" has "parse: 12 ms"

# A registered session, a result that an integration reports, and proposals. No command of amber's
# registers an integration yet, so this speaks the control protocol as one would. The kernel names
# python3 as the peer, and the daemon ties what that process writes to its session.
run proposals
check "lists no proposals when there are none" has "No open proposals."
check "and exits 0" exits 0
cat > "$work/agent.py" <<'PY'
import os, socket, sys

state, mnt, name, note = sys.argv[1:5]
PLAIN = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._/-+:=,@~"

def word(text):
    if not text:
        return b"%e"
    return b"".join(bytes([c]) if c in PLAIN else b"%%%02x" % c for c in os.fsencode(text))

def ask(verb, *words):
    # The socket's path may be longer than an address holds, so reach it through a descriptor.
    fd = os.open(state, os.O_RDONLY | os.O_DIRECTORY)
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.connect("/proc/self/fd/%d/control" % fd)
        s.sendall(b"amber2 0 " + verb.encode() + b"".join(b" " + word(w) for w in words) + b"\n")
        reply = b""
        while True:
            chunk = s.recv(65536)
            if not chunk:
                break
            reply += chunk
    os.close(fd)
    lines = reply.decode("utf-8", "replace").splitlines()
    if not lines or lines[-1] != "end 0":
        sys.exit("refused: %s %r" % (verb, lines))
    return dict(line.split(": ", 1) for line in lines[:-1] if ": " in line)

token = ask("adapter-register", name, "task.started,task.completed,test.result,restore.propose")["token"]
session = ask("session-register", token, "Refactor the parser", "make it faster", "")["session"]
with open(os.path.join(mnt, "agent.txt"), "w") as f:
    f.write("by the agent\n")
ask("result", "tests", "pass", "agent suite", "", "all green", session, "", token)
ask("proposal", "s" + session, note, token)
ask("proposal", "c1", "from a tool", "")
print(session)
PY
registered=s$(python3 "$work/agent.py" "$state" "$mnt" acme-agent "undo my own work")
check "registers a session over the control socket" test "$registered" != s
check "records what the registered process wrote" wait_for "captured" history agent.txt
check "labels a revision that the daemon tied to a session" line "session $registered, process python3 \\(observed\\) +feature/status\$"
run session show "$registered"
check "shows a registered session" has "kind:        registered by an integration"
check "names its integration" has "who:         integration acme-agent"
check "shows its task" has "task:        make it faster"
check "shows that it is open" has "still open"
check "confirms what the daemon tied to a registered session" has "attribution: confirmed"
check "lists the file that the session wrote" line '^created +agent\.txt'
run session list
check "lists a registered session as in progress" line "^$registered .* open +registered by an integration +integration acme-agent +in progress +Refactor the parser\$"
run activity
check "lists a registered session under its integration" line " $registered +integration acme-agent +Refactor the parser "
check "lists an integration's result under its name" line ' - +integration acme-agent +All tests passed +agent suite$'
run status --width 80
check "shows a registered session in the status view" line "acme-agent .* Refactor the parser .*\[$registered\]"
check "stays clean with a registered session" exits 0
run session end "$registered"
check "ends a registered session" exits 0
run session show "$registered"
check "shows how it ended" has "outcome:     completed"
run session end "$registered"
check "refuses to end a registered session twice" exits 1

run proposals
check "lists an integration's proposal under its name" line "^[0-9]+ +[0-9-]+ [0-9:]+ +acme-agent +$registered +undo my own work\$"
check "lists a tool's proposal" line '^[0-9]+ +[0-9-]+ [0-9:]+ +tool +c1 +from a tool$'
check "says that a proposal changes nothing" has "Nothing changes until you review and apply one."
proposed=$(awk '/acme-agent/ { print $1; exit }' <<<"$out")
run proposal dismiss "$proposed"
check "dismisses a proposal" exits 0
check "says that nothing was changed" has "Nothing was changed."
run proposals
check "no longer lists a dismissed proposal" lacks "undo my own work"
check "still lists the other" has "from a tool"
run proposal dismiss "$proposed"
check "fails to dismiss a proposal twice" exits 1
run proposal dismiss 999
check "fails to dismiss an unknown proposal" exits 1
run proposal dismiss many
check "needs a proposal's number" exits 2
run proposal accept 1
check "only dismisses proposals" exits 2

# Checks, while nothing changed outside the mount.
run check
check "finds nothing changed outside the mount" has "changed outside the mount: 0"
check "and exits 0" exits 0
run check --full
check "checks every file's bytes" exits 0
run check everything
check "takes no argument" exits 2

# Names that would tell a terminal what to do: an escape sequence, a newline and an override.
hostile_escape="evil${esc}[31mred.txt"
hostile_line=$'line1\nline2.txt'
hostile_bidi="gpj${bidi}exe.txt"
hostile_name="n${esc}]0;owned${esc}\\ame${bidi}"
hostile_began=$(date +%s)
bash -c 'for name in "$@"; do printf x > "$name"; done' _ "$mnt/$hostile_escape" "$mnt/$hostile_line" "$mnt/$hostile_bidi" "$mnt/café.txt"
check "records the hostile names" wait_for "captured" history "$hostile_bidi"
run session create --from "@$hostile_began" --name "$hostile_name" --note $'note\nline2 of the note'
check "creates a session with a hostile name safely" is_safe
hostile=$(sed -n 's/^Created session \(s[0-9]*\) .*/\1/p' <<<"$out")
run checkpoint create "$hostile_name"
check "creates a checkpoint with a hostile name safely" is_safe
hostile_point=c$(sed -n 's/^checkpoint: //p' <<<"$out")
run result tests --fail --name "$hostile_name" --summary $'summary\nline2 of the summary'
check "records a result with a hostile name safely" is_safe
hostile_agent=s$(python3 "$work/agent.py" "$state" "$mnt" "$hostile_name" $'note\nline2 of the note')
check "registers an integration with a hostile name" test "$hostile_agent" != s
run session show "$hostile"
check "shows an escape byte as text" has 'evil\u{1b}[31mred.txt'
check "shows a newline as text" has 'line1\u{a}line2.txt'
check "shows an override as text" has 'gpj\u{202e}exe.txt'
check "leaves an ordinary name as it is" has "café.txt"
run session show "$hostile" --ascii
check "writes a name past ASCII as an escape with --ascii" has 'caf\u{e9}.txt'
run status --width 80 --ascii
check "draws the box in ASCII" has "+----"
safely "status" status --width 80 --all
safely "a narrow status" status --width 44 --all
safely "activity" activity
safely "session list" session list
safely "session show" session show "$hostile"
safely "a registered session" session show "$hostile_agent"
safely "session rename" session rename "$hostile" "$hostile_name again"
safely "checkpoint list" checkpoint list
safely "checkpoint show" checkpoint show "$hostile_point"
safely "checkpoint rename" checkpoint rename "$hostile_point" "$hostile_name again"
safely "history of an escape" history "$hostile_escape"
safely "history of a newline" history "$hostile_line"
safely "history of an override" history "$mnt/$hostile_bidi"
safely "check" check
safely "proposals" proposals
safely "an unknown path" history "nope${esc}[31m${bidi}é"
safely "an unknown reference" session show "s1${esc}[31m${bidi}é"
safely "an unknown option" activity "--${esc}[31m${bidi}é"
safely "an unknown session command" session "é${esc}[31m${bidi}"

# A file edited in the backing directory, past the mount.
printf 'sneaky\n' >> "$backing/src/b.txt"
run check
check "finds a file changed outside the mount" has "changed outside the mount: 1"
check "names the file" has "changed: src/b.txt"
check "exits 3 for a change outside the mount" exits 3
run status --width 80
check "says that protection is degraded" has "Protection degraded"
check "no longer says that the directory is protected" lacks "Working directory protected"
check "says why" has "changed outside the mount since it was mounted"
check "shows an entry for the change" line '! Changed outside the mount'
check "status exits 3 when degraded" exits 3
run activity
check "lists the change outside the mount" line ' - +- +Changed outside the mount '
run history src/b.txt
check "labels the revision as from outside the mount" line '^v[0-9]+ .* captured +[0-9]+ B +outside the mount +feature/status when found$'
run session show "$first"
check "counts the outside change against the session's coverage" has "coverage:    partial"
check "and says so" has "changed outside the mount during it"

# Unmounted: the status says so, and what needs no daemon still runs, under the state lock.
"$amber" unmount --mountpoint "$mnt" || true
wait "$daemon" || true
check "unmounts" bash -c "! mountpoint -q '$mnt'"
run status --width 80
check "status exits 3 when unmounted" exits 3
check "says that nothing is being recorded" has "Not protected: changes are not being recorded"
check "says that it isn't mounted" has "not mounted"
check "doesn't say that the directory is protected" lacks "Working directory protected"
check "still shows the history" has "Changed outside the mount"
run status
check "keeps the first version's status when unmounted" has "mounted: no"
run session create --from -1m --name "made offline"
check "creates a session with nothing mounted" exits 0
run session rename "$first" "renamed offline"
run session list
check "lists and renames with nothing mounted" bash -c "grep -q 'made offline' <<<\"\$1\" && grep -q 'renamed offline' <<<\"\$1\"" _ "$out"
run checkpoint create "offline point"
check "creates a checkpoint with nothing mounted" exits 0
run result tests --pass --checkpoint --session "$first" --name "offline suite"
check "records a result and its checkpoint with nothing mounted" exits 0
run checkpoint list
check "lists the offline checkpoints" bash -c "grep -q 'offline point' <<<\"\$1\" && grep -q 'offline suite' <<<\"\$1\"" _ "$out"
run check
check "checks with nothing mounted" exits 0
# A file with a second link can't be recorded, so a checkpoint can't hold it.
ln "$backing/src/a.txt" "$backing/src/hard.txt"
run checkpoint create "with a hard link"
check "says that a checkpoint is incomplete" has "which is incomplete"
partial=c$(sed -n 's/^checkpoint: //p' <<<"$out")
run checkpoint list
check "lists how many files a checkpoint couldn't hold" line "^$partial .* with a hard link +[0-9]+ +2 files not held\$"
run checkpoint show "$partial"
check "shows a file that a checkpoint couldn't hold, and why" line '^not held +src/hard\.txt +not a single-link regular file$'
check "and how many" has "held:        2 files not held"
rm "$backing/src/hard.txt"
run history src/a.txt
check "reads a file's history with nothing mounted" exits 0
check "leaves the backing directory's files as they are" test "$(cat "$backing/src/a.txt")" = two

# The branch, from Git's own files: a detached commit, and a worktree whose `.git` is a file.
printf '0123456789abcdef0123456789abcdef01234567\n' > "$backing/.git/HEAD"
run status --width 80
check "shows the start of a detached commit" has " 0123456789ab "
rm -r "$backing/.git"
mkdir "$work/gitdir"
printf 'ref: refs/heads/linked\n' > "$work/gitdir/HEAD"
printf 'gitdir: %s\n' "$work/gitdir" > "$backing/.git"
run status --width 80
check "follows a .git file to its Git directory" has " linked "
rm "$backing/.git"
run status --width 80
check "shows no branch outside a Git work tree" line 'AMBER +/'

# A registered workspace is found by its name and by the current directory. The registry's words
# are escaped, so this part needs a scratch path of plain characters.
if [[ $work =~ ^[A-Za-z0-9._/-]+$ ]]; then
    mkdir -p "$XDG_STATE_HOME/amber"
    printf 'amber-registry 1\nworkspace demo %s %s %s\n' "$backing" "$mnt" "$state" > "$XDG_STATE_HOME/amber/workspaces"
    run_at "$work" status demo --width 80
    check "finds a workspace by its name" line 'AMBER .* demo '
    check "exits 3 for a registered workspace that isn't mounted" exits 3
    run_at "$backing/src" session list
    check "finds a workspace by the current directory" has "renamed offline"
    run_at "$backing/src" history a.txt
    check "reads a path from the current directory in a registered workspace" has "History of src/a.txt"
    run_at "$work" status nosuch
    check "fails for a workspace that isn't registered" exits 1
    # An experiment's own workspace: everything in it is the experiment's, whoever wrote it.
    printf 'workspace trial %s %s %s parent=demo\n' "$backing" "$mnt" "$state" >> "$XDG_STATE_HOME/amber/workspaces"
    run_at "$work" session show "$sed_group" --workspace trial
    check "confirms a group in an experiment's own workspace" has "attribution: confirmed"
    check "and still calls the process name an observation" has "who:         process sed (observed)"
    run_at "$work" session show "$sed_group" --workspace demo
    check "but not in the workspace that it was made from" has "attribution: observed, not confirmed"
    run_at "$work" session create --from -1m --name "in the experiment" --workspace trial
    check "says why a window in an experiment's workspace is confirmed" has "an experiment's own"
    check "and makes no claim that it then contradicts" lacks "claims nothing"
else
    echo "skip the registry checks: $work has characters that the registry escapes"
fi

echo "$failures failed"
[ "$failures" -eq 0 ]
