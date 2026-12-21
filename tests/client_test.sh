#!/bin/bash
# The client protocol: `amber client`, as docs/client-protocol.md defines it, against real kernel FUSE
# mounts. It checks the framing and its errors, the shape of every method's result, protection that
# is never `protected` when it shouldn't be, the timeline, review and diff, every kind of
# restoration with each choice, a stale token, experiments, coverage, privacy, forgetting, a path
# that isn't UTF-8, and unmounting.
#
# Needs Linux, /dev/fuse, python3 and either CAP_SYS_ADMIN or fusermount3:
#   bazel test //tests:client_test --test_tag_filters=   or   tests/client_test.sh PATH/TO/amber
set -euo pipefail

amber=$(realpath "$1")
work=$(mktemp -d)
mkdir -p "$work/home"
export HOME=$work/home XDG_STATE_HOME=$work/home/state XDG_DATA_HOME=$work/home/data
export AMBER=$amber WORK=$work
unset AMBER_UTC_OFFSET

cleanup() {
    # Every mount under the scratch directory, and every daemon that this script started.
    for _ in 1 2; do
        while read -r mount; do
            fusermount3 -u -z "$mount" 2>/dev/null || umount -l "$mount" 2>/dev/null || true
        done < <(awk -v w="$work" '$2 ~ "^"w {print $2}' /proc/self/mounts)
        sleep 0.3
    done
    while read -r pid; do
        kill "$pid" 2>/dev/null || true
    done < <(cat "$work/daemon.pids" 2>/dev/null)
    sleep 0.3
    rm -rf "$work"
}
trap cleanup EXIT

cat > "$work/client.py" <<'PY'
import json, os, re, select, shutil, signal, subprocess, sys, tempfile, time

AMBER, WORK = os.environ['AMBER'], os.environ['WORK']
failures = 0


def check(name, ok, detail=''):
    global failures
    if ok:
        print('ok   ' + name)
    else:
        failures += 1
        print('FAIL ' + name + (': ' + repr(detail)[:600] if detail else ''))
    sys.stdout.flush()


def until(what, timeout=15):
    deadline = time.time() + timeout
    while True:
        value = what()
        if value or time.time() > deadline:
            return value
        time.sleep(0.1)


class Client:
    """One `amber client`."""

    def __init__(self, hello=True):
        self.log = open(WORK + '/client-stderr.log', 'ab')
        self.p = subprocess.Popen([AMBER, 'client', '--utc-offset', '+01:00'], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=self.log, bufsize=0)
        self.fd = self.p.stdout.fileno()
        self.buffer = bytearray()
        self.n = 0
        self.framed = True
        if hello:
            self.call('hello', {'client': 'client_test'})

    def write(self, raw):
        self.p.stdin.write(raw + b'\n')

    def line(self, timeout=120):
        deadline = time.time() + timeout
        while b'\n' not in self.buffer:
            left = deadline - time.time()
            if left <= 0:
                raise TimeoutError('the server sent no reply')
            if select.select([self.fd], [], [], left)[0]:
                chunk = os.read(self.fd, 1 << 16)
                if not chunk:
                    raise EOFError('the server closed its output')
                self.buffer += chunk
        at = self.buffer.index(b'\n')
        line = bytes(self.buffer[:at])
        del self.buffer[:at + 1]
        if any(byte < 0x20 for byte in line):
            self.framed = False
        return line

    def reply(self):
        line = self.line()
        try:
            message = json.loads(line)
        except ValueError:
            self.framed = False
            raise
        if not isinstance(message, dict) or message.get('ok') not in (True, False) or 'id' not in message:
            self.framed = False
        return message

    def call(self, method, params=None):
        self.n += 1
        request = {'id': self.n, 'method': method}
        if params is not None:
            request['params'] = params
        self.write(json.dumps(request).encode())
        message = self.reply()
        if message.get('id') != self.n:
            self.framed = False
        return message

    def ok(self, method, params=None):
        message = self.call(method, params)
        if not message.get('ok'):
            raise AssertionError('%s failed: %r' % (method, message))
        return message['result']

    def close(self):
        try:
            self.p.stdin.close()
        except OSError:
            pass
        try:
            self.p.wait(10)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.wait()


def code(message):
    return (message.get('error') or {}).get('code')


# Shapes. A type, a tuple of types where None is null, a list of one shape, or a dict of shapes.
TEXT, INT, BOOL = str, int, bool
TIME = {'unix': INT, 'text': TEXT}
RESULT = {'kind': TEXT, 'passed': (BOOL, None), 'name': (TEXT, None), 'value': (TEXT, None), 'summary': (TEXT, None), 'time': TIME}
WORKSPACE = {'name': TEXT, 'backing': TEXT, 'mountpoint': TEXT, 'state': TEXT, 'automount': BOOL, 'hide_history': BOOL,
             'application': (TEXT, None), 'experiment_of': (TEXT, None), 'mounted': BOOL, 'protection': TEXT, 'notes': [TEXT],
             'git': ({'branch': (TEXT, None), 'commit': (TEXT, None)}, None)}
ENTRY = {'ref': (TEXT, None), 'kind': TEXT, 'time': TIME, 'who': TEXT, 'title': TEXT, 'summary': TEXT, 'confidence': (TEXT, None),
         'coverage': (TEXT, None), 'in_progress': BOOL, 'branches': [TEXT], 'lines': [TEXT], 'actions': [TEXT]}
PROPOSAL = {'id': INT, 'ref': TEXT, 'note': (TEXT, None), 'by': TEXT}
FILE = {'path': TEXT, 'change': TEXT, 'added': INT, 'removed': INT, 'revisions': INT, 'outside': BOOL, 'writers': [TEXT],
        'confidence': (TEXT, None), 'renamed_from': (TEXT, None)}
SUBJECT = {'ref': TEXT, 'kind': TEXT, 'title': TEXT, 'who': TEXT, 'from': TIME, 'to': (TIME, None), 'confidence': (TEXT, None),
           'coverage': (TEXT, None), 'notes': [TEXT], 'files': [FILE], 'results': [RESULT], 'pinned': (BOOL, None)}
# A session's or a group's SUBJECT also counts its files.
WORK_SUBJECT = dict(SUBJECT, counts={'modified': INT, 'created': INT, 'deleted': INT, 'revisions': INT},
                    attribution={'confirmed': INT, 'observed': INT, 'mixed': INT, 'unattributed': INT})
SIDE = {'state': TEXT, 'text': (TEXT, None), 'binary': BOOL, 'bytes': INT}
HUNK = {'before_start': INT, 'after_start': INT, 'lines': [{'kind': TEXT, 'text': TEXT}]}
DIFF = {'path': TEXT, 'before': SIDE, 'after': SIDE, 'hunks': [HUNK]}
REVISION = {'ref': TEXT, 'path': TEXT, 'time': TIME, 'what': TEXT, 'bytes': (INT, None), 'writer': TEXT, 'session': (TEXT, None), 'outside': BOOL,
            'held': BOOL, 'renamed_from': (TEXT, None), 'branch': (TEXT, None)}
PLANNED = {'path': TEXT, 'decision': TEXT, 'note': TEXT, 'added': INT, 'removed': INT, 'conflicts': INT, 'choices': [TEXT], 'default': TEXT}
# The restore of a revision also lists the changes it can take one by one.
PLANNED_PARTS = dict(PLANNED, hunks=[{'before_start': INT, 'after_start': INT, 'lines': [{'kind': TEXT, 'text': TEXT}]}])
PREVIEW = {'token': TEXT, 'title': TEXT, 'facts': [TEXT], 'mounted': BOOL, 'files': [PLANNED], 'text': TEXT}
APPLIED = {'restoration': (TEXT, None), 'checkpoint': (TEXT, None), 'applied': INT, 'total': INT,
           'files': [{'path': TEXT, 'outcome': TEXT, 'reason': (TEXT, None)}], 'lines': [TEXT]}
RESTORATION = {'ref': TEXT, 'time': TIME, 'kind': TEXT, 'source': TEXT, 'state': TEXT, 'applied': INT, 'steps': INT, 'checkpoint': (TEXT, None)}
CHECKPOINT = {'ref': TEXT, 'kind': TEXT, 'name': (TEXT, None), 'time': TIME, 'files': INT, 'complete': BOOL, 'results': [RESULT]}
EXPERIMENT = {'name': TEXT, 'dir': TEXT, 'mountpoint': TEXT, 'mounted': BOOL, 'protection': TEXT, 'application': (TEXT, None), 'started': (TIME, None),
              'changed': (INT, None), 'results': [RESULT]}
DETAIL = {'path': TEXT, 'decision': TEXT, 'note': TEXT, 'before': SIDE, 'after': SIDE, 'current': SIDE, 'proposed': (SIDE, None), 'marked': (TEXT, None),
          'conflicts': INT}
OVERVIEW = {'workspace': WORKSPACE, 'branches': [TEXT], 'applications': [{'label': TEXT, 'connected': (BOOL, None), 'last_seen': TIME}],
            'recent': {'since': TIME, 'modified': INT, 'created': INT, 'deleted': INT}, 'storage': {'logical': INT, 'physical': INT}, 'exclusions': [TEXT]}
PLACE = {'place': TEXT, 'sight': TEXT, 'notes': [TEXT]}
INTEGRATION = {'id': INT, 'name': TEXT, 'capabilities': [TEXT], 'connected': BOOL, 'verified': BOOL}
ENUMS = {
    'protection': {'protected', 'degraded', 'inactive'},
    'kind_entry': {'session', 'group', 'checkpoint', 'restoration', 'external', 'first-record', 'result', 'gap'},
    'confidence': {'confirmed', 'observed', 'mixed', 'unattributed'},
    'coverage': {'complete', 'partial', 'none'},
    'action': {'review', 'diff', 'undo', 'restore'},
    'change': {'created', 'modified', 'deleted'},
    'side': {'absent', 'present', 'unknown'},
    'line': {' ', '-', '+'},
    'decision': {'exact', 'review', 'merged', 'conflict', 'already-restored', 'missing-history'},
    'choice': {'keep', 'apply', 'earlier', 'theirs', 'edited'},
    'sight': {'protected', 'partially observed', 'unregistered', 'unobserved'},
}


def fits(value, shape, where='result'):
    """Why `value` doesn't have `shape`, or None."""
    if isinstance(shape, tuple):
        for one in shape:
            if one is None and value is None:
                return None
            if one is not None and fits(value, one, where) is None:
                return None
        return '%s is %r, not one of %r' % (where, value, shape)
    if isinstance(shape, dict):
        if not isinstance(value, dict):
            return '%s is not an object' % where
        if set(value) != set(shape):
            return '%s has the members %r, not %r' % (where, sorted(value), sorted(shape))
        for key, inner in shape.items():
            why = fits(value[key], inner, where + '.' + key)
            if why:
                return why
        return None
    if isinstance(shape, list):
        if not isinstance(value, list):
            return '%s is not a list' % where
        for i, item in enumerate(value):
            why = fits(item, shape[0], '%s[%d]' % (where, i))
            if why:
                return why
        return None
    if shape is int:
        return None if isinstance(value, int) and not isinstance(value, bool) else '%s is %r, not a number' % (where, value)
    return None if isinstance(value, shape) else '%s is %r, not %s' % (where, value, shape.__name__)


def shaped(name, value, shape):
    why = fits(value, shape)
    check(name, why is None, why)


def mounted(path):
    return os.path.ismount(path)


daemons = []


def open_workspace(name, mountpoint):
    log = open(WORK + '/daemon.log', 'ab')
    for _ in range(20):
        p = subprocess.Popen([AMBER, 'workspace', 'open', name], stdout=log, stderr=log)
        with open(WORK + '/daemon.pids', 'a') as pids:
            pids.write('%d\n' % p.pid)
        daemons.append(p)
        if until(lambda: mounted(mountpoint) or p.poll() is not None, 10) and mounted(mountpoint):
            return p
        time.sleep(0.3)
    raise RuntimeError('%s did not mount' % name)


def write(path, data):
    with open(path, 'wb') as f:
        f.write(data)


def read(path):
    with open(path, 'rb') as f:
        return f.read()


def amber(*args, env=None):
    return subprocess.run([AMBER] + list(args), stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env)


def lines(n, change=None):
    out = []
    for i in range(1, n + 1):
        out.append(('line %d' % i) if not change or i not in change else change[i])
    return ('\n'.join(out) + '\n').encode()


ws = WORK + '/ws'
mnt = WORK + '/mnt'
os.makedirs(ws)
write(ws + '/seed.txt', b'seed\n')

# Framing.
c = Client(hello=False)
early = c.call('status', {'workspace': 'main'})
check('a request before hello is refused with usage', code(early) == 'usage', early)
early = c.call('workspaces.list')
check('every method before hello is refused', code(early) == 'usage', early)
hello = c.call('hello', {'client': 'client_test'})
check('hello answers protocol 1', hello.get('ok') and hello['result'].get('protocol') == 1, hello)
check('hello names Amber', isinstance(hello.get('result', {}).get('amber'), str) and set(hello['result']) == {'protocol', 'amber'}, hello)
c.write(b'this is not json')
bad = c.reply()
check('a line that is not JSON is a parse error with a null id', bad.get('id') is None and code(bad) == 'parse', bad)
c.write(b'[1, 2]')
bad = c.reply()
check('a JSON value that is not an object is a parse error', bad.get('id') is None and code(bad) == 'parse', bad)
c.write(b'{"id": 77, "method": "status", "params": {"workspace": "main"')
bad = c.reply()
check('a cut-off object is a parse error', bad.get('id') is None and code(bad) == 'parse', bad)
c.write(b'{"id": 78}')
bad = c.reply()
check('a request without a method is a usage error with its id', bad.get('id') == 78 and code(bad) == 'usage', bad)
c.write(b'{"id": 79, "method": "status", "params": [1]}')
bad = c.reply()
check('params that are not an object are a usage error', bad.get('id') == 79 and code(bad) == 'usage', bad)
unknown = c.call('no.such.method')
check('an unknown method is unknown-method', code(unknown) == 'unknown-method', unknown)
c.write(b'{"id": 80, "method": "' + b'x' * (5 << 20) + b'"}')
huge = c.reply()
check('a line past the limit is a parse error', huge.get('id') is None and code(huge) == 'parse', huge)
check('the server is alive after bad input', c.call('workspaces.list').get('ok'))
wrong = c.call('status', {'workspace': 5})
check('a parameter of the wrong type is a usage error', code(wrong) == 'usage', wrong)
wrong = c.call('status', {'workspace': 'nowhere'})
check('an unknown workspace is a usage error', code(wrong) == 'usage', wrong)
check('the server is alive after errors', c.call('workspaces.list').get('ok'))

# Workspaces.
listed = c.ok('workspaces.list')
check('no workspace is registered at first', listed == {'workspaces': []}, listed)
added = c.call('workspaces.add', {'dir': ws, 'name': 'main', 'mountpoint': mnt, 'application': 'tests'})
check('workspaces.add registers a workspace', added.get('ok'), added)
shaped('workspaces.add gives a WORKSPACE and lines', added.get('result'), {'workspace': WORKSPACE, 'lines': [TEXT]})
w = added['result']['workspace']
check('the workspace has its name and application', w['name'] == 'main' and w['application'] == 'tests' and w['experiment_of'] is None, w)
check('a workspace never mounted is not protected', w['protection'] == 'inactive' and not w['mounted'] and w['notes'], w)
again = c.call('workspaces.add', {'dir': ws, 'name': 'twice'})
check('registering a directory twice is refused', code(again) == 'refused' and 'already registered' in again['error']['message'], again)
listed = c.ok('workspaces.list')
shaped('workspaces.list gives WORKSPACEs', listed, {'workspaces': [WORKSPACE]})
check('workspaces.list has the workspace', [it['name'] for it in listed['workspaces']] == ['main'], listed)
status = c.ok('status', {'workspace': 'main'})
shaped('status of a workspace never mounted has its shape', status, {'workspace': WORKSPACE, 'entries': [ENTRY], 'proposals': [PROPOSAL]})
check('an unmounted workspace is not protected', status['workspace']['protection'] != 'protected', status['workspace'])

# Mounted.
daemon = open_workspace('main', mnt)
protected = until(lambda: c.ok('status', {'workspace': 'main'})['workspace']['protection'] == 'protected')
check('a mounted workspace is protected', protected, c.ok('status', {'workspace': 'main'})['workspace'])

# A group: this process's own edits through the mount.
write(mnt + '/m.txt', lines(8))
write(mnt + '/c.txt', lines(8))
write(mnt + '/e.txt', b'e before\n')
write(mnt + '/d.txt', b'd before\n')
write(mnt + '/bin.dat', b'\x00\x01\x02binary\x00')
write(mnt + '/a.txt', b'one\ntwo\nthree\n')


def entries(kind=None):
    status = c.ok('status', {'workspace': 'main'})
    return [it for it in status['entries'] if kind is None or it['kind'] == kind]


groups = until(lambda: entries('group'))
check('this process\'s edits are a group on the timeline', groups, entries())
group = groups[0] if groups else {}
shaped('a group entry has its shape', group, ENTRY)
check('a group has a group reference', re.fullmatch(r'g\d+', group.get('ref') or '') is not None, group)
check('a group offers review, diff and undo', set(group.get('actions', [])) >= {'review', 'diff', 'undo'}, group)
check('a group\'s confidence and coverage are words of the protocol',
      group.get('confidence') in ENUMS['confidence'] and group.get('coverage') in ENUMS['coverage'], group)
check('a group says who as a label', 'python' in group.get('who', ''), group)

# A registered session, run by a shell that registers its own PID.
registered = amber('adapter', 'register', 'agent', '--workspace', 'main')
token = re.search(rb'token: (\S+)', registered.stdout)
check('an integration registers', token is not None, registered)
token = token.group(1).decode() if token else ''
agent = '''
set -e
"%(amber)s" notify task-started --token %(token)s --name job --workspace main --pid $$ > "%(work)s/started"
printf 'e by agent\\n' > "%(mnt)s/e.txt"
python3 -c "
import sys
data = open(sys.argv[1]).read().replace('line 1\\n', 'agent 1\\n')
open(sys.argv[1], 'w').write(data)
data = open(sys.argv[2]).read().replace('line 2\\n', 'agent 2\\n')
open(sys.argv[2], 'w').write(data)
" "%(mnt)s/m.txt" "%(mnt)s/c.txt"
rm "%(mnt)s/d.txt"
"%(amber)s" notify test-result --token %(token)s --pass --name unit --summary fine --session s1 --workspace main > /dev/null
"%(amber)s" notify task-completed --token %(token)s --session s1 --workspace main
''' % {'amber': AMBER, 'token': token, 'work': WORK, 'mnt': mnt}
ran = subprocess.run(['bash', '-c', agent], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
check('the agent ran', ran.returncode == 0, ran)
check('the session is s1', 's1' in open(WORK + '/started').read())
sessions = until(lambda: [it for it in entries('session') if it['ref'] == 's1' and not it['in_progress']])
check('the registered session is on the timeline', sessions, entries())
session = sessions[0] if sessions else {}
shaped('a session entry has its shape', session, ENTRY)
check('a registered session is confirmed', session.get('confidence') == 'confirmed' and session.get('coverage') == 'complete', session)
check('a session offers review, diff and undo', set(session.get('actions', [])) >= {'review', 'diff', 'undo'}, session)
check('a session\'s who is the integration\'s name', 'agent' in session.get('who', ''), session)

# What happened since: this process changes m.txt far from the agent's change, and c.txt where it changed.
write(mnt + '/m.txt', lines(8, {1: 'agent 1', 8: 'mine 8'}))
write(mnt + '/c.txt', lines(8, {2: 'mine 2'}))

# Review.
subject = c.ok('subject', {'workspace': 'main', 'ref': 's1'})
shaped('subject of a session has the SUBJECT shape', subject, WORK_SUBJECT)
check('a session counts its files by change', subject['counts'] == {'modified': 3, 'created': 0, 'deleted': 1, 'revisions': subject['counts']['revisions']}
      and subject['counts']['revisions'] >= 4, subject['counts'])
check('a registered session\'s files are all confirmed', subject['attribution'] == {'confirmed': 4, 'observed': 0, 'mixed': 0, 'unattributed': 0},
      subject['attribution'])
check('each file of a registered session is confirmed', all(it['confidence'] == 'confirmed' for it in subject['files']), subject['files'])
paths = {it['path']: it for it in subject['files']}
check('the session lists the files it changed', set(paths) == {'e.txt', 'm.txt', 'c.txt', 'd.txt'}, sorted(paths))
check('a deleted file is deleted', paths.get('d.txt', {}).get('change') == 'deleted', paths.get('d.txt'))
check('a modified file counts its lines', paths.get('m.txt', {}).get('added') == 1 and paths['m.txt']['removed'] == 1, paths.get('m.txt'))
check('the session carries its reported result', [it['name'] for it in subject['results']] == ['unit'] and subject['results'][0]['passed'] is True, subject['results'])
check('a session has a pinned flag', subject['pinned'] is False, subject)
check('the session\'s confidence is confirmed', subject['confidence'] == 'confirmed', subject)
check('every change word is the protocol\'s', all(it['change'] in ENUMS['change'] for it in subject['files']), subject['files'])
gsubject = c.ok('subject', {'workspace': 'main', 'ref': group.get('ref', 'g1')})
shaped('subject of a group has the SUBJECT shape', gsubject, WORK_SUBJECT)
check('a process name\'s files are observed, not confirmed', all(it['confidence'] == 'observed' for it in gsubject['files']), gsubject['files'])
check('a group\'s attribution counts its files', sum(gsubject['attribution'].values()) == len(gsubject['files']), gsubject)
check('a group has no pinned flag', gsubject['pinned'] is None, gsubject)
check('a group lists its files', {'a.txt', 'bin.dat'} <= {it['path'] for it in gsubject['files']}, gsubject['files'])
bad = c.call('subject', {'workspace': 'main', 'ref': 'q9'})
check('a ref that is not one is a usage error', code(bad) == 'usage', bad)
bad = c.call('subject', {'workspace': 'main', 'ref': 's99'})
check('a session that is not there is refused', code(bad) == 'refused', bad)

# Diffs.
d = c.ok('diff', {'workspace': 'main', 'ref': 's1', 'path': 'm.txt'})
shaped('diff has the DIFF shape', d, DIFF)
check('a text diff has both sides as text', d['before']['text'] == lines(8).decode() and d['after']['state'] == 'present', d)
kinds = [line['kind'] for hunk in d['hunks'] for line in hunk['lines']]
check('a text diff has a hunk with a removed and an added line', kinds.count('-') == 1 and kinds.count('+') == 1 and d['hunks'][0]['before_start'] == 1, d['hunks'])
check('every line kind is the protocol\'s', set(kinds) <= ENUMS['line'], kinds)
d = c.ok('diff', {'workspace': 'main', 'ref': 's1', 'path': 'd.txt'})
check('a deleted file\'s after side is absent', d['after']['state'] == 'absent' and d['after']['text'] is None and d['before']['text'] == 'd before\n', d)
d = c.ok('diff', {'workspace': 'main', 'ref': group['ref'], 'path': 'bin.dat'})
check('a binary side is binary with no text', d['after']['binary'] and d['after']['text'] is None and d['after']['bytes'] == 10 and d['hunks'] == [], d)
check('a created file\'s before side is absent', d['before']['state'] == 'absent', d)
d = c.ok('diff', {'workspace': 'main', 'ref': group['ref'], 'path': 'a.txt'})
check('a created text file is all added lines', [line['kind'] for line in d['hunks'][0]['lines']] == ['+', '+', '+'] if d['hunks'] else False, d)
bad = c.call('diff', {'workspace': 'main', 'ref': 's1', 'path': 'nothing.txt'})
check('a diff of a file the session did not change is refused', code(bad) == 'refused', bad)

# History.
h = c.ok('history', {'workspace': 'main', 'path': 'e.txt'})
shaped('history has REVISIONs', h, {'revisions': [REVISION]})
check('history is newest first', len(h['revisions']) >= 2 and int(h['revisions'][0]['ref'][1:]) > int(h['revisions'][-1]['ref'][1:]), h)
check('a revision of the session names it', h['revisions'][0]['session'] == 's1', h['revisions'][0])
h1 = c.ok('history', {'workspace': 'main', 'path': 'e.txt', 'limit': 1})
check('history takes a limit', len(h1['revisions']) == 1, h1)
v_first = h['revisions'][-1]['ref']
d = c.ok('diff', {'workspace': 'main', 'ref': h['revisions'][0]['ref'], 'path': 'e.txt'})
check('a revision diff has its own two sides', d['before']['text'] == 'e before\n' and d['after']['text'] == 'e by agent\n', d)

# A checkpoint.
cp = c.ok('checkpoints.create', {'workspace': 'main', 'name': 'before undo'})
shaped('checkpoints.create has its shape', cp, {'ref': TEXT, 'complete': BOOL, 'lines': [TEXT]})
check('the checkpoint is complete', cp['complete'], cp)
cps = c.ok('checkpoints.list', {'workspace': 'main'})
shaped('checkpoints.list has its shape', cps, {'checkpoints': [CHECKPOINT]})
check('the checkpoint is listed with its name', any(it['ref'] == cp['ref'] and it['name'] == 'before undo' for it in cps['checkpoints']), cps)
check('the checkpoint is on the timeline', until(lambda: any(it['ref'] == cp['ref'] for it in entries('checkpoint'))), entries())
cpentry = [it for it in entries('checkpoint') if it['ref'] == cp['ref']]
check('a checkpoint offers diff and restore', cpentry and set(cpentry[0]['actions']) == {'diff', 'restore'}, cpentry)
shaped('subject of a checkpoint has the SUBJECT shape', c.ok('subject', {'workspace': 'main', 'ref': cp['ref']}), SUBJECT)
other = c.ok('checkpoints.create', {'workspace': 'main'})
check('a checkpoint is renamed', c.ok('checkpoints.rename', {'workspace': 'main', 'ref': other['ref'], 'name': 'renamed'}) == {})
check('the new name is listed', any(it['ref'] == other['ref'] and it['name'] == 'renamed' for it in c.ok('checkpoints.list', {'workspace': 'main'})['checkpoints']))
check('a checkpoint is deleted', c.ok('checkpoints.delete', {'workspace': 'main', 'ref': other['ref']}) == {})
check('a deleted checkpoint is gone', all(it['ref'] != other['ref'] for it in c.ok('checkpoints.list', {'workspace': 'main'})['checkpoints']))
bad = c.call('checkpoints.delete', {'workspace': 'main', 'ref': 's1'})
check('checkpoints.delete takes only a checkpoint', code(bad) == 'usage', bad)

# Undo of the session: exact, merged, conflict.
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': 's1'})
shaped('preview has the PREVIEW shape', p, PREVIEW)
planned = {it['path']: it for it in p['files']}
check('preview says the workspace is mounted', p['mounted'], p)
check('an untouched file of a confirmed session is exact', planned.get('e.txt', {}).get('decision') == 'exact' and planned['e.txt']['default'] == 'apply', planned.get('e.txt'))
check('an exact file can be kept or applied', planned.get('e.txt', {}).get('choices') == ['keep', 'apply'], planned.get('e.txt'))
check('a file changed since, apart, is merged', planned.get('m.txt', {}).get('decision') == 'merged' and planned['m.txt']['default'] == 'keep', planned.get('m.txt'))
check('a merged text file can be kept, merged, taken earlier or edited', planned.get('m.txt', {}).get('choices') == ['keep', 'apply', 'earlier', 'edited'], planned.get('m.txt'))
check('a file changed since, in the same place, conflicts', planned.get('c.txt', {}).get('decision') == 'conflict' and planned['c.txt']['conflicts'] == 1, planned.get('c.txt'))
check('a text conflict can be kept, taken earlier or edited', planned.get('c.txt', {}).get('choices') == ['keep', 'earlier', 'edited'], planned.get('c.txt'))
check('every decision and choice is the protocol\'s', all(it['decision'] in ENUMS['decision'] and set(it['choices']) <= ENUMS['choice'] for it in p['files']), p['files'])
check('the preview text carries the token', p['token'] in p['text'], p['text'])
again = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': 's1'})
check('a preview changes nothing, so its token stays', again['token'] == p['token'], again)
bad = c.call('preview', {'workspace': 'main', 'kind': 'restore', 'ref': 's1'})
check('a session is not restored', code(bad) == 'usage', bad)
bad = c.call('preview', {'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'paths': ['e.txt']})
check('an undo takes no paths', code(bad) == 'usage', bad)

# One file of the plan, in detail.
bad = c.call('preview.file', {'token': 'old', 'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'path': 'e.txt'})
check('details require their reviewed plan', code(bad) == 'stale', bad)
de = c.ok('preview.file', {'token': p['token'], 'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'path': 'e.txt'})
shaped('preview.file gives a DETAIL', de, DETAIL)
check('an exact file\'s detail has its three versions', (de['before']['text'], de['after']['text'], de['current']['text']) == ('e before\n', 'e by agent\n', 'e by agent\n'), de)
check('an exact file proposes the earlier version', de['decision'] == 'exact' and de['proposed']['text'] == 'e before\n' and de['marked'] == 'e before\n', de)
dm = c.ok('preview.file', {'token': p['token'], 'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'path': 'm.txt'})
check('a merged file proposes the merge', dm['decision'] == 'merged' and dm['proposed']['text'] == lines(8, {8: 'mine 8'}).decode() and dm['marked'] == dm['proposed']['text'], dm)
dc = c.ok('preview.file', {'token': p['token'], 'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'path': 'c.txt'})
check('a conflict proposes nothing', dc['decision'] == 'conflict' and dc['proposed'] is None and dc['conflicts'] == 1, dc)
check('a conflict is marked, the file now first', dc['marked'] is not None and dc['marked'].index('mine 2') < dc['marked'].index('=======') < dc['marked'].index('line 2')
      and '<<<<<<<' in dc['marked'] and '>>>>>>>' in dc['marked'], dc['marked'])
bad = c.call('preview.file', {'token': p['token'], 'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'path': 'nothere.txt'})
check('preview.file of a file that isn\'t planned is a usage error', code(bad) == 'usage', bad)
check('preview.file changes nothing', c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': 's1'})['token'] == p['token'])

# A stale token changes nothing.
write(mnt + '/m.txt', lines(8, {1: 'agent 1', 7: 'mine 7', 8: 'mine 8'}))
before = {name: read(mnt + '/' + name) for name in ('e.txt', 'm.txt', 'c.txt')}
stale = c.call('apply', {'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'token': p['token'], 'select': ['m.txt']})
check('a stale token is stale', code(stale) == 'stale' and 'preview' in stale['error']['message'], stale)
check('a stale token changed nothing', all(read(mnt + '/' + name) == data for name, data in before.items()))
check('a stale apply made no restoration', c.ok('restores.list', {'workspace': 'main'}) == {'restorations': []})
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': 's1'})
bad = c.call('apply', {'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'token': p['token'], 'select': ['nothere.txt']})
check('a path that is not in the plan is a usage error', code(bad) == 'usage', bad)
applied = c.call('apply', {'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'token': p['token'], 'select': ['m.txt'], 'earlier': ['c.txt']})
check('apply undoes the session', applied.get('ok'), applied)
applied = applied.get('result', {})
shaped('apply gives APPLIED', applied, APPLIED)
outcomes = {it['path']: it['outcome'] for it in applied.get('files', [])}
check('the chosen files are restored', outcomes == {'e.txt': 'restored', 'm.txt': 'restored', 'c.txt': 'restored', 'd.txt': 'restored'}, applied)
check('APPLIED counts them', applied.get('applied') == 4 and applied.get('total') == 4, applied)
check('apply names the restoration and its checkpoint', re.fullmatch(r'r\d+', applied.get('restoration') or '') and re.fullmatch(r'c\d+', applied.get('checkpoint') or ''), applied)
check('the exact file is as it was', read(mnt + '/e.txt') == b'e before\n')
check('the merged file keeps the later changes', read(mnt + '/m.txt') == lines(8, {7: 'mine 7', 8: 'mine 8'}), read(mnt + '/m.txt'))
check('the conflicting file takes the earlier version', read(mnt + '/c.txt') == lines(8))
check('the deleted file is back', read(mnt + '/d.txt') == b'd before\n')
r1 = applied.get('restoration', 'r1')
rs = c.ok('restores.list', {'workspace': 'main'})
shaped('restores.list has its shape', rs, {'restorations': [RESTORATION]})
check('the restoration is listed as finished', rs['restorations'] and rs['restorations'][0]['ref'] == r1 and rs['restorations'][0]['state'] == 'finished', rs)
rentry = until(lambda: [it for it in entries('restoration') if it['ref'] == r1])
check('the restoration is on the timeline', rentry, entries())
check('a restoration offers diff and undo', rentry and set(rentry[0]['actions']) == {'diff', 'undo'}, rentry)
shaped('subject of a restoration has the SUBJECT shape', c.ok('subject', {'workspace': 'main', 'ref': r1}), SUBJECT)
d = c.ok('diff', {'workspace': 'main', 'ref': r1, 'path': 'e.txt'})
check('a restoration\'s diff is what it changed', d['before']['text'] == 'e by agent\n' and d['after']['text'] == 'e before\n', d)

# Undoing the restoration puts back exactly what it replaced.
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': r1})
check('undoing a restoration is exact for every file', p['files'] and all(it['decision'] == 'exact' for it in p['files']), p['files'])
redo = c.ok('apply', {'workspace': 'main', 'kind': 'undo', 'ref': r1, 'token': p['token']})
check('undoing a restoration applies every exact file', redo['applied'] == 4, redo)
check('the restoration is taken back', read(mnt + '/e.txt') == b'e by agent\n' and read(mnt + '/c.txt') == lines(8, {2: 'mine 2'}) and not os.path.exists(mnt + '/d.txt'))

# A group's undo needs review.
time.sleep(1)
write(mnt + '/g.txt', b'g one\n')
gid = until(lambda: [it['ref'] for it in entries('group') if any(f['path'] == 'g.txt' for f in c.ok('subject', {'workspace': 'main', 'ref': it['ref']})['files'])])
gref = gid[0] if gid else 'g1'
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': gref})
gplanned = {it['path']: it for it in p['files']}
check('an observed group\'s file needs review', gplanned.get('g.txt', {}).get('decision') == 'review' and gplanned['g.txt']['default'] == 'keep', gplanned)
check('a review file can be kept or applied', gplanned.get('g.txt', {}).get('choices') == ['keep', 'apply'], gplanned.get('g.txt'))
nothing = c.ok('apply', {'workspace': 'main', 'kind': 'undo', 'ref': gref, 'token': p['token'], 'keep': [it['path'] for it in p['files']]})
shaped('an apply that selects nothing still has the APPLIED shape', nothing, APPLIED)
check('an apply that selects nothing changes nothing', nothing['restoration'] is None and nothing['applied'] == 0 and os.path.exists(mnt + '/g.txt'), nothing)
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': gref})
c.ok('apply', {'workspace': 'main', 'kind': 'undo', 'ref': gref, 'token': p['token'], 'select': ['g.txt']})
check('a selected review file is restored', not os.path.exists(mnt + '/g.txt'))

# Restore a checkpoint and a revision.
write(mnt + '/e.txt', b'e changed again\n')
p = c.ok('preview', {'workspace': 'main', 'kind': 'restore', 'ref': cp['ref'], 'paths': ['e.txt']})
check('restoring a checkpoint needs review', [(it['path'], it['decision']) for it in p['files']] == [('e.txt', 'review')], p['files'])
c.ok('apply', {'workspace': 'main', 'kind': 'restore', 'ref': cp['ref'], 'paths': ['e.txt'], 'token': p['token'], 'select': ['e.txt']})
check('the checkpoint\'s version is back', read(mnt + '/e.txt') == b'e by agent\n')
p = c.ok('preview', {'workspace': 'main', 'kind': 'restore', 'ref': v_first})
c.ok('apply', {'workspace': 'main', 'kind': 'restore', 'ref': v_first, 'token': p['token'], 'select': ['e.txt']})
check('a revision is restored', read(mnt + '/e.txt') == b'e before\n')
bad = c.call('preview', {'workspace': 'main', 'kind': 'undo', 'ref': cp['ref']})
check('a checkpoint is not undone', code(bad) == 'usage', bad)

# A path that isn't UTF-8.
odd = b'caf\xe9\\x.txt'
write(mnt.encode() + b'/' + odd, b'odd one\n')
write(mnt.encode() + b'/' + odd, b'odd two\n')
shown = 'caf\\xe9\\\\x.txt'
oh = until(lambda: len(c.ok('history', {'workspace': 'main', 'path': shown})['revisions']) >= 2)
h = c.ok('history', {'workspace': 'main', 'path': shown})
check('a path that is not UTF-8 is escaped and taken back', oh and len(h['revisions']) >= 2, h)
groups = c.ok('status', {'workspace': 'main'})['entries']
seen = [f['path'] for it in groups if it['kind'] == 'group' for f in c.ok('subject', {'workspace': 'main', 'ref': it['ref']})['files']]
check('the escaped path is what subject lists', shown in seen, seen)
d = c.ok('diff', {'workspace': 'main', 'ref': h['revisions'][0]['ref'], 'path': shown})
check('the escaped path is what diff takes', d['path'] == shown and d['after']['text'] == 'odd two\n', d)
p = c.ok('preview', {'workspace': 'main', 'kind': 'restore', 'ref': h['revisions'][-1]['ref']})
check('a plan lists the escaped path', [it['path'] for it in p['files']] == [shown], p['files'])
c.ok('apply', {'workspace': 'main', 'kind': 'restore', 'ref': h['revisions'][-1]['ref'], 'token': p['token'], 'select': [shown]})
check('the file with that name is restored', read(mnt.encode() + b'/' + odd) == b'odd one\n')
bad = c.call('history', {'workspace': 'main', 'path': 'bad\\qescape'})
check('a path with a bad escape is a usage error', code(bad) == 'usage', bad)

# Sessions and proposals.
made = c.ok('sessions.create', {'workspace': 'main', 'from': '-1h', 'name': 'window', 'note': 'a note'})
check('sessions.create gives a session ref', re.fullmatch(r's\d+', made.get('ref', '')) is not None, made)
check('sessions.update changes a session', c.ok('sessions.update', {'workspace': 'main', 'ref': made['ref'], 'name': 'renamed', 'pinned': True}) == {})
s = c.ok('subject', {'workspace': 'main', 'ref': made['ref']})
check('the session has its new name and pin', s['title'] == 'renamed' and s['pinned'] is True, s)
bad = c.call('sessions.update', {'workspace': 'main', 'ref': made['ref'], 'end': 'sideways'})
check('sessions.update refuses an unknown end', code(bad) == 'usage', bad)
bad = c.call('sessions.create', {'workspace': 'main', 'from': 'yesterday-ish', 'name': 'x'})
check('sessions.create refuses a time it can not read', code(bad) == 'usage', bad)
check('sessions.delete deletes a session', c.ok('sessions.delete', {'workspace': 'main', 'ref': made['ref']}) == {})
proposed = amber('notify', 'propose-restore', '--token', token, 's1', '--note', 'please', '--workspace', 'main')
check('an integration proposes a restoration', proposed.returncode == 0, proposed)
props = c.ok('status', {'workspace': 'main'})['proposals']
check('status lists the open proposal', [(it['ref'], it['note'], it['by']) for it in props] == [('s1', 'please', 'agent')], props)
check('proposals.dismiss dismisses it', props and c.ok('proposals.dismiss', {'workspace': 'main', 'id': props[0]['id']}) == {})
check('a dismissed proposal is not listed', c.ok('status', {'workspace': 'main'})['proposals'] == [])

# Integrations, coverage and privacy.
integrations = c.ok('integrations.list', {'workspace': 'main'})
PARTICIPANT = {'id': TEXT, 'label': TEXT, 'kind': TEXT, 'method': TEXT, 'confidence': TEXT, 'processes': [TEXT], 'first_seen': TIME,
               'last_seen': TIME, 'sessions': [TEXT], 'revisions': INT, 'notes': [TEXT]}
shaped('integrations.list has its shape', integrations, {'integrations': [INTEGRATION], 'participants': [PARTICIPANT]})
people = integrations['participants']
check('integrations.list lists the participants', len(people) > 0, people)
check('a participant is confirmed only by a registration or a dedicated workspace',
      all(it['confidence'] != 'confirmed' or it['method'] in ('registered integration', 'dedicated workspace') for it in people), people)
check('the registered session is a participant', any(it['sessions'] == ['s1'] and it['method'] == 'registered integration' for it in people), people)

# One revision's own change is undone, with what came after it left in place.
write(mnt + '/lines.txt', b'one\ntwo\nthree\nfour\nfive\n')
write(mnt + '/lines.txt', b'ONE\ntwo\nthree\nfour\nfive\n')
write(mnt + '/lines.txt', b'ONE\ntwo\nthree\nfour\nFIVE\n')
until(lambda: len(c.ok('history', {'workspace': 'main', 'path': 'lines.txt'})['revisions']) >= 3)
revs = c.ok('history', {'workspace': 'main', 'path': 'lines.txt'})['revisions']
middle = revs[1]['ref']
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': middle})
check('preview undoes one revision by merging around later changes', [(f['path'], f['decision']) for f in p['files']] == [('lines.txt', 'merged')], p['files'])
done = c.ok('apply', {'workspace': 'main', 'kind': 'undo', 'ref': middle, 'token': p['token'], 'select': ['lines.txt']})
check('applying it changes that file', done['applied'] == 1, done)
check('the later change is kept and the revision\'s own change is gone', read(mnt + '/lines.txt') == b'one\ntwo\nthree\nfour\nFIVE\n', read(mnt + '/lines.txt'))
check('the integration is listed', [it['name'] for it in integrations['integrations']] == ['agent'], integrations)
cov = c.ok('coverage', {'workspace': 'main'})
shaped('coverage has its shape', cov, {'places': [PLACE]})
check('every sight is the protocol\'s', all(it['sight'] in ENUMS['sight'] for it in cov['places']), cov)
check('the mounted workspace is seen through its mount', cov['places'] and cov['places'][0]['sight'] == 'protected', cov)
priv = c.ok('privacy', {'workspace': 'main'})
shaped('privacy has its shape', priv, {'revisions': INT, 'objects': INT, 'bytes': INT, 'state': TEXT, 'history_hidden': (BOOL, None),
                                       'task_text': BOOL, 'lines': [TEXT]})
check('privacy says what is held', priv['revisions'] > 0 and priv['lines'] and priv['task_text'] is True, priv)
check('privacy.set stores the setting', c.ok('privacy.set', {'workspace': 'main', 'task_text': False}) == {})
check('task text is off', c.ok('privacy', {'workspace': 'main'})['task_text'] is False)
write(mnt + '/a.txt', b'one\ntwo\nthree\nfour\n')
until(lambda: len(c.ok('history', {'workspace': 'main', 'path': 'a.txt'})['revisions']) >= 2)
fp = c.ok('forget.preview', {'workspace': 'main', 'path': 'a.txt'})
shaped('forget.preview has its shape', fp, {'token': TEXT, 'revisions': INT, 'checkpoints': INT, 'lines': [TEXT]})
check('forget.preview counts revisions and checkpoints', fp['revisions'] >= 1 and fp['checkpoints'] >= 1, fp)
check('forget.preview changes nothing', c.ok('history', {'workspace': 'main', 'path': 'a.txt'})['revisions'])
gone = c.ok('forget', {'token': fp['token'], 'workspace': 'main', 'path': 'a.txt'})
shaped('forget has its shape', gone, {'revisions': INT, 'objects': INT, 'bytes': INT})
check('forget removes history', gone['revisions'] >= 1, gone)
bad = c.call('forget.preview', {'workspace': 'main', 'path': 'never.txt'})
check('forgetting what history does not hold is refused', code(bad) == 'refused', bad)

# Revisions of a session, history across a rename, and comparisons of any two versions.
revs = c.ok('revisions', {'workspace': 'main', 'ref': 's1'})
shaped('revisions has REVISIONs', revs, {'revisions': [REVISION]})
ids = [int(it['ref'][1:]) for it in revs['revisions']]
check('a session\'s revisions are oldest first', ids == sorted(ids) and len(ids) >= 4, ids)
check('a session\'s revisions are its own', all(it['session'] == 's1' for it in revs['revisions']) and {it['path'] for it in revs['revisions']} == {'e.txt', 'm.txt', 'c.txt', 'd.txt'}, revs)
bad = c.call('revisions', {'workspace': 'main', 'ref': cp['ref']})
check('revisions takes only a session or a group', code(bad) == 'usage', bad)
write(mnt + '/r1.txt', b'r one\n')
write(mnt + '/r1.txt', b'r one\nmore\n')
os.rename(mnt + '/r1.txt', mnt + '/r2.txt')
write(mnt + '/r2.txt', b'r one\nmore\nlast\n')
until(lambda: len(c.ok('history', {'workspace': 'main', 'path': 'r2.txt'})['revisions']) >= 2)
plain = c.ok('history', {'workspace': 'main', 'path': 'r2.txt'})['revisions']
followed = c.ok('history', {'workspace': 'main', 'path': 'r2.txt', 'follow': True})['revisions']
check('history without follow keeps to one name', {it['path'] for it in plain} == {'r2.txt'}, plain)
check('history with follow goes on under the earlier name', {it['path'] for it in followed} == {'r1.txt', 'r2.txt'} and len(followed) > len(plain), followed)
check('the arrival names what it was renamed from', any(it['renamed_from'] == 'r1.txt' for it in followed), followed)
older = [it for it in followed if it['path'] == 'r1.txt']
# A save that renames a temporary file over the path, as `sed -i` does: the path's own history stays.
write(mnt + '/over.txt', b'one\n')
write(mnt + '/over.txt', b'one\ntwo\n')
until(lambda: len(c.ok('history', {'workspace': 'main', 'path': 'over.txt'})['revisions']) >= 2)
write(mnt + '/over-tmp9', b'one\ntwo\nthree\n')
os.rename(mnt + '/over-tmp9', mnt + '/over.txt')
until(lambda: any(it['renamed_from'] == 'over-tmp9' for it in c.ok('history', {'workspace': 'main', 'path': 'over.txt'})['revisions']))
plain = c.ok('history', {'workspace': 'main', 'path': 'over.txt'})['revisions']
followed = c.ok('history', {'workspace': 'main', 'path': 'over.txt', 'follow': True})['revisions']
refs = lambda revisions: [it['ref'] for it in revisions]
check('following a rename over a file loses none of its own revisions', all(ref in refs(followed) for ref in refs(plain)) and len(plain) >= 3, (plain, followed))
check('and adds what the temporary name held', {it['path'] for it in followed} == {'over.txt', 'over-tmp9'}, followed)
check('followed history stays newest first', refs(followed) == sorted(refs(followed), key=lambda ref: -int(ref[1:])), followed)
check('a limit applies to followed history', len(c.ok('history', {'workspace': 'main', 'path': 'over.txt', 'follow': True, 'limit': 2})['revisions']) == 2)
first_r1 = older[-1]['ref']
d = c.ok('diff', {'workspace': 'main', 'path': 'r2.txt', 'from': first_r1, 'to': 'current'})
check('an END may be a revision under the file\'s earlier name', d['before']['text'] == 'r one\n' and d['after']['text'] == 'r one\nmore\nlast\n', d)
renamed_group = [it['ref'] for it in entries('group') if any(f['path'] == 'r2.txt' and f['renamed_from'] == 'r1.txt'
                                                              for f in c.ok('subject', {'workspace': 'main', 'ref': it['ref']})['files'])]
check('a FILE names what it was renamed from', renamed_group, entries('group'))
e_rev = [it['ref'] for it in c.ok('history', {'workspace': 'main', 'path': 'e.txt'})['revisions'] if it['session'] == 's1'][0]
d = c.ok('diff', {'workspace': 'main', 'path': 'e.txt', 'from': 'before:' + e_rev, 'to': e_rev})
check('before:vN to vN is the revision\'s own change', d == c.ok('diff', {'workspace': 'main', 'ref': e_rev, 'path': 'e.txt'}), d)
d = c.ok('diff', {'workspace': 'main', 'path': 'e.txt', 'from': 'start:s1', 'to': 'current'})
check('start:sN is the file when the session began, current is the file now',
      d['before']['text'] == 'e before\n' and d['after']['text'] == read(mnt + '/e.txt').decode(), d)
d = c.ok('diff', {'workspace': 'main', 'path': 'e.txt', 'from': cp['ref'], 'to': {'text': 'e by agent\n'}})
check('cN is the checkpoint\'s version, and {"text"} is the client\'s', d['before']['text'] == 'e by agent\n' and d['hunks'] == [], d)
d = c.ok('diff', {'workspace': 'main', 'path': 'e.txt', 'from': {'text': 'from git\n'}, 'to': 'current'})
check('text that the client supplies is one side', d['before']['text'] == 'from git\n' and [l['kind'] for h in d['hunks'] for l in h['lines']] == ['-', '+'], d)
for wrong in ['nonsense', 'before:c3', 'start:g1', 5]:
    bad = c.call('diff', {'workspace': 'main', 'path': 'e.txt', 'from': wrong, 'to': 'current'})
    check('an END that isn\'t one is a usage error: %r' % (wrong,), code(bad) == 'usage', bad)
bad = c.call('diff', {'workspace': 'main', 'path': 'e.txt', 'ref': 's1', 'from': 'current', 'to': 'current'})
check('diff takes ref or from and to, not both', code(bad) == 'usage', bad)

# The timeline, filtered. A filter only chooses entries; it changes none.
os.makedirs(mnt + '/dir/sub', exist_ok=True)
write(mnt + '/dir/sub/x.txt', b'deep\n')
until(lambda: any(f['path'] == 'dir/sub/x.txt' for it in entries('group') for f in c.ok('subject', {'workspace': 'main', 'ref': it['ref']})['files']))
everything = c.ok('status', {'workspace': 'main'})['entries']
s1_entry = [it for it in everything if it['ref'] == 's1']


def listed(filter):
    return c.ok('status', {'workspace': 'main', 'filter': filter})['entries']


def files_of(ref):
    return {f['path'] for f in c.ok('subject', {'workspace': 'main', 'ref': ref})['files']}


people = c.ok('integrations.list', {'workspace': 'main'})['participants']
agent_id = [it['id'] for it in people if it['sessions'] == ['s1']]
got = listed({'participant': agent_id[0] if agent_id else 'p0'})
check('a participant filter lists its session and nothing of another writer', s1_entry and s1_entry[0] in got and all(it['ref'] == 's1' or it['ref'] is None for it in got), got)
got = listed({'application': 'agent'})
check('an application filter lists what its label wrote', s1_entry and s1_entry[0] in got and all(it['kind'] != 'group' for it in got), got)
got = listed({'session': 's1'})
check('a session filter lists the session and its results', s1_entry and s1_entry[0] in got and all(it['ref'] in ('s1', None) for it in got), got)
got = listed({'path': 'e.txt'})
check('a path filter lists what changed the file', s1_entry and s1_entry[0] in got and all(it['ref'] is None or 'e.txt' in files_of(it['ref']) or it['kind'] in ('restoration', 'external')
                                                                                       for it in got if it['kind'] in ('session', 'group')), got)
got = listed({'path': 'dir'})
check('a directory filter lists what changed below it', got and all('dir/sub/x.txt' in files_of(it['ref']) for it in got if it['kind'] in ('session', 'group'))
      and not any(it['ref'] == 's1' for it in got), got)
got = listed({'change': 'deleted'})
check('a change filter lists what deleted a file', s1_entry and s1_entry[0] in got, got)
got = listed({'change': 'renamed'})
check('a renamed filter lists what renamed a file', renamed_group and any(it['ref'] == renamed_group[0] for it in got) and not any(it['ref'] == 's1' for it in got), got)
got = listed({'confidence': 'confirmed'})
check('a confidence filter lists only entries of that confidence', s1_entry and s1_entry[0] in got and all(it['confidence'] == 'confirmed' for it in got), got)
got = listed({'coverage': 'complete'})
check('a coverage filter lists only entries of that coverage', got and all(it['coverage'] == 'complete' for it in got), got)
got = listed({'result': 'passed'})
check('a result filter lists entries with a passing result', s1_entry and s1_entry[0] in got and all(it['kind'] in ('session', 'checkpoint', 'result') for it in got), got)
check('no entry has a failing result', listed({'result': 'failed'}) == [])
later = s1_entry[0]['time']['unix'] + 1 if s1_entry else 0
got = listed({'from': '@%d' % later})
check('from leaves out what is older', got and all(it['time']['unix'] >= later for it in got) and not any(it['ref'] == 's1' for it in got), got)
got = listed({'to': '@%d' % later})
check('to leaves out what is newer', s1_entry and s1_entry[0] in got and all(it['time']['unix'] <= later for it in got), got)
got = listed({'session': 's1', 'path': 'dir'})
check('every field of a filter has to match', got == [], got)
for wrong in [{'colour': 'red'}, {'change': 'moved'}, {'participant': 'x'}, {'from': 'whenever'}, []]:
    bad = c.call('status', {'workspace': 'main', 'filter': wrong})
    check('a filter that isn\'t one is a usage error: %r' % (wrong,), code(bad) == 'usage', bad)

# Exports.
exports = WORK + '/exports'
os.makedirs(exports)
out = c.ok('export', {'workspace': 'main', 'ref': e_rev, 'to': exports + '/e.txt'})
shaped('export has its shape', out, {'bytes': INT, 'lines': [TEXT]})
check('export writes what a revision left', read(exports + '/e.txt') == b'e by agent\n' and out['bytes'] == 11, out)
check('an exported file is the user\'s alone', os.stat(exports + '/e.txt').st_mode & 0o777 == 0o600, oct(os.stat(exports + '/e.txt').st_mode))
git = shutil.which('git')
check('git is installed, to check patches', git is not None)


def git_apply(files, patch, really=False):
    repo = tempfile.mkdtemp(dir=WORK)
    subprocess.run(['git', 'init', '-q', repo], check=True)
    for name, data in files.items():
        os.makedirs(os.path.dirname(os.path.join(repo, name)), exist_ok=True)
        write(os.path.join(repo, name), data)
    ran = subprocess.run(['git', '-C', repo, 'apply', '--check', patch], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if really and ran.returncode == 0:
        subprocess.run(['git', '-C', repo, 'apply', patch], check=True)
    return ran, repo


c.ok('export', {'workspace': 'main', 'ref': 's1', 'to': exports + '/s1.patch', 'format': 'patch'})
patch = read(exports + '/s1.patch')
check('a session\'s patch has its files', all(b'a/' + name in patch for name in (b'e.txt', b'm.txt', b'c.txt', b'd.txt')) and b'deleted file mode' in patch, patch)
ran, _ = git_apply({'e.txt': b'e before\n', 'm.txt': lines(8), 'c.txt': lines(8), 'd.txt': b'd before\n'}, exports + '/s1.patch')
check('git apply takes a session\'s patch', ran.returncode == 0, ran)
write(mnt + '/nonl.txt', b'a\nb')
write(mnt + '/nonl.txt', b'a\nc')
until(lambda: len(c.ok('history', {'workspace': 'main', 'path': 'nonl.txt'})['revisions']) >= 2)
nonl = c.ok('history', {'workspace': 'main', 'path': 'nonl.txt'})['revisions'][0]['ref']
c.ok('export', {'workspace': 'main', 'ref': nonl, 'to': exports + '/nonl.patch', 'format': 'patch'})
check('a patch marks a last line without a newline', b'\\ No newline at end of file' in read(exports + '/nonl.patch'), read(exports + '/nonl.patch'))
ran, repo = git_apply({'nonl.txt': b'a\nb'}, exports + '/nonl.patch', really=True)
check('git apply takes it and gives the revision\'s bytes', ran.returncode == 0 and read(repo + '/nonl.txt') == b'a\nc', ran)
write(mnt + '/zdel.txt', b'to delete\n')
write(mnt + '/zmod.txt', b'one\ntwo\n')
zcp = c.ok('checkpoints.create', {'workspace': 'main', 'name': 'for a patch'})['ref']
os.unlink(mnt + '/zdel.txt')
write(mnt + '/zmod.txt', b'one\nTWO\n')
write(mnt + '/znew.txt', b'made\n')
write(mnt + '/zbin.dat', b'\x00\x01binary')
out = c.ok('export', {'workspace': 'main', 'ref': zcp, 'to': exports + '/c.patch', 'format': 'patch'})
patch = read(exports + '/c.patch')
check('a binary change is named and not carried', any('zbin.dat' in line for line in out['lines']) and b'not carried: zbin.dat' in patch and b'\x00' not in patch, out)
check('a patch creates with /dev/null and deletes to /dev/null', b'--- /dev/null\n+++ b/znew.txt' in patch and b'--- a/zdel.txt\n+++ /dev/null' in patch, patch)
ran, repo = git_apply({'zdel.txt': b'to delete\n', 'zmod.txt': b'one\ntwo\n'}, exports + '/c.patch', really=True)
check('git apply takes a checkpoint\'s patch', ran.returncode == 0, ran)
check('applied, it gives the files as they are now', not os.path.exists(repo + '/zdel.txt') and read(repo + '/zmod.txt') == b'one\nTWO\n' and read(repo + '/znew.txt') == b'made\n')
bad = c.call('export', {'workspace': 'main', 'ref': e_rev, 'to': exports + '/e.txt'})
check('export refuses a file that is there', code(bad) == 'refused' and read(exports + '/e.txt') == b'e by agent\n', bad)
bad = c.call('export', {'workspace': 'main', 'ref': e_rev, 'to': 'relative.txt'})
check('export refuses a relative path', code(bad) == 'refused', bad)
state_dir = c.ok('workspaces.list')['workspaces'][0]['state']
for inside in [ws + '/out.txt', mnt + '/out.txt', state_dir + '/out.txt']:
    bad = c.call('export', {'workspace': 'main', 'ref': e_rev, 'to': inside})
    check('export refuses a path in a workspace: %s' % inside.replace(WORK, ''), code(bad) == 'refused' and not os.path.exists(inside), bad)
os.symlink(ws, WORK + '/link')
bad = c.call('export', {'workspace': 'main', 'ref': e_rev, 'to': WORK + '/link/out.txt'})
check('export refuses a workspace reached through a symlinked parent', code(bad) == 'refused' and not os.path.exists(ws + '/out.txt'), bad)
os.unlink(WORK + '/link')
bad = c.call('export', {'workspace': 'main', 'ref': 's1', 'to': exports + '/s1.txt'})
check('content is exported from a revision only', code(bad) == 'usage', bad)

# Part of a revision's change.
write(mnt + '/h.txt', lines(12))
write(mnt + '/h.txt', lines(12, {2: 'two', 11: 'eleven'}))
until(lambda: len(c.ok('history', {'workspace': 'main', 'path': 'h.txt'})['revisions']) >= 2)
h_first = c.ok('history', {'workspace': 'main', 'path': 'h.txt'})['revisions'][-1]['ref']
p = c.ok('preview', {'workspace': 'main', 'kind': 'restore', 'ref': h_first})
shaped('the restore of a revision lists its changes', p['files'][0] if p['files'] else None, PLANNED_PARTS)
parts = p['files'][0]['hunks'] if p['files'] else []
check('it has the two changes from the file now', len(parts) == 2 and [l['text'] for l in parts[0]['lines'] if l['kind'] == '-'] == ['two'], parts)
listing = amber('restore', h_first, '--hunks', '--workspace', 'main')
check('`amber restore vN --hunks` numbers the same changes', listing.returncode == 0 and b'change 0:' in listing.stdout and b'change 1:' in listing.stdout and b'-two' in listing.stdout, listing)
whole_token = p['token']
bad = c.call('preview', {'workspace': 'main', 'kind': 'restore', 'ref': h_first, 'hunks': [0], 'base_token': 'old'})
check('hunk indexes require their reviewed file', code(bad) == 'stale', bad)
p0 = c.ok('preview', {'workspace': 'main', 'kind': 'restore', 'ref': h_first, 'hunks': [0], 'base_token': whole_token})
check('a part of a revision has a token of its own, and needs review', p0['token'] != p['token'] and [f['decision'] for f in p0['files']] == ['review'], p0)
check('its preview text applies the same part', '--hunk 0' in p0['text'], p0['text'])
done = c.ok('apply', {'workspace': 'main', 'kind': 'restore', 'ref': h_first, 'hunks': [0], 'base_token': whole_token, 'token': p0['token'], 'select': ['h.txt']})
check('applying one change takes only that one', read(mnt + '/h.txt') == lines(12, {11: 'eleven'}), read(mnt + '/h.txt'))
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': done['restoration']})
c.ok('apply', {'workspace': 'main', 'kind': 'undo', 'ref': done['restoration'], 'token': p['token']})
check('undoing that restoration puts both changes back', read(mnt + '/h.txt') == lines(12, {2: 'two', 11: 'eleven'}), read(mnt + '/h.txt'))
both = c.ok('preview', {'workspace': 'main', 'kind': 'restore', 'ref': h_first, 'hunks': [1, 0], 'base_token': whole_token})
whole_plan = c.ok('preview', {'workspace': 'main', 'kind': 'restore', 'ref': h_first})
check('taking every change is the whole restore', both['token'] == whole_plan['token'], (both['title'], whole_plan['title']))
for wrong in [[5], [-1], 'all']:
    bad = c.call('preview', {'workspace': 'main', 'kind': 'restore', 'ref': h_first, 'hunks': wrong, 'base_token': whole_token})
    check('hunks that aren\'t the revision\'s are refused: %r' % (wrong,), code(bad) in ('usage', 'refused'), bad)
bad = c.call('preview', {'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'hunks': [0]})
check('only the restore of a revision takes hunks', code(bad) == 'usage', bad)
cli = amber('restore', h_first, '--hunk', '1', '--base', whole_token, '--workspace', 'main')
check('`amber restore vN --hunk N` previews that part', cli.returncode == 0 and b'--hunk 1 --apply' in cli.stdout, cli)

# The user's own text for a conflict and for a merge.
write(mnt + '/ed.txt', lines(8))
write(mnt + '/ed.txt', lines(8, {2: 'two'}))
write(mnt + '/ed.txt', lines(8, {2: 'TWO again'}))
write(mnt + '/em.txt', lines(8))
write(mnt + '/em.txt', lines(8, {1: 'ONE'}))
write(mnt + '/em.txt', lines(8, {1: 'ONE', 8: 'EIGHT'}))
until(lambda: len(c.ok('history', {'workspace': 'main', 'path': 'em.txt'})['revisions']) >= 3)
ed_rev = c.ok('history', {'workspace': 'main', 'path': 'ed.txt'})['revisions'][1]['ref']
em_rev = c.ok('history', {'workspace': 'main', 'path': 'em.txt'})['revisions'][1]['ref']
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': ed_rev})
check('undoing a change that a later one overlaps is a conflict that can be edited',
      [(f['decision'], f['choices']) for f in p['files']] == [('conflict', ['keep', 'earlier', 'edited'])], p['files'])
detail = c.ok('preview.file', {'token': p['token'], 'workspace': 'main', 'kind': 'undo', 'ref': ed_rev, 'path': 'ed.txt'})
check('the conflict\'s marked text is where an edit starts', '<<<<<<<' in (detail['marked'] or '') and 'TWO again' in detail['marked'], detail)
mine = lines(8, {2: 'my own two'}).decode()
done = c.call('apply', {'workspace': 'main', 'kind': 'undo', 'ref': ed_rev, 'token': p['token'], 'edited': {'ed.txt': mine}})
check('apply writes the edited text over a conflict', done.get('ok') and read(mnt + '/ed.txt') == mine.encode(), done)
done = done.get('result', {})
check('the edited restoration took a checkpoint first', done.get('checkpoint') in [it['ref'] for it in c.ok('checkpoints.list', {'workspace': 'main'})['checkpoints']], done)
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': done.get('restoration', 'r0')})
c.ok('apply', {'workspace': 'main', 'kind': 'undo', 'ref': done.get('restoration', 'r0'), 'token': p['token']})
check('undoing the edited restoration puts the file back', read(mnt + '/ed.txt') == lines(8, {2: 'TWO again'}), read(mnt + '/ed.txt'))
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': em_rev})
check('undoing a change apart from a later one is a merge that can be edited', [(f['decision'], f['choices']) for f in p['files']] == [('merged', ['keep', 'apply', 'earlier', 'edited'])], p['files'])
mine = 'my own merge\n'
write(mnt + '/em.txt', lines(8, {1: 'ONE', 8: 'EIGHT', 4: 'four since'}))
stale = c.call('apply', {'workspace': 'main', 'kind': 'undo', 'ref': em_rev, 'token': p['token'], 'edited': {'em.txt': mine}})
check('an edit of a file that changed since the preview is stale', code(stale) == 'stale', stale)
check('and the file that changed is left as it is', read(mnt + '/em.txt') == lines(8, {1: 'ONE', 8: 'EIGHT', 4: 'four since'}), read(mnt + '/em.txt'))
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': em_rev})
done = c.ok('apply', {'workspace': 'main', 'kind': 'undo', 'ref': em_rev, 'token': p['token'], 'edited': {'em.txt': mine}})
check('apply writes the edited text over a merge, byte for byte', read(mnt + '/em.txt') == mine.encode() and done['applied'] == 1, done)
bad = c.call('apply', {'workspace': 'main', 'kind': 'undo', 'ref': e_rev, 'token': c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': e_rev})['token'],
                       'edited': {'e.txt': 'x\n'}})
check('edited text is only for a merge or a conflict', code(bad) in ('usage', 'refused') and read(mnt + '/e.txt') != b'x\n', bad)
# A process in a registered session can't apply, edited text or not.
write(mnt + '/ag.txt', lines(8))
write(mnt + '/ag.txt', lines(8, {3: 'three'}))
write(mnt + '/ag.txt', lines(8, {3: 'THREE'}))
until(lambda: len(c.ok('history', {'workspace': 'main', 'path': 'ag.txt'})['revisions']) >= 3)
ag_rev = c.ok('history', {'workspace': 'main', 'path': 'ag.txt'})['revisions'][1]['ref']
with open(WORK + '/agent_apply.py', 'w') as f:
    f.write("""
import json, subprocess, sys
p = subprocess.Popen([sys.argv[1], 'client'], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
def call(n, method, params):
    p.stdin.write((json.dumps({'id': n, 'method': method, 'params': params}) + '\\n').encode()); p.stdin.flush()
    return json.loads(p.stdout.readline())
call(1, 'hello', {'client': 'agent'})
plan = call(2, 'preview', {'workspace': 'main', 'kind': 'undo', 'ref': sys.argv[2]})['result']
reply = call(3, 'apply', {'workspace': 'main', 'kind': 'undo', 'ref': sys.argv[2], 'token': plan['token'], 'edited': {'ag.txt': 'by the agent\\n'}})
open(sys.argv[3], 'w').write(json.dumps(reply))
""")
agent = '''
"%(amber)s" notify task-started --token %(token)s --name editing --workspace main --pid $$ > "%(work)s/started2"
python3 "%(work)s/agent_apply.py" "%(amber)s" %(rev)s "%(work)s/agent_reply"
''' % {'amber': AMBER, 'token': token, 'work': WORK, 'rev': ag_rev}
subprocess.run(['bash', '-c', agent], stdout=subprocess.PIPE, stderr=subprocess.PIPE)
second = re.search(r'\bs\d+\b', open(WORK + '/started2').read())
amber('notify', 'task-completed', '--token', token, '--session', second.group(0) if second else 's2', '--workspace', 'main')
reply = json.loads(open(WORK + '/agent_reply').read()) if os.path.exists(WORK + '/agent_reply') else {}
check('a process in a registered session can\'t apply edited text', code(reply) == 'refused' and 'registered session' in reply['error']['message'], reply)
check('and the file is left as it is', read(mnt + '/ag.txt') == lines(8, {3: 'THREE'}), read(mnt + '/ag.txt'))

# A registered writer changes lines 1 and 20. A second process changes line 10 in between.
path = mnt + '/interleaved.txt'
write(path, lines(20))
worker = """
import os, subprocess, sys
binary, token, path = sys.argv[1:]
answer = subprocess.check_output([binary, 'notify', 'task-started', '--workspace', 'main',
                                  '--token', token, '--name', 'interleaved', '--pid', str(os.getpid())])
def edit(before, after):
    with open(path, 'rb') as f:
        content = f.read()
    with open(path, 'wb') as f:
        f.write(content.replace(before, after))
edit(b'line 1\\n', b'first\\n')
print(answer.decode().split('session: ')[1].split()[0], flush=True)
input()
edit(b'line 20\\n', b'last\\n')
"""
writer = subprocess.Popen(['python3','-c',worker,AMBER,token,path], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
session = writer.stdout.readline().strip()
write(path, lines(20, {1:'first',10:'human'}))
writer.communicate(input='continue\n',timeout=10)
assert writer.returncode == 0
amber('notify','task-completed','--workspace','main','--token',token,'--session',session)
req = {'workspace':'main','kind':'undo','ref':session}
inter = c.ok('preview', req)
check('session undo merges around a different writer', [f['decision'] for f in inter['files']] == ['merged'], inter)
detail = c.ok('preview.file', dict(req, token=inter['token'], path='interleaved.txt'))
check('an interleaved undo preview preserves the human edit', detail['proposed']['text'] == lines(20,{10:'human'}).decode(), detail)
done = amber('undo',session,'--workspace','main','--all','--apply',inter['token'])
check('undo --all keeps the human line', done.returncode == 0 and read(path) == lines(20,{10:'human'}), done)

# Experiments.
emnt = WORK + '/exp-mnt'
made = c.call('experiments.new', {'workspace': 'main', 'name': 'exp1', 'mountpoint': emnt})
check('experiments.new makes an experiment', made.get('ok'), made)
shaped('experiments.new has its shape', made.get('result'), {'experiment': EXPERIMENT, 'lines': [TEXT]})
exp_dir = made.get('result', {}).get('experiment', {}).get('dir', '')
check('the experiment has the tracked files', os.path.exists(exp_dir + '/e.txt'), exp_dir)
open_workspace('exp1', emnt)
write(emnt + '/new.txt', b'from the experiment\n')
write(emnt + '/m.txt', read(emnt + '/m.txt') + b'exp line\n')
# The workspace changes m.txt too, far from the experiment's change.
write(mnt + '/m.txt', read(mnt + '/m.txt').replace(b'line 3\n', b'main 3\n'))
lst = until(lambda: [it for it in c.ok('experiments.list', {'workspace': 'main'})['experiments'] if it['changed'] == 2])
shaped('experiments.list has its shape', c.ok('experiments.list', {'workspace': 'main'}), {'experiments': [EXPERIMENT]})
check('experiments.list counts what changed', lst, c.ok('experiments.list', {'workspace': 'main'}))
es = c.ok('subject', {'workspace': 'exp1', 'ref': 'experiment'})
shaped('subject of an experiment has the SUBJECT shape', es, SUBJECT)
check('the experiment\'s subject lists its changes', sorted(it['path'] for it in es['files']) == ['m.txt', 'new.txt'] and es['confidence'] == 'confirmed', es)
check('surveying the experiment keeps no checkpoint', [it['kind'] for it in c.ok('checkpoints.list', {'workspace': 'exp1'})['checkpoints']] == ['baseline'],
      c.ok('checkpoints.list', {'workspace': 'exp1'}))
ed = c.ok('diff', {'workspace': 'exp1', 'ref': 'experiment', 'path': 'new.txt'})
check('the experiment\'s diff is from its baseline', ed['before']['state'] == 'absent' and ed['after']['text'] == 'from the experiment\n', ed)
c.ok('export', {'workspace': 'exp1', 'ref': 'experiment', 'to': exports + '/exp1.patch', 'format': 'patch'})
ran, repo = git_apply({'m.txt': read(exp_dir + '/m.txt').replace(b'exp line\n', b'')}, exports + '/exp1.patch', really=True)
check('an experiment\'s patch is what it changed from its start', ran.returncode == 0 and read(repo + '/new.txt') == b'from the experiment\n'
      and read(repo + '/m.txt') == read(emnt + '/m.txt'), ran)
check('exporting an experiment\'s patch keeps no checkpoint', [it['kind'] for it in c.ok('checkpoints.list', {'workspace': 'exp1'})['checkpoints']] == ['baseline'])
bad = c.call('subject', {'workspace': 'main', 'ref': 'experiment'})
check('a workspace that is not an experiment has no experiment subject', code(bad) == 'usage', bad)
cmp = c.ok('experiments.compare', {'workspace': 'main'})
shaped('experiments.compare has its shape', cmp, {'columns': [TEXT], 'rows': [{'label': TEXT, 'cells': [TEXT]}], 'files': [{'path': TEXT, 'cells': [TEXT]}]})
check('the comparison has a column for the experiment', cmp['columns'] == ['exp1'] and [it['path'] for it in cmp['files']] == ['m.txt', 'new.txt'], cmp)
p = c.ok('preview', {'workspace': 'main', 'kind': 'import', 'ref': 'exp1'})
iplanned = {it['path']: it for it in p['files']}
check('a file made only in the experiment is imported exactly', iplanned.get('new.txt', {}).get('decision') == 'exact', iplanned)
check('a file changed on both sides merges, or takes theirs', iplanned.get('m.txt', {}).get('decision') == 'merged' and 'theirs' in iplanned['m.txt']['choices'], iplanned)
di = c.ok('preview.file', {'token': p['token'], 'workspace': 'main', 'kind': 'import', 'ref': 'exp1', 'path': 'm.txt'})
check('an import\'s detail runs from the baseline to the experiment, beside the file now',
      di['after']['text'] == read(emnt + '/m.txt').decode() and di['current']['text'] == read(mnt + '/m.txt').decode()
      and di['before']['text'] == read(emnt + '/m.txt').decode().replace('exp line\n', '') and di['proposed'] is not None, di)
imported = c.ok('apply', {'workspace': 'main', 'kind': 'import', 'ref': 'exp1', 'token': p['token'], 'theirs': ['m.txt']})
check('import brings the experiment\'s files over', read(mnt + '/new.txt') == b'from the experiment\n' and read(mnt + '/m.txt') == read(emnt + '/m.txt'), imported)
check('APPLIED of an import has its shape', fits(imported, APPLIED) is None, imported)
check('the import keeps a checkpoint of the experiment', any('holds what was imported' in line for line in imported['lines']), imported)
bad = c.call('preview', {'workspace': 'exp1', 'kind': 'import', 'ref': 'exp1'})
check('an experiment is imported into its own workspace only', code(bad) == 'usage', bad)
bad = c.call('experiments.discard', {'workspace': 'main', 'name': 'exp1'})
check('a mounted experiment is not discarded', code(bad) == 'refused', bad)
un = c.ok('workspaces.unmount', {'name': 'exp1'})
check('the experiment is unmounted', not mounted(emnt) and un['open_files'] == [], un)
gone = c.ok('experiments.discard', {'workspace': 'main', 'name': 'exp1'})
check('an experiment is discarded', gone['lines'] and 'exp1' not in [it['name'] for it in c.ok('workspaces.list')['workspaces']], gone)

# An experiment from a checkpoint, over a Git worktree, for an application.
write(mnt + '/fromtest.txt', b'old\n')
start_cp = c.ok('checkpoints.create', {'workspace': 'main', 'name': 'experiment start'})['ref']
write(mnt + '/fromtest.txt', b'new\n')
made = c.call('experiments.new', {'workspace': 'main', 'name': 'exp2', 'from': start_cp, 'application': 'editor-x', 'mountpoint': WORK + '/exp2-mnt'})
check('experiments.new starts from a checkpoint', made.get('ok') and read(made['result']['experiment']['dir'] + '/fromtest.txt') == b'old\n', made)
x2 = made.get('result', {}).get('experiment', {})
check('the experiment names its application and when it started', x2.get('application') == 'editor-x' and x2.get('started') is not None, x2)
check('no new checkpoint of the workspace was taken', any(start_cp in line for line in made.get('result', {}).get('lines', [])), made)
bad = c.call('experiments.new', {'workspace': 'main', 'name': 'exp9', 'from': 'c999999'})
check('an experiment from a checkpoint that isn\'t there is refused', code(bad) == 'refused' and 'exp9' not in [it['name'] for it in c.ok('workspaces.list')['workspaces']], bad)
write(mnt + '/seed.txt', b'seed\n')
quiet = ['-c', 'user.name=test', '-c', 'user.email=', '-c', 'commit.gpgsign=false']
subprocess.run(['git', '-C', ws, 'init', '-q'], check=True)
subprocess.run(['git', '-C', ws] + quiet + ['add', 'seed.txt'], check=True)
subprocess.run(['git', '-C', ws] + quiet + ['commit', '-q', '-m', 'seed'], check=True)
tree = WORK + '/tree'
subprocess.run(['git', '-C', ws, 'worktree', 'add', '-q', tree], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
write(tree + '/only-here.txt', b'mine\n')
made = c.call('experiments.new', {'workspace': 'main', 'name': 'exp3', 'dir': tree, 'overlay': True, 'from': start_cp, 'mountpoint': WORK + '/exp3-mnt'})
check('overlay writes a checkpoint over a Git worktree of the workspace', made.get('ok') and read(tree + '/fromtest.txt') == b'old\n' and read(tree + '/e.txt') == read(ws + '/e.txt'), made)
check('overlay deletes nothing, and names what the checkpoint doesn\'t have',
      read(tree + '/only-here.txt') == b'mine\n' and os.path.exists(tree + '/.git') and any('only-here.txt' in line for line in made.get('result', {}).get('lines', [])), made)
plain_dir = WORK + '/plain'
os.makedirs(plain_dir)
write(plain_dir + '/keep.txt', b'keep\n')
bad = c.call('experiments.new', {'workspace': 'main', 'name': 'exp4', 'dir': plain_dir, 'overlay': True})
check('overlay is refused over a directory that isn\'t a worktree', code(bad) == 'refused' and os.listdir(plain_dir) == ['keep.txt']
      and 'exp4' not in [it['name'] for it in c.ok('workspaces.list')['workspaces']], bad)
bad = c.call('experiments.new', {'workspace': 'main', 'name': 'exp5', 'dir': ws, 'overlay': True})
check('overlay is refused over the workspace itself', code(bad) == 'refused', bad)
for name in ('exp2', 'exp3'):
    c.ok('experiments.discard', {'workspace': 'main', 'name': name})
check('the experiments are discarded', not [it for it in c.ok('workspaces.list')['workspaces'] if it['experiment_of']])

# The overview of a workspace whose history is known.
fresh, fresh_mnt = WORK + '/fresh', WORK + '/fresh-mnt'
os.makedirs(fresh)
write(fresh + '/old1.txt', b'old one\n')
write(fresh + '/old2.txt', b'old two\n')
write(fresh + '/.amberignore', b'*.log\n')
c.ok('workspaces.add', {'dir': fresh, 'name': 'fresh', 'mountpoint': fresh_mnt})
open_workspace('fresh', fresh_mnt)
until(lambda: c.ok('status', {'workspace': 'fresh'})['workspace']['protection'] == 'protected')
write(fresh_mnt + '/new.txt', b'new\n')
write(fresh_mnt + '/old1.txt', b'old one, changed\n')
os.unlink(fresh_mnt + '/old2.txt')
write(fresh_mnt + '/skip.log', b'not recorded\n')
want = {'modified': 1, 'created': 1, 'deleted': 1}
until(lambda: {k: c.ok('overview', {'workspace': 'fresh'})['recent'][k] for k in want} == want)
ov = c.ok('overview', {'workspace': 'fresh'})
shaped('overview has its shape', ov, OVERVIEW)
check('overview counts the last day\'s changed files', {k: ov['recent'][k] for k in want} == want, ov['recent'])
recorded = sum(r['bytes'] or 0 for name in ('old1.txt', 'old2.txt', 'new.txt', '.amberignore', 'skip.log')
               for r in c.ok('history', {'workspace': 'fresh', 'path': name})['revisions'])
check('logical storage is every recorded version\'s size', ov['storage']['logical'] == recorded and recorded > 0, (ov['storage'], recorded))
check('physical storage is what the object store holds', ov['storage']['physical'] > 0, ov['storage'])
check('exclusions are the built-in rules and .amberignore\'s', '.git/' in ov['exclusions'] and '*.log' in ov['exclusions'], ov['exclusions'])
check('the writer of the last day is an application, by its process name', any(it['label'].startswith('python') and it['connected'] is None for it in ov['applications']), ov['applications'])
main_ov = c.ok('overview', {'workspace': 'main'})
check('a connected integration is an application', any(it['label'] == 'agent' and it['connected'] in (True, False) for it in main_ov['applications']), main_ov['applications'])
c.ok('workspaces.unmount', {'name': 'fresh'})
c.ok('workspaces.remove', {'name': 'fresh'})

# A change in the backing directory, found by check.
write(ws + '/outside.txt', b'written behind the mount\n')
chk = c.ok('check', {'workspace': 'main'})
shaped('check has its shape', chk, {'lines': [TEXT], 'changed': INT})
check('check finds the change outside the mount', chk['changed'] >= 1, chk)
st = c.ok('status', {'workspace': 'main'})
check('a change outside the mount means not protected', st['workspace']['protection'] != 'protected' and st['workspace']['notes'], st['workspace'])
check('the change outside is an external entry', any(it['kind'] == 'external' and it['ref'] is None for it in st['entries']), st['entries'])

# Unmounting: busy while a file is open, then clean.
held = open(mnt + '/seed.txt', 'rb')
busy = c.call('workspaces.unmount', {'name': 'main'})
check('unmounting with an open file is busy', code(busy) == 'busy' and 'seed.txt' in busy.get('error', {}).get('open_files', []), busy)
check('a busy workspace stays mounted', mounted(mnt))
held.close()
un = until(lambda: c.call('workspaces.unmount', {'name': 'main'}).get('ok'))
check('unmounting a workspace with nothing open works', un and not mounted(mnt))
daemon.wait(20)
again = c.call('workspaces.unmount', {'name': 'main'})
check('unmounting what is not mounted is unmounted', code(again) == 'unmounted', again)
check('after unmount the backing directory holds the files',
      read(ws + '/e.txt') == b'e before\n' and read(ws + '/new.txt') == b'from the experiment\n' and read(ws.encode() + b'/' + odd) == b'odd one\n')
st = c.ok('status', {'workspace': 'main'})
check('an unmounted workspace is not protected', st['workspace']['protection'] == 'inactive' and not st['workspace']['mounted'], st['workspace'])
p = c.ok('preview', {'workspace': 'main', 'kind': 'undo', 'ref': 's1'})
check('a preview while unmounted says so', p['mounted'] is False, p)
before = {name: read(ws + '/' + name) for name in ('e.txt', 'm.txt', 'c.txt')}
un = c.call('apply', {'workspace': 'main', 'kind': 'undo', 'ref': 's1', 'token': p['token'], 'select': [it['path'] for it in p['files']]})
check('apply while unmounted is unmounted', code(un) == 'unmounted', un)
check('apply while unmounted changed nothing', all(read(ws + '/' + name) == data for name, data in before.items()))

# A daemon that was killed.
# The branch that HEAD named when a change was recorded.
gws, gmnt = WORK + '/branched', WORK + '/branched-mnt'
os.makedirs(gws)
subprocess.run(['git', 'init', '-q', '-b', 'main', gws], check=True)
write(gws + '/seed.txt', b'seed\n')
c.ok('workspaces.add', {'dir': gws, 'name': 'branched', 'mountpoint': gmnt})
open_workspace('branched', gmnt)
until(lambda: c.ok('status', {'workspace': 'branched'})['workspace']['protection'] == 'protected')
write(gmnt + '/on-main.txt', b'written on main\n')
until(lambda: c.ok('history', {'workspace': 'branched', 'path': 'on-main.txt'})['revisions'])
# Git moves HEAD in the backing directory, past the mount; the next recorded change sees it.
subprocess.run(['git', '-C', gws, 'symbolic-ref', 'HEAD', 'refs/heads/feature/x'], check=True)
write(gmnt + '/on-feature.txt', b'written on the feature branch\n')
until(lambda: c.ok('history', {'workspace': 'branched', 'path': 'on-feature.txt'})['revisions'])
rev = lambda name: c.ok('history', {'workspace': 'branched', 'path': name})['revisions'][0]
check('a revision carries the branch it was recorded on', (rev('on-main.txt')['branch'], rev('on-feature.txt')['branch']) == ('main', 'feature/x'),
      (rev('on-main.txt'), rev('on-feature.txt')))
check('a file recorded before any change has the branch of its first record or none', rev('seed.txt')['branch'] in ('main', None), rev('seed.txt'))
bov = c.ok('overview', {'workspace': 'branched'})
shaped('overview with branches has its shape', bov, OVERVIEW)
check('overview lists the branches that history has, most recent first', bov['branches'][:2] == ['feature/x', 'main'], bov['branches'])
every = c.ok('status', {'workspace': 'branched'})['entries']
shaped('entries with branches have their shape', every, [ENTRY])
check('an entry lists the branches of its changes', any('feature/x' in it['branches'] for it in every) and any('main' in it['branches'] for it in every), every)
for name in ('main', 'feature/x'):
    listed = c.ok('status', {'workspace': 'branched', 'filter': {'branch': name}})['entries']
    check('the branch filter keeps entries recorded on %s' % name, listed and all(name in it['branches'] for it in listed), listed)
    check('the branch filter changes no entry', all(it in every for it in listed), listed)
check('the branch filter lists nothing for a branch that history lacks', c.ok('status', {'workspace': 'branched', 'filter': {'branch': 'nowhere'}})['entries'] == [])
c.ok('workspaces.unmount', {'name': 'branched'})
c.ok('workspaces.remove', {'name': 'branched'})
check('Amber wrote nothing into .git', sorted(n for n in os.listdir(gws + '/.git') if 'amber' in n.lower()) == [])

ows, omnt = WORK + '/other', WORK + '/other-mnt'
os.makedirs(ows)
write(ows + '/x.txt', b'x\n')
c.ok('workspaces.add', {'dir': ows, 'name': 'other', 'mountpoint': omnt})
odaemon = open_workspace('other', omnt)
check('the other workspace is protected', until(lambda: c.ok('status', {'workspace': 'other'})['workspace']['protection'] == 'protected'))
write(omnt + '/y.txt', b'y\n')
until(lambda: c.ok('history', {'workspace': 'other', 'path': 'y.txt'})['revisions'])
plain = c.ok('status', {'workspace': 'other'})['entries']
check('a workspace with no Git repository records no branch',
      plain and c.ok('overview', {'workspace': 'other'})['branches'] == [] and all(it['branches'] == [] for it in plain)
      and c.ok('history', {'workspace': 'other', 'path': 'y.txt'})['revisions'][0]['branch'] is None, plain)
odaemon.send_signal(signal.SIGKILL)
odaemon.wait()
st = c.ok('status', {'workspace': 'other'})
check('a killed daemon is not protected', st['workspace']['protection'] != 'protected' and st['workspace']['notes'], st['workspace'])
subprocess.run(['fusermount3', '-u', '-z', omnt], stderr=subprocess.DEVNULL)
removed = c.ok('workspaces.remove', {'name': 'other'})
shaped('workspaces.remove has its shape', removed, {'lines': [TEXT]})
check('a removed workspace is not listed', [it['name'] for it in c.ok('workspaces.list')['workspaces']] == ['main'])
bad = c.call('workspaces.remove', {'name': 'other'})
check('removing an unknown workspace is a usage error', code(bad) == 'usage', bad)

check('every reply was one JSON object on one line', c.framed)
c.close()
check('the server ends at the end of its input', c.p.returncode == 0, c.p.returncode)
for p in daemons:
    if p.poll() is None:
        p.terminate()
sys.exit(min(failures, 100))
PY

code=0
python3 "$work/client.py" || code=$?
echo "$code failed"
[ "$code" -eq 0 ]
