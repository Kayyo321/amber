#!/bin/bash
# Mounts a scratch backing tree with a real kernel FUSE mount, exercises the M1 passthrough and the
# reserved .amber namespace, and checks that unmounting leaves the backing tree intact.
#
# Needs Linux, /dev/fuse and CAP_SYS_ADMIN, since this version calls mount(2) itself. Run it as root in a
# throwaway VM or container:  bazel test //tests:mount_test --test_tag_filters=  or  tests/mount_test.sh PATH/TO/amber
set -euo pipefail

amber=$(realpath "$1")
work=$(mktemp -d)
backing=$work/backing
mnt=$work/mnt
state=$work/state
mkdir -p "$backing/src" "$mnt" "$work/mnt2"
printf 'hello\n' > "$backing/src/main.rt"
printf '*.o\n' > "$backing/.amberignore"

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
fails_with() {
    local errno_text=$1
    shift
    local output
    if output=$("$@" 2>&1); then
        return 1
    fi
    [[ $output == *"$errno_text"* ]]
}

"$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground &
daemon=$!
for _ in $(seq 50); do
    mountpoint -q "$mnt" && break
    sleep 0.1
done

cleanup() {
    "$amber" unmount --mountpoint "$mnt" 2>/dev/null || umount -l "$mnt" 2>/dev/null || true
    wait "$daemon" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

check "it mounts" mountpoint -q "$mnt"
mountpoint -q "$mnt" || exit 1
check "locks the backing tree even with a different state directory" fails_with "another Amber daemon" \
    timeout 5 "$amber" mount --backing "$backing" --mountpoint "$work/mnt2" --state "$work/other-state" --foreground
check "refuses to drain a different state" fails_with "does not match" \
    "$amber" unmount --mountpoint "$mnt" --state "$work"
check "refuses a non-Amber unmount" fails_with "not an Amber mount" "$amber" unmount --mountpoint "$work"
check "reads a backing file" test "$(cat "$mnt/src/main.rt")" = hello
check "lists the backing tree and .amber" bash -c "ls -a '$mnt' | grep -qx src && ls -a '$mnt' | grep -qx .amber"
check "lists the history views" test "$(ls "$mnt/.amber" | sort | tr '\n' ' ')" = "by-file by-proc by-time deleted "

printf 'new\n' > "$mnt/notes.txt"
check "creates through the mount" test "$(cat "$backing/notes.txt")" = new
printf 'more\n' >> "$mnt/notes.txt"
check "appends through the mount" test "$(cat "$backing/notes.txt")" = $'new\nmore'
truncate -s 2 "$mnt/notes.txt"
check "truncates through the mount" test "$(cat "$backing/notes.txt")" = ne
mkdir "$mnt/docs"
check "makes directories" test -d "$backing/docs"
mv "$mnt/notes.txt" "$mnt/docs/notes.txt"
check "renames files" test -f "$backing/docs/notes.txt" -a ! -e "$backing/notes.txt"
check "reads after a rename" test "$(cat "$mnt/docs/notes.txt")" = ne
rm "$mnt/docs/notes.txt"
check "unlinks files" test ! -e "$backing/docs/notes.txt"
rmdir "$mnt/docs"
check "removes directories" test ! -e "$backing/docs"
chmod 600 "$mnt/src/main.rt"
check "changes modes" test "$(stat -c %a "$backing/src/main.rt")" = 600

check "refuses writes in .amber" fails_with "Read-only file system" touch "$mnt/.amber/x"
check "refuses mkdir in .amber" fails_with "Read-only file system" mkdir "$mnt/.amber/by-time/x"
check "refuses removing .amber" fails_with "Read-only file system" rmdir "$mnt/.amber/by-file"
check "refuses renaming into .amber" fails_with "Read-only file system" mv "$mnt/src/main.rt" "$mnt/.amber/main.rt"
check "refuses renaming .amber" fails_with "Read-only file system" mv "$mnt/.amber" "$mnt/history"
check "keeps missing virtual names missing" fails_with "No such file or directory" cat "$mnt/.amber/nothing"
check "refuses directory renames" fails_with "not supported" mv "$mnt/src" "$mnt/source"
check "refuses symlinks" fails_with "not supported" ln -s src/main.rt "$mnt/link"
check "refuses hard links" fails_with "not supported" ln "$mnt/src/main.rt" "$mnt/hard"
check "hides host inode numbers" test "$(stat -c %i "$mnt/src/main.rt")" != "$(stat -c %i "$backing/src/main.rt")"

exec 3>"$mnt/src/main.rt"
check "truncates at open" test ! -s "$backing/src/main.rt"
printf 'hello\n' >&3
check "allows one writer per file" fails_with "busy" bash -c "echo x > '$mnt/src/main.rt'"
check "refuses unlinking an open writer's file" fails_with "busy" rm "$mnt/src/main.rt"
exec 3>&-
check "lets a writer truncate its own file" python3 -c "
import os
fd = os.open('$mnt/src/main.rt', os.O_WRONLY)
os.write(fd, b'hello there\\n')
os.ftruncate(fd, 6)
os.close(fd)
assert open('$backing/src/main.rt', 'rb').read() == b'hello '
"
printf 'hello\n' > "$mnt/src/main.rt"

# History.
revisions() { find "$mnt/.amber/$1" -type f 2>/dev/null | sort; }
latest() { revisions "$1" | tail -1; }
printf 'one\n' > "$mnt/src/story.txt"
printf 'two\n' > "$mnt/src/story.txt"
check "records each save" test "$(revisions by-file/children/src/children/story.txt/revisions | wc -l)" -ge 2
check "keeps the earlier bytes" grep -rqx one "$mnt/.amber/by-file/children/src/children/story.txt/revisions"
check "shows the latest bytes last" test "$(cat "$(latest by-file/children/src/children/story.txt/revisions)")" = two
check "lists saves by time" bash -c "find '$mnt/.amber/by-time' -path '*/src/story.txt' | grep -q ."
check "attributes saves to the process" bash -c "ls '$mnt/.amber/by-proc' | grep '^n-' >/dev/null"
check "refuses a hard link from history into backing" fails_with "Read-only file system" \
    ln "$(latest by-file/children/src/children/story.txt/revisions)" "$mnt/copy"
check "refuses writing history" fails_with "Read-only file system" bash -c "echo x > '$(latest by-file/children/src/children/story.txt/revisions)'"
rm "$mnt/src/story.txt"
check "keeps what an unlink removed" test "$(cat "$(latest deleted/children/src/children/story.txt/revisions)")" = two
check "remembers notes.txt's deletion" bash -c "find '$mnt/.amber/deleted' -path '*notes.txt/revisions/*' -type f | grep -q ."
printf 'draft\n' > "$mnt/src/save.rt"
printf 'saved\n' > "$mnt/src/save.rt.tmp"
mv "$mnt/src/save.rt.tmp" "$mnt/src/save.rt"
check "records an atomic save at its destination" test "$(cat "$(latest by-file/children/src/children/save.rt/revisions)")" = saved
check "keeps the replaced bytes" grep -rqx draft "$mnt/.amber/deleted/children/src/children/save.rt"
check "records nothing under a temp name" test -z "$(revisions by-file/children/src/children/save.rt.tmp)"
printf 'obj\n' > "$mnt/src/main.o"
check "records nothing for ignored files" test -z "$(revisions by-file/children/src/children/main.o)"
mv "$mnt/src/save.rt" "$mnt/src/kept.rt"
check "records a rename's arrival" test "$(cat "$(latest by-file/children/src/children/kept.rt/revisions)")" = saved
check "records a rename's departure" bash -c "find '$mnt/.amber/deleted/children/src/children/save.rt' -type f | xargs grep -lx saved | grep -q ."
check "counts revisions in status" bash -c "'$amber' status --state '$state' | grep -E '^revisions: [1-9]' >/dev/null"

check "refuses a backing tree on a FUSE filesystem" fails_with "FUSE filesystem" \
    "$amber" mount --backing "$mnt/src" --mountpoint "$work/mnt2" --state "$work/state2" --foreground
check "refuses a second daemon on the same state" fails_with "another Amber daemon" \
    "$amber" mount --backing "$backing" --mountpoint "$work/mnt2" --state "$state" --foreground

check "reports status" bash -c "'$amber' status --state '$state' | grep 'mounted: yes' >/dev/null"

# The control channel: status, collection and draining go through the running daemon.
check "lists the state directory as the mount's source" grep -q " $mnt [^-]*- fuse.amber $state " /proc/self/mountinfo
check "reports open handles through the daemon" bash -c "'$amber' status --state '$state' | grep '^open files: 0' >/dev/null"
check "collects while mounted" bash -c "'$amber' gc --state '$state' | grep '^reachable bytes: [1-9]' >/dev/null"
check "still shows history after collecting" test "$(cat "$(latest by-file/children/src/children/kept.rt/revisions)")" = saved
exec 4<"$mnt/src/main.rt"
check "refuses to unmount while a file is open" fails_with "busy" "$amber" unmount --mountpoint "$mnt"
check "names the open file" bash -c "'$amber' unmount --mountpoint '$mnt' 2>/dev/null | grep 'open: src/main.rt' >/dev/null"
check "stays mounted when busy" mountpoint -q "$mnt"
exec 4<&-
exec 5>>"$mnt/src/drain.rt"
printf 'pending\n' >&5
"$amber" unmount --mountpoint "$mnt" >/dev/null 2>&1 || true
check "records a pending batch when draining" test "$(cat "$(latest by-file/children/src/children/drain.rt/revisions)")" = pending
exec 5>&-
pinned=$(latest deleted/children/src/children/story.txt/revisions)
exec 6<"$pinned"
check "trims history to a byte cap while mounted" "$amber" gc --state "$state" --max-bytes 0
check "an open deletion preimage survives collection" test "$(cat <&6)" = two
exec 6<&-
check "keeps the latest content of live files under a cap" test "$(cat "$(latest by-file/children/src/children/kept.rt/revisions)")" = saved
check "unmounts" "$amber" unmount --mountpoint "$mnt"
wait "$daemon" || true
check "leaves the backing tree intact" test "$(cat "$backing/src/main.rt")" = hello -a -f "$backing/.amberignore"
check "keeps state out of the backing tree" test ! -e "$backing/lock" -a ! -e "$backing/amber.db"
check "collects offline and finds every object intact" "$amber" gc --state "$state"
check "keeps recent history through collection" bash -c "'$amber' status --state '$state' | grep -E '^revisions: [1-9]' >/dev/null"

"$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground &
daemon=$!
for _ in $(seq 50); do
    mountpoint -q "$mnt" && break
    sleep 0.1
done
check "keeps history across mounts" test "$(cat "$(latest by-file/children/src/children/kept.rt/revisions)")" = saved
"$amber" unmount --mountpoint "$mnt"
wait "$daemon" || true

# A crash between an intent and its revisions leaves an unsettled operation. The next mount records a
# visible gap instead of guessing what happened.
python3 -c "
import sqlite3
db = sqlite3.connect('$state/amber.db')
db.execute(\"INSERT INTO operations (kind, paths, stage, time_ns) VALUES (2, x'737263', 0, 0)\")
db.commit()
"
check "reports pending recovery" bash -c "'$amber' status --state '$state' | grep 'pending recovery: 1' >/dev/null"
"$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground 2>"$work/recovery.log" &
daemon=$!
for _ in $(seq 50); do
    mountpoint -q "$mnt" && break
    sleep 0.1
done
check "turns an interrupted change into a gap" grep -q "recorded as history gaps" "$work/recovery.log"
"$amber" unmount --mountpoint "$mnt"
wait "$daemon" || true
check "shows the gap in status" bash -c "'$amber' status --state '$state' | grep 'known history gaps: 1' >/dev/null"

mkdir -p "$work/other"
check "refuses a state directory that belongs to another tree" fails_with "another backing tree" \
    "$amber" mount --backing "$work/other" --mountpoint "$mnt" --state "$state" --foreground
chmod 755 "$state"
"$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground 2>"$work/private.log" &
daemon=$!
for _ in $(seq 50); do
    mountpoint -q "$mnt" && break
    sleep 0.1
done
check "makes a loose state directory private" test "$(stat -c %a "$state")" = 700
check "says it made the state private" grep -q "private to you" "$work/private.log"
"$amber" unmount --mountpoint "$mnt"
wait "$daemon" || true

mkdir "$backing/.amber"
check "refuses a real root .amber" fails_with "reserves" "$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground
rmdir "$backing/.amber"
printf '[ab]\n' > "$backing/.amberignore"
check "refuses an unreadable .amberignore" fails_with ".amberignore line 1" "$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground
check "refuses overlapping state" fails_with "overlap" "$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$backing/state" --foreground

check "leaves the backing tree untouched on layout refusal" test ! -e "$backing/state"
ln -s "$backing" "$work/alias"
check "refuses an overlapping state through an existing alias" fails_with "overlap" \
    "$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$work/alias/state" --foreground
check "does not create state via an alias" test ! -e "$backing/state"

echo "$failures failed"
[ "$failures" -eq 0 ]
