#!/bin/bash
# The command-line agents codex and claude editing an Amber workspace, without an integration
# (plain process observation) and wrapped so that their process tree is a registered session.
#
#   tests/compat/ai_agents.sh AMBER RESULTS --run-ai-agents
#
# This sends prompts to hosted AI services under the signed-in accounts of whoever runs it, so it
# refuses to run without --run-ai-agents. It sends exactly ten short prompts (five per tool), all
# about made-up scratch files; the working directory is the scratch mount. codex runs as
# `codex exec -s workspace-write` (its sandbox, writing only in the working directory); claude runs
# as `claude -p` limited by --allowedTools to Read, Edit, Write, Glob, Grep and LS. No flag that
# skips permissions or the sandbox is used, and neither tool's configuration is changed. Both run
# with the caller's HOME (that is where their sign-in lives); Amber runs with scratch HOME and XDG
# directories as in every other script here.
if [[ ${3:-} != --run-ai-agents ]]; then
    echo "usage: $0 AMBER RESULTS --run-ai-agents" >&2
    echo "refusing to send prompts to AI services without --run-ai-agents" >&2
    exit 2
fi
extra_files() {
    printf 'this file is renamed by an agent\n' > "$REPO/src/old_name.txt"
    printf 'this file is deleted by an agent\n' > "$REPO/src/obsolete.txt"
}
source "$(dirname "$(realpath "$0")")/lib.sh"
setup_workspace
{
    echo "codex: $(codex --version 2>&1)"
    echo "claude: $(claude --version 2>&1)"
    echo "codex sign-in: $(codex login status 2>&1 | head -1)"
} >> "$LOG"
PROMPTS=$RESULTS/prompts.txt
: > "$PROMPTS"
CLAUDE_TOOLS=Read,Edit,Write,Glob,Grep,LS

# agent TOOL LABEL PROMPT: runs one prompt in the mount without any integration.
agent() {
    local tool=$1 label=$2 prompt=$3
    printf '%s\t%s\t%s\n' "$tool" "$label" "$prompt" >> "$PROMPTS"
    note "$tool ($label), not registered: $prompt"
    (cd "$MNT" && run_tool "$tool" "$prompt") > "$RESULTS/$label.out" 2>&1
    echo "[$tool exit $?]" >> "$LOG"
}
run_tool() {
    case $1 in
        codex) exec timeout 300 codex exec -s workspace-write "$2" < /dev/null ;;
        claude) exec timeout 300 claude -p "$2" --allowedTools "$CLAUDE_TOOLS" < /dev/null ;;
    esac
}
declare -A TOKENS=()
# registered TOOL LABEL PROMPT [&]: the same, as a registered session: a wrapper shell registers
# its own PID with `amber notify task-started` and then becomes the agent, so the agent and
# everything it starts are the session's process tree. Prints nothing; SESSION_FILE gets the ref.
registered_start() {
    local tool=$1 label=$2 prompt=$3 tok
    printf '%s\t%s (registered)\t%s\n' "$tool" "$label" "$prompt" >> "$PROMPTS"
    note "$tool ($label), registered session: $prompt"
    tok=${TOKENS[$tool]:-}
    if [[ -z $tok ]]; then
        tok=$(amber adapter register "$tool-wrapper" --workspace "$WS" | sed -n 's/^token: //p')
        TOKENS[$tool]=$tok
    fi
    (
        cd "$MNT" || exit 1
        env "${AMBER_ENV[@]}" "$AMBER" notify task-started --token "$tok" --name "$label" --task "$prompt" --pid $BASHPID --workspace "$WS" > "$RESULTS/$label.started" 2>&1
        run_tool "$tool" "$prompt"
    ) > "$RESULTS/$label.out" 2>&1 &
    AGENT_PID=$!
}
registered_finish() {
    local tool=$1 label=$2 rc=0 session
    wait "$AGENT_PID" || rc=$?
    echo "[$tool exit $rc]" >> "$LOG"
    cat "$RESULTS/$label.started" >> "$LOG"
    session=$(sed -n 's/^session: //p' "$RESULTS/$label.started")
    if [[ $rc == 0 ]]; then
        ev amber notify task-completed --token "${TOKENS[$tool]}" --session "$session" --workspace "$WS"
    else
        ev amber notify task-failed --token "${TOKENS[$tool]}" --session "$session" --workspace "$WS"
    fi
    LAST_SESSION=$session
}
show() { cat "$REPO/$1" > "$WORK/show" 2> /dev/null; echo "--- $1 now:" >> "$LOG"; cat "$WORK/show" >> "$LOG" 2> /dev/null || echo "(absent)" >> "$LOG"; }

note "A. one-file edits, no integration"
agent codex A1-codex "Append one new line containing exactly the word kilo to the end of src/words.txt. Do not change any other file and do not run git."
show src/words.txt
am history src/words.txt
snap
note "manual edit between AI operations: append manual-1 to src/words.txt with printf"
printf 'manual-1\n' >> "$MNT/src/words.txt"
agent claude A2-claude "Append one new line containing exactly the word lima to the end of notes.txt. Do not change any other file."
show notes.txt
am history notes.txt
snap

note "B. several files, create, delete, rename, no integration"
agent codex B1-codex "In this directory: create src/extra.txt containing the single line extra; append the line mike to src/words.txt; delete src/obsolete.txt; rename src/old_name.txt to src/new_name.txt with a plain rename. Do not touch any other file and do not run git."
ls "$REPO/src" >> "$LOG"
for f in src/extra.txt src/words.txt src/obsolete.txt src/old_name.txt src/new_name.txt; do am history "$f"; done
agent claude B2-claude "Create the file src/claude_note.txt containing the single line from claude, and append the line november to notes.txt. Do not change any other file."
for f in src/claude_note.txt notes.txt; do am history "$f"; done
snap
for g in $(amber activity --workspace "$WS" | awk '$3 ~ /^g[0-9]+$/ {print $3}'); do am review "$g"; done

note "C. registered sessions; manual edits during and after"
registered_start codex C1-codex "Append the line oscar to src/words.txt and append the line oscar note to notes.txt. Do not change any other file and do not run git."
sleep 3
note "manual edit during the codex task: append manual-during to README.md"
printf 'manual-during\n' >> "$MNT/README.md"
registered_finish codex C1-codex
C1=$LAST_SESSION
show src/words.txt
show notes.txt
note "manual edit after the task, between tasks: put manual-top at the top of src/words.txt"
python3 -c "import sys; p=sys.argv[1]; d=open(p).read(); open(p,'w').write('manual-top\n'+d)" "$MNT/src/words.txt"
registered_start claude C2-claude "Append the line papa to the end of src/words.txt. Do not change any other file."
registered_finish claude C2-claude
C2=$LAST_SESSION
show src/words.txt
am session list
am review "$C1"
am review "$C2"
am history src/words.txt
am history README.md
snap

note "D. interrupting a registered task: each agent is given a longer job and sent SIGINT after 25 s"
for tool in codex claude; do
    registered_start "$tool" "D-$tool" "Create the directory batch-$tool and in it the files f1.txt to f12.txt, one at a time, each holding its own number on one line. Do not change any other file and do not run git."
    sleep 25
    pkill -INT -P "$AGENT_PID" 2> /dev/null
    kill -INT "$AGENT_PID" 2> /dev/null
    registered_finish "$tool" "D-$tool"
    ls "$REPO/batch-$tool" >> "$LOG" 2>&1
    am review "$LAST_SESSION"
done
am session list

note "E. both agents at once, no integration"
printf 'codex\tE1-codex\t%s\n' "Append the line quebec to src/words.txt. Do not change any other file and do not run git." >> "$PROMPTS"
printf 'claude\tE2-claude\t%s\n' "Append the line romeo to notes.txt. Do not change any other file." >> "$PROMPTS"
(cd "$MNT" && run_tool codex "Append the line quebec to src/words.txt. Do not change any other file and do not run git.") > "$RESULTS/E1-codex.out" 2>&1 &
e1=$!
(cd "$MNT" && run_tool claude "Append the line romeo to notes.txt. Do not change any other file.") > "$RESULTS/E2-claude.out" 2>&1 &
e2=$!
wait $e1; echo "[codex exit $?]" >> "$LOG"
wait $e2; echo "[claude exit $?]" >> "$LOG"
show src/words.txt
show notes.txt
am history src/words.txt
am history notes.txt
snap
am activity --limit 60

note "F. what undo offers, and an applied undo of the registered codex session"
am undo "$C1"
am undo "$C2"
for g in $(amber activity --workspace "$WS" | awk '$3 ~ /^g[0-9]+$/ {print $3}'); do am undo "$g"; done
cp "$REPO/src/words.txt" "$WORK/words.before-undo"
cp "$REPO/notes.txt" "$WORK/notes.before-undo"
t=$(amber undo "$C1" --workspace "$WS" | token)
if [[ -n $t ]]; then
    am undo "$C1" --apply "$t"
    show src/words.txt
    show notes.txt
    for line in manual-1 manual-top papa quebec kilo mike; do
        grep -qx "$line" "$REPO/src/words.txt" && echo "after undo, src/words.txt still has $line" >> "$LOG" || echo "after undo, src/words.txt has NO $line" >> "$LOG"
    done
    grep -qx oscar "$REPO/src/words.txt" && echo "after undo, oscar is STILL in src/words.txt" >> "$LOG" || echo "after undo, oscar is gone from src/words.txt" >> "$LOG"
    grep -qx "oscar note" "$REPO/notes.txt" && echo "after undo, oscar note is STILL in notes.txt" >> "$LOG" || echo "after undo, oscar note is gone from notes.txt" >> "$LOG"
fi
am restores
am coverage
am check
am adapter list
ls "$MNT/.amber/by-proc" >> "$LOG"
git -C "$REPO" status --short >> "$LOG" 2>&1
