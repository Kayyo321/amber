#!/bin/bash
# Real FUSE requests, SQLite failure injection and recovery on disposable state.
set -eu
python3 -u - "$1" <<'PY'
from contextlib import contextmanager, closing
from pathlib import Path
import os, re, socket, sqlite3, subprocess, sys, tempfile, time

amber = Path(sys.argv[1]).resolve()
scratch = tempfile.TemporaryDirectory()
home = Path(scratch.name)
os.environ.update(HOME=str(home), XDG_STATE_HOME=str(home / "state"))
back, mount, state = home/"back", home/"mnt", home/"index"
back.mkdir()
mount.mkdir()

def cmd(*args, ok=(0,)):
    p = subprocess.run([amber,*args,"--state",state], text=True, capture_output=True,timeout=20)
    assert p.returncode in ok, (args, p.returncode, p.stdout, p.stderr)
    return p.stdout

def sql(query, *args):
    with closing(sqlite3.connect(state/"amber.db", isolation_level=None)) as db:
        return db.execute(query,args).fetchall()

def raw(verb, *lines):
    with socket.socket(socket.AF_UNIX) as sock:
        sock.connect(str(state/"control"))
        sock.sendall(("amber2 %d %s\n"%(len(lines),verb)+"".join(l+"\n" for l in lines)).encode())
        return sock.makefile().read()

@contextmanager
def mounted():
    p = subprocess.Popen([amber,"mount","--backing",back,"--mountpoint",mount,"--state",state,"--foreground"])
    try:
        for _ in range(150):
            if mount.is_mount() or p.poll() is not None:
                break
            time.sleep(.05)
        assert mount.is_mount()
        yield p
    finally:
        if p.poll() is None:
            subprocess.run([amber,"unmount","--mountpoint",mount],timeout=10)
        if " "+str(mount)+" " in Path("/proc/self/mountinfo").read_text():
            subprocess.run(["fusermount3","-uz",mount],check=True)
        p.wait(timeout=10)

def plan(*args):
    return re.search(r"--apply (\w+)",cmd(*args))[1]

def digest(name):
    return sql("SELECT lower(hex(object)) FROM revisions WHERE path=? ORDER BY id DESC LIMIT 1", name.encode())[0][0]

def stage():
    answer = raw("restore-begin undo fault", "f "+digest("f")+" "+"0"*64)
    nonce = re.search(r"stage: (\w+)",answer)[1]
    return ".amber-restore-"+nonce+"-0.tmp"

(back/"f").write_text("first")
sentinel = back/".amber-restore-1-0.tmp"
sentinel.write_text("user")
with mounted() as daemon:
    cmd("checkpoint","create")
    (mount/"f").write_text("second")
    step = ("restore","c1","f")
    cmd(*step,"--all","--apply",plan(*step))
    assert sentinel.read_text()=="user" and (back/"f").read_text()=="first"
    name = stage()
    # Kill before the very first staging write. Even the precise reserved pathname is unowned.
    daemon.kill()
    daemon.wait()
    (back/name).write_text("never created by amber")
with mounted() as daemon:
    assert (back/name).read_text()=="never created by amber"
    name = stage()
    with (mount/name).open("x") as out:
        out.write("wrong")
    try:
        os.replace(mount/name,mount/"f")
        raise AssertionError("wrong content was accepted")
    except OSError as e:
        assert e.errno == 16, e
    daemon.kill()
    daemon.wait()
    (back/name).rename(back/"saved.tmp")
    (back/name).write_text("replacement")
with mounted():
    assert (back/name).read_text()=="replacement"
    print("ok 2 pre-existing, unowned and replaced stages survive normal apply, refusal and restart")
    assert "refused" in raw("restore-begin undo git", ".git/HEAD absent "+"0"*64)
    with (mount/"f").open("a") as writer:
        writer.write("open")
        writer.flush()
        assert "complete: no" in cmd("checkpoint","create")
        assert sql("SELECT state FROM checkpoint_files WHERE path=? ORDER BY checkpoint DESC LIMIT 1",b"f")==[(3,)]
        cmd("forget","f",ok=(1,))
    print("ok 3/4/9 open writers are unheld, forget waits, Git paths cannot be armed")

# Each operation changes the live bytes. The journal and revision must both commit, or neither.
for replacement in (False,True):
    for fail in (False, True):
        with mounted():
            if replacement:
                (mount/"f").write_text("second")
                step = ("restore","c1","f")
            else:
                (mount/"created").write_text("new")
                step = ("restore","c1","created")
            if fail:
                sql("""CREATE TRIGGER stop_step BEFORE UPDATE OF outcome ON restore_steps
                       WHEN new.outcome=1 BEGIN SELECT raise(ABORT,'fault'); END""")
            cmd(*step,"--all","--apply",plan(*step),ok=(1,3,5) if fail else (0,))
            rid,outcome = sql("SELECT restore,outcome FROM restore_steps ORDER BY restore DESC LIMIT 1")[0]
            assert bool(sql("SELECT id FROM revisions WHERE restore=?",rid)) == (not fail)
            assert outcome == (0 if fail else 1), outcome
            if fail:
                sql("DROP TRIGGER stop_step")
            assert (back/"f").read_text()=="first" if replacement else not (back/"created").exists()
        with mounted():
            undo = cmd("undo","r%d"%rid)
            assert ("There is nothing to change." in undo) == fail, undo
            if fail:
                assert sql("SELECT 1 FROM operations WHERE outcome=2")
        print("ok 6 journal and revision agree across restart",replacement,fail)

with mounted():
    # Publish one batch, then reject the next transaction. No remount between CLI and FUSE.
    for i in range(129):
        (back/("batch%03d"%i)).write_text("value")
    sql("""CREATE TRIGGER late_failure BEFORE INSERT ON revisions
           WHEN (SELECT count(*) FROM revisions WHERE cast(path AS text) LIKE 'batch%') >= 128
           BEGIN SELECT raise(ABORT,'file 129'); END""")
    cmd("checkpoint","create",ok=(1,))
    rows = sql("SELECT path FROM revisions WHERE cast(path AS text) LIKE 'batch%'")
    assert len(rows)==128, len(rows)
    for (path,) in rows:
        assert list((mount/".amber/by-file/children"/path.decode()/"revisions").iterdir())
    sql("DROP TRIGGER late_failure")
    cmd("checkpoint","create")
    print("ok 16 virtual history includes the committed batch when file 129 fails")

    # Force a reply larger than the socket's buffer. Accept a little data after two seconds,
    # leaving another partial send blocked, then check EOF against one total budget.
    with socket.socket(socket.AF_UNIX) as sock:
        sock.settimeout(9)
        sock.connect(str(state/"control"))
        line = b"x"*650 + b".tmp absent " + b"0"*64 + b"\n"
        sock.sendall(b"amber2 4000 restore-begin undo long\n" + line*4000)
        assert sock.recv(1)
        start = time.monotonic()
        time.sleep(2)
        assert sock.recv(131072)
        time.sleep(3.7)
        # An independent request must be served even though we still refuse to drain.
        with socket.socket(socket.AF_UNIX) as status:
            status.settimeout(1)
            status.connect(str(state/"control"))
            status.sendall(b"status\n")
            assert status.recv(1024)
        received = 0
        while chunk := sock.recv(65536):
            received += len(chunk)
        assert received < 2400000 and time.monotonic()-start < 6.8, received
    print("ok 17 partial progress does not restart the reply deadline")
PY
