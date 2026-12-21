#!/bin/bash
# Interrupting a registered codex task part-way: the task is paced with sleeps so that SIGINT
# arrives while it is still writing, and a manual edit is made to another file meanwhile.
#
#   tests/compat/ai_interrupt.sh AMBER RESULTS --run-ai-agents
#
# Sends one prompt to codex (`codex exec -s workspace-write`, no flag that skips its sandbox or
# approvals) under the caller's sign-in, so it refuses to run without --run-ai-agents.
if [[ ${3:-} != --run-ai-agents ]]; then
    echo "usage: $0 AMBER RESULTS --run-ai-agents" >&2
    echo "refusing to send prompts to AI services without --run-ai-agents" >&2
    exit 2
fi
source "$(dirname "$(realpath "$0")")/lib.sh"
setup_workspace
echo "codex: $(codex --version 2>&1)" >> "$LOG"
prompt="Create the directory slow and in it the files f1.txt to f12.txt, one at a time, each holding its own number on one line. Run sleep 4 between one file and the next, each sleep as a separate command. Do not change any other file and do not run git."
printf 'codex\tinterrupt (registered)\t%s\n' "$prompt" > "$RESULTS/prompts.txt"
tok=$(amber adapter register codex-wrapper --workspace "$WS" | sed -n 's/^token: //p')
note "registered codex task, paced: $prompt"
(
    cd "$MNT" || exit 1
    env "${AMBER_ENV[@]}" "$AMBER" notify task-started --token "$tok" --name slow --pid $BASHPID --workspace "$WS" > "$RESULTS/started" 2>&1
    exec timeout 300 codex exec -s workspace-write "$prompt" < /dev/null
) > "$RESULTS/codex.out" 2>&1 &
agent=$!
sleep 12
note "manual edit during the task: append manual-during to notes.txt"
printf 'manual-during\n' >> "$MNT/notes.txt"
sleep 12
note "SIGINT to codex 24 s after the start"
ls "$REPO/slow" >> "$LOG" 2>&1
pkill -INT -P "$agent" 2> /dev/null
kill -INT "$agent" 2> /dev/null
rc=0
wait "$agent" || rc=$?
echo "[codex exit $rc]" >> "$LOG"
cat "$RESULTS/started" >> "$LOG"
sleep 2
echo "files after the interrupt:" >> "$LOG"
ls "$REPO/slow" >> "$LOG" 2>&1
for p in /proc/[0-9]*; do
    [[ $(readlink "$p/cwd" 2> /dev/null) == "$MNT"* ]] && echo "still running in the mount: ${p#/proc/} $(cat "$p/comm")" >> "$LOG"
done
session=$(sed -n 's/^session: //p' "$RESULTS/started")
am session show "$session"
note "the session as Amber has it before the integration says anything"
am review "$session"
ev amber notify task-failed --token "$tok" --session "$session" --workspace "$WS"
am review "$session"
am session list
snap
note "what undo offers for the interrupted session; applied"
am undo "$session"
t=$(amber undo "$session" --workspace "$WS" | token)
[[ -n $t ]] && am undo "$session" --apply "$t"
ls "$REPO/slow" >> "$LOG" 2>&1 || echo "slow/ holds nothing or is gone" >> "$LOG"
grep -qx manual-during "$REPO/notes.txt" && echo "manual-during survived the undo" >> "$LOG" || echo "manual-during is GONE after the undo" >> "$LOG"
