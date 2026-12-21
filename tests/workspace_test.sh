#!/bin/bash
# Registers workspaces, mounts them with a real kernel FUSE mount through `amber workspace open`, and
# checks the registry, the protection that `amber workspace status` reports, Git's exclude line and the
# systemd user units of `amber service`. The registry, the mountpoints and the units all live under a
# scratch HOME.
#
# Needs Linux, /dev/fuse, and CAP_SYS_ADMIN or fusermount3. Run it with
# bazel test //tests:workspace_test --test_tag_filters=  or  tests/workspace_test.sh PATH/TO/amber
set -euo pipefail

amber=$(realpath "$1")
work=$(mktemp -d)
export HOME=$work/home XDG_STATE_HOME=$work/xdg-state XDG_CONFIG_HOME=$work/xdg-config
mkdir -p "$HOME"
registry_dir=$XDG_STATE_HOME/amber
registry=$registry_dir/workspaces
units=$XDG_CONFIG_HOME/systemd/user
daemon=
mounts=()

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
    local text=$1
    shift
    local output
    if output=$("$@" 2>&1); then
        return 1
    fi
    [[ $output == *"$text"* ]]
}
# Runs a command, and shows what it printed only if it failed.
quietly() {
    local output
    if output=$("$@" 2>&1); then
        return 0
    fi
    echo "$output" >&2
    return 1
}
# The exit status of a command, whose output is dropped.
code_of() {
    local code=0
    "$@" >/dev/null 2>&1 || code=$?
    echo "$code"
}
# Whether a command's output has this whole line, whatever its exit status.
says() {
    local line=$1 output
    shift
    output=$("$@" 2>&1) || true
    grep -qxF -- "$line" <<<"$output"
}
# Whether `workspace status` claims no protection at all. "not protected" is no such claim.
claims_none() {
    local output
    output=$("$amber" workspace status "$@" 2>&1) || true
    ! grep -Eq '^[^ ]+: protected( |$)' <<<"$output"
}
# A workspace's status line, once it stops changing: a close's release may still be on its way.
settles_protected() {
    for _ in $(seq 30); do
        says "$1: protected" "$amber" workspace status "$1" && return 0
        sleep 0.1
    done
    return 1
}

open_workspace() {
    "$amber" workspace open "$1" 2>>"$work/daemon.log" &
    daemon=$!
    mounts+=("$2")
    for _ in $(seq 50); do
        mountpoint -q "$2" && return 0
        sleep 0.1
    done
    cat "$work/daemon.log" >&2
    return 1
}
plain_mount() {
    "$amber" mount --backing "$1" --mountpoint "$2" --state "$3" --foreground 2>>"$work/daemon.log" &
    daemon=$!
    mounts+=("$2")
    for _ in $(seq 50); do
        mountpoint -q "$2" && return 0
        sleep 0.1
    done
    cat "$work/daemon.log" >&2
    return 1
}
plain_unmount() {
    "$amber" unmount --mountpoint "$1" >/dev/null 2>&1 || fusermount3 -u -z "$1" 2>/dev/null || true
    wait "$daemon" 2>/dev/null || true
}
cleanup() {
    for mount in "${mounts[@]}"; do
        "$amber" unmount --mountpoint "$mount" >/dev/null 2>&1 || fusermount3 -u -z "$mount" 2>/dev/null || true
    done
    [ -n "$daemon" ] && wait "$daemon" 2>/dev/null || true
    rm -rf --one-file-system "$work"
}
trap cleanup EXIT

# Every file and directory under a path: names, types and modes, and each file's size, time and
# checksum. A directory's own time is left out, since replacing a file in it changes that.
snapshot() {
    (
        cd "$1"
        shift
        find . "$@" \( -type f -printf '%p f %m %s %T@\n' \) -o -printf '%p %y %m %l\n' | sort
        find . "$@" -type f -print0 | sort -z | xargs -0 -r sha256sum
    )
}
# The same, of everything in the scratch directory but the registry and the units.
outside() { snapshot "$work" \( -path "./xdg-config" -o -path "./xdg-state/amber/workspaces" -o -path "./xdg-state/amber/workspaces.lock" \) -prune -o; }

# Registration.
project="$work/my project"
mkdir -p "$project/src"
printf 'hello\n' > "$project/src/main.rt"
mnt=$HOME/Amber/my-project
check "registers a directory" quietly "$amber" workspace add "$project"
check "makes the registry private" test "$(stat -c %a "$registry")" = 600
check "keeps the registry in a private directory" test "$(stat -c %a "$registry_dir")" = 700
check "makes the default mountpoint" test -d "$mnt" -a "$(stat -c %a "$mnt")" = 700
check "names the workspace after its directory" bash -c "'$amber' workspace list | grep -q '^my-project	$project	$mnt\$'"
state=$(sed -n 's/^workspace my-project [^ ]* [^ ]* \([^ ]*\).*/\1/p' "$registry")
check "keeps history beside the registry by default" test "$(dirname "$state")" = "$registry_dir"
check "doesn't make the state directory yet" test ! -e "$state"
check "refuses to register a directory twice" fails_with "already registered" "$amber" workspace add "$project"
check "refuses it under another name too" fails_with "already registered" "$amber" workspace add "$project" --name again
mkdir -p "$work/other/my project"
check "refuses a taken name and asks for --name" fails_with "--name" "$amber" workspace add "$work/other/my project"
check "doesn't rename silently" test "$(grep -c '^workspace ' "$registry")" = 1
check "takes a name" quietly "$amber" workspace add "$work/other/my project" --name second --application "Some Editor"
for name in -x .hidden 'a b' a/b ''; do
    check "refuses the name '$name'" fails_with "can't name a workspace" "$amber" workspace add "$work/other" --name "$name"
done
check "refuses a name of 65 characters" fails_with "can't name a workspace" \
    "$amber" workspace add "$work/other" --name "$(printf 'x%.0s' $(seq 65))"
check "refuses a missing directory" fails_with "no such file" "$amber" workspace add "$work/nowhere"
check "refuses a file" fails_with "not a directory" "$amber" workspace add "$project/src/main.rt"
check "refuses an unknown option" test "$(code_of "$amber" workspace add "$work/other" --frobnicate)" = 2
check "refuses an unknown command" test "$(code_of "$amber" workspace frobnicate)" = 2

odd="$work/new"$'\n'"line"
mkdir -p "$odd"
check "registers a path with a newline" quietly "$amber" workspace add "$odd" --name odd --mountpoint "$work/odd mount"
check "makes a given mountpoint whose parent exists" test -d "$work/odd mount"
check "writes the newline as one word" grep -q "^workspace odd $work/new%0aline $work/odd%20mount " "$registry"
check "lists the newline without printing it" bash -c "'$amber' workspace list | grep -qF 'odd	$work/new\\u{a}line	$work/odd mount'"
check "lists a path with a space" bash -c "'$amber' workspace list | grep -qF 'second	$work/other/my project	'"
check "lists an application label" bash -c "'$amber' workspace list | grep -q '^second	.*	application=Some Editor\$'"
check "lists one line for each workspace" test "$("$amber" workspace list | wc -l)" = 3

# What a refusal leaves behind: nothing.
refuses() {
    local text=$1
    shift
    local before after output
    before=$(snapshot "$work")
    if output=$("$amber" workspace add "$@" 2>&1); then
        return 1
    fi
    after=$(snapshot "$work")
    [[ $output == *"$text"* ]] && [ "$before" = "$after" ]
}
base=$work/base
new=$work/n
mkdir -p "$base/b/sub" "$base/m" "$base/s/inner" "$new/b" "$new/s" "$work/full"
touch "$work/full/file"
check "registers a workspace with every path given" \
    quietly "$amber" workspace add "$base/b" --name base --mountpoint "$base/m" --state "$base/s"
check "refuses a backing directory inside another's" refuses "overlaps the backing directory of the workspace base" "$base/b/sub"
check "refuses a backing directory that holds another's" refuses "overlaps the backing directory of the workspace base" "$base" --name whole
check "refuses a backing directory that is another's mountpoint" refuses "overlaps the mountpoint of the workspace base" "$base/m"
check "refuses a backing directory inside another's state" refuses "overlaps the state directory of the workspace base" "$base/s/inner"
check "refuses a mountpoint inside another's backing directory" refuses "overlaps the backing directory of the workspace base" \
    "$new/b" --mountpoint "$base/b/sub"
check "refuses another's mountpoint" refuses "overlaps the mountpoint of the workspace base" "$new/b" --mountpoint "$base/m"
check "refuses a mountpoint under another's mountpoint" refuses "overlaps the mountpoint of the workspace base" \
    "$new/b" --mountpoint "$base/m/child"
check "refuses a mountpoint inside another's state" refuses "overlaps the state directory of the workspace base" \
    "$new/b" --mountpoint "$base/s/inner"
check "refuses a state directory inside another's backing directory" refuses "overlaps the backing directory of the workspace base" \
    "$new/b" --mountpoint "$new/m" --state "$base/b/state"
check "refuses a state directory inside another's mountpoint" refuses "overlaps the mountpoint of the workspace base" \
    "$new/b" --mountpoint "$new/m" --state "$base/m/state"
check "refuses another's state directory" refuses "overlaps the state directory of the workspace base" \
    "$new/b" --mountpoint "$new/m" --state "$base/s"
check "refuses a state directory under another's" refuses "overlaps the state directory of the workspace base" \
    "$new/b" --mountpoint "$new/m" --state "$base/s/deeper/state"
check "refuses a mountpoint inside its own backing directory" refuses "the mountpoint $new/b/m and the backing directory $new/b overlap" \
    "$new/b" --mountpoint "$new/b/m"
check "refuses a state directory inside its own backing directory" refuses "the state directory $new/b/s and the backing directory $new/b overlap" \
    "$new/b" --mountpoint "$new/m" --state "$new/b/s"
check "refuses a state directory inside its own mountpoint" refuses "the state directory $new/m/s and the mountpoint $new/m overlap" \
    "$new/b" --mountpoint "$new/m" --state "$new/m/s"
check "refuses a mountpoint inside its own state directory" refuses "the state directory $new/s and the mountpoint $new/s/m overlap" \
    "$new/b" --mountpoint "$new/s/m" --state "$new/s"
ln -s "$base/b" "$work/alias"
check "refuses an overlap through a symlink" refuses "overlaps the backing directory of the workspace base" \
    "$new/b" --mountpoint "$new/m" --state "$work/alias/state"
check "refuses a backing directory that holds the registry" refuses "overlaps the state directory" "$XDG_STATE_HOME" --mountpoint "$new/m" --state "$new/s"
check "refuses a mountpoint beside the registry" refuses "Amber's own directory" "$new/b" --mountpoint "$registry_dir/mount"
check "refuses a mountpoint that isn't empty" refuses "isn't empty" "$new/b" --mountpoint "$work/full"
check "refuses a mountpoint with no parent" refuses "make its parent first" "$new/b" --mountpoint "$work/none/deeper"
check "refuses a mountpoint that is a file" refuses "not a directory" "$new/b" --mountpoint "$work/full/file"
check "refuses a relative state directory" refuses "absolute" "$new/b" --mountpoint "$new/m" --state relative
mkdir "$new/b/.amber"
check "refuses a backing directory with its own .amber" refuses "reserves" "$new/b" --mountpoint "$new/m"
rmdir "$new/b/.amber"
check "registers what it refused, once nothing overlaps" quietly "$amber" workspace add "$new/b" --mountpoint "$new/m" --state "$new/s" --hide-history
check "lists hide-history" bash -c "'$amber' workspace list | grep -q '^b	.*	hide-history\$'"

# Protection, before and after mounting.
check "says not protected before mounting" says "my-project: not protected (not mounted)" "$amber" workspace status my-project
check "exits 3 when not protected" test "$(code_of "$amber" workspace status my-project)" = 3
check "claims no protection before mounting" claims_none
check "reports every workspace" test "$("$amber" workspace status | grep -c ': not protected (not mounted)$')" = 5
check "exits 1 for an unknown workspace" test "$(code_of "$amber" workspace status nothing)" = 1
check "refuses to open an unknown workspace" fails_with "no workspace is named nothing" timeout 20 "$amber" workspace open nothing
check "exits 1 for it" test "$(code_of timeout 20 "$amber" workspace open nothing)" = 1
check "refuses to close what isn't mounted" fails_with "isn't mounted" "$amber" workspace close my-project

check "opens a workspace" open_workspace my-project "$mnt"
mountpoint -q "$mnt" || exit 1
check "says protected once mounted" says "my-project: protected" "$amber" workspace status my-project
check "exits 0 when protected" test "$(code_of "$amber" workspace status my-project)" = 0
check "mounts the registered state directory" grep -q " $mnt [^-]*- fuse.amber $state " /proc/self/mountinfo
check "exits 3 while another workspace is not protected" test "$(code_of "$amber" workspace status)" = 3
check "reads the backing directory through the mount" test "$(cat "$mnt/src/main.rt")" = hello
printf 'through\n' > "$mnt/src/new.rt"
check "writes through the mount into the backing directory" test "$(cat "$project/src/new.rt")" = through
check "records the write" bash -c "find '$mnt/.amber/by-file' -path '*new.rt/revisions/*' -type f | grep -q ."
check "stays protected after a write" settles_protected my-project
check "refuses to remove a mounted workspace" fails_with "close it first" "$amber" workspace remove my-project
check "keeps a mounted workspace registered" bash -c "'$amber' workspace list | grep -q '^my-project	'"
check "refuses a backing directory inside an Amber mount" fails_with "inside the Amber mount" "$amber" workspace add "$mnt/src"
check "refuses a mountpoint inside an Amber mount" fails_with "inside the Amber mount" \
    "$amber" workspace add "$work/full" --mountpoint "$mnt/src/deeper"
check "makes nothing inside the mount" test ! -e "$project/src/deeper"
check "refuses a mounted mountpoint" fails_with "an Amber mount is attached" "$amber" workspace add "$work/full" --mountpoint "$mnt"
check "registers none of them" test "$("$amber" workspace list | wc -l)" = 5
check "closes a workspace" quietly "$amber" workspace close my-project
wait "$daemon" || true
check "detaches the mount" bash -c "! mountpoint -q '$mnt'"
check "says not protected after closing" says "my-project: not protected (not mounted)" "$amber" workspace status my-project
check "leaves the backing directory an ordinary tree" test "$(cat "$project/src/new.rt")" = through -a ! -e "$project/.amber"

# A mount that isn't the registered one doesn't count.
mkdir -p "$work/elsewhere"
check "mounts the backing directory elsewhere with plain amber mount" plain_mount "$project" "$work/elsewhere" "$work/other-state"
check "is not protected by a mount elsewhere" says "my-project: not protected (not mounted)" "$amber" workspace status my-project
check "claims no protection for it" claims_none my-project
plain_unmount "$work/elsewhere"
check "mounts another state directory at the registered mountpoint" plain_mount "$project" "$mnt" "$work/other-state"
check "is not protected by another state directory" says "my-project: not protected (another state directory is mounted there)" \
    "$amber" workspace status my-project
check "exits 3 for it" test "$(code_of "$amber" workspace status my-project)" = 3
check "claims no protection for that either" claims_none my-project
check "refuses to close a mount of another state directory" fails_with "does not match" "$amber" workspace close my-project
check "leaves that mount attached" mountpoint -q "$mnt"
plain_unmount "$mnt"
# The workspace `b` has never been mounted, so its state directory would take any backing directory.
mkdir -p "$work/impostor"
check "mounts another backing directory with a workspace's state and mountpoint" plain_mount "$work/impostor" "$new/m" "$new/s"
check "is not protected by another backing directory" says "b: not protected (the mount there records history for another backing directory)" \
    "$amber" workspace status b
plain_unmount "$new/m"
check "fails to open a workspace whose state belongs to another tree" fails_with "another backing tree" timeout 20 "$amber" workspace open b
check "exits 1 when the mount fails" test "$(code_of timeout 20 "$amber" workspace open b)" = 1

# A daemon that died leaves its mount in the table.
check "opens the workspace again" open_workspace my-project "$mnt"
check "is protected again" says "my-project: protected" "$amber" workspace status my-project
kill -9 "$daemon"
wait "$daemon" 2>/dev/null || true
check "says not protected once the daemon is killed" says "my-project: not protected (the daemon does not answer)" \
    "$amber" workspace status my-project
check "exits 3 for a dead daemon" test "$(code_of "$amber" workspace status my-project)" = 3
check "refuses to remove a workspace with a dead mount" fails_with "close it first" "$amber" workspace remove my-project
fusermount3 -u -z "$mnt"
check "opens after a killed daemon" open_workspace my-project "$mnt"
check "is protected after recovery" settles_protected my-project
check "closes it" quietly "$amber" workspace close my-project
wait "$daemon" || true

# Odd paths mount too, and an index that is missing or can't be read is never taken for a clean one.
odd_state=$(sed -n 's/^workspace odd [^ ]* [^ ]* \([^ ]*\).*/\1/p' "$registry")
check "opens a workspace whose paths have a newline and a space" open_workspace odd "$work/odd mount"
check "protects it" says "odd: protected" "$amber" workspace status odd
printf 'kept\n' > "$work/odd mount/file.txt"
check "writes into its backing directory" test "$(cat "$odd/file.txt")" = kept
check "stays protected" settles_protected odd
mv "$odd_state/amber.db" "$work/hidden.db"
check "claims nothing while the index is missing" bash -c "'$amber' workspace status odd 2>&1 | grep -q '^odd: unknown (.*amber.db'"
check "exits 1 for it" test "$(code_of "$amber" workspace status odd)" = 1
check "claims no protection for it" claims_none odd
mv "$work/hidden.db" "$odd_state/amber.db"
check "is protected again with its index" says "odd: protected" "$amber" workspace status odd
check "closes it too" quietly "$amber" workspace close odd
wait "$daemon" 2>/dev/null || true
second_state=$(sed -n 's/^workspace second [^ ]* [^ ]* \([^ ]*\).*/\1/p' "$registry")
mkdir -p "$second_state"
printf 'not a database\n' > "$second_state/amber.db"
check "says when an index can't be read" bash -c "'$amber' workspace status second 2>&1 | grep -q \"^second: not protected (not mounted; can't read its history index\""
check "exits 3 for it" test "$(code_of "$amber" workspace status second)" = 3
rm -r "$second_state"

# Removing a workspace unregisters it, and nothing more.
before=$(snapshot "$project")
removal=$("$amber" workspace remove my-project 2>&1) && removed=0 || removed=$?
check "removes a workspace" test "$removed" = 0
check "says where the history stays" grep -qxF "  its history remains in $state" <<<"$removal"
check "says that the mountpoint stays" grep -qF "the mountpoint $mnt and the backing directory $project were left as they are" <<<"$removal"
check "unregisters it" bash -c "! '$amber' workspace list | grep -q '^my-project	'"
check "keeps the history" test -f "$state/amber.db" -a -d "$state/objects"
check "keeps the mountpoint" test -d "$mnt"
check "keeps the backing directory as it was" test "$before" = "$(snapshot "$project")"
check "refuses to remove an unknown workspace" fails_with "no workspace is named my-project" "$amber" workspace remove my-project
check "registers it again with its history" quietly "$amber" workspace add "$project"
check "finds the same state directory" grep -q "^workspace my-project [^ ]* [^ ]* $state\$" "$registry"

# Git's exclude line is written only when asked for, and once.
repo=$work/repo
mkdir -p "$repo"
if command -v git >/dev/null; then
    git init -q -b main "$repo" 2>/dev/null
else
    mkdir -p "$repo/.git/info"
    printf 'ref: refs/heads/main\n' > "$repo/.git/HEAD"
fi
printf 'tracked\n' > "$repo/file.txt"
before=$(snapshot "$repo")
before_but_exclude=$(snapshot "$repo" -path ./.git/info/exclude -prune -o)
check "registers a work tree without the flag" quietly "$amber" workspace add "$repo"
check "changes nothing under the backing directory without the flag" test "$before" = "$(snapshot "$repo")"
check "shows the branch" says "  git: branch main" "$amber" workspace status repo
"$amber" workspace remove repo >/dev/null
check "adds the exclude line when asked" bash -c "'$amber' workspace add '$repo' --git-exclude | grep -qF 'added the line /.amber/ to $repo/.git/info/exclude'"
check "writes the exclude line" grep -qx '/.amber/' "$repo/.git/info/exclude"
"$amber" workspace remove repo >/dev/null
check "leaves the exclude line when the workspace is removed" grep -qx '/.amber/' "$repo/.git/info/exclude"
check "says that the line is there already" bash -c "'$amber' workspace add '$repo' --git-exclude | grep -q 'already'"
check "writes the exclude line once" test "$(grep -cx '/.amber/' "$repo/.git/info/exclude")" = 1
check "changes nothing else under the work tree" test "$before_but_exclude" = "$(snapshot "$repo" -path ./.git/info/exclude -prune -o)"
if command -v git >/dev/null; then
    check "opens the work tree" open_workspace repo "$HOME/Amber/repo"
    check "keeps .amber out of Git's untracked files" bash -c "git -C '$HOME/Amber/repo' status --porcelain | grep -qx '?? file.txt' && ! git -C '$HOME/Amber/repo' status --porcelain | grep -q amber"
    "$amber" workspace close repo
    wait "$daemon" || true
fi

# A `.git` file: a submodule's or a moved Git directory, by an absolute and by a relative path.
mkdir -p "$work/gitdirs/absolute/info" "$work/gitdirs/relative" "$work/sub-absolute" "$work/sub-relative"
printf 'ref: refs/heads/topic\n' > "$work/gitdirs/absolute/HEAD"
printf '*.log' > "$work/gitdirs/absolute/info/exclude"
printf '0123456789abcdef0123456789abcdef01234567\n' > "$work/gitdirs/relative/HEAD"
printf 'gitdir: %s\n' "$work/gitdirs/absolute" > "$work/sub-absolute/.git"
printf 'gitdir: ../gitdirs/relative\n' > "$work/sub-relative/.git"
before=$(snapshot "$work/sub-absolute")
check "follows a .git file" quietly "$amber" workspace add "$work/sub-absolute" --git-exclude
check "ends the last line before the exclude line" test "$(cat "$work/gitdirs/absolute/info/exclude")" = '*.log
/.amber/'
"$amber" workspace remove sub-absolute >/dev/null
"$amber" workspace add "$work/sub-absolute" --git-exclude >/dev/null
check "writes it once through a .git file" test "$(grep -cx '/.amber/' "$work/gitdirs/absolute/info/exclude")" = 1
check "leaves the work tree of a .git file alone" test "$before" = "$(snapshot "$work/sub-absolute")"
check "shows another branch" says "  git: branch topic" "$amber" workspace status sub-absolute
check "follows a relative .git file and makes info" quietly "$amber" workspace add "$work/sub-relative" --git-exclude
check "writes the line there" test "$(cat "$work/gitdirs/relative/info/exclude")" = '/.amber/'
check "shows a detached commit" says "  git: detached at 0123456789ab" "$amber" workspace status sub-relative

# A linked worktree shares the exclude file of its repository.
mkdir -p "$repo/.git/worktrees/linked" "$work/linked"
printf 'ref: refs/heads/experiment\n' > "$repo/.git/worktrees/linked/HEAD"
printf '../..\n' > "$repo/.git/worktrees/linked/commondir"
printf 'gitdir: %s\n' "$repo/.git/worktrees/linked" > "$work/linked/.git"
sed -i '/^\/\.amber\/$/d' "$repo/.git/info/exclude"
check "uses a linked worktree's common directory" bash -c "'$amber' workspace add '$work/linked' --git-exclude | grep -qF '$repo/.git/worktrees/linked/../../info/exclude'"
check "writes the line in the repository's exclude file" test "$(grep -cx '/.amber/' "$repo/.git/info/exclude")" = 1
check "writes nothing in the worktree's own Git directory" test ! -e "$repo/.git/worktrees/linked/info"
check "shows the worktree's branch" says "  git: branch experiment" "$amber" workspace status linked
mkdir -p "$work/plain"
check "says when there is no work tree" bash -c "'$amber' workspace add '$work/plain' --git-exclude | grep -q \"isn't a Git work tree\""
check "writes nothing in a plain directory" test -z "$(ls -A "$work/plain")"

# The login service.
unit=$units/amber-my-project.service
link=$units/default.target.wants/amber-my-project.service
before=$(outside)
check "installs a login service" quietly "$amber" service install my-project
check "writes the unit" test "$(cat "$unit")" = "[Unit]
Description=Amber workspace my-project

[Service]
Type=exec
ExecStart=$amber workspace open my-project
ExecStop=-$amber workspace close my-project
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target"
check "makes the unit readable" test "$(stat -c %a "$unit")" = 644
check "enables it with a relative link" test "$(readlink "$link")" = ../amber-my-project.service
check "sets automount" bash -c "'$amber' workspace list | grep -q '^my-project	.*	automount\$'"
check "names the command that systemd needs" bash -c "'$amber' service install my-project 2>/dev/null | grep -qx '  systemctl --user daemon-reload'"
check "doesn't say that the service runs" bash -c "! '$amber' service install my-project 2>&1 | grep -Eiq 'is running|is active|has started|is started|is mounted'"
check "says that nothing was started" bash -c "'$amber' service install my-project 2>/dev/null | grep -q 'nothing was started'"
check "installs twice without change" test "$(readlink "$link")" = ../amber-my-project.service -a "$(ls "$units" | wc -l)" = 2
check "touches nothing outside the units and the registry" test "$before" = "$(outside)"
check "writes only systemd user units under the configuration directory" \
    test -z "$(find "$XDG_CONFIG_HOME" -mindepth 1 ! -path "$XDG_CONFIG_HOME/systemd" ! -path "$units" ! -path "$units/*")"
check "refuses to remove a workspace with a login service" fails_with "amber service remove my-project" "$amber" workspace remove my-project
check "refuses an unknown workspace" fails_with "no workspace is named nothing" "$amber" service install nothing
check "installs nothing for it" test ! -e "$units/amber-nothing.service"
printf '[Unit]\nDescription=Mine\n' > "$units/amber-base.service"
check "refuses to replace a unit that it didn't write" fails_with "wasn't written by Amber" "$amber" service install base
check "leaves that unit alone" test "$(cat "$units/amber-base.service")" = "[Unit]
Description=Mine"
check "enables nothing for it" test ! -e "$units/default.target.wants/amber-base.service"
check "refuses to remove a unit that it didn't write" fails_with "wasn't written by Amber" "$amber" service remove base
check "still leaves that unit alone" test -f "$units/amber-base.service"
rm "$units/amber-base.service"
ln -s /somewhere/else "$units/default.target.wants/amber-base.service"
check "refuses to replace a link that it didn't make" fails_with "isn't a link that Amber made" "$amber" service install base
check "leaves that link alone" test "$(readlink "$units/default.target.wants/amber-base.service")" = /somewhere/else
check "writes no unit beside it" test ! -e "$units/amber-base.service"
rm "$units/default.target.wants/amber-base.service"
printf '[Unit]\nDescription=Mine\n' > "$units/amber-plain.service"
check "removes a workspace beside a unit that Amber didn't write" quietly "$amber" workspace remove plain
check "leaves that unit as well" test -f "$units/amber-plain.service"
rm "$units/amber-plain.service"
ln -sf "$unit" "$link"
check "takes over a link as systemctl enable writes it" quietly "$amber" service install my-project
check "makes it relative" test "$(readlink "$link")" = ../amber-my-project.service
check "removes a login service" quietly "$amber" service remove my-project
check "deletes the unit and the link" test ! -e "$unit" -a ! -L "$link"
check "clears automount" bash -c "! '$amber' workspace list | grep -q automount"
check "still touches nothing outside the units and the registry" test "$before" = "$(outside)"
check "names the command after removing too" bash -c "'$amber' service install my-project >/dev/null 2>&1 && '$amber' service remove my-project | grep -qx '  systemctl --user daemon-reload'"
check "registers a workspace with automount" quietly "$amber" workspace add "$work/full" --automount --mountpoint "$work/full-mount"
check "installs every automount workspace when none is named" quietly "$amber" service install
check "installs only those" test "$(ls "$units" | sort | tr '\n' ' ')" = "amber-full.service default.target.wants "
check "removes every automount workspace's service when none is named" quietly "$amber" service remove
check "leaves no unit" test -z "$(find "$units" -type f -o -type l)"
check "refuses to install when no workspace has automount" fails_with "no workspace has automount" "$amber" service install
mkdir "$work/bin dir"
cp "$amber" "$work/bin dir/amber"
check "refuses a binary path that a unit would need quoted" fails_with "quoted" "$work/bin dir/amber" service install full
check "writes no unit with such a path" test -z "$(find "$units" -type f -o -type l)"
check "writes under HOME without XDG_CONFIG_HOME" bash -c "unset XDG_CONFIG_HOME; '$amber' service install full >/dev/null 2>&1 && test -f '$HOME/.config/systemd/user/amber-full.service' && '$amber' service remove full >/dev/null && test ! -e '$HOME/.config/systemd/user/amber-full.service'"

# Two commands at once both land.
for i in 1 2 3 4 5 6 7 8; do
    mkdir -p "$work/many/dir$i"
done
pids=()
for i in 1 2 3 4 5 6 7 8; do
    "$amber" workspace add "$work/many/dir$i" >/dev/null 2>&1 &
    pids+=($!)
done
together=0
for pid in "${pids[@]}"; do
    wait "$pid" || together=$((together + 1))
done
check "lets concurrent registrations all succeed" test "$together" = 0
check "registers every one of them" test "$("$amber" workspace list | grep -c "^dir[1-8]	$work/many/dir[1-8]	")" = 8
check "leaves no temp file" test -z "$(find "$registry_dir" -maxdepth 1 -name 'workspaces.tmp-*')"
check "keeps the registry private after rewriting it" test "$(stat -c %a "$registry")" = 600

# A registry that doesn't parse is reported by every command, and left as it is.
cp "$registry" "$work/registry.good"
corrupt() {
    local text=$1
    shift
    local before output
    before=$(sha256sum < "$registry")
    if output=$("$@" 2>&1); then
        return 1
    fi
    [[ $output == *"$text"* ]] && [ "$before" = "$(sha256sum < "$registry")" ] && [ -z "$(find "$registry_dir" -maxdepth 1 -name 'workspaces.tmp-*')" ]
}
printf 'workspace broken\n' >> "$registry"
bad=$(($(wc -l < "$registry")))
mkdir -p "$work/late"
check "workspace add reports a corrupt registry" corrupt "line $bad of the registry" "$amber" workspace add "$work/late"
check "workspace list reports it" corrupt "line $bad of the registry" "$amber" workspace list
check "workspace status reports it" corrupt "line $bad of the registry" "$amber" workspace status
check "workspace status exits 1 for it" test "$(code_of "$amber" workspace status)" = 1
check "workspace open reports it" corrupt "line $bad of the registry" timeout 20 "$amber" workspace open my-project
check "workspace close reports it" corrupt "line $bad of the registry" "$amber" workspace close my-project
check "workspace remove reports it" corrupt "line $bad of the registry" "$amber" workspace remove my-project
check "service install reports it" corrupt "line $bad of the registry" "$amber" service install my-project
check "service remove reports it" corrupt "line $bad of the registry" "$amber" service remove my-project
check "writes no unit for it" test -z "$(find "$units" -type f -o -type l)"
check "registers nothing in it" bash -c "! grep -q late '$registry'"
printf 'amber-registry 9\n' > "$registry"
check "reports a registry of another version" corrupt "line 1 of the registry" "$amber" workspace add "$work/late"
check "lists nothing from it" corrupt "line 1 of the registry" "$amber" workspace list
cp "$work/registry.good" "$registry"
printf 'workspace base /a /b /c\n' >> "$registry"
check "reports a repeated name" corrupt "repeats the name" "$amber" workspace list
cp "$work/registry.good" "$registry"
check "reads the registry again once it is mended" test "$("$amber" workspace list | wc -l)" -ge 8

echo "$failures failed"
[ "$failures" -eq 0 ]
