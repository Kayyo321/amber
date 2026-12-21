#!/bin/bash
# An independently created Git worktree of the workspace's repository, outside the mount.
#   tests/compat/worktree.sh AMBER RESULTS
source "$(dirname "$(realpath "$0")")/lib.sh"
setup_workspace

note "git worktree add, run in the mount, for a worktree outside it"
ev git -C "$MNT" worktree add -q "$WORK/side" -b side
ev git -C "$MNT" worktree list
am status "$WS"
am coverage
snap

note "edit and commit in the outside worktree"
printf 'edited in the side worktree\n' >> "$WORK/side/notes.txt"
printf 'new in the side worktree\n' > "$WORK/side/src/side.txt"
ev gitc -C "$WORK/side" add -A
ev gitc -C "$WORK/side" commit -qm side-work
am check
am status "$WS"
am coverage
am history notes.txt
am history src/side.txt
snap

note "bring the side branch into the workspace's own worktree with git merge, through the mount"
ev gitc -C "$MNT" merge -q --no-edit side
am history notes.txt
am history src/side.txt
snap

note "the outside worktree registered as a workspace of its own"
ev amber workspace add "$WORK/side" --name side --mountpoint "$WORK/side-mnt"
ev amber workspace list
am coverage
ev amber workspace remove side
ev git -C "$MNT" worktree remove --force "$WORK/side"
