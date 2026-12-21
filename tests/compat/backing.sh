#!/bin/bash
# Writes made directly in the backing directory, while the workspace is mounted and while it
# isn't, and what Amber says about them.
#   tests/compat/backing.sh AMBER RESULTS
source "$(dirname "$(realpath "$0")")/lib.sh"
setup_workspace

note "while mounted: append to notes.txt and create src/direct.txt in the backing directory"
printf 'direct while mounted\n' >> "$REPO/notes.txt"
printf 'made directly\n' > "$REPO/src/direct.txt"
sleep 1
am status "$WS"
am coverage
am history notes.txt
note "amber check finds them"
am check
am status "$WS"
am history notes.txt
am history src/direct.txt
snap
am coverage

note "a checkpoint now (it runs the reconcile walk first)"
am checkpoint create after-direct

note "unmounted: edit src/words.txt and delete README.md in the backing directory, then mount again"
unmount_ws
printf 'direct while unmounted\n' >> "$REPO/src/words.txt"
rm "$REPO/README.md"
mount_ws
am status "$WS"
am history src/words.txt
am history README.md
snap
am coverage
group=$(amber activity --workspace "$WS" | awk '/outside the mount/ {print $3; exit}')
echo "external entry ref: ${group:-none}" >> "$LOG"

note "what undo and restore offer for a file changed outside the mount"
v=$(amber history src/words.txt --workspace "$WS" | awk 'NR > 2 && $1 ~ /^v/ {print $1}' | tail -1)
[[ -n $v ]] && am restore "$v"
am restore c1
