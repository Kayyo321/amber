#!/bin/bash
# GNU nano through an Amber mount, driven through a pseudo-terminal with its default settings
# (no nanorc of the user's: HOME is empty).
#   tests/compat/nano.sh AMBER RESULTS
source "$(dirname "$(realpath "$0")")/lib.sh"
here=$(dirname "$(realpath "$0")")
setup_workspace
echo "nano: $(nano --version | head -1)" >> "$LOG"
export HOME=$WORK/home
steps() { printf '%s\n' "$@" > "$WORK/steps"; }
drive() { (cd "$MNT" && python3 "$here/pty_drive.py" "$WORK/steps" -- "$@") >> "$LOG" 2>&1; }

# In nano: Alt+/ goes to the last line, Ctrl+O writes (Enter accepts the name), Ctrl+X leaves.
note "edit an existing file, save with Ctrl+O, leave with Ctrl+X"
printf 'alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\n' > "$WORK/want1"
steps "sleep 1" "send \x1b/" "send foxtrot" "send \x0f" "sleep 0.5" "send \r" "sleep 1" "send \x18" "wait_exit 5"
drive nano src/words.txt
sleep 1
same_bytes src/words.txt "$WORK/want1"
ls -la "$REPO/src" >> "$LOG"
am history src/words.txt
snap

note "two saves in one session"
printf 'alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nhotel\n' > "$WORK/want2"
steps "sleep 1" "send \x1b/" "send golf" "send \x0f" "sleep 0.5" "send \r" "sleep 2" "send \rhotel" "send \x0f" "sleep 0.5" "send \r" "sleep 1" "send \x18" "wait_exit 5"
drive nano src/words.txt
same_bytes src/words.txt "$WORK/want2"
am history src/words.txt
snap

note "create a new file"
printf 'a new file from nano\n' > "$WORK/want3"
steps "sleep 1" "send a new file from nano" "send \x0f" "sleep 0.5" "send \r" "sleep 1" "send \x18" "wait_exit 5"
drive nano src/new.txt
same_bytes src/new.txt "$WORK/want3"
am history src/new.txt

note "search within a file with Ctrl+W (reads only)"
steps "sleep 1" "send \x17" "send bravo\r" "sleep 0.5" "send \x18" "wait_exit 5"
drive nano src/words.txt
snap

note "nano told to hang up while a change is unsaved: its emergency save"
steps "sleep 1" "send \x1b/" "send unsaved-india" "sleep 6"
(cd "$MNT" && exec python3 "$here/pty_drive.py" "$WORK/steps" -- nano src/words.txt) >> "$LOG" 2>&1 &
drv=$!
sleep 2.5
pkill -HUP -P "$drv" -x nano || echo "no nano to hang up" >> "$LOG"
wait $drv 2> /dev/null
sleep 1
ls -la "$REPO/src" >> "$LOG"
am history src/words.txt
am history src/words.txt.save
snap

note "reopen after the hang-up and save"
printf 'alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\ngolf\nhotel\njuliet\n' > "$WORK/want4"
answer=()
[[ -e $REPO/src/.words.txt.swp ]] && { echo "nano's lock file is still there; answering its question with y" >> "$LOG"; answer=("send y"); }
steps "sleep 1" "${answer[@]}" "send \x1b/" "send juliet" "send \x0f" "sleep 0.5" "send \r" "sleep 1" "send \x18" "wait_exit 5"
drive nano src/words.txt
same_bytes src/words.txt "$WORK/want4"
am history src/words.txt

note "what undo offers for the nano group, previewed only"
group=$(amber activity --workspace "$WS" | awk '$3 ~ /^g[0-9]+$/ && /nano/ {print $3; exit}')
echo "newest nano group: ${group:-none}" >> "$LOG"
[[ -n $group ]] && am review "$group" && am undo "$group"
am check
ls "$MNT/.amber/by-proc" >> "$LOG"
