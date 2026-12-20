#!/bin/bash
# The release gates of docs/amber.md section 9 that mount_test.sh doesn't already cover: directory
# enumeration with a small buffer, unsupported entry types, reused handles, capture edge cases,
# non-UTF-8 names, a file replaced by a directory, equal timestamps, a clock that runs backwards, a
# killed daemon, and deletion-queue replay.
#
# Like mount_test.sh, it needs Linux, /dev/fuse and CAP_SYS_ADMIN. Run it as root in a throwaway VM or
# container:  tests/release_gates.sh PATH/TO/amber
set -euo pipefail

amber=$(realpath "$1")
work=$(mktemp -d)
backing=$work/backing
mnt=$work/mnt
state=$work/state
mkdir -p "$backing" "$mnt"
printf 'secret\n' > "$work/outside"
daemon=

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

start() {
    "$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground 2>>"$work/daemon.log" &
    daemon=$!
    for _ in $(seq 50); do
        mountpoint -q "$mnt" && return 0
        sleep 0.1
    done
    cat "$work/daemon.log" >&2
    return 1
}
stop() {
    "$amber" unmount --mountpoint "$mnt" >/dev/null 2>&1 || umount -l "$mnt" 2>/dev/null || true
    wait "$daemon" 2>/dev/null || true
}
cleanup() {
    stop
    rm -rf "$work"
}
trap cleanup EXIT

revisions() { find "$mnt/.amber/$1" -type f 2>/dev/null | sort; }
latest() { revisions "$1" | tail -1; }
sql() { python3 -c "import sqlite3, sys; db = sqlite3.connect('$state/amber.db'); r = db.execute(sys.argv[1]).fetchall(); db.commit(); print(r[0][0] if r else '')" "$1"; }

# Reads a directory with getdents64 into a buffer that holds only a few entries at a time, and checks
# that every name comes back exactly once.
small_readdir() {
    python3 - "$1" "$2" <<'PY'
import ctypes, os, sys
path, expected = sys.argv[1], int(sys.argv[2])
libc = ctypes.CDLL(None, use_errno=True)
fd = os.open(path, os.O_RDONLY | os.O_DIRECTORY)
buffer = ctypes.create_string_buffer(256)
names = []
while True:
    count = libc.syscall(217, fd, buffer, len(buffer))
    if count < 0:
        sys.exit("getdents64: errno %d" % ctypes.get_errno())
    if count == 0:
        break
    raw = buffer.raw[:count]
    at = 0
    while at < count:
        reclen = int.from_bytes(raw[at + 16:at + 18], "little")
        names.append(raw[at + 19:at + reclen].split(b"\0")[0])
        at += reclen
os.close(fd)
names = [n for n in names if n not in (b".", b"..")]
sys.exit(0 if len(names) == len(set(names)) == expected else "%d names, %d distinct, %d expected" % (len(names), len(set(names)), expected))
PY
}

mkdir "$backing/many"
for i in $(seq 1 150); do
    printf '%s\n' "$i" > "$backing/many/a-fairly-long-file-name-for-the-buffer-$i.txt"
done
ln -s "$work/outside" "$backing/escape"
mkfifo "$backing/pipe"
start

# FUSE integration.
check "enumerates a large directory with a small buffer" small_readdir "$mnt/many" 150
check "refuses making a fifo" bash -c "! mkfifo '$mnt/newpipe' 2>/dev/null && test ! -e '$backing/newpipe'"
check "doesn't follow a backing symlink out of the tree" bash -c "! grep -q secret '$mnt/escape' 2>/dev/null"
check "doesn't open a backing fifo as a file" bash -c "! timeout 5 cat '$mnt/pipe' 2>/dev/null"
check "reuses handles without mixing them up" python3 -c "
import os
for i in range(300):
    fd = os.open('$mnt/many/a-fairly-long-file-name-for-the-buffer-%d.txt' % (i % 150 + 1), os.O_RDONLY)
    assert os.read(fd, 16) == b'%d\n' % (i % 150 + 1)
    os.close(fd)
"
for i in $(seq 1 40); do
    printf 'v%s\n' "$i" > "$mnt/many/a-fairly-long-file-name-for-the-buffer-$i.txt"
done
check "enumerates a large history directory with a small buffer" small_readdir "$mnt/.amber/by-file/children/many/children" 40

# Capture.
printf 'kept\n' > "$backing/untouched.txt"
python3 -c "import os; os.close(os.open('$mnt/untouched.txt', os.O_RDWR))"
check "records nothing for a file opened for writing and left alone" test -z "$(revisions by-file/children/untouched.txt)"
printf 'one\n' > "$mnt/over.txt"
printf 'two\n' > "$mnt/over.txt"
check "records an overwrite's bytes" test "$(cat "$(latest by-file/children/over.txt/revisions)")" = two
check "keeps the overwritten bytes" bash -c "cat \$(find '$mnt/.amber/by-file/children/over.txt' -type f) | grep -qx one"
truncate -s 0 "$mnt/over.txt"
check "records a truncate to nothing" test ! -s "$(latest by-file/children/over.txt/revisions)"
printf 'same\n' > "$mnt/twin-a.txt"
printf 'same\n' > "$mnt/twin-b.txt"
mv "$mnt/twin-a.txt" "$mnt/twin-b.txt"
check "records a same-content rename's arrival" test "$(cat "$(latest by-file/children/twin-b.txt/revisions)")" = same
check "records a same-content rename's departure" test -n "$(revisions deleted/children/twin-a.txt)"
check "records the bytes at close after a sync" python3 -c "
import os
fd = os.open('$mnt/synced.txt', os.O_WRONLY | os.O_CREAT, 0o644)
os.write(fd, b'first\n')
os.fsync(fd)
os.write(fd, b'second\n')
os.close(fd)
"
check "keeps the synced bytes" bash -c "cat \$(find '$mnt/.amber/by-file/children/synced.txt' -type f) | grep -qx first"
check "ends with the closed bytes" test "$(tail -1 "$(latest by-file/children/synced.txt/revisions)")" = second
exec 3>"$mnt/writer.txt"
check "refuses renaming an open writer's file" bash -c "! mv '$mnt/writer.txt' '$mnt/moved.txt' 2>/dev/null"
check "refuses truncating an open writer's file from elsewhere" bash -c "! truncate -s 0 '$mnt/writer.txt' 2>/dev/null"
exec 3>&-

# Browsing.
name=$(printf 'caf\xe9.txt')
printf 'latin-1\n' > "$mnt/$name"
check "keeps a non-UTF-8 name as bytes" test "$(cat "$(latest "by-file/children/$name/revisions")")" = latin-1
check "lists a non-UTF-8 name" bash -c "ls '$mnt/.amber/by-file/children' | grep 'caf' >/dev/null"
printf 'file\n' > "$mnt/shape"
rm "$mnt/shape"
mkdir "$mnt/shape"
printf 'inside\n' > "$mnt/shape/inner.txt"
check "keeps a file's history after a directory takes its name" test -n "$(revisions deleted/children/shape)"
check "shows the directory's files beside it" test "$(cat "$(latest by-file/children/shape/children/inner.txt/revisions)")" = inside

for i in 1 2 3; do printf 'eq%s\n' "$i" > "$mnt/eq.txt"; done
printf 'later\n' > "$mnt/future.txt"
stop

# Persistence and retention, with the state edited while nothing is mounted.
sql "UPDATE revisions SET time_ns = (SELECT min(time_ns) FROM revisions WHERE path = x'65712e747874') WHERE path = x'65712e747874'"
equal=$(sql "SELECT count(*) FROM revisions WHERE path = x'65712e747874' AND object IS NOT NULL")
sql "UPDATE revisions SET time_ns = time_ns + 315360000000000000 WHERE path = x'6675747572652e747874'"
future=$(sql "SELECT count(*) FROM revisions WHERE path = x'6675747572652e747874'")
digest=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
mkdir -p "$state/objects/01/23"
printf 'queued' > "$state/objects/01/23/$digest.zst"
sql "INSERT INTO deletion_queue (digest) VALUES (x'$digest')"
printf 'stale' > "$state/objects/01/23/.tmp-stale"
orphan=0123aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
printf 'published without metadata' > "$state/objects/01/23/$orphan.zst"
printf 'recent' > "$state/objects/01/23/.tmp-recent"
touch -d '2 days ago' "$state/objects/01/23/.tmp-stale"
check "replays a queued deletion" "$amber" gc --state "$state"
check "removes the queued object" test ! -e "$state/objects/01/23/$digest.zst"
check "empties the deletion queue" test "$(sql 'SELECT count(*) FROM deletion_queue')" = 0
check "removes a stale temp file" test ! -e "$state/objects/01/23/.tmp-stale"
check "reclaims a final object without a metadata row" test ! -e "$state/objects/01/23/$orphan.zst"
check "respects the grace interval on restart" test -e "$state/objects/01/23/.tmp-recent"
check "keeps a revision from the future through collection" test "$(sql "SELECT count(*) FROM revisions WHERE path = x'6675747572652e747874'")" = "$future"

start
check "lists revisions with equal timestamps apart" test "$(revisions by-file/children/eq.txt/revisions | wc -l)" = "$equal"

# A daemon that is killed while a batch is unrecorded leaves the live bytes alone and a gap behind.
# A shell redirection would close a duplicate descriptor, which flushes, so a writer that never
# flushes holds the file instead.
python3 -c "
import os, time
fd = os.open('$mnt/crash.txt', os.O_WRONLY | os.O_CREAT, 0o644)
os.write(fd, b'unsaved\\n')
open('$work/written', 'w').close()
time.sleep(60)
" &
writer=$!
for _ in $(seq 50); do
    [ -e "$work/written" ] && break
    sleep 0.1
done
kill -9 "$daemon"
wait "$daemon" 2>/dev/null || true
kill "$writer" 2>/dev/null || true
wait "$writer" 2>/dev/null || true
umount -l "$mnt" 2>/dev/null || true
check "keeps the live bytes after a crash" test "$(cat "$backing/crash.txt")" = unsaved
check "reports the unrecorded batch as pending recovery" bash -c "'$amber' status --state '$state' | grep '^pending recovery: [1-9]' >/dev/null"
gaps_before=$("$amber" status --state "$state" | sed -n 's/^known history gaps: //p' || true)
start
check "turns the unrecorded batch into a gap" bash -c "'$amber' status --state '$state' | grep '^known history gaps: $((gaps_before + 1))' >/dev/null"
stop

# Refuse inconsistent deletion work and corrupt history before touching live files.
refused() {
    local code=0
    "$@" >"$work/refused.log" 2>&1 || code=$?
    [ "$code" = 1 ]
}
digest=$(sql "SELECT lower(hex(object)) FROM revisions WHERE object IS NOT NULL LIMIT 1")
object="$state/objects/${digest:0:2}/${digest:2:2}/$digest.zst"
sql "INSERT INTO deletion_queue VALUES (x'$digest')"
check "refuses a queue entry for a still-referenced object" refused "$amber" gc --state "$state"
check "leaves the referenced object intact" test -s "$object"
sql "DELETE FROM deletion_queue WHERE digest = x'$digest'"
mv "$object" "$work/good"
printf 'bad frame' >"$object"
check "detects a corrupt referenced object" refused "$amber" gc --state "$state"
check "corrupt history leaves live data alone" test "$(cat "$backing/crash.txt")" = unsaved
mv "$work/good" "$object"
check "collects after the object is restored" "$amber" gc --state "$state" --grace 0
check "removes the temp with zero grace" test ! -e "$state/objects/01/23/.tmp-recent"

# Simulate SQLite refusing publication after the backing change. The caller must
# see failure, and the original bytes must stay rooted until recovery.
printf 'preimage\n' >"$backing/fault.txt"
sql "CREATE TRIGGER fail_history BEFORE INSERT ON revisions WHEN NEW.kind=3 BEGIN SELECT RAISE(ABORT,'injected'); END"
start
check "reports a failed deletion commit" refused rm "$mnt/fault.txt"
check "does not pretend the unlink was rolled back" test ! -e "$backing/fault.txt"
check "suspends tracked changes after a failed commit" refused bash -c "echo no > '$mnt/blocked.txt'"
check "keeps the uncommitted deletion preimage" test "$(sql 'SELECT count(*) FROM intent_refs')" -gt 0
stop
sql "DROP TRIGGER fail_history"
check "recovers and validates preimages after commit failure" "$amber" gc --state "$state"

# Test the format check against a real DELETE-mode database owned by another application.
mkdir -m 700 "$work/foreign"
touch "$work/foreign/lock"
python3 -c "import sqlite3; sqlite3.connect('$work/foreign/amber.db').execute('CREATE TABLE foreign_data (v)')"
check "refuses an unrecognized database" refused "$amber" gc --state "$work/foreign"
check "does not change another database's journal or tables" python3 -c "
import sqlite3
db = sqlite3.connect('$work/foreign/amber.db')
assert db.execute('PRAGMA journal_mode').fetchone() == ('delete',)
assert db.execute('SELECT name FROM sqlite_schema').fetchall() == [('foreign_data',)]
"

# Without CAP_SYS_ADMIN the daemon mounts through fusermount3. This part needs the helper, setpriv and
# a /dev/fuse that ordinary users may open, as distributions ship it.
if [ -x /usr/bin/fusermount3 ] && command -v setpriv >/dev/null && [ -r /dev/fuse ] && [ -w /dev/fuse ] &&
    [ "$(stat -c %a /dev/fuse)" = 666 ] && id nobody >/dev/null 2>&1; then
    user=$work/user
    mkdir -p "$user/backing" "$user/mnt"
    printf 'mine\n' > "$user/backing/file.txt"
    cp "$amber" "$user/amber"
    chown -R nobody "$user"
    chmod 755 "$work"
    as_user() { setpriv --reuid=nobody --regid="$(id -g nobody)" --clear-groups env HOME="$user" "$@"; }
    as_user "$user/amber" mount --backing "$user/backing" --mountpoint "$user/mnt" --state "$user/state" --foreground 2>"$user/daemon.log" &
    user_daemon=$!
    for _ in $(seq 50); do
        mountpoint -q "$user/mnt" && break
        sleep 0.1
    done
    check "mounts without CAP_SYS_ADMIN through fusermount3" grep -q " $user/mnt [^-]*- fuse.amber $user/state " /proc/self/mountinfo
    as_user bash -c "printf 'changed\n' > '$user/mnt/file.txt'"
    check "records history for an ordinary user" test "$(as_user find "$user/mnt/.amber/by-file/children/file.txt/revisions" -type f | wc -l)" = 2
    check "unmounts through fusermount3" as_user "$user/amber" unmount --mountpoint "$user/mnt"
    wait "$user_daemon" 2>/dev/null || true
    check "leaves an ordinary user's bytes in place" test "$(cat "$user/backing/file.txt")" = changed
    umount -l "$user/mnt" 2>/dev/null || true
else
    echo "skip mounting without CAP_SYS_ADMIN: needs fusermount3, setpriv, the nobody user and /dev/fuse at mode 666"
fi

echo "$failures failed"
[ "$failures" -eq 0 ]
