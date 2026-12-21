#!/bin/bash
# Cursor (the Electron editor installed as /usr/share/cursor) opening an Amber workspace on a
# private Xvfb display, with an isolated profile: its own HOME, --user-data-dir and
# --extensions-dir in scratch, a private D-Bus session, and an environment cleared of the user's
# display and session variables. Nothing is signed in and nothing is accepted: the script records
# what the application shows, what it wrote through the mount while it was open, and stops it.
#   tests/compat/cursor.sh AMBER RESULTS
source "$(dirname "$(realpath "$0")")/lib.sh"
setup_workspace
CUR=/usr/share/cursor/cursor
echo "cursor: $(cursor --version 2> /dev/null | head -1) (product: $(grep -o '"nameLong": *"[^"]*"' /usr/share/cursor/resources/app/product.json | head -1))" >> "$LOG"
CH=$WORK/chome
mkdir -p "$CH"
# Electron's IPC socket path must fit in 107 bytes, so the runtime directory is a short one.
CRUN=$(mktemp -d /tmp/acur.XXXXXX)
exec 9> "$WORK/displayfd"
Xvfb -displayfd 9 -screen 0 1280x800x24 -nolisten tcp > "$WORK/xvfb.log" 2>&1 &
XVFB=$!
for _ in $(seq 50); do [[ -s $WORK/displayfd ]] && break; sleep 0.1; done
D=:$(head -1 "$WORK/displayfd")
# Every process of this run has HOME=$CH; that is how they are found again to stop them.
stop_cursor() {
    local p pids=()
    for p in /proc/[0-9]*; do
        { tr '\0' '\n' < "$p/environ"; } 2> /dev/null | grep -qx "HOME=$CH" && pids+=("${p#/proc/}")
    done
    [[ ${#pids[@]} -gt 0 ]] && kill -TERM "${pids[@]}" 2> /dev/null
    sleep 3
    pids=()
    for p in /proc/[0-9]*; do
        { tr '\0' '\n' < "$p/environ"; } 2> /dev/null | grep -qx "HOME=$CH" && pids+=("${p#/proc/}")
    done
    [[ ${#pids[@]} -gt 0 ]] && kill -KILL "${pids[@]}" 2> /dev/null
    echo "cursor processes left after stop: ${#pids[@]} (killed)" >> "$LOG"
}
CLEANUP_HOOKS+=('stop_cursor; sed "s#$WORK#\$WORK#g" "$WORK/cursor.log" > "$RESULTS/cursor.log"; kill $XVFB 2> /dev/null; wait $XVFB 2> /dev/null; rm -rf "$CRUN"')

note "start Cursor on the mounted workspace folder and wait 30 s"
(cd "$MNT" && exec env -i PATH=/usr/bin:/bin HOME="$CH" DISPLAY="$D" XDG_RUNTIME_DIR="$CRUN" LANG=C.UTF-8 \
    dbus-run-session -- "$CUR" --user-data-dir="$WORK/cud" --extensions-dir="$WORK/cext" \
    --ozone-platform=x11 --disable-gpu "$MNT") > "$WORK/cursor.log" 2>&1 &
sleep 30
import -display "$D" -window root "$RESULTS/01-start.png" 2> /dev/null
echo "windows:" >> "$LOG"
for w in $(DISPLAY=$D xdotool search --name . 2> /dev/null); do
    n=$(DISPLAY=$D xdotool getwindowname "$w" 2> /dev/null)
    [[ -n $n ]] && echo "  $n" >> "$LOG"
done
note "what Cursor wrote through the mount before anything was clicked"
snap
ls -la "$REPO" >> "$LOG"
am check
stop_cursor
