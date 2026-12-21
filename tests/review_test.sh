#!/bin/bash
# Review, undo, restore and experiments on real kernel mounts: the format upgrade, guarded
# restorations and what stops them, restorations that die half-way, changes made outside the mount,
# checkpoints and retention, experiments, registered sessions, and the acceptance scenario of
# docs/amber.md as far as a command line can drive it.
#
# Needs Linux, /dev/fuse, python3 and either CAP_SYS_ADMIN or fusermount3:
#   bazel test //tests:review_test --test_tag_filters=   or   tests/review_test.sh PATH/TO/amber
set -euo pipefail

amber=$(realpath "$1")
fixtures=$(dirname "$(realpath "$0")")/fixtures
work=$(mktemp -d)
export HOME=$work/home XDG_STATE_HOME=$work/home/state XDG_DATA_HOME=$work/home/data
unset AMBER_UTC_OFFSET XDG_CONFIG_HOME
mkdir -p "$HOME"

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
# says TEXT COMMAND...: the command's output has TEXT, whatever its exit status.
says() {
    local text=$1 output
    shift
    output=$("$@" 2>&1) || true
    [[ $output == *"$text"* ]]
}
lacks() {
    local text=$1 output
    shift
    output=$("$@" 2>&1) || true
    [[ $output != *"$text"* ]]
}
# exits N COMMAND...: the command's exit status is N.
exits() {
    local want=$1 got=0
    shift
    "$@" > /dev/null 2>&1 || got=$?
    [[ $got == "$want" ]]
}
holds() {
    [[ $(cat "$1" 2>/dev/null) == "$2" ]]
}
# revisions_of STATE PATH: how many revisions the index holds of a path.
revisions_of() {
    python3 -c 'import sqlite3, sys
db = sqlite3.connect("file:" + sys.argv[1] + "/amber.db?mode=ro", uri=True)
print(db.execute("SELECT count(*) FROM revisions WHERE path = ?", (sys.argv[2].encode(),)).fetchone()[0])' "$1" "$2"
}
token() {
    grep -o 'apply [0-9a-f]\{16\}' | cut -d' ' -f2 | tail -1
}

declare -A daemons=()
start() {
    local backing=$1 mnt=$2 state=$3
    shift 3
    mkdir -p "$mnt"
    "$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground "$@" 2>> "$work/daemon.log" &
    daemons[$mnt]=$!
    for _ in $(seq 100); do
        mountpoint -q "$mnt" && break
        sleep 0.1
    done
}
stop() {
    local mnt=$1
    "$amber" unmount --mountpoint "$mnt" > /dev/null 2>&1 || fusermount3 -u -z "$mnt" 2> /dev/null || umount -l "$mnt" 2> /dev/null || true
    if [[ -n ${daemons[$mnt]:-} ]]; then
        wait "${daemons[$mnt]}" 2> /dev/null || true
        unset "daemons[$mnt]"
    fi
}
cleanup() {
    for mnt in "${!daemons[@]}" "$HOME"/Amber/*; do
        [[ -d $mnt ]] && mountpoint -q "$mnt" && stop "$mnt"
    done
    rm -rf "$work"
}
trap cleanup EXIT

# The control protocol, for what no command does on purpose: a restoration that is begun and
# then abandoned, and a client that stalls.
cat > "$work/raw.py" << 'PY'
import os, socket, sqlite3, sys, time

state, mode = sys.argv[1], sys.argv[2]

def ask(header, lines=()):
    s = socket.socket(socket.AF_UNIX)
    s.connect(state + "/control")
    s.sendall(("amber2 %d %s\n" % (len(lines), header)).encode() + b"".join(l.encode() + b"\n" for l in lines))
    out = b""
    while True:
        chunk = s.recv(65536)
        if not chunk:
            break
        out += chunk
    return out.decode()

def digest(path):
    """What the index says the file holds now."""
    db = sqlite3.connect("file:%s/amber.db?mode=ro" % state, uri=True)
    row = db.execute("select kind, lower(hex(object)) from revisions where cast(path as text) = ? order by id desc limit 1", (path,)).fetchone()
    return row[1]

if mode == "ask":
    print(ask(sys.argv[3], sys.argv[4:]), end="")
elif mode == "stall":
    s = socket.socket(socket.AF_UNIX)
    s.connect(state + "/control")
    s.sendall(b"amber2 5 check\n")
    time.sleep(float(sys.argv[3]))
elif mode == "begin":
    # begin MNT WHAT PATH=CONTENT...: begins a restoration that would give each file CONTENT.
    # WHAT says how far it gets before this process leaves without ending it.
    import hashlib
    mnt, what = sys.argv[3], sys.argv[4]
    wanted = [arg.split("=", 1) for arg in sys.argv[5:]]
    steps = []
    for path, target in wanted:
        steps.append("%s %s %s" % (path, digest(path), target))
    out = ask("restore-begin undo test", steps)
    print(out, end="", flush=True)
    if "restore: " not in out:
        sys.exit(1)
    nonce = out.split("stage: ")[1].split()[0]
    rid = int(out.split("restore: ")[1].split()[0])
    def staged(index, path):
        head = os.path.dirname(path)
        return os.path.join(mnt, head, ".amber-restore-%s-%d.tmp" % (nonce, index))
    if what == "stage":
        open(staged(0, wanted[0][0]), "x").write("staged\n")
    elif what in ("wait", "hold-stage"):
        if what == "hold-stage":
            open(staged(len(wanted)-1, wanted[-1][0]), "x").write("staged\n")
        time.sleep(float(os.environ.get("HOLD", "3")))
        print(ask("restore-end %d" % rid), end="")
PY
raw() {
    python3 "$work/raw.py" "$@"
}

echo "# format upgrade"
mkdir -p "$work/v1" "$work/v1/backing"
tar --no-same-owner -xf "$fixtures/state-v1.tar" -C "$work/v1"
v1=$work/v1/state
check "reads a format 1 state without changing it" says "revisions: 10" "$amber" status --state "$v1"
check "a format 1 state has no restorations to show" says "Nothing has been restored" "$amber" restores --state "$v1"
check "gc upgrades it" says "upgraded the state directory from format 1 to format 2" "$amber" gc --state "$v1" --grace 0
check "the upgrade keeps every revision" says "revisions: 10" "$amber" status --state "$v1"
check "an upgraded state has no restorations" says "Nothing has been restored" "$amber" restores --state "$v1"
start "$work/v1/backing" "$work/v1/mnt" "$v1"
check "an upgraded state mounts" mountpoint -q "$work/v1/mnt"
check "its old history has no recorded earlier states to invent" lacks "Restored exactly" "$amber" undo g1 --state "$v1"
check "a revision with no recorded earlier state is missing history" says "isn't in history" "$amber" undo v1 --state "$v1"
check "an upgraded index's history is shown" says "History of a.txt" "$amber" history a.txt --state "$v1"
check "an upgraded index has no branches to show" lacks "BRANCH" "$amber" history a.txt --state "$v1"
check "an upgraded index lists no branch" lacks "on branch" "$amber" activity --state "$v1"
stop "$work/v1/mnt"

echo "# undo"
u=$work/undo
mkdir -p "$u/backing/src"
printf 'line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\n' > "$u/backing/src/a.txt"
echo keep > "$u/backing/b.txt"
echo gone > "$u/backing/c.txt"
start "$u/backing" "$u/mnt" "$u/state"
check "it mounts" mountpoint -q "$u/mnt"
mountpoint -q "$u/mnt" || exit 1
# One program stands in for a tool that changes several files; its name is all that Amber sees.
python3 - "$u/mnt" << 'PY'
import os, sys
m = sys.argv[1]
text = open(m + "/src/a.txt").read().replace("line2", "line2 by tool")
open(m + "/src/a.txt", "w").write(text)
open(m + "/new.txt", "w").write("made by tool\n")
os.unlink(m + "/c.txt")
open(m + "/b.txt", "w").write("tool rewrote\n")
PY
# Later edits by another program: one that merges, one that overlaps.
sed -i 's/line7/line7 by hand/' "$u/mnt/src/a.txt"
sed -i 's/tool rewrote/hand rewrote/' "$u/mnt/b.txt"
check "review names the observed program as a label" says "python3" "$amber" review g1 --state "$u/state"
check "an observed program name is never confirmed attribution" says "observed, not confirmed" "$amber" review g1 --state "$u/state"
"$amber" undo g1 --state "$u/state" > "$u/preview" 2>&1 || true
t=$(token < "$u/preview")
check "the preview offers no exact restore on a program name alone" lacks "Restored exactly" cat "$u/preview"
check "the preview asks for a choice" says "Need your choice" cat "$u/preview"
check "the preview offers a merge for a file changed since" says "merge" grep "src/a.txt" "$u/preview"
check "the preview marks an overlapping later change as a conflict" says "overlap" grep "b.txt" "$u/preview"
check "the preview changes nothing" holds "$u/backing/b.txt" "hand rewrote"
check "the preview leaves the deleted file deleted" test ! -e "$u/backing/c.txt"
check "a token for another preview is refused" exits 5 "$amber" undo g1 --state "$u/state" --apply 0000000000000000 --all
check "a refused token changes nothing" test ! -e "$u/backing/c.txt"
check "applying without a selection changes nothing" says "Nothing was selected" "$amber" undo g1 --state "$u/state" --apply "$t"
check "nothing was restored without a selection" test -e "$u/backing/new.txt"
check "a path outside the plan is refused" exits 1 "$amber" undo g1 --state "$u/state" --apply "$t" --select nope.txt
check "undo applies the selected files" exits 0 "$amber" undo g1 --state "$u/state" --apply "$t" --all
check "undo recreates the deleted file" holds "$u/backing/c.txt" gone
check "undo removes the created file" test ! -e "$u/backing/new.txt"
check "undo takes the tool's line out" lacks "by tool" cat "$u/backing/src/a.txt"
check "undo keeps the later manual edit" says "line7 by hand" cat "$u/backing/src/a.txt"
check "undo leaves the conflicting file alone" holds "$u/backing/b.txt" "hand rewrote"
check "the used token is stale" exits 5 "$amber" undo g1 --state "$u/state" --apply "$t" --all
"$amber" undo g1 --state "$u/state" > "$u/preview" 2>&1 || true
t=$(token < "$u/preview")
check "what was undone shows as done" says "Already as they were: 3 files" cat "$u/preview"
check "the earlier version is taken only by name" exits 0 "$amber" undo g1 --state "$u/state" --apply "$t" --earlier b.txt
check "the named file has its earlier version" holds "$u/backing/b.txt" keep
check "restorations are listed" says "r2" "$amber" restores --state "$u/state"
check "a restoration's revisions name it" says "restoration r1" "$amber" history c.txt --state "$u/state"
"$amber" undo r1 --state "$u/state" > "$u/preview" 2>&1 || true
t=$(token < "$u/preview")
check "Amber's own restoration can be undone exactly" says "Restored exactly" cat "$u/preview"
check "redo applies without a selection" exits 0 "$amber" undo r1 --state "$u/state" --apply "$t"
check "redo deletes the file again" test ! -e "$u/backing/c.txt"
check "redo brings the created file back" holds "$u/backing/new.txt" "made by tool"
check "redo keeps the manual edit" says "line7 by hand" cat "$u/backing/src/a.txt"
check "redo brings the tool's line back" says "line2 by tool" cat "$u/backing/src/a.txt"
check "undo refuses a checkpoint" exits 2 "$amber" undo c1 --state "$u/state"
check "restore refuses a session" exits 2 "$amber" restore g1 --state "$u/state"
check "an unknown reference fails" exits 1 "$amber" undo g999 --state "$u/state"

echo "# a symlink in a file's path"
mkdir -p "$u/outside"
echo secret > "$u/outside/a.txt"
mv "$u/backing/src" "$u/backing/src.real"
ln -s "$u/outside" "$u/backing/src"
"$amber" undo g1 --state "$u/state" > "$u/preview" 2>&1 || true
t=$(token < "$u/preview")
check "a file behind a symlinked directory can't be restored" says "symlink" grep "src/a.txt" "$u/preview"
check "the preview reads nothing through the symlink" lacks "secret" cat "$u/preview"
"$amber" undo g1 --state "$u/state" --apply "$t" --all --earlier src/a.txt > /dev/null 2>&1 || true
check "nothing is written through the symlink" holds "$u/outside/a.txt" secret
check "nothing is staged through the symlink" test "$(ls -A "$u/outside")" = a.txt
rm "$u/backing/src"
mv "$u/backing/src.real" "$u/backing/src"

echo "# guards"
g=$work/guard
mkdir -p "$g/backing"
echo one > "$g/backing/one.txt"
echo two > "$g/backing/two.txt"
start "$g/backing" "$g/mnt" "$g/state"
echo "one changed" > "$g/mnt/one.txt"
echo "two changed" > "$g/mnt/two.txt"
check "a step that expects another state stops the whole plan" says "end 5" raw "$g/state" ask "restore-begin undo test" "one.txt absent $(printf '%064d' 0)"
check "a refused plan arms nothing" lacks "restoring: 1" "$amber" status --state "$g/state"
check "a step on .amber is refused" says "refused" raw "$g/state" ask "restore-begin undo test" ".amber/x absent $(printf '%064d' 1)"
check "a step on an ignored name is refused" says "refused" raw "$g/state" ask "restore-begin undo test" "x.tmp absent $(printf '%064d' 1)"
check "a step outside the workspace is refused" says "refused" raw "$g/state" ask "restore-begin undo test" "../x absent $(printf '%064d' 1)"
# A restoration that is in progress, held open by its command.
HOLD=3 raw "$g/state" begin "$g/mnt" wait "one.txt=absent" "two.txt=absent" > "$g/held" 2>&1 &
holder=$!
sleep 1
check "a second restoration waits for the first" says "is in progress" raw "$g/state" ask "restore-begin undo other" "one.txt $(printf '%064d' 2) absent"
echo "two changed again" > "$g/mnt/two.txt"
check "a guarded file that changed is not removed" bash -c "! rm '$g/mnt/two.txt' 2>/dev/null"
check "the changed file keeps its later content" holds "$g/backing/two.txt" "two changed again"
check "a guarded file that didn't change is removed" rm "$g/mnt/one.txt"
wait "$holder" || true
check "the restoration reports the applied step" says "step: 0 applied" cat "$g/held"
check "the restoration reports the refused step" says "step: 1 refused" cat "$g/held"
check "a partly refused restoration isn't a success" says "end 5" cat "$g/held"

echo "# restorations that die"
echo one > "$g/mnt/one.txt"
raw "$g/state" begin "$g/mnt" stage "one.txt=$(printf '%064d' 3)" > /dev/null 2>&1 || true
check "a killed command can leave a staged file" bash -c "ls -A '$g/backing' | grep -q amber-restore"
HOLD=1 raw "$g/state" begin "$g/mnt" wait "two.txt=absent" > /dev/null 2>&1 &
holder=$!
sleep 0.5
check "the next restoration removes what the last one staged" bash -c "! ls -A '$g/backing' | grep -q amber-restore"
wait "$holder" || true
check "the abandoned restoration is recorded as interrupted" says "interrupted" "$amber" restores --state "$g/state"
# The daemon dies between two steps.
echo three > "$g/mnt/three.txt"
echo four > "$g/mnt/four.txt"
HOLD=30 raw "$g/state" begin "$g/mnt" hold-stage "three.txt=absent" "four.txt=$(printf '%064d' 4)" > "$g/held2" 2>&1 &
holder=$!
sleep 1
rm "$g/mnt/three.txt"
# The second step got as far as staging its bytes.
check "the second step's bytes are staged in the backing directory" bash -c "ls -A '$g/backing' | grep -q amber-restore"
kill -9 "${daemons[$g/mnt]}"
wait "${daemons[$g/mnt]}" 2> /dev/null || true
kill "$holder" 2> /dev/null || true
wait "$holder" 2> /dev/null || true
stop "$g/mnt"
check "the unfinished step's file is intact" holds "$g/backing/four.txt" four
check "the applied step's file is gone" test ! -e "$g/backing/three.txt"
start "$g/backing" "$g/mnt" "$g/state"
check "it mounts again after a killed daemon" mountpoint -q "$g/mnt"
check "the next mount removes what the killed restoration staged" bash -c "! ls -A '$g/backing' | grep -q amber-restore"
last=$("$amber" restores --state "$g/state" 2> /dev/null | grep -o '^r[0-9]*' | head -1)
check "the restoration is interrupted, with its applied step" bash -c "'$amber' restores --state '$g/state' | grep '^$last ' | grep -q '1 of 2.*interrupted'"
check "undoing it covers exactly what it applied" says "three.txt" "$amber" undo "$last" --state "$g/state"
check "undoing it leaves out what it never changed" lacks "four.txt" "$amber" undo "$last" --state "$g/state"
t=$("$amber" undo "$last" --state "$g/state" | token)
check "the applied step is taken back" exits 0 "$amber" undo "$last" --state "$g/state" --apply "$t"
check "the file is back" holds "$g/backing/three.txt" three

echo "# an unmount during a restoration"
HOLD=30 raw "$g/state" begin "$g/mnt" hold-stage "four.txt=$(printf '%064d' 4)" > "$g/held3" 2>&1 &
holder=$!
sleep 1
stop "$g/mnt"
kill "$holder" 2> /dev/null || true
wait "$holder" 2> /dev/null || true
check "an unmount leaves nothing of a restoration in the backing directory" bash -c "! ls -A '$g/backing' | grep -q amber-restore"
check "an unmount leaves the restoration's file as it was" holds "$g/backing/four.txt" four
start "$g/backing" "$g/mnt" "$g/state"

echo "# a stalled client"
raw "$g/state" stall 6 &
staller=$!
sleep 0.3
check "a client that stalls doesn't hold the filesystem" timeout 4 ls "$g/mnt"
wait "$staller" 2> /dev/null || true
stop "$g/mnt"

echo "# changes outside the mount"
o=$work/outside
mkdir -p "$o/backing"
echo first > "$o/backing/f.txt"
echo steady > "$o/backing/s.txt"
start "$o/backing" "$o/mnt" "$o/state"
python3 -c "open('$o/mnt/f.txt', 'w').write('by tool\n'); open('$o/mnt/s.txt', 'w').write('by tool too\n')"
check "a clean mount is protected" exits 0 "$amber" status --state "$o/state" --ascii
echo "edited behind the mount" > "$o/backing/f.txt"
check "check finds the change made in the backing directory" exits 3 "$amber" check --state "$o/state"
check "check names the file" says "f.txt" "$amber" history f.txt --state "$o/state"
check "the change has no writer" says "outside the mount" "$amber" history f.txt --state "$o/state"
check "the status isn't protected after a change outside the mount" exits 3 "$amber" status --state "$o/state" --ascii
check "the status never says protected then" lacks "protected" bash -c "'$amber' status --state '$o/state' --ascii | grep -i 'working directory'"
"$amber" undo g1 --state "$o/state" > "$o/preview" 2>&1 || true
check "a file that changed outside the mount is never restored unasked" lacks "Restored exactly" cat "$o/preview"
check "it says why" says "outside the mount" cat "$o/preview"
stop "$o/mnt"
check "undo previews without a mount" exits 0 "$amber" undo g1 --state "$o/state"
t=$("$amber" undo g1 --state "$o/state" | token)
check "undo doesn't apply without a mount" exits 6 "$amber" undo g1 --state "$o/state" --apply "$t" --all
check "nothing changed without a mount" holds "$o/backing/s.txt" "by tool too"
echo "edited while unmounted" > "$o/backing/s.txt"
start "$o/backing" "$o/mnt" "$o/state"
check "a change made while unmounted is found at the next mount" says "outside the mount" "$amber" history s.txt --state "$o/state"
check "what changed while unmounted doesn't count against the new mount" exits 0 "$amber" status --state "$o/state" --ascii
check "coverage says the mount is protected" says "Local workspace, opened at $o/mnt: protected" "$amber" coverage --state "$o/state"
check "coverage says direct writes are unobserved" says "written directly: unobserved" "$amber" coverage --state "$o/state"
check "coverage never calls a remote machine observed" says "Remote machine or cloud agent: unobserved" "$amber" coverage --state "$o/state"
# Once every tracked file is recorded, a file that the index has never seen was made past the mount.
"$amber" checkpoint create everything --state "$o/state" > /dev/null
echo "made behind the mount" > "$o/backing/made.txt"
check "check finds a file made in the backing directory" exits 3 "$amber" check --state "$o/state"
check "the new file is recorded as made outside the mount" says "outside the mount" "$amber" history made.txt --state "$o/state"
check "the status isn't protected after it" exits 3 "$amber" status --state "$o/state" --ascii
check "coverage counts it" says "1 file changed that way" "$amber" coverage --state "$o/state"
check "coverage isn't protected then" exits 3 "$amber" coverage --state "$o/state"
# A degraded mount still records what comes through it: partly observed, never protected or unobserved.
check "coverage calls a degraded mount partially observed" says "Local workspace, opened at $o/mnt: partially observed" "$amber" coverage --state "$o/state"
check "coverage says what a container sees of it" says "Container that binds the mounted workspace: partially observed" "$amber" coverage --state "$o/state"
check "coverage says a container's changes through the mount are recorded" says "What it changes through the mount is recorded" "$amber" coverage --state "$o/state"
check "coverage says a runtime of another user can't open the mount" says "can't open the mount at all" "$amber" coverage --state "$o/state"
# Editors' swap files and backup copies aren't history.
echo "swap" > "$o/mnt/.s.txt.swo"
echo "probe" > "$o/mnt/.s.txt.swx"
echo "kate" > "$o/mnt/.s.txt.kate-swp"
echo "backup" > "$o/mnt/s.txt~"
echo "kept" > "$o/mnt/notes.save"
for name in .s.txt.swo .s.txt.swx .s.txt.kate-swp "s.txt~"; do
    check "no history is kept of $name" test "$(revisions_of "$o/state" "$name")" = 0
    check "$name is in the backing directory" test -f "$o/backing/$name"
done
check "a file that only looks like an editor's keeps its history" test "$(revisions_of "$o/state" notes.save)" != 0
rm -f "$o/mnt/.s.txt.swo" "$o/mnt/.s.txt.swx" "$o/mnt/.s.txt.kate-swp" "$o/mnt/s.txt~"
# A copy of the mount in another mount namespace, as a sandbox or a container keeps one, outlives
# the unmount here. The daemon ends anyway once nothing is open through it.
if unshare -Ur -m true 2> /dev/null; then
    unshare -Ur -m sleep 30 &
    holder=$!
    sleep 0.3
    served=${daemons[$o/mnt]}
    check "unmount succeeds while another mount namespace keeps a copy" exits 0 "$amber" unmount --mountpoint "$o/mnt"
    check "the mount is gone here" bash -c "! mountpoint -q '$o/mnt'"
    check "the daemon ended with it" bash -c "! kill -0 $served 2> /dev/null"
    kill "$holder" 2> /dev/null || true
    wait "$holder" 2> /dev/null || true
    start "$o/backing" "$o/mnt" "$o/state"
    check "the workspace mounts again afterwards" mountpoint -q "$o/mnt"
fi
stop "$o/mnt"
check "a container's changes aren't called recorded once unmounted" lacks "is recorded" "$amber" coverage --state "$o/state"
check "coverage of an unmounted, unregistered workspace says so" says "Local workspace: unregistered" "$amber" coverage --state "$o/state"

echo "# checkpoints and retention"
c=$work/checkpoint
mkdir -p "$c/backing/dir"
echo v1 > "$c/backing/a.txt"
echo v1 > "$c/backing/dir/b.txt"
start "$c/backing" "$c/mnt" "$c/state"
check "a checkpoint is made" says "checkpoint: 1" "$amber" checkpoint create first --state "$c/state"
check "a checkpoint of a quiet tree is complete" says "complete: yes" "$amber" checkpoint create second --state "$c/state"
for n in 2 3 4 5; do
    echo "v$n" > "$c/mnt/a.txt"
done
echo v2 > "$c/mnt/dir/b.txt"
echo extra > "$c/mnt/extra.txt"
mkdir -p "$c/mnt/deep/er"
echo deep > "$c/mnt/deep/er/f.txt"
rm "$c/mnt/dir/b.txt"
sleep 1.1
from=$(date -u +%s)
echo pinned > "$c/mnt/pinned.txt"
echo "pinned again" > "$c/mnt/pinned.txt"
check "a session over a window is made" says "session" "$amber" session create --from "@$from" --name kept --state "$c/state"
check "a session is pinned" exits 0 "$amber" session pin s1 --state "$c/state"
check "retention runs" exits 0 "$amber" gc --state "$c/state" --max-bytes 1 --grace 0
check "retention keeps what a pinned session needs" lacks "isn't in history" "$amber" diff s1 --state "$c/state"
check "retention keeps what a checkpoint holds" lacks "Can't be restored" "$amber" restore c1 --state "$c/state"
"$amber" restore c1 --state "$c/state" > "$c/preview" 2>&1 || true
t=$(token < "$c/preview")
check "a checkpoint's restore never applies unasked" says "Nothing was selected" "$amber" restore c1 --state "$c/state" --apply "$t"
check "a checkpoint's restore lists files made since" says "extra.txt" cat "$c/preview"
check "a checkpoint is restored, less what is kept" exits 0 "$amber" restore c1 --state "$c/state" --apply "$t" --all --keep extra.txt --keep pinned.txt
check "a changed file is back" holds "$c/backing/a.txt" v1
check "a deleted file is back" holds "$c/backing/dir/b.txt" v1
check "a kept file stays" holds "$c/backing/extra.txt" extra
check "a file made since is removed" test ! -e "$c/backing/deep/er/f.txt"
check "the checkpoint now matches, but for what was kept" lacks "+++ a.txt" "$amber" diff c1 --state "$c/state"
echo scratch > "$c/mnt/a.txt"
echo "scratch dir" > "$c/mnt/dir/b.txt"
t=$("$amber" restore c1 dir --state "$c/state" | token)
check "a checkpoint is restored for one directory" exits 0 "$amber" restore c1 dir --state "$c/state" --apply "$t" --all
check "the directory's file is back" holds "$c/backing/dir/b.txt" v1
check "a file outside the directory is untouched" holds "$c/backing/a.txt" scratch
v=$("$amber" history a.txt --state "$c/state" | grep -o '^v[0-9]\+' | sed -n 2p)
t=$("$amber" restore "$v" --state "$c/state" | token)
check "one file is restored to a revision" exits 0 "$amber" restore "$v" --state "$c/state" --apply "$t" --all
check "a revision's restore changed the file" bash -c "! grep -q scratch '$c/backing/a.txt'"
check "deleting a checkpoint is refused for a missing one" exits 1 "$amber" checkpoint delete c99 --state "$c/state"
stop "$c/mnt"
check "after unmount the tree is ordinary" test "$(ls -A "$c/backing" | grep -c amber)" = 0

forget_reviewed() {
    local token
    token=$("$amber" forget "$@" | sed -n 's/^.*--yes //p') || return 1
    "$amber" forget "$@" --yes "$token"
}
echo "# privacy"
f=$work/forget
mkdir -p "$f/backing"
echo public > "$f/backing/keep.txt"
start "$f/backing" "$f/mnt" "$f/state"
echo "SECRET=hunter2" > "$f/mnt/.env"
echo "SECRET=rotated" > "$f/mnt/.env"
echo two > "$f/mnt/keep.txt"
"$amber" checkpoint create with-secret --state "$f/state" > /dev/null
rm "$f/mnt/.env"
objects() {
    find "$f/state/objects" -type f | wc -l
}
before=$(objects)
check "the privacy summary says it is no access control" says "None of this is access control" "$amber" privacy --state "$f/state"
check "forget without --yes removes nothing" says "This would remove 3 revisions" "$amber" forget .env --state "$f/state"
check "nothing was removed yet" test "$(objects)" = "$before"
check "forget refuses a path with no history" exits 1 forget_reviewed nope --state "$f/state"
check "forget removes the file's history" says "revisions removed: 3" forget_reviewed .env --state "$f/state"
check "forget deletes the objects" test "$(objects)" = "$((before - 2))"
check "the history has nothing of it" exits 1 "$amber" history .env --state "$f/state"
check "the mount's history has nothing of it" test -z "$(ls -A "$f/mnt/.amber/deleted" 2> /dev/null)"
check "the checkpoint says that it no longer holds the file" says "removed on request" "$amber" checkpoint show c1 --state "$f/state"
check "the checkpoint keeps its other files" says "keep.txt" "$amber" checkpoint show c1 --state "$f/state"
check "collection finds nothing broken afterwards" exits 0 "$amber" gc --state "$f/state" --grace 0
stop "$f/mnt"
check "forget works without a mount" says "objects removed: 1" forget_reviewed keep.txt --state "$f/state"
check "a present file keeps the revision of what it holds" says "revisions: 1" "$amber" status --state "$f/state"
check "the present file is untouched" holds "$f/backing/keep.txt" two

echo "# forgetting while files are open"
f2=$work/forget2
mkdir -p "$f2/backing"
echo steady > "$f2/backing/keep.txt"
start "$f2/backing" "$f2/mnt" "$f2/state"
echo "KEY=first" > "$f2/mnt/tok.txt"
echo "KEY=second" > "$f2/mnt/tok.txt"
echo "KEY=third" > "$f2/mnt/tok.txt"
hist=$(find "$f2/mnt/.amber/by-file" -type f -path '*tok.txt*' | sort | head -1)
check "a version of the file is listed in the mount" test -n "$hist"
exec 7< "${hist:-/dev/null}"
exec 8>> "$f2/mnt/keep.txt"
echo more >&8
check "forget runs while a version is open and another file is being written" says "revisions removed" forget_reviewed tok.txt --state "$f2/state"
check "the open version can still be read" test -n "$(cat <&7)"
exec 8>&-
check "the write that was in flight is recorded" holds "$f2/backing/keep.txt" "steady
more"
check "its earlier content is still in history" says "preimage" "$amber" history keep.txt --state "$f2/state"
check "nothing is broken while the version is open" exits 0 "$amber" gc --state "$f2/state" --grace 0
exec 7<&-
check "nothing is broken after it closes" exits 0 "$amber" gc --state "$f2/state" --grace 0
check "the forgotten file keeps only what it holds now" test "$("$amber" history tok.txt --state "$f2/state" | grep -c '^v[0-9]')" = 1
stop "$f2/mnt"

echo "# experiments"
p=$work/proj
mkdir -p "$p/src"
printf 'a1\na2\na3\na4\na5\na6\na7\na8\n' > "$p/src/a.txt"
echo b > "$p/b.txt"
echo c > "$p/c.txt"
printf '#!/bin/sh\necho hi\n' > "$p/run.sh"
chmod 755 "$p/run.sh"
check "a workspace is registered" exits 0 "$amber" workspace add "$p" --name main
"$amber" workspace open main 2>> "$work/daemon.log" &
daemons[$HOME/Amber/main]=$!
for _ in $(seq 100); do mountpoint -q "$HOME/Amber/main" && break; sleep 0.1; done
main=$HOME/Amber/main
check "an experiment inside its workspace is refused" exits 1 "$amber" experiment new inside --workspace main --dir "$p/sub"
check "a refused experiment leaves no directory" test ! -e "$p/sub"
check "a refused experiment isn't registered" lacks "inside" "$amber" experiment list
check "an experiment is made" exits 0 "$amber" experiment new fast --workspace main
exp=$XDG_DATA_HOME/amber/experiments/fast
check "the experiment has the tracked files" holds "$exp/b.txt" b
check "the experiment keeps a file's mode" test -x "$exp/run.sh"
check "an experiment of an experiment is refused" exits 1 "$amber" experiment new nested --workspace fast
check "a taken name is refused" exits 1 "$amber" experiment new fast --workspace main
"$amber" workspace open fast 2>> "$work/daemon.log" &
daemons[$HOME/Amber/fast]=$!
for _ in $(seq 100); do mountpoint -q "$HOME/Amber/fast" && break; sleep 0.1; done
fast=$HOME/Amber/fast
sed -i 's/^a2$/a2 fast/' "$fast/src/a.txt"
printf '#!/bin/sh\necho new\n' > "$fast/tool.sh"
chmod 755 "$fast/tool.sh"
rm "$fast/c.txt"
echo "b from experiment" > "$fast/b.txt"
sed -i 's/^a7$/a7 main/' "$main/src/a.txt"
echo "b from main" > "$main/b.txt"
check "the experiment's changes are its own by its workspace" says "confirmed, by its own workspace" "$amber" experiment review fast
check "the review lists a created file" says "tool.sh" "$amber" experiment review fast
check "the diff shows the change" says "+a2 fast" "$amber" experiment diff fast src/a.txt
check "a review leaves no checkpoint behind" test "$("$amber" checkpoint list --workspace fast | grep -c '^c')" = 1
"$amber" experiment import fast > "$work/import" 2>&1 || true
t=$(token < "$work/import")
check "import brings unchanged files over" says "Brought over as they are" cat "$work/import"
check "import offers a merge where both changed" says "merge" grep "src/a.txt" "$work/import"
check "import marks an overlap as a conflict" says "overlap" grep "b.txt" "$work/import"
check "the import preview changes nothing" test -e "$p/c.txt"
check "import applies" exits 0 "$amber" experiment import fast --apply "$t" --select src/a.txt
check "import merges both sides" bash -c "grep -q 'a2 fast' '$p/src/a.txt' && grep -q 'a7 main' '$p/src/a.txt'"
check "import leaves the workspace's own edit" holds "$p/b.txt" "b from main"
check "import brings a new file with its mode" test -x "$p/tool.sh"
check "import removes what the experiment deleted" test ! -e "$p/c.txt"
check "the import is a restoration that can be undone" says "import" "$amber" restores --workspace main
check "the experiment keeps a checkpoint of what was imported" says "imported into main" "$amber" checkpoint list --workspace fast
check "the experiment's version is taken only by name" bash -c "t=\$('$amber' experiment import fast | grep -o 'apply [0-9a-f]\{16\}' | cut -d' ' -f2); '$amber' experiment import fast --apply \$t --theirs b.txt"
check "the named file has the experiment's version" holds "$p/b.txt" "b from experiment"
check "a second experiment is made" exits 0 "$amber" experiment new slow --workspace main
echo "b slow" > "$XDG_DATA_HOME/amber/experiments/slow/b.txt"
check "experiments are compared" says "different results" "$amber" experiment compare
check "the comparison invents no test results" says "none reported" "$amber" experiment compare
check "a workspace can't be discarded as an experiment" exits 1 "$amber" experiment discard main
check "a mounted experiment isn't discarded" exits 1 "$amber" experiment discard fast
stop "$fast"
check "an experiment is discarded" exits 0 "$amber" experiment discard fast
check "discarding deletes nothing" test -e "$exp/tool.sh"
stop "$main"
check "the workspace's files are ordinary files after unmount" holds "$p/b.txt" "b from experiment"

echo "# registered sessions"
r=$work/registered
mkdir -p "$r/backing"
echo base > "$r/backing/x.txt"
echo base > "$r/backing/y.txt"
start "$r/backing" "$r/mnt" "$r/state"
tok=$("$amber" adapter register test-agent --state "$r/state" | sed -n 's/^token: //p')
check "an integration registers" test -n "$tok"
# The agent: a shell that registers itself, edits two files, and tries to apply its own undo.
cat > "$r/agent.sh" << AGENT
"$amber" notify task-started --token "$tok" --name job --state "$r/state" --pid \$\$ > "$r/started"
echo "by agent" > "$r/mnt/x.txt"
python3 -c "open('$r/mnt/y.txt', 'w').write('by agent child\n')"
t=\$("$amber" undo s1 --state "$r/state" | grep -o 'apply [0-9a-f]\{16\}' | cut -d' ' -f2)
"$amber" undo s1 --state "$r/state" --apply "\$t" > "$r/self" 2>&1
echo "exit \$?" >> "$r/self"
"$amber" forget x.txt --state "$r/state" --yes invalid > "$r/forget" 2>&1
"$amber" session delete s1 --state "$r/state" > "$r/delete" 2>&1
"$amber" session end s1 --state "$r/state" > "$r/end" 2>&1
"$amber" notify task-completed --token "$tok" --session s1 --state "$r/state"
AGENT
bash "$r/agent.sh" || true
check "the session is registered" says "s1" cat "$r/started"
check "an agent can't apply a restoration itself" says "can't apply a restoration" cat "$r/self"
check "the agent's attempt changed nothing" holds "$r/backing/x.txt" "by agent"
check "an agent can't remove history" says "registered session" cat "$r/forget"
check "an agent can't delete its session" says "registered session" cat "$r/delete"
check "an agent ends a session only with its token" says "token" cat "$r/end"
check "the history is still there" says "x.txt" "$amber" history x.txt --state "$r/state"
echo unrelated > "$r/mnt/z.txt"
check "a registered session's attribution is confirmed" says "confirmed" "$amber" review s1 --state "$r/state"
check "the session holds its process's change" says "x.txt" "$amber" review s1 --state "$r/state"
check "the session holds its child's change" says "y.txt" "$amber" review s1 --state "$r/state"
check "the session leaves out an unrelated change" lacks "z.txt" "$amber" review s1 --state "$r/state"
"$amber" undo s1 --state "$r/state" > "$r/preview" 2>&1 || true
t=$(token < "$r/preview")
check "a confirmed session is restored exactly" says "Restored exactly" cat "$r/preview"
check "the user applies it with no selection" exits 0 "$amber" undo s1 --state "$r/state" --apply "$t"
check "one-click undo restored the first file" holds "$r/backing/x.txt" base
check "one-click undo restored the second file" holds "$r/backing/y.txt" base
check "one-click undo left the unrelated file" holds "$r/backing/z.txt" unrelated
# An integration vouches only for the tree it runs in.
sleep 300 &
bystander=$!
check "a session of some other process isn't confirmed" says "unconfirmed" "$amber" notify task-started --token "$tok" --name other --state "$r/state" --pid "$bystander"
kill "$bystander"
# With task text off, a session is kept without what the integration called it.
check "task text can be turned off" exits 0 "$amber" privacy task-text off --state "$r/state"
bash -c "'$amber' notify task-started --token '$tok' --name 'classified plan' --task 'classified task' --state '$r/state' --pid \$\$" > "$r/quiet"
quiet=$(sed -n 's/^session: //p' "$r/quiet")
check "the quiet session is registered" test -n "$quiet"
"$amber" notify test-result --token "$tok" --pass --name "classified suite" --summary "classified summary" --session "$quiet" --state "$r/state" > /dev/null
"$amber" notify checkpoint --token "$tok" "classified checkpoint" --state "$r/state" > /dev/null
"$amber" notify benchmark-result --token "$tok" --name "classified benchmark" --value 100 --summary "classified performance" --state "$r/state" > /dev/null
"$amber" notify propose-restore --token "$tok" "$quiet" --note "classified note" --state "$r/state" > /dev/null
check "the session is shown without its name or task" lacks "classified" "$amber" session show "$quiet" --state "$r/state"
check "the proposal is listed without its note" lacks "classified" "$amber" proposals --state "$r/state"
stop "$r/mnt"
check "nothing of the integration's text was stored" bash -c "! grep -aq classified '$r/state'/amber.db*"

if command -v git > /dev/null; then
    echo "# the Git branch of each change"
    gb() { git -c user.name=Test -c user.email=test@example.invalid -c advice.detachedHead=false "$@"; }
    br=$work/branches
    mkdir -p "$br/backing"
    gb -C "$br/backing" init -q -b main
    printf 'one\n' > "$br/backing/f.txt"
    gb -C "$br/backing" add -A
    gb -C "$br/backing" commit -q -m one
    start "$br/backing" "$br/mnt" "$br/state"
    echo "on main" >> "$br/mnt/f.txt"
    check "a change is recorded on its branch" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -q ' main\$'"
    check "history has a branch column" says "BRANCH" "$amber" history f.txt --state "$br/state"
    gb -C "$br/mnt" checkout -q -b feature
    echo "on feature" >> "$br/mnt/f.txt"
    check "a switch through the mount is seen" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -q ' feature\$'"
    gb -C "$br/backing" checkout -q -b other
    echo "on other" >> "$br/mnt/f.txt"
    check "a switch in the backing directory is seen at the next change" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -q ' other\$'"
    check "the earlier changes keep their branches" bash -c "'$amber' history f.txt --state '$br/state' | grep -q ' feature\$' && '$amber' history f.txt --state '$br/state' | grep -q ' main\$'"
    gb -C "$br/mnt" checkout -q --detach
    commit=$(gb -C "$br/backing" rev-parse HEAD | cut -c1-12)
    echo "detached" >> "$br/mnt/f.txt"
    check "a detached HEAD is recorded with its commit" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -q 'detached HEAD $commit\$'"
    gb -C "$br/mnt" checkout -q -b $'caf\xe9'
    echo "odd" >> "$br/mnt/f.txt"
    check "a branch name that isn't UTF-8 is kept as its bytes" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -qF 'caf\\xe9'"
    check "--branch takes a name's bytes" says "on branch caf\\xe9" "$amber" activity --state "$br/state" --branch $'caf\xe9'
    check "an entry says every branch it spans" says "on branch caf\\xe9, detached HEAD $commit, branch other, branch feature, branch main" "$amber" activity --state "$br/state"
    check "a checkpoint records its branch" exits 0 "$amber" checkpoint create marked --state "$br/state"
    check "the checkpoint shows its branch" says "caf\\xe9" "$amber" checkpoint show c1 --state "$br/state"
    # A checkout writes the files before it moves HEAD, so its own writes are the branch it left's.
    gb -C "$br/mnt" commit -q -am odd
    gb -C "$br/mnt" checkout -q main
    check "a checkout's own write is recorded on the branch it left" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -qF 'caf\\xe9'"
    echo "back on main" >> "$br/mnt/f.txt"
    check "the next change is on the branch checked out" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -q ' main\$'"
    # Outside the mount: found on whatever HEAD names when Amber looks.
    echo "outside" >> "$br/backing/f.txt"
    gb -C "$br/backing" checkout -q -b found
    "$amber" check --state "$br/state" > /dev/null 2>&1 || true
    check "a change found outside the mount carries the branch when it was found" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -q 'found when found\$'"
    check "the found branch is worded as such" says "found while HEAD named branch found" "$amber" status --state "$br/state" --all --width 200
    check "--branch on activity selects entries" lacks "Changed outside the mount" "$amber" activity --state "$br/state" --branch feature
    check "--branch on activity keeps entries on that branch" says "on branch" "$amber" activity --state "$br/state" --branch feature
    check "--branch on activity selects a found change by when it was found" says "Changed outside the mount" "$amber" activity --state "$br/state" --branch found
    check "--branch on activity selects a checkpoint" says "marked" "$amber" activity --state "$br/state" --branch $'caf\xe9'
    check "--branch on activity with no such branch lists nothing" says "No recorded activity on branch nowhere" "$amber" activity --state "$br/state" --branch nowhere
    check "--branch on status selects entries" lacks "Changed outside the mount" "$amber" status --state "$br/state" --branch main --width 200
    check "--branch on status keeps entries whole" says "branch other, branch feature" "$amber" status --state "$br/state" --branch feature --width 400
    check "Amber wrote nothing in .git" test -z "$(find "$br/backing/.git" -name '*amber*')"
    # A daemon killed with changes recorded: they keep their branches.
    kill -9 "${daemons[$br/mnt]}"
    wait "${daemons[$br/mnt]}" 2> /dev/null || true
    unset "daemons[$br/mnt]"
    fusermount3 -u -z "$br/mnt" 2> /dev/null || umount -l "$br/mnt" 2> /dev/null || true
    before=$("$amber" history f.txt --state "$br/state" --limit 100 | grep -c ' main$\| feature$\| other$')
    start "$br/backing" "$br/mnt" "$br/state"
    check "a killed daemon's branches are intact after the next mount" test "$("$amber" history f.txt --state "$br/state" --limit 100 | grep -c ' main$\| feature$\| other$')" = "$before"
    echo "after the crash" >> "$br/mnt/f.txt"
    check "changes after the crash are recorded on the branch" bash -c "'$amber' history f.txt --state '$br/state' | grep '^v' | head -1 | grep -q ' found\$'"
    # Forgetting a file's history leaves its one current revision, with its branch.
    echo "g" > "$br/mnt/g.txt"
    echo "g2" >> "$br/mnt/g.txt"
    check "a branch-tagged history is forgotten" exits 0 forget_reviewed g.txt --state "$br/state"
    check "forgetting keeps one revision with its branch" test "$("$amber" history g.txt --state "$br/state" | grep -c ' found$')" = 1
    check "forgetting drops the other revisions' rows" test "$(python3 -c "import sqlite3,sys; print(sqlite3.connect('file:' + sys.argv[1] + '/amber.db?mode=ro', uri=True).execute(\"select count(*) from revisions where path = cast('g.txt' as blob)\").fetchone()[0])" "$br/state")" = 1
    check "collection keeps every object that history names" exits 0 "$amber" gc --state "$br/state" --grace 0
    stop "$br/mnt"
    check "collection with branches leaves the index sound" says "f.txt" "$amber" history f.txt --state "$br/state"

    # No Git repository: nothing recorded, nothing shown.
    ng=$work/nogit
    mkdir -p "$ng/backing"
    echo a > "$ng/backing/a.txt"
    start "$ng/backing" "$ng/mnt" "$ng/state"
    echo b >> "$ng/mnt/a.txt"
    check "without Git, history has no branch column" lacks "BRANCH" "$amber" history a.txt --state "$ng/state"
    check "without Git, activity names no branch" lacks "on branch" "$amber" activity --state "$ng/state"
    check "without Git, --branch lists nothing" says "No recorded activity on branch main" "$amber" activity --state "$ng/state" --branch main
    stop "$ng/mnt"

    # A linked worktree as the workspace: its own HEAD, not the main work tree's.
    wt=$work/worktree
    mkdir -p "$wt/main"
    gb -C "$wt/main" init -q -b main
    echo w > "$wt/main/w.txt"
    gb -C "$wt/main" add -A
    gb -C "$wt/main" commit -q -m w
    gb -C "$wt/main" worktree add -q -b side "$wt/linked"
    start "$wt/linked" "$wt/mnt" "$wt/state"
    echo more >> "$wt/mnt/w.txt"
    check "a worktree's own HEAD is read" bash -c "'$amber' history w.txt --state '$wt/state' | grep '^v' | head -1 | grep -q ' side\$'"
    stop "$wt/mnt"
fi

echo "# participants and application profiles"
p=$work/participants
mkdir -p "$p/backing"
printf 'one\n' > "$p/backing/f.txt"
start "$p/backing" "$p/mnt" "$p/state"
tok=$("$amber" adapter register agent-x --state "$p/state" | sed -n 's/^token: //p')
# One shell registers two sessions in turn, then writes the same file outside both.
cat > "$p/agent.sh" << AGENT
"$amber" notify task-started --token "$tok" --name first --state "$p/state" --pid \$\$ > /dev/null
echo first >> "$p/mnt/f.txt"
"$amber" notify task-completed --token "$tok" --session s1 --state "$p/state" > /dev/null
"$amber" notify task-started --token "$tok" --name second --state "$p/state" --pid \$\$ > /dev/null
echo second >> "$p/mnt/f.txt"
"$amber" notify task-completed --token "$tok" --session s2 --state "$p/state" > /dev/null
echo outside >> "$p/mnt/f.txt"
AGENT
bash "$p/agent.sh"
# Two processes with one name: each instance is a participant of its own.
python3 -c "open('$p/mnt/g.txt', 'w').write('a\n')"
python3 -c "open('$p/mnt/g.txt', 'a').write('b\n')"
"$amber" participant list --state "$p/state" > "$p/list" 2>&1 || true
check "each registered session is a participant" test "$(grep -c 'registered integration  ' "$p/list")" = 2
check "both sessions are one application's" test "$(grep 'registered integration  ' "$p/list" | grep -c 'agent-x')" = 2
check "a registered session's participant is confirmed" bash -c "grep 's1 ' '$p/list' | grep -q confirmed"
check "a process name's participant is only observed" bash -c "grep python3 '$p/list' | grep -q 'observed, not confirmed'"
check "a reused name with another PID is another participant" test "$(grep -c python3 "$p/list")" = 2
check "the shell's changes outside the sessions are mixed" bash -c "grep 'bash' '$p/list' | grep -q mixed"
first=$(grep 's1 ' "$p/list" | grep -o '^p[0-9]*')
check "a participant is shown" says "the process tree of process" "$amber" participant show "$first" --state "$p/state"
check "the session's participant says that its process is shared" says "outside the session" "$amber" participant show "$first" --state "$p/state"
check "the numbers stay the same" test "$("$amber" participant list --state "$p/state" 2>&1)" = "$(cat "$p/list")"
check "an unknown participant fails" exits 1 "$amber" participant show p999 --state "$p/state"
check "a profile is added" exits 0 "$amber" profile add notes --type editor --executable python3 --no-grouping
check "a profile's name is taken once" exits 1 "$amber" profile add notes --type tool
check "a profile needs a known type" exits 2 "$amber" profile add other --type robot
check "an executable name is a process name" exits 2 "$amber" profile add other --type tool --executable /usr/bin/python3
check "profiles are listed" says "python3" "$amber" profile list
check "the profiles file is beside the registry" test -f "$XDG_STATE_HOME/amber/profiles"
"$amber" participant list --state "$p/state" > "$p/labelled" 2>&1 || true
check "a profile names the application" test "$(grep -c ' notes ' "$p/labelled")" = 2
check "a profile never raises confidence" bash -c "grep ' notes ' '$p/labelled' | grep -q 'observed, not confirmed'"
check "a profile labels a process with an observed name" says "a label, which confirms nothing" "$amber" participant show "$(grep ' notes ' "$p/labelled" | grep -o '^p[0-9]*' | head -1)" --state "$p/state"
check "without grouping, each burst is a group" says "Changes by a process of notes (editor)" "$amber" activity --state "$p/state"
check "a profile is removed" exits 0 "$amber" profile remove notes
check "a removed profile is gone" lacks "notes" "$amber" profile list
stop "$p/mnt"

echo "# undoing single revisions"
u=$work/selective
mkdir -p "$u/backing"
printf 'l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\n' > "$u/backing/f.txt"
start "$u/backing" "$u/mnt" "$u/state"
edit() {
    python3 -c "import sys; p = sys.argv[1]; t = open(p).read().replace(sys.argv[2], sys.argv[3], 1); open(p, 'w').write(t)" "$u/mnt/f.txt" "$1" "$2"
}
edit l2 "l2 A"
edit l5 "l5 B"
edit l8 "l8 C"
rev() { "$amber" history f.txt --state "$u/state" | grep -o '^v[0-9]\+' | sed -n "${1}p"; }
vA=$(rev 3) vB=$(rev 2) vC=$(rev 1)
check "undoing a revision with later changes merges" says "merging keeps the later changes" "$amber" undo "$vA" --state "$u/state"
t=$("$amber" undo "$vA" --state "$u/state" | token)
check "the revision's undo is applied" exits 0 "$amber" undo "$vA" --state "$u/state" --apply "$t" --all
check "only that revision's change is reversed" holds "$u/backing/f.txt" "$(printf 'l1\nl2\nl3\nl4\nl5 B\nl6\nl7\nl8 C\nl9')"
check "the undo of a revision is a restoration" says "undo  $vA" "$amber" restores --state "$u/state"
r=$("$amber" restores --state "$u/state" | grep -o '^r[0-9]*' | head -1)
t=$("$amber" undo "$r" --state "$u/state" | token)
check "undoing the undo is offered" test -n "$t"
check "the undo is undone" exits 0 "$amber" undo "$r" --state "$u/state" --apply "$t" --all
check "the revision's change is back" holds "$u/backing/f.txt" "$(printf 'l1\nl2 A\nl3\nl4\nl5 B\nl6\nl7\nl8 C\nl9')"
# Two revisions apart from each other, with one between them kept.
check "two revisions apart are reversed together" says "Undo $vA $vC" "$amber" undo "$vA" "$vC" --state "$u/state"
t=$("$amber" undo "$vA" "$vC" --state "$u/state" | token)
check "the two revisions' undo is applied" exits 0 "$amber" undo "$vA" "$vC" --state "$u/state" --apply "$t" --all
check "both are reversed and the one between kept" holds "$u/backing/f.txt" "$(printf 'l1\nl2\nl3\nl4\nl5 B\nl6\nl7\nl8\nl9')"
# A later change that overlaps the revision's.
edit "l5 B" "l5 D"
vD=$(rev 1)
check "an overlapping later change is a conflict" says "overlaps" "$amber" undo "$vB" --state "$u/state"
t=$("$amber" undo "$vB" --state "$u/state" | token)
check "a conflict isn't applied by default" says "nothing was changed" "$amber" undo "$vB" --state "$u/state" --apply "$t" --all
check "the conflict left the file alone" says "l5 D" cat "$u/backing/f.txt"
t=$("$amber" undo "$vB" --state "$u/state" | token)
check "--earlier takes what the file held before the revision" exits 0 "$amber" undo "$vB" --state "$u/state" --apply "$t" --earlier f.txt
check "--earlier discards the later change too" holds "$u/backing/f.txt" "$(printf 'l1\nl2 A\nl3\nl4\nl5\nl6\nl7\nl8\nl9')"
# Two revisions of a file in a row are one transition.
edit l7 "l7 E"
edit l9 "l9 F"
vE=$(rev 2) vF=$(rev 1)
t=$("$amber" undo "$vE" "$vF" --state "$u/state" | token)
check "two revisions in a row are reversed as one" says "+2 -2  f.txt" "$amber" undo "$vE" "$vF" --state "$u/state"
check "and applied" exits 0 "$amber" undo "$vE" "$vF" --state "$u/state" --apply "$t" --all
check "both of their changes are gone" holds "$u/backing/f.txt" "$(printf 'l1\nl2 A\nl3\nl4\nl5\nl6\nl7\nl8\nl9')"
check "undo takes revisions with nothing else" exits 2 "$amber" undo "$vA" s1 --state "$u/state"
check "an unknown revision fails" exits 1 "$amber" undo v999 --state "$u/state"
stop "$u/mnt"

echo "# a session whose daemon was killed"
k=$work/killed
mkdir -p "$k/backing"
start "$k/backing" "$k/mnt" "$k/state"
tok=$("$amber" adapter register agent-k --state "$k/state" | sed -n 's/^token: //p')
sleep 300 &
sleeper=$!
"$amber" notify task-started --token "$tok" --name held --state "$k/state" --pid "$sleeper" > /dev/null
echo x > "$k/mnt/x.txt"
kill -9 "${daemons[$k/mnt]}"
wait "${daemons[$k/mnt]}" 2> /dev/null || true
unset "daemons[$k/mnt]"
fusermount3 -u -z "$k/mnt" 2> /dev/null || umount -l "$k/mnt" 2> /dev/null || true
# SQLite rebuilds its shared-memory index after a crash; the index and its log are what count.
before=$(cat "$k/state/amber.db" "$k/state/amber.db-wal" | sha256sum)
check "a session whose daemon died is interrupted" says "interrupted" "$amber" session list --state "$k/state"
check "and not in progress" lacks "in progress" "$amber" session list --state "$k/state"
check "its review says so" says "interrupted" "$amber" session show s1 --state "$k/state"
check "showing it wrote nothing" test "$(cat "$k/state/amber.db" "$k/state/amber.db-wal" | sha256sum)" = "$before"
kill "$sleeper"

echo "# a closed pipe"
cat > "$work/closed.py" << 'PY'
import os, subprocess, sys
read, write = os.pipe()
os.close(read)
run = subprocess.run(sys.argv[1:], stdout=write, stderr=subprocess.PIPE)
os.close(write)
sys.exit(0 if run.returncode == 141 and run.stderr == b"" else 1)
PY
for command in status activity "history f.txt" "diff $vA"; do
    # shellcheck disable=SC2086
    check "amber $command ends quietly on a closed pipe" python3 "$work/closed.py" "$amber" $command --state "$u/state"
done
check "amber status | head ends at once" bash -c "set -o pipefail; '$amber' status --state '$u/state' 2>&1 | head -1 > /dev/null; test \${PIPESTATUS[0]} = 0 -o \${PIPESTATUS[0]} = 141"
check "a closed pipe prints no panic" lacks "panicked" bash -c "'$amber' status --state '$u/state' | head -1"

if command -v git > /dev/null; then
    echo "# the acceptance scenario, by command line"
    a=$work/repo
    mkdir -p "$a"
    git -C "$a" init -q -b trunk
    git -C "$a" config user.email test@example.invalid
    git -C "$a" config user.name Test
    printf 'fn one() {}\nfn two() {}\nfn three() {}\nfn four() {}\nfn five() {}\nfn six() {}\n' > "$a/lib.rt"
    echo notes > "$a/notes.md"
    git -C "$a" add -A
    git -C "$a" commit -q -m first
    check "the repository is registered" exits 0 "$amber" workspace add "$a" --name repo --git-exclude
    "$amber" workspace open repo 2>> "$work/daemon.log" &
    daemons[$HOME/Amber/repo]=$!
    for _ in $(seq 100); do mountpoint -q "$HOME/Amber/repo" && break; sleep 0.1; done
    m=$HOME/Amber/repo
    # Uncommitted work, some of it staged.
    echo "uncommitted note" >> "$m/notes.md"
    echo "staged file" > "$m/staged.md"
    git -C "$m" add staged.md
    index_before=$(git -C "$a" ls-files -s)
    head_before=$(git -C "$a" rev-parse HEAD)
    # The tool, as a registered session; then manual edits.
    tok=$("$amber" adapter register tool --workspace repo | sed -n 's/^token: //p')
    cat > "$work/tool.sh" << TOOL
"$amber" notify task-started --token "$tok" --name feature --workspace repo --pid \$\$ > /dev/null
sed -i 's/fn two() {}/fn two() { feature(); }/' "$m/lib.rt"
echo "feature" > "$m/feature.rt"
echo "tool note" >> "$m/notes.md"
"$amber" notify test-result --token "$tok" --pass --name unit --session s1 --workspace repo > /dev/null
"$amber" notify task-completed --token "$tok" --session s1 --workspace repo > /dev/null
TOOL
    bash "$work/tool.sh"
    sed -i 's/fn five() {}/fn five() { by_hand(); }/' "$m/lib.rt"
    echo "manual note" >> "$m/notes.md"
    check "the timeline shows the tool's session" says "feature" "$amber" status repo --ascii
    check "the timeline shows the Git branch" says "trunk" "$amber" status repo --ascii
    check "file revisions can be inspected" says "session s1" "$amber" history lib.rt --workspace repo
    check "the session's attribution is confirmed" says "confirmed" "$amber" review s1 --workspace repo
    "$amber" undo s1 --workspace repo > "$work/accept" 2>&1 || true
    t=$(token < "$work/accept")
    check "the undo preview merges around the manual edit" says "merge" grep "lib.rt" "$work/accept"
    check "the undo preview shows the conflict with manual work" says "overlap" grep "notes.md" "$work/accept"
    check "the reviewed restoration applies" exits 0 "$amber" undo s1 --workspace repo --apply "$t" --select lib.rt
    check "the tool's change is reversed" lacks "feature()" cat "$a/lib.rt"
    check "the tool's file is gone" test ! -e "$a/feature.rt"
    check "the manual edit made afterwards survives" says "by_hand()" cat "$a/lib.rt"
    check "the original uncommitted work survives" says "uncommitted note" cat "$a/notes.md"
    check "the conflicting file is left for the user" says "manual note" cat "$a/notes.md"
    check "Amber leaves the Git index alone" test "$(git -C "$a" ls-files -s)" = "$index_before"
    check "Amber leaves HEAD alone" test "$(git -C "$a" rev-parse HEAD)" = "$head_before"
    check "Amber leaves the branch alone" test "$(git -C "$a" symbolic-ref --short HEAD)" = trunk
    check "Git sees no .amber" lacks ".amber" git -C "$m" status --porcelain
    r1=$("$amber" restores --workspace repo | grep -o '^r[0-9]*' | head -1)
    t=$("$amber" undo "$r1" --workspace repo | token)
    check "the restoration is redone" exits 0 "$amber" undo "$r1" --workspace repo --apply "$t"
    check "redo brings the tool's change back" says "feature()" cat "$a/lib.rt"
    v=$("$amber" history lib.rt --workspace repo | grep -o '^v[0-9]\+' | sed -n 3p)
    t=$("$amber" restore "$v" --workspace repo | token)
    check "an intermediate version is recovered" exits 0 "$amber" restore "$v" --workspace repo --apply "$t" --all
    check "an experiment is made from the repository" exits 0 "$amber" experiment new attempt --workspace repo
    echo "experiment" >> "$XDG_DATA_HOME/amber/experiments/attempt/feature.rt"
    echo "independent" >> "$m/notes.md"
    check "the experiment is compared" says "feature.rt" "$amber" experiment review attempt
    t=$("$amber" experiment import attempt | token)
    check "the experiment's change is imported" exits 0 "$amber" experiment import attempt --apply "$t"
    check "the import arrived" says "experiment" cat "$a/feature.rt"
    check "the import kept the independent edit" says "independent" cat "$a/notes.md"
    stop "$m"
    check "after unmount the files are ordinary files" says "independent" cat "$a/notes.md"
    check "after unmount the repository has no Amber state" test "$(find "$a" -name '*amber*' -not -path '*/.git/*' | wc -l)" = 0
    check "Git still works on the directory" git -C "$a" status --porcelain
fi

if [[ $failures != 0 ]]; then
    echo "$failures failed"
    exit 1
fi
echo "all passed"
