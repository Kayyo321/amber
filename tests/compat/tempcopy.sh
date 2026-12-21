#!/bin/bash
# An IDE-style temporary copy of the workspace: the tree is copied elsewhere, edited there, and a
# file is copied back, once into the backing directory and once through the mount.
#   tests/compat/tempcopy.sh AMBER RESULTS
source "$(dirname "$(realpath "$0")")/lib.sh"
setup_workspace

# A copy of the mount can hold .amber's read-only directories; make them removable at the end.
CLEANUP_HOOKS+=('chmod -R u+w "$WORK/ide-copy" 2> /dev/null')
note "copy the mounted tree elsewhere with cp -a (what comes along: .amber too?)"
ev cp -a "$MNT/." "$WORK/ide-copy/"
ev ls -a "$WORK/ide-copy"
du -sh "$WORK/ide-copy/.amber" 2> /dev/null | sed "s#$WORK#\$WORK#" >> "$LOG"
am activity

note "edit in the copy; nothing reaches the workspace"
printf 'edited in the temporary copy\n' >> "$WORK/ide-copy/src/words.txt"
printf 'second file edited in the copy\n' >> "$WORK/ide-copy/notes.txt"
am check
am status "$WS"

note "copy src/words.txt back into the backing directory"
cp "$WORK/ide-copy/src/words.txt" "$REPO/src/words.txt"
am check
am status "$WS"
am history src/words.txt
am coverage

note "copy notes.txt back through the mount"
cp "$WORK/ide-copy/notes.txt" "$MNT/notes.txt"
am history notes.txt
snap
