#!/bin/bash
# Kate through an Amber mount, on a private Xvfb display, driven with xdotool. Kate gets its own
# empty HOME and XDG directories and a private D-Bus session; the user's Wayland display is
# removed from its environment so that no window can appear on the real screen.
#   tests/compat/kate.sh AMBER RESULTS
source "$(dirname "$(realpath "$0")")/lib.sh"
setup_workspace
echo "kate: $(kate --version 2> /dev/null)" >> "$LOG"
KH=$WORK/khome
mkdir -p "$KH/.config"
printf '[user]\n\tname = compat\n\temail = compat@example.invalid\n' > "$KH/.gitconfig"
exec 9> "$WORK/displayfd"
Xvfb -displayfd 9 -screen 0 1280x800x24 -nolisten tcp > "$WORK/xvfb.log" 2>&1 &
XVFB=$!
CLEANUP_HOOKS+=('kate_stop; kill $XVFB 2> /dev/null; wait $XVFB 2> /dev/null')
for _ in $(seq 50); do [[ -s $WORK/displayfd ]] && break; sleep 0.1; done
export DISPLAY=:$(head -1 "$WORK/displayfd")
KENV=(env -u WAYLAND_DISPLAY -u QT_WAYLAND_RECONNECT -u DBUS_SESSION_BUS_ADDRESS QT_QPA_PLATFORM=xcb
    HOME="$KH" XDG_CONFIG_HOME="$KH/.config" XDG_DATA_HOME="$KH/.local/share" XDG_CACHE_HOME="$KH/.cache" XDG_STATE_HOME="$KH/.local/state")
KATE=
shot() { import -window root "$RESULTS/$1.png" 2> /dev/null; }
kate_start() {
    (cd "$MNT" && exec "${KENV[@]}" dbus-run-session -- kate -n "$@") >> "$WORK/kate.log" 2>&1 &
    KATE=$!
    # Kate can take more than ten seconds to map its main window on a fresh profile.
    local w
    for _ in $(seq 150); do
        for w in $(xdotool search --name 'Kate' 2> /dev/null); do
            xdotool getwindowname "$w" | grep -q ' Kate$' && break 2
        done
        sleep 0.2
    done
    sleep 3
    focus
}
# focus: the Kate main window (its title ends in "Kate"), focused. Without a window manager Kate
# keeps its default 800x533 at the screen's corner, and the coordinates below are for that layout.
focus() {
    local w
    for w in $(xdotool search --name 'Kate' 2> /dev/null); do
        if xdotool getwindowname "$w" | grep -q ' Kate$'; then
            xdotool windowfocus --sync "$w" 2> /dev/null
            echo "kate window: $(xdotool getwindowgeometry "$w" | tr '\n' ' ')" >> "$LOG"
            return
        fi
    done
}
kate_stop() {
    [[ -n $KATE ]] || return 0
    focus
    xdotool key ctrl+q
    for _ in $(seq 50); do kill -0 "$KATE" 2> /dev/null || break; sleep 0.2; done
    if kill -0 "$KATE" 2> /dev/null; then
        echo "kate did not leave on Ctrl+Q; terminated" >> "$LOG"
        pkill -TERM -P "$KATE" 2> /dev/null
        kill -TERM "$KATE" 2> /dev/null
        wait "$KATE" 2> /dev/null
    fi
    KATE=
}
# The bottom bar's Search and Terminal buttons, the left bar's Projects and Git buttons, and the
# first rows of a side panel sit at fixed places in Kate's default 800x533 window.
click() { xdotool mousemove "$1" "$2" click "${3:-1}"; sleep 1; }
k() { xdotool key --delay 80 "$@"; sleep 0.4; }
t() { xdotool type --delay 40 "$1"; sleep 0.4; }
src_ls() { ls -la "$REPO" "$REPO/src" >> "$LOG"; }

note "open the Git repository's folder with a file (the project plugin loads the repository); browse"
kate_start "$MNT/src/words.txt"
shot 01-open
snap

note "edit the file and save with Ctrl+S"
k ctrl+End
t "foxtrot"
k ctrl+s
sleep 2
shot 02-saved
same_bytes src/words.txt
am history src/words.txt
src_ls
snap

note "edit and save again"
k Return
t "golf"
k ctrl+s
sleep 2
same_bytes src/words.txt
am history src/words.txt
snap

note "create a file: Ctrl+N, type, Ctrl+S, name it in the save dialog"
k ctrl+n
t "a new file from kate"
k ctrl+s
sleep 2
shot 03-savedialog
t "$MNT/src/new.txt"
k Return
sleep 2
shot 04-created
same_bytes src/new.txt
am history src/new.txt
src_ls

note "search across the workspace: Search panel, scope In Current Project, for bravo"
click 200 517
click 666 319
click 656 446
click 200 319
t "bravo"
k Return
sleep 2
shot 05-search
snap

note "rename notes.txt to notes-renamed.txt from the Projects panel (filtered to that one file)"
click 22 143
click 140 484
t "notes"
sleep 1.5
shot 06-projects-filtered
click 96 124 3
shot 07-context
click 154 167
k ctrl+a
t "notes-renamed.txt"
k Return
sleep 2
shot 08-renamed
ls "$REPO" >> "$LOG"
am history notes.txt
am history notes-renamed.txt

note "delete README.md from the Projects panel (filtered), confirming Yes"
click 140 484
k ctrl+a
t "README"
sleep 1.5
click 96 124 3
shot 09-context
click 148 193
sleep 1
shot 10-confirm
k Return
sleep 2
ls "$REPO" >> "$LOG"
am history README.md
snap

note "terminal panel: make build, make test, git stash with stash pop, git checkout of a file"
click 335 517
sleep 3
# Keyboard focus stays in the editor until the terminal itself is clicked.
click 500 420
t "make build && make test"
k Return
sleep 3
t "echo stash-me >> src/greet.sh && git stash -q && git stash pop -q && git checkout -- src/greet.sh"
k Return
sleep 3
shot 11-terminal
am history out/all.txt
am history src/greet.sh
snap

note "integrated source control: Git panel, Stage All on the first section's menu, Commit with a message"
click 22 187
shot 12-git
click 95 143 3
shot 13-git-menu
click 154 161
sleep 1
click 98 91
t "kate commit"
shot 14-commit
click 551 413
sleep 2
shot 15-committed
git -C "$REPO" log --oneline --stat >> "$LOG" 2>&1
git -C "$REPO" status --short >> "$LOG" 2>&1
snap

note "quit (Ctrl+Q) and restart with the same file, edit and save"
kate_stop
kate_start "$MNT/src/words.txt"
shot 07-reopened
k ctrl+End
k Return
t "hotel"
k ctrl+s
sleep 2
same_bytes src/words.txt
am history src/words.txt
kate_stop

note "automatic saving: katerc sets Auto Save on, interval 3 s; edit without saving and wait"
cat >> "$KH/.config/katerc" << 'EOF'

[KTextEditor Document]
Auto Save=true
Auto Save Interval=3
Auto Save On Focus Out=true
EOF
kate_start "$MNT/src/words.txt"
k ctrl+End
k Return
t "india-autosaved"
sleep 8
shot 08-autosave
same_bytes src/words.txt
grep -q india-autosaved "$REPO/src/words.txt" && echo "autosave wrote the edit" >> "$LOG" || echo "autosave did NOT write the edit" >> "$LOG"
am history src/words.txt
kate_stop

note "everything Kate's saves left in history, and what undo offers"
ls -la "$REPO/src" >> "$LOG"
am activity --limit 40
group=$(amber activity --workspace "$WS" | awk '$3 ~ /^g[0-9]+$/ && /kate/ {print $3; exit}')
echo "newest kate group: ${group:-none}" >> "$LOG"
[[ -n $group ]] && am review "$group" && am undo "$group" && am diff "$group" --stat
for f in src/new.txt notes-renamed.txt notes.txt README.md src/.words.txt.kate-swp src/.new.txt.kate-swp; do am history "$f"; done
am check
ls "$MNT/.amber/by-proc" >> "$LOG"
cp "$WORK/kate.log" "$RESULTS/kate.log" 2> /dev/null
