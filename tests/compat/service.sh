#!/bin/bash
# The systemd user unit that `amber service install` writes, run for real under the user's
# systemd without installing anything persistent: the unit is written under a scratch
# XDG_CONFIG_HOME, copied under a unique name into $XDG_RUNTIME_DIR/systemd/user (runtime units
# vanish at logout) with Environment= lines giving it this run's XDG_STATE_HOME and XDG_DATA_HOME,
# started, written through, stopped, and removed again; systemd is reloaded after each change.
#   tests/compat/service.sh AMBER RESULTS
source "$(dirname "$(realpath "$0")")/lib.sh"
make_repo
ev amber workspace add "$REPO" --name "$WS" --mountpoint "$MNT"
ev amber service install "$WS"
unit_src=$WORK/config/systemd/user/amber-$WS.service
ev cat "$unit_src"
ev find "$WORK/config" -type l -printf '%p -> %l\n'
[[ -n ${XDG_RUNTIME_DIR:-} && -d $XDG_RUNTIME_DIR ]] || { echo "no XDG_RUNTIME_DIR; stopped" >> "$LOG"; exit 0; }
systemctl --user is-system-running > /dev/null 2>&1 || echo "user manager state: $(systemctl --user is-system-running 2>&1)" >> "$LOG"
rundir=$XDG_RUNTIME_DIR/systemd/user
made_rundir=no
[[ -d $rundir ]] || { mkdir -p "$rundir" && made_rundir=yes; }
name=amber-compat-test-$$-$RANDOM.service
unit=$rundir/$name
[[ -e $unit ]] && { echo "$unit exists; stopped" >> "$LOG"; exit 1; }
cleanup_unit() {
    systemctl --user stop "$name" > /dev/null 2>&1
    rm -f "$unit"
    [[ $made_rundir == yes ]] && rmdir "$rundir" 2> /dev/null
    systemctl --user daemon-reload
    systemctl --user reset-failed "$name" > /dev/null 2>&1
}
CLEANUP_HOOKS+=(cleanup_unit)
# The unit as written, with the scratch environment added to its [Service] section.
awk -v s="$WORK/state" -v d="$WORK/data" '{print} /^\[Service\]/ {print "Environment=XDG_STATE_HOME=" s; print "Environment=XDG_DATA_HOME=" d}' "$unit_src" > "$unit"
echo "runtime unit: \$XDG_RUNTIME_DIR/systemd/user/$name" >> "$LOG"
sed "s#$WORK#\$WORK#g" "$unit" >> "$LOG"
ev systemctl --user daemon-reload
note "start the unit"
ev systemctl --user start "$name"
for _ in $(seq 100); do mountpoint -q "$MNT" && break; sleep 0.1; done
ev systemctl --user status "$name" --no-pager --lines 5
ev amber status "$WS"
ev amber coverage --workspace "$WS"
note "write through the mount"
printf 'written while systemd runs the mount\n' >> "$MNT/notes.txt"
sleep 0.5
ev amber history notes.txt --workspace "$WS"
note "stop the unit"
ev systemctl --user stop "$name"
sleep 1
is_mounted && echo "still mounted after stop" >> "$LOG" || echo "unmounted after stop" >> "$LOG"
ev systemctl --user show "$name" -p ActiveState -p Result -p ExecMainStatus -p NRestarts
ev amber workspace status "$WS"
ev cat "$REPO/notes.txt"
note "start again, then close the workspace with amber instead of systemctl: does Restart=on-failure bring it back?"
ev systemctl --user start "$name"
for _ in $(seq 100); do mountpoint -q "$MNT" && break; sleep 0.1; done
ev amber workspace close "$WS"
sleep 8
is_mounted && echo "mounted again 8 s after amber workspace close" >> "$LOG" || echo "not mounted 8 s after amber workspace close" >> "$LOG"
ev systemctl --user show "$name" -p ActiveState -p Result -p ExecMainStatus -p NRestarts
ev amber workspace status "$WS"
