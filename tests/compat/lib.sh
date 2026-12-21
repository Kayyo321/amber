# Shared helpers for the compatibility runs in tests/compat. Sourced, not run.
#
# Each case script is called as   SCRIPT AMBER RESULTS [flags]
# and sources this file first. It makes a private scratch area with mktemp, a made-up Git
# repository in it, registers that repository as an Amber workspace (non-root: the mount goes
# through fusermount3), and records every Amber command and its output in RESULTS/log.txt.
# Everything it starts is stopped and the scratch area removed when the script exits.

set -uo pipefail

if [[ $# -lt 2 ]]; then
    echo "usage: $0 AMBER RESULTS [flags]" >&2
    exit 2
fi
AMBER=$(realpath "$1")
RESULTS=$(realpath -m "$2")
shift 2
mkdir -p "$RESULTS"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/amber-compat.XXXXXX")
LOG=$RESULTS/log.txt
: > "$LOG"
WS=compat
REPO=$WORK/repo
MNT=$WORK/mnt
DAEMON_PID=
declare -a CLEANUP_HOOKS=()

# Amber runs with its own HOME and XDG directories inside the scratch area, so the registry,
# history and any generated service units are scratch too. Applications get the same unless a
# script says otherwise (the command-line agents need the user's HOME for their sign-in).
AMBER_ENV=(HOME="$WORK/home" XDG_STATE_HOME="$WORK/state" XDG_DATA_HOME="$WORK/data" XDG_CONFIG_HOME="$WORK/config")
mkdir -p "$WORK/home" "$WORK/state" "$WORK/data" "$WORK/config"
amber() { env "${AMBER_ENV[@]}" "$AMBER" "$@"; }

note() { printf '\n### %s\n' "$*" >> "$LOG"; }
# ev COMMAND...: runs the command, appending it and its output (and exit status) to the log.
ev() {
    local out rc=0
    out=$("$@" 2>&1) || rc=$?
    printf '$ %s\n%s\n[exit %d]\n' "$*" "$out" "$rc" | sed "s#$WORK#\$WORK#g" >> "$LOG"
    return $rc
}
# am ARGS...: an Amber command against this run's workspace, logged.
am() { ev amber "$@" --workspace "$WS"; }
# snap: what Amber says now.
snap() {
    am activity --limit 30
    am session list
}
# rev_dir PATH: the virtual directory that holds PATH's revisions.
rev_dir() {
    local p=$1 d=$MNT/.amber/by-file
    local IFS=/
    for part in $p; do d=$d/children/$part; done
    echo "$d/revisions"
}
# last_rev PATH: the newest recorded revision file of PATH.
# Revision files are named TIME.N, where N is the revision number.
last_rev() { ls -1 "$(rev_dir "$1")" 2> /dev/null | awk -F. '{print $NF, $0}' | sort -n | tail -1 | cut -d' ' -f2; }
# same_bytes PATH EXPECTED_FILE: logs whether PATH's newest revision holds the bytes that are now in
# the backing directory (what the application wrote), and whether those are the bytes the run meant
# to write (EXPECTED_FILE).
same_bytes() {
    local r live=$REPO/$1
    r=$(last_rev "$1")
    if [[ -z $r ]]; then
        echo "bytes $1: no revision" >> "$LOG"
    elif cmp -s "$(rev_dir "$1")/$r" "$live"; then
        echo "bytes $1: newest revision ${r##*.} matches the live file" >> "$LOG"
    else
        echo "bytes $1: newest revision ${r##*.} DIFFERS from the live file" >> "$LOG"
    fi
    if [[ $# -gt 1 ]]; then
        if cmp -s "$live" "$2"; then
            echo "bytes $1: live file is what the run typed" >> "$LOG"
        else
            echo "bytes $1: live file differs from what the run typed:" >> "$LOG"
            diff "$2" "$live" >> "$LOG" 2>&1
        fi
    fi
}
# token: the plan token from an undo or restore preview on standard input.
token() { grep -o 'apply [0-9a-f]\{16\}' | cut -d' ' -f2 | tail -1; }

make_repo() {
    mkdir -p "$REPO/src" "$REPO/tests"
    printf 'Scratch project for Amber compatibility runs.\n' > "$REPO/README.md"
    printf 'alpha\nbravo\ncharlie\ndelta\necho\n' > "$REPO/src/words.txt"
    printf 'first note\nsecond note\n' > "$REPO/notes.txt"
    printf '#!/bin/sh\necho "hello from the scratch project"\n' > "$REPO/src/greet.sh"
    printf 'build:\n\tmkdir -p out && cat src/words.txt notes.txt > out/all.txt\n\ntest:\n\tsh tests/run.sh\n' > "$REPO/Makefile"
    printf '#!/bin/sh\nset -e\nsh src/greet.sh | grep -q hello && echo "tests: 1 passed"\n' > "$REPO/tests/run.sh"
    printf 'out/\n' > "$REPO/.gitignore"
    git -C "$REPO" init -q -b main
    git -C "$REPO" add -A
    git -C "$REPO" -c user.name=compat -c user.email=compat@example.invalid commit -qm "scratch start"
}
gitc() { git -c user.name=compat -c user.email=compat@example.invalid "$@"; }

mount_ws() {
    env "${AMBER_ENV[@]}" "$AMBER" workspace open "$WS" >> "$WORK/daemon.log" 2>&1 &
    DAEMON_PID=$!
    for _ in $(seq 100); do
        mountpoint -q "$MNT" && return 0
        sleep 0.1
    done
    echo "mount did not appear" >> "$LOG"
    return 1
}
# is_mounted: whether the kernel still lists the mount, even one whose daemon is gone.
is_mounted() { awk -v m="$MNT" '$2 == m {found = 1} END {exit !found}' /proc/mounts; }
# unmount_ws: closes the workspace, retrying while something still has a file open under it (a
# process that an application started may take a moment to leave), and logs whether the daemon
# left on its own.
unmount_ws() {
    [[ -n $DAEMON_PID ]] || return 0
    local tries
    for tries in $(seq 10); do
        ev amber workspace close "$WS" && break
        is_mounted || break
        echo "close refused (try $tries); open under the mount:" >> "$LOG"
        for p in /proc/[0-9]*; do
            if ls -l "$p/cwd" "$p/fd" 2> /dev/null | grep -q "$MNT"; then
                echo "  ${p#/proc/} $(tr '\0' ' ' < "$p/cmdline" 2> /dev/null | cut -c1-80)" >> "$LOG"
            fi
        done
        sleep 1
    done
    for _ in $(seq 50); do
        kill -0 "$DAEMON_PID" 2> /dev/null || break
        sleep 0.1
    done
    if kill -0 "$DAEMON_PID" 2> /dev/null; then
        echo "NOTE: daemon $DAEMON_PID still running 5 s after workspace close; mounted: $(is_mounted && echo yes || echo no); sending SIGTERM" >> "$LOG"
        kill -TERM "$DAEMON_PID" 2> /dev/null
        sleep 1
    fi
    is_mounted && { fusermount3 -u -z "$MNT" 2> /dev/null || true; }
    wait "$DAEMON_PID" 2> /dev/null
    DAEMON_PID=
}
setup_workspace() {
    make_repo
    if [[ $(type -t extra_files) == function ]]; then
        extra_files
        git -C "$REPO" add -A
        gitc -C "$REPO" commit -qm "more scratch files"
    fi
    ev amber workspace add "$REPO" --name "$WS" --mountpoint "$MNT" --git-exclude
    mount_ws
    am status "$WS"
}
finish() {
    local hook
    for hook in "${CLEANUP_HOOKS[@]}"; do eval "$hook" || true; done
    unmount_ws
    cp "$WORK/daemon.log" "$RESULTS/daemon.log" 2> /dev/null
    sed -i "s#$WORK#\$WORK#g" "$RESULTS/daemon.log" 2> /dev/null
    if is_mounted; then
        echo "mount still present at $MNT; scratch left in place" >&2
    else
        rm -rf "$WORK"
    fi
}
trap finish EXIT
{
    echo "date: $(date -u '+%Y-%m-%d %H:%M UTC')"
    echo "amber sha256: $(sha256sum "$AMBER" | cut -d' ' -f1)"
    echo "kernel: $(uname -r)"
    echo "fusermount3: $(fusermount3 --version 2>&1)"
    echo "uid: $(id -u)"
} >> "$LOG"
