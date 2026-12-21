#!/bin/bash
# Vim through an Amber mount, driven through a pseudo-terminal so that its real save path runs:
# no vimrc (so defaults.vim), swap file, write-backup, the 4913 probe.
#   tests/compat/vim.sh AMBER RESULTS
source "$(dirname "$(realpath "$0")")/lib.sh"
here=$(dirname "$(realpath "$0")")
setup_workspace
echo "vim: $(vim --version | head -1)" >> "$LOG"
export HOME=$WORK/home   # an empty home: no user vimrc, no viminfo of the user's
steps() { printf '%s\n' "$@" > "$WORK/steps"; }
drive() { (cd "$MNT" && python3 "$here/pty_drive.py" "$WORK/steps" -- "$@") >> "$LOG" 2>&1; }

note "open the folder (netrw) and browse, then quit"
steps "sleep 1" "send :q\r" "wait_exit 5"
drive vim .
snap

note "edit an existing file and save with :w, then quit"
printf 'alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\n' > "$WORK/want1"
steps "sleep 1" "send Gofoxtrot\x1b" "send :w\r" "sleep 1" "send :q\r" "wait_exit 5"
drive vim src/words.txt
sleep 1
ls -la "$REPO/src" >> "$LOG"
same_bytes src/words.txt "$WORK/want1"
am history src/words.txt
am history 'src/words.txt~'
snap

note "edit and save again with Vim's write-backup active: backupskip cleared, because its default skips /tmp/*, where this scratch area may be"
printf 'alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\nbackup-on\n' > "$WORK/wantb"
steps "sleep 1" "send Gobackup-on\x1b" "send :w\r" "sleep 1" "send :q\r" "wait_exit 5"
drive vim --cmd 'set backupskip=' src/words.txt
sleep 1
same_bytes src/words.txt "$WORK/wantb"
am history src/words.txt
am history 'src/words.txt~'
ls -la "$REPO/src" >> "$LOG"
snap

note "two saves in one session, a few seconds apart"
printf 'alpha\nbravo\ncharlie\ndelta\necho\nfoxtrot\nbackup-on\ngolf\nhotel\n' > "$WORK/want2"
steps "sleep 1" "send Gogolf\x1b" "send :w\r" "sleep 2" "send ohotel\x1b" "send :w\r" "sleep 1" "send :q\r" "wait_exit 5"
drive vim src/words.txt
same_bytes src/words.txt "$WORK/want2"
am history src/words.txt
snap

note "create a new file with :w"
printf 'a new file from vim\n' > "$WORK/want3"
steps "sleep 1" "send ia new file from vim\x1b" "send :w\r" "sleep 1" "send :q\r" "wait_exit 5"
drive vim src/new.txt
same_bytes src/new.txt "$WORK/want3"
am history src/new.txt

note "rename with vim's rename() and delete with delete()"
steps "sleep 1" "send :call rename('src/new.txt', 'src/renamed.txt')\r" "sleep 1" "send :call delete('notes.txt')\r" "sleep 1" "send :q\r" "wait_exit 5"
drive vim
ls "$REPO" "$REPO/src" >> "$LOG"
am history src/new.txt
am history src/renamed.txt
am history notes.txt
snap

note "search across the workspace with :vimgrep (reads only)"
steps "sleep 1" "send :vimgrep /bravo/ **/*.txt\r" "sleep 1" "send :q\r" "wait_exit 5"
drive vim
snap

note "build and tests from inside vim with :!make"
steps "sleep 1" "send :!make build\r" "sleep 2" "send \r" "send :!make test\r" "sleep 2" "send \r" "send :q\r" "wait_exit 5"
drive vim
cat "$REPO/out/all.txt" > /dev/null 2>&1 && echo "build output present" >> "$LOG"
snap

note "source control from inside vim: git add, commit, stash, stash pop, checkout of a file"
steps "sleep 1" \
    "send :!git add -A && git -c user.name=compat -c user.email=compat@example.invalid commit -qm vim-edits\r" "sleep 2" "send \r" \
    "send :!echo stash-me >> README.md && git stash -q && git stash pop -q\r" "sleep 2" "send \r" \
    "send :!git checkout -- README.md\r" "sleep 2" "send \r" \
    "send :q\r" "wait_exit 5"
drive vim
git -C "$REPO" log --oneline >> "$LOG"
am history README.md
snap

note "restart: vim killed while editing (swap file left), then reopened; recovery prompt answered (E)dit anyway"
steps "sleep 1" "send Goindia\x1b" "sleep 1"
(cd "$MNT" && timeout -s KILL 3 python3 "$here/pty_drive.py" "$WORK/steps" -- vim src/words.txt) >> "$LOG" 2>&1
ls -la "$REPO/src" >> "$LOG"
steps "sleep 1.5" "send e" "sleep 1" "send Gojuliet\x1b" "send :w\r" "sleep 1" "send :q\r" "wait_exit 5"
drive vim src/words.txt
ls -la "$REPO/src" >> "$LOG"
am history src/words.txt
snap

note "the vim backup and swap-name variants that history holds"
ls -R "$MNT/.amber/by-file" | grep -E 'sw[a-z]+$|~$|4913' >> "$LOG" || echo "none" >> "$LOG"

note "what undo offers for the last vim group, previewed only"
group=$(amber activity --workspace "$WS" | awk '$3 ~ /^g[0-9]+$/ && /vim/ {print $3; exit}')
echo "newest vim group: ${group:-none}" >> "$LOG"
[[ -n $group ]] && am review "$group" && am undo "$group"
am coverage
am check
ls -R "$MNT/.amber/by-proc" | grep '^n-\|unknown' >> "$LOG" 2>&1 || true
ls "$MNT/.amber/by-proc" >> "$LOG"
