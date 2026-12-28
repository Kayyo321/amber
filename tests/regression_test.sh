#!/bin/bash
# Offline checks. Run as a normal user so the unreadable directory fails with EACCES.
set -eu
python3 - "$1" <<'PY'
import json, os, re, sqlite3, subprocess, sys, tempfile, time
from contextlib import closing
from pathlib import Path

binary = Path(sys.argv[1]).resolve(strict=True)
assert os.geteuid(), "run this test without root privileges"
with tempfile.TemporaryDirectory(prefix="amber-regression-") as tmp:
    home = Path(tmp)
    env = dict(PATH=os.environ["PATH"], HOME=tmp, XDG_STATE_HOME=tmp+"/state",
               XDG_CONFIG_HOME=tmp+"/config", XDG_DATA_HOME=tmp+"/data", LC_ALL="C")

    def run(*args, ok=(0,), data=None):
        p = subprocess.run(args, cwd=repo, env=env, text=True, input=data,
                           capture_output=True, timeout=30)
        assert p.returncode in ok, (args, p.returncode, p.stdout, p.stderr)
        return p.stdout

    def amber(*args, **kw):
        return run(binary, *args, **kw)

    def workspace(name):
        out = amber("workspace", "add", repo, "--name", name)
        return Path(out.split("history: ")[1].splitlines()[0]) / "amber.db"

    def checkpoint():
        out = amber("checkpoint", "create", "test")
        return "c" + re.search(r"checkpoint: (\d+)", out)[1]

    def experiment(name, dest, *args, **kw):
        return amber("experiment", "new", name, "--dir", dest, *args, **kw)

    def query(sql, *args):
        with closing(sqlite3.connect(db)) as conn, conn:
            return conn.execute(sql, args).fetchall()

    def token():
        return re.search(r"--yes (\w+)", amber("forget", "a"))[1]

    # Hold the same read lock a status query takes during the first mount.
    repo = home / "starting"
    repo.mkdir()
    db = workspace("starting")
    db.parent.mkdir(mode=0o700)
    reader = sqlite3.connect(db)
    reader.execute("BEGIN")
    reader.execute("SELECT 1 FROM sqlite_schema").fetchall()
    writer = subprocess.Popen([binary,"checkpoint","create"], cwd=repo, env=env,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        for _ in range(100):
            if (db.parent / "lock").exists():
                break
            time.sleep(.01)
        time.sleep(.1)
        assert writer.poll() is None, writer.communicate()
    finally:
        reader.close()
    output = writer.communicate(timeout=10)
    assert writer.returncode == 0 and b"checkpoint:" in output[0], output
    assert query("PRAGMA journal_mode") == [("wal",)]
    print("ok first startup tolerates a concurrent status reader")

    repo = home / "first"
    repo.mkdir()
    db = workspace("first")
    a = repo / "a"
    a.write_text("original")
    first = checkpoint()
    # 9. Offline edits, changes to just the checkpoint set and interrupted publication.
    old = token()
    a.write_text("replaced")
    amber("forget", "a", ok=(1,))
    amber("forget", "a", "--yes", old, ok=(1,5))
    amber("check", "--full", ok=(0,3))
    amber("forget", "a", "--yes", old, ok=(5,))
    old = token()
    checkpoint()
    amber("forget", "a", "--yes", old, ok=(5,))
    new = token()
    query("CREATE TRIGGER stop_forget BEFORE DELETE ON revisions BEGIN SELECT raise(ABORT,'stop'); END")
    amber("forget", "a", "--yes", new, ok=(1,))
    assert query("SELECT count(*) FROM checkpoint_files WHERE object IS NOT NULL") == [(2,)]
    query("DROP TRIGGER stop_forget")
    amber("forget", "a", "--yes", new)
    assert query("SELECT count(*) FROM revisions WHERE path=?", b"a") == [(1,)]
    assert not query("SELECT object FROM checkpoint_files WHERE object IS NOT NULL")
    assert a.read_text() == "replaced"
    print("ok 9 forget checks current content and all reviewed references atomically")

    sub = repo / "sub"
    sub.mkdir()
    item = sub / "existing"
    item.write_text("exists")
    for indexed in (False, True):
        before = query("SELECT count(*) FROM checkpoints")
        sub.chmod(0)
        try:
            amber("checkpoint", "create", "inaccessible", ok=(1,))
            assert query("SELECT count(*) FROM checkpoints") == before
        finally:
            sub.chmod(0o700)
        checkpoint()
        item.write_text("changed")
    print("ok 3 unreadable directories abort before and after indexing")

    (repo / ".amberignore").write_text("sub/\n")
    point = checkpoint()
    assert "sub/existing" not in amber("checkpoint", "show", point)
    assert "sub/existing" not in amber("restore", point)
    dest = home / "copy"
    made = experiment("copy", dest, "--from", point)
    assert not (dest / "sub").exists()
    assert query("SELECT 1 FROM revisions WHERE path=?", b"sub/existing")
    print("ok 7 current exclusions govern copies, preserving existing history")

    child_db = Path(made.split("history: ")[1].splitlines()[0]) / "amber.db"
    before = child_db.stat().st_ino
    out = amber("experiment", "discard", "copy")
    assert "history remains" in out and child_db.exists() and (dest / "a").exists()
    assert "copy" not in amber("experiment", "list")
    experiment("again", dest)
    assert child_db.stat().st_ino == before
    amber("experiment", "discard", "again")
    print("ok 15 discard explicitly retains history and permits re-registration")

    empty = home / "empty"
    empty.mkdir()
    inode = empty.stat().st_ino
    experiment("invalid", empty, "--mountpoint", repo, ok=(1,))
    assert empty.stat().st_ino == inode
    print("ok 14 a failed experiment keeps the caller's empty directory")

    stamp = a.stat().st_mtime_ns
    a.write_text("REPLACED")
    os.utime(a, ns=(stamp, stamp))
    point = checkpoint()
    assert "replaces what it holds now" not in amber("restore", point, "a")
    experiment("fresh", home / "fresh", "--from", point)
    assert (home / "fresh/a").read_text() == "REPLACED"
    print("ok 8 checkpoint detects same-size, same-time edits")

    amber("workspace", "remove", "first", ok=(1,))
    other = home / "other"
    other.mkdir()
    repo = other
    workspace("other")
    requests = [("hello", {"client": "test"}), ("experiments.discard", {"workspace":"other","name":"fresh"})]
    data = "".join(json.dumps(dict(id=i,method=m,params=p))+"\n" for i,(m,p) in enumerate(requests,1))
    replies = [json.loads(line) for line in amber("client", data=data).splitlines()]
    assert replies[0]["ok"] and not replies[1]["ok"] and "fresh" in amber("experiment","list"), replies
    # Simulate an old registry already reusing a parent's name.
    registry = home / "state/amber/workspaces"
    saved = registry.read_bytes()
    registry.write_bytes(saved.replace(b"workspace first ",b"workspace former ").replace(b"workspace other ",b"workspace first "))
    checkpoint()
    amber("experiment","import","fresh",ok=(1,))
    registry.write_bytes(saved)
    print("ok 5 parent removal, wrong-parent discard and legacy name reuse are refused")

    tokens = []
    for index in (1,2):
        repo = home / ("clone%d" % index)
        repo.mkdir()
        (repo / "identical").write_text("before")
        workspace("clone")
        checkpoint()
        (repo / "identical").write_text("after")
        tokens.append(re.search(r"--apply (\w+)", amber("restore","c1"))[1])
        if index == 2:
            amber("restore","c1","--apply",tokens[0],"--all",ok=(5,))
        amber("workspace","remove","clone")
    assert tokens[0] != tokens[1]
    print("ok 11 a preview cannot follow a reused registration to an identical clone")

    repo = home / "main"
    repo.mkdir()
    run("git","init","-q")
    (repo / "alpha").write_text("first")
    run("git","add","alpha")
    run("git","-c","user.name=Test","-c","user.email=test@example.invalid","commit","-qm","first")
    wt = home / "linked"
    run("git","worktree","add","--quiet","--detach",wt)
    db = workspace("main")
    sentinel = wt / ".amber-overlay-alpha"
    sentinel.write_text("unrelated")
    (repo / "z").write_text("z")
    (repo / ".amber-overlay-z").write_text("also held")
    long = "b"*255
    (repo / long).write_text("long")
    (repo / ".amberignore").write_text("!.git/\n!.git\n!HEAD\n")
    point = checkpoint()
    assert ".git/HEAD" not in amber("checkpoint","show",point)
    # Simulate previously admitted Git metadata in a historical checkpoint.
    for path in (b".git", b".git/HEAD", b".git/index"):
        query("INSERT INTO checkpoint_files(checkpoint,path,state,object) SELECT 1,?,2,object FROM checkpoint_files WHERE path=?",path,b"alpha")
    def metadata():
        names = [wt / ".git", repo / ".git/HEAD", repo / ".git/index"]
        names += [p for p in (repo / ".git/refs").rglob("*") if p.is_file()]
        names += [repo / ".git/worktrees/linked" / name for name in ("HEAD","index")]
        return {p:p.read_bytes() for p in names}
    before = metadata()
    experiment("linked", wt, "--overlay", "--from", point)
    assert sentinel.read_text() == "unrelated"
    assert (wt / ".amber-overlay-z").read_text() == "also held"
    assert (wt / long).read_text() == "long"
    print("ok 1 overlay preserves siblings and accepts a 255-byte basename")
    assert ".git/HEAD" not in amber("restore",point)
    experiment("old", home / "old","--from",point)
    assert not (home / "old/.git").exists() and metadata() == before
    wt2 = home / "secondary"
    run("git","worktree","add","--quiet","--detach",wt2)
    repo = wt2
    workspace("secondary")
    experiment("another", home / "another")
    assert not (home / "another/.git").exists()
    print("ok 4 historical rows, worktree pointers and negated Git rules stay isolated")
PY
