#!/bin/bash
# Integrations: the `amber adapter` and `amber notify` commands and the `amber mcp` server, against a
# real kernel FUSE mount. It checks the MCP handshake and its errors, every tool, that a registered
# session holds the changes of its process tree and no others, that nothing an integration can send
# applies a restoration, and that everything which needs the daemon fails loudly without one.
#
# Needs Linux, /dev/fuse, python3 and either CAP_SYS_ADMIN or fusermount3:
#   bazel test //tests:mcp_test --test_tag_filters=  or  tests/mcp_test.sh PATH/TO/amber
set -euo pipefail

amber=$(realpath "$1")
work=$(mktemp -d)
backing=$work/backing
mnt=$work/mnt
state=$work/state
mkdir -p "$backing" "$mnt" "$work/home"
export HOME=$work/home XDG_STATE_HOME=$work/home/state
export AMBER=$amber WORK=$work BACKING=$backing MNT=$mnt STATE=$state
# The name that procfs gives this script's own process, which is what its writes are observed as.
SCRIPT_COMM=$(cat "/proc/$$/comm")
export SCRIPT_COMM
printf 'seed\n' > "$backing/seed.txt"
daemon=

failures=0
check() {
    local name=$1
    shift
    if "$@"; then
        echo "ok   $name"
    else
        echo "FAIL $name"
        failures=$((failures + 1))
    fi
}
has() { [[ $1 == *"$2"* ]]; }
lacks() { [[ $1 != *"$2"* ]]; }
matches() { [[ $1 =~ $2 ]]; }
# Runs a command and compares its exit status. What it printed is in $work/out and $work/err.
exits() {
    local want=$1 code=0
    shift
    "$@" > "$work/out" 2> "$work/err" || code=$?
    [ "$code" -eq "$want" ]
}
said() { grep -qF -- "$1" "$work/err" "$work/out"; }
wait_for() {
    for _ in $(seq 200); do
        [ -e "$1" ] && return 0
        sleep 0.05
    done
    return 1
}

# A daemon that just let go of the mount may still hold the state lock, so mounting tries again.
start() {
    for _ in $(seq 20); do
        "$amber" mount --backing "$backing" --mountpoint "$mnt" --state "$state" --foreground 2>> "$work/daemon.log" &
        daemon=$!
        echo "$daemon" >> "$work/daemon.pids"
        for _ in $(seq 50); do
            mountpoint -q "$mnt" && return 0
            kill -0 "$daemon" 2>/dev/null || break
            sleep 0.1
        done
        sleep 0.2
    done
    cat "$work/daemon.log" >&2
    return 1
}
# Something else that looks into the mount for a moment makes it busy, so unmounting tries again. A
# daemon that is gone has removed its control socket.
stop() {
    for _ in $(seq 25); do
        "$amber" unmount --mountpoint "$mnt" >/dev/null 2>&1 && break
        mountpoint -q "$mnt" || break
        sleep 0.2
    done
    if mountpoint -q "$mnt"; then
        fusermount3 -u -z "$mnt" 2>/dev/null || umount -l "$mnt" 2>/dev/null || true
    fi
    wait "$daemon" 2>/dev/null || true
    for _ in $(seq 100); do
        [ -e "$state/control" ] || break
        sleep 0.1
    done
}
cleanup() {
    touch "$work/stop-worker"
    fusermount3 -u -z "$mnt" 2>/dev/null || umount -l "$mnt" 2>/dev/null || true
    sleep 0.3
    # The daemons that this script and its driver started, if one outlived its mount.
    while read -r pid; do
        kill "$pid" 2>/dev/null || true
    done < <(cat "$work/daemon.pids" 2>/dev/null)
    [ -z "${idle:-}" ] || kill "$idle" 2>/dev/null || true
    rm -rf "$work"
}
trap cleanup EXIT

# What the index holds of what an integration can add or change, to see that a refusal changed nothing.
counts() {
    python3 - <<'PY'
import os, sqlite3
db = sqlite3.connect('file:%s/amber.db?mode=ro' % os.environ['STATE'], uri=True)
parts = []
for table in ('adapters', 'sessions', 'checkpoints', 'results', 'proposals', 'restores', 'revisions'):
    parts.append('%s=%d' % (table, db.execute('select count(*) from ' + table).fetchone()[0]))
parts.append(repr(db.execute('select * from sessions order by id').fetchall()))
parts.append(repr(db.execute('select id, connected from adapters order by id').fetchall()))
print(' '.join(parts))
PY
}
tokens() {
    python3 -c "
import os, sqlite3
db = sqlite3.connect('file:%s/amber.db?mode=ro' % os.environ['STATE'], uri=True)
for row in db.execute('select token from adapters'): print(bytes(row[0]).decode())"
}

# The driver of the MCP server. It prints `ok` and `FAIL` lines as this script does, and its exit
# status is how many checks failed.
cat > "$work/mcp.py" <<'PY'
import json, os, re, select, signal, socket, sqlite3, subprocess, sys, time

AMBER, WORK, BACKING, MNT, STATE = (os.environ[name] for name in ('AMBER', 'WORK', 'BACKING', 'MNT', 'STATE'))
COMM = os.environ['SCRIPT_COMM']
LOG = WORK + '/mcp-stderr.log'
failures = 0
# Everything that any server wrote to its standard output.
transcript = bytearray()


def check(name, ok, detail=''):
    global failures
    if ok:
        print('ok   ' + name)
    else:
        failures += 1
        print('FAIL ' + name + (': ' + repr(detail)[:400] if detail else ''))
    sys.stdout.flush()


def until(what, timeout=10):
    deadline = time.time() + timeout
    while True:
        value = what()
        if value or time.time() > deadline:
            return value
        time.sleep(0.1)


def code_of(reply):
    return (reply.get('error') or {}).get('code')


class Server:
    """One `amber mcp`, started with no shell in between, so its parent is this process."""

    def __init__(self, initialize=True, client='test-agent', version='2025-06-18'):
        self.log = open(LOG, 'ab')
        self.p = subprocess.Popen([AMBER, 'mcp', '--state', STATE], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.log, bufsize=0)
        self.fd = self.p.stdout.fileno()
        self.buffer = bytearray()
        self.n = 0
        self.framed = True
        if initialize:
            reply = self.request('initialize', {'protocolVersion': version, 'capabilities': {}, 'clientInfo': {'name': client, 'version': '0'}})
            assert reply['result']['protocolVersion'] == version, reply
            self.notify('notifications/initialized')

    def write(self, raw):
        self.p.stdin.write(raw + b'\n')

    def line(self, timeout=60):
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
                transcript.extend(chunk)
        at = self.buffer.index(b'\n')
        line = bytes(self.buffer[:at])
        del self.buffer[:at + 1]
        # One message is one line, with no raw control character in it.
        if any(byte < 0x20 or byte == 0x7f for byte in line):
            self.framed = False
        return line

    def reply(self):
        line = self.line()
        try:
            message = json.loads(line)
        except ValueError:
            self.framed = False
            raise
        if not isinstance(message, dict) or message.get('jsonrpc') != '2.0':
            self.framed = False
        return message

    def raw(self, data):
        self.write(data)
        return self.reply()

    def request(self, method, params=None):
        self.n += 1
        message = {'jsonrpc': '2.0', 'id': self.n, 'method': method}
        if params is not None:
            message['params'] = params
        reply = self.raw(json.dumps(message).encode())
        if reply.get('id') != self.n:
            self.framed = False
        return reply

    def notify(self, method, params=None):
        message = {'jsonrpc': '2.0', 'method': method}
        if params is not None:
            message['params'] = params
        self.write(json.dumps(message).encode())

    def call(self, name, arguments=None):
        """A tool's text and whether it is an error. A protocol error is neither, and raises."""
        reply = self.request('tools/call', {'name': name, 'arguments': {} if arguments is None else arguments})
        result = reply['result']
        content = result['content']
        if len(content) != 1 or content[0]['type'] != 'text' or not isinstance(result['isError'], bool):
            self.framed = False
        return content[0]['text'], result['isError']

    def alive(self):
        reply = self.request('ping')
        return reply.get('result') == {} and reply.get('id') == self.n

    def close(self):
        """Ends the input, and returns the exit status and whether nothing more was written."""
        self.p.stdin.close()
        rest = self.p.stdout.read()
        transcript.extend(rest)
        return self.p.wait(timeout=30), rest == b'' and len(self.buffer) == 0


def tokens():
    db = sqlite3.connect('file:%s/amber.db?mode=ro' % STATE, uri=True)
    try:
        return [bytes(row[0]) for row in db.execute('select token from adapters')]
    finally:
        db.close()


def rows(query):
    db = sqlite3.connect('file:%s/amber.db?mode=ro' % STATE, uri=True)
    try:
        return db.execute(query).fetchall()
    finally:
        db.close()


def adapters(name, connected=None):
    """How many integrations have this name. The index holds a name as bytes."""
    query = "select count(*) from adapters where cast(name as text) = '%s'" % name
    if connected is not None:
        query += ' and connected = %d' % connected
    return rows(query)[0][0]


def snapshot():
    out = [rows('select count(*) from ' + table) for table in ('adapters', 'sessions', 'checkpoints', 'results', 'proposals', 'restores', 'revisions')]
    return repr(out) + repr(rows('select * from sessions order by id')) + repr(rows('select id, connected from adapters order by id'))


def no_token_leaked(where):
    found = tokens()
    logged = open(LOG, 'rb').read() if os.path.exists(LOG) else b''
    check(where + ': no token is in any reply or log', len(found) > 0 and not any(token in transcript or token in logged for token in found))


def session_ref(text):
    found = re.search(r'^session: (s\d+)$', text, re.M)
    return found.group(1) if found else None


def unmount():
    """Unmounts, and says whether the mount and its daemon are gone: the daemon removes its socket."""
    for _ in range(25):
        subprocess.run([AMBER, 'unmount', '--mountpoint', MNT], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if not os.path.ismount(MNT):
            break
        # Something else that looks into the mount for a moment makes it busy.
        time.sleep(0.2)
    return until(lambda: not os.path.ismount(MNT) and not os.path.exists(STATE + '/control'))


def mount():
    # The daemon that let go of the mount may still hold the state lock for a moment.
    for _ in range(20):
        log = open(WORK + '/daemon.log', 'ab')
        daemon = subprocess.Popen(
            [AMBER, 'mount', '--backing', BACKING, '--mountpoint', MNT, '--state', STATE, '--foreground'],
            stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
        with open(WORK + '/daemon.pids', 'a') as pids:
            pids.write('%d\n' % daemon.pid)
        if until(lambda: os.path.ismount(MNT) or daemon.poll() is not None, 5) and os.path.ismount(MNT):
            return True
        time.sleep(0.2)
    return False


def protocol():
    s = Server(initialize=False)
    check('refuses tools/list before initialize', code_of(s.request('tools/list')) == -32002)
    check('refuses tools/call before initialize', code_of(s.request('tools/call', {'name': 'amber_status'})) == -32002)
    check('answers ping before initialize', s.alive())
    reply = s.request('initialize', {'protocolVersion': '2024-11-05', 'capabilities': {}, 'clientInfo': {'name': 'test-agent', 'version': '0'}})
    result = reply.get('result', {})
    check('initialize answers with the version that the client asked for', result.get('protocolVersion') == '2024-11-05', reply)
    check('initialize offers tools and nothing else', result.get('capabilities') == {'tools': {}}, reply)
    check('initialize names the server', result.get('serverInfo') == {'name': 'amber', 'version': '1'}, reply)
    s.notify('notifications/initialized')
    check('notifications/initialized gets no reply', s.alive())
    for asked, want in (('2025-03-26', '2025-03-26'), ('2025-06-18', '2025-06-18'), ('1999-01-01', '2025-06-18'), (None, '2025-06-18')):
        other = Server(initialize=False)
        params = {'capabilities': {}, 'clientInfo': {'name': 'versions'}}
        if asked:
            params['protocolVersion'] = asked
        reply = other.request('initialize', params)
        check('initialize answers %s to a client that asks for %s' % (want, asked), reply.get('result', {}).get('protocolVersion') == want, reply)
        check('and ends cleanly at the end of its input', other.close() == (0, True))
    other = Server(initialize=False)
    check('initialize with params that are no object is invalid params', code_of(other.request('initialize', [1])) == -32602)
    check('initialize with a version that is no string is invalid params', code_of(other.request('initialize', {'protocolVersion': 5})) == -32602)
    other.close()

    for name, raw in (('a line that is not JSON', b'this is not json'),
                      ('a cut message', b'{"jsonrpc":"2.0","id":1,"method":"ping"'),
                      ('two values on a line', b'{"jsonrpc":"2.0","id":1,"method":"ping"} {}'),
                      ('bytes that are not UTF-8', b'\xff\xfe{"jsonrpc":"2.0","id":1,"method":"ping"}'),
                      ('a raw control character in a string', b'{"jsonrpc":"2.0","id":1,"method":"pi\x01ng"}'),
                      ('a NUL', b'{"jsonrpc":"2.0","id":1,\x00"method":"ping"}')):
        reply = s.raw(raw)
        check('parse error for ' + name, code_of(reply) == -32700 and 'id' in reply and reply['id'] is None, reply)
    for raw in (b'[1,2]', b'[]', b'42', b'"text"', b'null', b'true',
                b'[{"jsonrpc":"2.0","id":1,"method":"ping"}]',
                b'{"jsonrpc":"1.0","id":7,"method":"ping"}',
                b'{"id":7,"method":"ping"}',
                b'{"jsonrpc":"2.0","id":7}',
                b'{"jsonrpc":"2.0","id":{"a":1},"method":"ping"}',
                b'{"jsonrpc":"2.0","id":[1],"method":"ping"}',
                b'{"jsonrpc":"2.0","id":null,"method":"ping"}',
                b'{"jsonrpc":"2.0","id":true,"method":"ping"}',
                b'{"jsonrpc":"2.0","id":7,"method":5}',
                b'{"jsonrpc":"2.0","id":7,"method":null}'):
        reply = s.raw(raw)
        check('invalid request for ' + raw.decode(), code_of(reply) == -32600 and reply.get('id') in (None, 7), reply)
    check('method not found for a method that the server lacks', code_of(s.request('resources/list')) == -32601)
    check('method not found for a made-up method', code_of(s.request('amber/restore_apply')) == -32601)
    check('invalid params for tools/call with no params', code_of(s.request('tools/call')) == -32602)
    check('invalid params for tools/call with a list', code_of(s.request('tools/call', ['amber_status'])) == -32602)
    check('invalid params for a tool name that is no string', code_of(s.request('tools/call', {'name': 5})) == -32602)
    check('invalid params for a tool that does not exist', code_of(s.request('tools/call', {'name': 'amber_restore_apply', 'arguments': {}})) == -32602)

    for raw in (b'', b'   ', b'\r', b'\t \r'):
        s.write(raw)
    s.notify('tools/list')
    s.notify('no/such/method')
    s.notify('tools/call', {'name': 'amber_status'})
    s.notify('ping')
    s.write(b'{"jsonrpc":"2.0","id":99,"result":{}}')
    s.write(b'{"jsonrpc":"2.0","id":99,"error":{"code":1,"message":"x"}}')
    check('blank lines, notifications and responses get no reply', s.alive())

    s.write(b'{"jsonrpc":"2.0","id":1,"method":"ping","params":{"x":"' + b'a' * (4 << 20) + b'"}}')
    reply = s.reply()
    check('parse error for a line longer than 4 MiB', code_of(reply) == -32700 and reply.get('id') is None, reply)
    check('and the next line is read as a new message', s.alive())
    check('parse error for 100000 nested lists', code_of(s.raw(b'[' * 100000 + b']' * 100000)) == -32700)
    check('parse error for three million open brackets', code_of(s.raw(b'[' * 3000000)) == -32700)
    deep = '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"amber_status","arguments":{"a":%s}}}'
    check('parse error for arguments nested 70 deep', code_of(s.raw((deep % ('[' * 70 + ']' * 70)).encode())) == -32700)
    reply = s.raw((deep % ('[' * 20 + ']' * 20)).encode())
    check('arguments nested 20 deep are read, and refused as arguments', reply.get('result', {}).get('isError') is True, reply)

    s.write(b'{"jsonrpc":"2.0","id":' + b'9' * 10000 + b',"method":"ping"}')
    line = s.line()
    check('a number of 10000 digits as an id comes back as it was', b'"id":' + b'9' * 10000 + b',' in line and b'"result":{}' in line, line[:80])
    long_id = 'x' * (1 << 20)
    reply = s.raw(json.dumps({'jsonrpc': '2.0', 'id': long_id, 'method': 'ping'}).encode())
    check('a string of 1 MiB as an id comes back as it was', reply.get('id') == long_id and reply.get('result') == {})
    check('a fraction as an id comes back as it was', s.raw(b'{"jsonrpc":"2.0","id":1.5,"method":"ping"}').get('id') == 1.5)
    check('a negative id comes back as it was', s.raw(b'{"jsonrpc":"2.0","id":-7,"method":"ping"}').get('id') == -7)
    reply = s.raw(b'{"jsonrpc":"2.0","id":"a\\u001b[31m\\nb","method":"ping"}')
    check('an id with control characters comes back escaped on one line', reply.get('id') == 'a\x1b[31m\nb')

    for name, arguments in (('amber_activity', []), ('amber_activity', 'x'), ('amber_activity', None), ('amber_activity', {'limit': '5'}),
                            ('amber_activity', {'limit': 1.5}), ('amber_activity', {'limit': 0}), ('amber_activity', {'limit': -3}),
                            ('amber_activity', {'limit': 501}), ('amber_activity', {'limit': 10 ** 30}), ('amber_activity', {'limit': True}),
                            ('amber_activity', {'since': 5}), ('amber_activity', {'since': 'the other day'}), ('amber_activity', {'nope': 1}),
                            ('amber_status', {'verbose': True}), ('amber_session', {}), ('amber_session', {'ref': 5}),
                            ('amber_session', {'ref': None}), ('amber_session', {'ref': ['s1']}), ('amber_session', {'ref': 'x9'}),
                            ('amber_session', {'ref': 's4', 'extra': True}), ('amber_session', {'ref': 's18446744073709551616'}),
                            ('amber_diff', {'ref': 's1'}), ('amber_diff', {'path': 'a'}), ('amber_file_history', {'path': ''}),
                            ('amber_file_history', {'path': 'a', 'limit': '1'}), ('amber_restore_preview', {'ref': 'nonsense'}),
                            ('amber_task_started', {}), ('amber_task_started', {'name': 5}), ('amber_task_started', {'name': ''}),
                            ('amber_task_finished', {'failed': 'yes'}), ('amber_report_result', {}), ('amber_report_result', {'kind': 'lint'}),
                            ('amber_report_result', {'kind': 'tests', 'passed': 'yes'}), ('amber_restore_propose', {}),
                            ('amber_restore_propose', {'ref': 's1', 'apply': True})):
        reply = s.raw(json.dumps({'jsonrpc': '2.0', 'id': 5, 'method': 'tools/call', 'params': {'name': name, 'arguments': arguments}}).encode())
        result = reply.get('result') or {}
        check('%s with %s is a tool error, not a protocol error' % (name, json.dumps(arguments)[:60]),
              result.get('isError') is True and result['content'][0]['type'] == 'text' and len(result['content'][0]['text']) > 0, reply)
    check('the server is still there after all of that', s.alive())

    s.p.stdin.write(b'{"jsonrpc":"2.0","id":"last","method":"ping"}')
    status, quiet = s.close()
    last = s.buffer + transcript[-200:]
    check('a last line with no newline is answered', b'"id":"last"' in transcript[-200:], bytes(last))
    check('the server ends cleanly at the end of its input', status == 0)
    check('every reply was one line of JSON-RPC with no raw control character', s.framed)


EXPECTED = ['amber_status', 'amber_activity', 'amber_session', 'amber_diff', 'amber_file_history', 'amber_restore_preview',
            'amber_task_started', 'amber_task_finished', 'amber_checkpoint_request', 'amber_report_result', 'amber_restore_propose']


def tools():
    s = Server()
    listed = s.request('tools/list')['result']['tools']
    names = [tool['name'] for tool in listed]
    check('tools/list has exactly the documented tools', sorted(names) == sorted(EXPECTED), names)
    banned = ('apply', 'undo', 'delete', 'remove', 'restore_apply', 'rename', 'edit', 'forget', 'setting', 'config', 'gc')
    check('no tool applies, undoes, deletes, removes, renames, edits or configures',
          len(names) > 0 and not [name for name in names if any(word in name for word in banned)], names)
    shaped = True
    for tool in listed:
        schema = tool.get('inputSchema', {})
        properties = schema.get('properties')
        required = schema.get('required')
        ok = (isinstance(tool.get('description'), str) and len(tool['description']) > 40 and schema.get('type') == 'object'
              and isinstance(properties, dict) and isinstance(required, list) and schema.get('additionalProperties') is False
              and all(name in properties for name in required)
              and all(isinstance(it, dict) and it.get('type') in ('string', 'integer', 'boolean') and isinstance(it.get('description'), str)
                      for it in properties.values()))
        if not ok:
            shaped = False
            check('the schema of %s' % tool.get('name'), False, tool)
    check('every tool has a description and an object schema that takes no other argument', shaped)
    about = {tool['name']: tool['description'] for tool in listed}
    started = about.get('amber_task_started', '')
    check('amber_task_started says which process tree it ties',
          'application that launched this MCP server' in started and 'descendants' in started)
    check('amber_task_started says what it does not tie', 'container' in started and 'SSH' in started and 'not tied' in started)
    check('amber_restore_propose says that it changes nothing', 'changes no file' in about.get('amber_restore_propose', '')
          and 'only the user' in about.get('amber_restore_propose', ''))
    check('the read tools say that they are read-only',
          all(about.get(name, '').startswith('Read-only') for name in EXPECTED[:6]))
    hints = {tool['name']: tool.get('annotations', {}) for tool in listed}
    check('the read tools are marked read-only, and no other tool is',
          all(hints[name].get('readOnlyHint') is (name in EXPECTED[:6]) for name in names))
    check('no tool is marked destructive', all(hints[name].get('destructiveHint', False) is False for name in names))
    s.close()
    check('tools/list is one line of JSON-RPC', s.framed)


def sessions_of(s, text):
    return {ref: s.call('amber_session', {'ref': ref})[0] for ref in sorted(set(re.findall(r'^(g\d+) ', text, re.M)))}


def read(mode):
    before = snapshot()
    s = Server()
    text, error = s.call('amber_status')
    check('amber_status works when ' + mode, not error and 'timeline, newest first' in text, text)
    if mode == 'mounted':
        check('amber_status says protected, and where', 'status: protected' in text and 'mounted at: ' + MNT in text, text)
    else:
        check('amber_status says not protected, and why', 'status: not protected' in text and 'not mounted' in text and 'mounted at: nowhere' in text, text)
    text, error = s.call('amber_activity', {'limit': 500})
    check('amber_activity lists groups by observed process name when ' + mode,
          not error and re.search(r'^g\d+  \d{4}-\d\d-\d\d \d\d:\d\d  %s  ' % re.escape(COMM), text, re.M) is not None and 'observed, not confirmed' in text, text)
    check('amber_activity shows what changed outside the mount', 'Changed outside the mount' in text, text)
    groups = sessions_of(s, text)
    one, error = s.call('amber_activity', {'limit': 1})
    check('amber_activity takes a limit', not error and one.startswith('1 entries') and 'older entries' in one, one)
    recent, error = s.call('amber_activity', {'since': '-1d'})
    check('amber_activity takes a time to start from', not error and 'entries, newest first' in recent, recent)
    later, error = s.call('amber_activity', {'since': '2099-01-01'})
    check('amber_activity says when nothing is that new', not error and 'nothing is recorded since then' in later, later)

    made = [ref for ref, facts in groups.items() if 'created  notes.txt' in facts]
    removed = [ref for ref, facts in groups.items() if 'deleted  doomed.txt' in facts]
    check('amber_session lists what a group created, modified and deleted when ' + mode,
          len(made) == 1 and len(removed) == 1 and 'modified  seed.txt' in groups[made[0]] and 'created  blob.bin' in groups[made[0]], groups)
    if made and removed:
        facts = groups[made[0]]
        check('amber_session gives a group its confidence, coverage and summary',
              'attribution: observed, not confirmed' in facts and re.search(r'^coverage: (complete|partial)$', facts, re.M) is not None
              and re.search(r'^summary: \d+ files changed', facts, re.M) is not None and 'who: %s (a label, not an identity)' % COMM in facts, facts)
        text, error = s.call('amber_diff', {'ref': made[0], 'path': 'seed.txt'})
        check('amber_diff shows a modified file', not error and '--- a/seed.txt' in text and '+++ b/seed.txt' in text and '\n+more\n' in text and '\n seed\n' in text, text)
        text, error = s.call('amber_diff', {'ref': made[0], 'path': 'notes.txt'})
        check('amber_diff shows a created file', not error and '--- /dev/null' in text and '\n+three\n' in text, text)
        text, error = s.call('amber_diff', {'ref': removed[0], 'path': 'doomed.txt'})
        check('amber_diff shows a deleted file', not error and '+++ /dev/null' in text and '\n-gone\n' in text, text)
        text, error = s.call('amber_diff', {'ref': made[0], 'path': 'blob.bin'})
        check('amber_diff says that a binary file has no diff', not error and 'no diff: a side is binary' in text and '@@' not in text, text)
        text, error = s.call('amber_diff', {'ref': made[0], 'path': 'never-there.txt'})
        check('amber_diff refuses a path that the group did not change', error and 'changed no file' in text, text)
        strange = [ref for ref, facts in groups.items() if 'bad\\u{1b}[31m\\u{a}name.txt' in facts]
        check('a file name with an escape sequence and a newline is listed escaped', len(strange) == 1, groups)
        if strange:
            text, error = s.call('amber_diff', {'ref': strange[0], 'path': 'bad\x1b[31m\nname.txt'})
            check('amber_diff finds that file by its name, and escapes its lines',
                  not error and '\x1b' not in text and '+x\\u{1b}[31mred' in text and 'bad\\u{1b}[31m\\u{a}name.txt' in text, text)
            text, error = s.call('amber_diff', {'ref': strange[0], 'path': 'caf\\xe9.txt'})
            check('amber_diff finds a name that is not UTF-8 as it is shown', not error and '+latin' in text, text)
    text, error = s.call('amber_session', {'ref': 's999999'})
    check('amber_session refuses a session that does not exist', error and 'no session s999999' in text, text)
    text, error = s.call('amber_session', {'ref': 'g999999'})
    check('amber_session refuses a group that does not exist', error and 'no group g999999' in text, text)
    text, error = s.call('amber_session', {'ref': 'c1'})
    check('amber_session refuses what is neither', error, text)

    text, error = s.call('amber_file_history', {'path': 'seed.txt'})
    check('amber_file_history lists revisions with the process that was observed when ' + mode,
          not error and re.search(r'^v\d+  \S+ \S+  saved  process %s \(observed\)$' % re.escape(COMM), text, re.M) is not None, text)
    check('amber_file_history says which revision was found outside the mount', re.search(r'^v\d+  \S+ \S+  saved  outside the mount$', text, re.M) is not None, text)
    newest, error = s.call('amber_file_history', {'path': 'seed.txt', 'limit': 1})
    check('amber_file_history takes a limit', not error and newest.startswith('1 of ') and len(newest.strip().split('\n')) == 2, newest)
    text, error = s.call('amber_file_history', {'path': 'doomed.txt'})
    check('amber_file_history shows a deletion', not error and re.search(r'  deleted  process rm \(observed\)$', text, re.M) is not None, text)
    text, error = s.call('amber_file_history', {'path': 'never-there.txt'})
    check('amber_file_history says when history holds nothing', not error and 'history holds no revision' in text, text)

    for ref in ('s1', made[0] if made else 'g1', 'c1'):
        text, error = s.call('amber_restore_preview', {'ref': ref})
        check('amber_restore_preview answers with text for ' + ref[0], isinstance(text, str) and len(text) > 0 and isinstance(error, bool), text)
        # The preview is the one that `amber undo` or `amber restore` prints: it names the source,
        # and says that nothing has changed. It never carries a way to apply it from here.
        check('amber_restore_preview returns a real preview, or says why not, for ' + ref[0],
              error or text.startswith(('Undo ', 'Restore ')), text)
        if ref[0] == 'g':
            check('amber_restore_preview of a group is the preview that amber undo prints', not error and text.startswith('Undo ' + ref) and 'Nothing has changed' in text, text)
    check('the server is still there after the read tools when ' + mode, s.alive())
    s.close()
    check('the read tools changed nothing when ' + mode, snapshot() == before)
    check('the read tools kept to one line a message when ' + mode, s.framed)
    if mode == 'mounted':
        check('the read tools registered no integration', adapters('test-agent') == 0 and adapters('versions') == 0)


def session():
    before = rows('select count(*) from adapters')[0][0]
    s = Server(client='test-agent')
    text, error = s.call('amber_task_finished')
    check('amber_task_finished with no session open is an error', error and 'no session is open' in text, text)
    text, error = s.call('amber_task_started', {'name': 'driver task', 'task': 'write three files'})
    ref = session_ref(text)
    check('amber_task_started returns the session', not error and ref is not None, text)
    check('amber_task_started says which process it tied', 'process %d (python' % os.getpid() in text and 'not tied' in text, text)
    check('the server registered itself once, under the client name', rows('select count(*) from adapters')[0][0] == before + 1
          and adapters('test-agent') == 1 and adapters('test-agent', 1) == 1)
    with open(MNT + '/agent.txt', 'w') as out:
        out.write('written by the driver\n')
    subprocess.run(['sh', '-c', 'printf "written by a child\\n" > "$1/agent-child.txt"; printf "more\\n" >> "$1/notes.txt"', '_', MNT], check=True)
    # A process that is no descendant of this one writes now: the script that runs this driver.
    open(WORK + '/go-unrelated', 'w').close()
    check('an unrelated process wrote in between', until(lambda: os.path.exists(WORK + '/done-unrelated')))
    with open(MNT + '/agent-late.txt', 'w') as out:
        out.write('after the unrelated write\n')
    text, error = s.call('amber_report_result', {'kind': 'tests', 'passed': True, 'name': 'unit', 'summary': '12 passed'})
    check('amber_report_result ties a result to the open session', not error and 'tied to session ' + ref in text, text)
    text, error = s.call('amber_report_result', {'kind': 'benchmark', 'name': 'parse', 'value': '3.2 ms'})
    check('amber_report_result takes a benchmark', not error and 'recorded' in text, text)
    text, error = s.call('amber_checkpoint_request', {'name': 'after the task'})
    check('amber_checkpoint_request records a checkpoint', not error and re.search(r'^checkpoint: c\d+$', text, re.M) is not None
          and re.search(r'^complete: (yes|no)$', text, re.M) is not None, text)
    kept = open(BACKING + '/agent.txt').read()
    text, error = s.call('amber_restore_propose', {'ref': ref, 'note': 'the tests regressed'})
    check('amber_restore_propose records a proposal', not error and re.search(r'^proposal: \d+$', text, re.M) is not None, text)
    check('and says that nothing changed and that only the user applies it',
          'nothing was changed' in text and 'only the user can apply it' in text and "Amber's own interface" in text and 'amber undo ' + ref in text, text)
    check('and changed no file', open(BACKING + '/agent.txt').read() == kept and os.path.exists(BACKING + '/agent-child.txt')
          and rows('select count(*) from restores')[0][0] == 0)
    text, error = s.call('amber_restore_propose', {'ref': 's999999'})
    check('amber_restore_propose refuses what the index does not hold', error and 'no session' in text, text)
    text, error = s.call('amber_restore_propose', {'ref': 'v1'})
    check('amber_restore_propose refuses a revision', error, text)
    text, error = s.call('amber_task_finished')
    check('amber_task_finished ends the session as completed', not error and ref + ' ended as completed' in text, text)

    facts = until(lambda: (lambda text: text if 'agent-late.txt' in text and 'agent-child.txt' in text else None)(s.call('amber_session', {'ref': ref})[0]))
    facts = facts or s.call('amber_session', {'ref': ref})[0]
    check('amber_session shows the files that the registered process and its child wrote',
          'created  agent.txt' in facts and 'created  agent-child.txt' in facts and 'created  agent-late.txt' in facts and 'modified  notes.txt' in facts, facts)
    check('and not the file that an unrelated process wrote in between', 'unrelated.txt' not in facts, facts)
    check('its attribution is confirmed and its coverage complete', '\nattribution: confirmed\n' in facts and '\ncoverage: complete\n' in facts, facts)
    check('it is a registered session that ended as completed', 'an integration registered' in facts and 'state: ended, reported as completed' in facts
          and 'task: write three files' in facts and 'who: test-agent (a label, not an identity)' in facts, facts)
    check('it shows the results reported for it', 'reported result: tests passed | unit | 12 passed' in facts and 'reported result: benchmark | parse | 3.2 ms' in facts, facts)
    text, error = s.call('amber_file_history', {'path': 'unrelated.txt'})
    check('the unrelated write is recorded with its observed process and no session', not error and '(observed)' in text and 'session s' not in text, text)
    text, error = s.call('amber_file_history', {'path': 'agent-child.txt'})
    check('a tied revision names its session and the observed process', not error and 'session %s, process sh (observed)' % ref in text, text)
    text, error = s.call('amber_diff', {'ref': ref, 'path': 'notes.txt'})
    check('amber_diff shows a file across the session', not error and '\n+more\n' in text and 'attribution confirmed' in text, text)
    text, error = s.call('amber_activity')
    check('amber_activity shows the session as confirmed', re.search(r'^%s  \S+ \S+  test-agent  driver task$' % ref, text, re.M) is not None
          and 'attribution confirmed · coverage complete' in text, text)

    text, error = s.call('amber_task_started', {'name': 'first of two'})
    first = session_ref(text)
    text, error = s.call('amber_task_started', {'name': 'second of two'})
    second = session_ref(text)
    check('starting another session ends the one before as completed', not error and first and second and first != second
          and 'ended the previous session %s as completed' % first in text, text)
    check('the one before is closed as completed', 'reported as completed' in s.call('amber_session', {'ref': first})[0])
    text, error = s.call('amber_task_finished', {'failed': True})
    check('amber_task_finished can end a session as failed', not error and second + ' ended as failed' in text, text)
    check('and the session says so', 'state: ended, reported as failed' in s.call('amber_session', {'ref': second})[0])
    text, error = s.call('amber_report_result', {'kind': 'tests', 'passed': False})
    check('a result with no session open is tied to none', not error and 'tied to no session' in text, text)
    check('the server registered itself only once', rows('select count(*) from adapters')[0][0] == before + 1)
    status, quiet = s.close()
    check('the server ends cleanly', status == 0 and quiet)
    check('and its integration is disconnected then', until(lambda: adapters('test-agent', 1) == 0) and adapters('test-agent', 0) == 1)
    check('the session tools kept to one line a message', s.framed)
    no_token_leaked('the session tools')


def eof():
    s = Server(client='leaver')
    text, error = s.call('amber_task_started', {'name': 'left open'})
    ref = session_ref(text)
    with open(MNT + '/left-open.txt', 'w') as out:
        out.write('x\n')
    check('a server whose client goes away ends cleanly', s.close()[0] == 0)
    t = Server()
    facts = until(lambda: (lambda text: text if 'abandoned' in text else None)(t.call('amber_session', {'ref': ref})[0])) or t.call('amber_session', {'ref': ref})[0]
    check('its open session is closed without an outcome', 'state: ended without an outcome (abandoned)' in facts and 'reported as' not in facts, facts)
    check('and the read tools report its coverage as partial, and why', '\ncoverage: partial\n' in facts and 'went away before saying that it ended' in facts, facts)
    check('and it still holds what was tied to it', 'left-open.txt' in facts, facts)
    t.close()


def kill():
    s = Server(client='killed')
    text, error = s.call('amber_task_started', {'name': 'killed mid-session'})
    ref = session_ref(text)
    with open(MNT + '/before-kill.txt', 'w') as out:
        out.write('x\n')
    os.kill(s.p.pid, signal.SIGKILL)
    s.p.wait()
    t = Server()
    facts = t.call('amber_session', {'ref': ref})[0]
    check('a killed server told the daemon nothing, so its session is still open', ref is not None and 'state: in progress' in facts, facts)
    t.close()
    with open(WORK + '/killed-ref', 'w') as out:
        out.write(ref or '')


def after_kill():
    ref = open(WORK + '/killed-ref').read()
    t = Server()
    facts = t.call('amber_session', {'ref': ref})[0]
    check('after a remount the killed server\'s session is closed as abandoned', 'state: ended without an outcome (abandoned)' in facts, facts)
    check('and the read tools report its coverage as partial', '\ncoverage: partial\n' in facts and 'went away' in facts, facts)
    check('and its integration is no longer connected', adapters('killed', 0) == 1 and adapters('killed', 1) == 0)
    t.close()


def remount():
    s = Server(client='remounter')
    text, error = s.call('amber_task_started', {'name': 'before the remount'})
    old = session_ref(text)
    check('the workspace is mounted anew under a running server', old is not None and unmount() and mount())
    text, error = s.call('amber_task_finished')
    check('the session from before the remount is not ended with an outcome', error and old + ' is no longer open' in text, text)
    text, error = s.call('amber_report_result', {'kind': 'tests', 'passed': True})
    check('the server registered again, and a result is tied to no session', not error and 'tied to no session' in text and old in text, text)
    check('it registered again exactly once', adapters('remounter') == 2 and adapters('remounter', 1) == 1)
    text, error = s.call('amber_task_started', {'name': 'after the remount'})
    new = session_ref(text)
    check('a new session starts after the remount', not error and new and new != old, text)
    with open(MNT + '/after-remount.txt', 'w') as out:
        out.write('x\n')
    text, error = s.call('amber_task_finished')
    check('and ends as completed', not error, text)
    facts = until(lambda: (lambda text: text if 'after-remount.txt' in text else None)(s.call('amber_session', {'ref': new})[0])) or ''
    check('and is confirmed', 'attribution: confirmed' in facts and 'after-remount.txt' in facts, facts)
    facts = s.call('amber_session', {'ref': old})[0]
    check('the session from before is abandoned, with partial coverage', 'abandoned' in facts and '\ncoverage: partial\n' in facts, facts)
    s.close()
    no_token_leaked('a remount')


def stale():
    # Someone ends the server's registration behind its back, as a remount would.
    s = Server(client='stale')
    text, error = s.call('amber_task_started', {'name': 'before the disconnect'})
    old = session_ref(text)
    token = rows("select token from adapters where cast(name as text) = 'stale' and connected = 1")[0][0]
    left = subprocess.run([AMBER, 'adapter', 'disconnect', '--token', bytes(token).decode(), '--state', STATE], capture_output=True)
    check('the server\'s integration is disconnected behind its back', left.returncode == 0 and adapters('stale', 1) == 0, left)
    text, error = s.call('amber_checkpoint_request', {'name': 'after the disconnect'})
    check('the server registers again when the daemon no longer serves its token', not error and 'checkpoint: c' in text, text)
    check('exactly once', adapters('stale') == 2 and adapters('stale', 1) == 1)
    text, error = s.call('amber_task_finished')
    check('and gives the session that it lost no outcome', error and old + ' is no longer open' in text, text)
    facts = s.call('amber_session', {'ref': old})[0]
    check('which is abandoned, with partial coverage', 'abandoned' in facts and '\ncoverage: partial\n' in facts, facts)
    check('and says which process it was tied to', 'tied: the changes of process %d and of what it started' % os.getpid() in facts, facts)
    s.close()
    no_token_leaked('a lost registration')


def hostile():
    evil = 'evil\x1b[31m\nname\x07\u202e'
    s = Server(client='cli\x1b]0;owned\x07\nent')
    count = rows('select count(*) from sessions')[0][0]
    for name, arguments in (('amber_task_started', {'name': 'n' * (1 << 20)}),
                            ('amber_task_started', {'name': 'n' * 201}),
                            ('amber_task_started', {'name': 'ok', 'task': 't' * 4097}),
                            ('amber_checkpoint_request', {'name': 'c' * (1 << 20)}),
                            ('amber_report_result', {'kind': 'tests', 'summary': 's' * (1 << 20)}),
                            ('amber_report_result', {'kind': 'tests', 'value': 'v' * 201}),
                            ('amber_restore_propose', {'ref': 's1', 'note': 'n' * (1 << 20)}),
                            ('amber_restore_propose', {'ref': 's1\x1b[2J\n'}),
                            ('amber_session', {'ref': 'r' * (1 << 20)}),
                            ('amber_diff', {'ref': 's1', 'path': 'p' * (1 << 20)}),
                            ('amber_file_history', {'path': 'p' * 4097})):
        text, error = s.call(name, arguments)
        check('%s refuses an argument of %d bytes' % (name, max(len(str(v)) for v in arguments.values())), error and len(text) < 2000 and '\x1b' not in text, text[:200])
    check('and none of them began a session', rows('select count(*) from sessions')[0][0] == count)
    text, error = s.call('amber_task_started', {'name': evil, 'task': 'line one\nline two\x1b[0m'})
    ref = session_ref(text)
    check('a name with an escape sequence and a newline is taken', not error and ref is not None, text)
    text, error = s.call('amber_report_result', {'kind': 'tests', 'passed': True, 'name': evil, 'summary': 'a\nb\x1b[1m'})
    check('a result with them is taken', not error, text)
    text, error = s.call('amber_checkpoint_request', {'name': evil})
    check('a checkpoint with them is taken', not error, text)
    text, error = s.call('amber_restore_propose', {'ref': ref, 'note': evil})
    check('a proposal with them is taken', not error, text)
    s.call('amber_task_finished')
    shown = 'evil\\u{1b}[31m\\u{a}name\\u{7}\\u{202e}'
    facts = s.call('amber_session', {'ref': ref})[0]
    check('amber_session shows them escaped', ref + ': ' + shown + '\n' in facts and 'task: line one\\u{a}line two\\u{1b}[0m' in facts
          and 'reported result: tests passed | ' + shown + ' | a\\u{a}b\\u{1b}[1m' in facts, facts)
    check('and the client\'s name, which labels the integration', 'who: cli\\u{1b}]0;owned\\u{7}\\u{a}ent (a label' in facts, facts)
    texts = [facts, s.call('amber_status')[0], s.call('amber_activity', {'limit': 500})[0]]
    for name, arguments in (('amber_diff', {'ref': ref, 'path': evil}), ('amber_file_history', {'path': evil}),
                            ('amber_session', {'ref': 'g\x1b[31m'}), ('amber_restore_preview', {'ref': '\x1b[31m\n'}),
                            ('amber_activity', {'since': '\x1b[31m\n'}), ('amber_restore_propose', {'ref': '\x1b\n'}),
                            ('amber_no_such_tool\x1b\n', {})):
        reply = s.request('tools/call', {'name': name, 'arguments': arguments})
        texts.append(json.dumps(reply, ensure_ascii=False))
    check('the status and the timeline show them escaped', shown in texts[1] and shown in texts[2], texts[1])
    check('no reply holds a raw control character but the newlines between its own lines',
          not any(any((ord(c) < 0x20 and c != '\n') or 0x7f <= ord(c) <= 0x9f or c in '\u202e\u2028\u2029' for c in text) for text in texts))
    check('a newline in an argument never starts a line of a reply',
          not any(re.search(r'^(name|line two|b|ent)', text, re.M) for text in texts[:3]), texts[0])
    s.close()

    long = Server(client='c' * (1 << 20))
    text, error = long.call('amber_task_started', {'name': 'long client name'})
    check('a client name of 1 MiB is cut to what the daemon takes', not error and rows("select length(name) from adapters order by id desc limit 1")[0][0] == 100, text)
    long.call('amber_task_finished')
    long.close()
    nameless = Server(client='')
    text, error = nameless.call('amber_checkpoint_request')
    check('a client with no name registers as mcp-client', not error and rows("select name from adapters order by id desc limit 1")[0][0] == b'mcp-client', text)
    nameless.close()
    check('hostile arguments never broke the framing', s.framed and long.framed and nameless.framed)
    listing = subprocess.run([AMBER, 'adapter', 'list', '--state', STATE], capture_output=True).stdout
    check('amber adapter list shows a hostile name escaped', b'\x1b' not in listing and b'cli\\u{1b}]0;owned\\u{7}\\u{a}ent' in listing, listing[-600:])
    no_token_leaked('hostile arguments')


CONTROLLED = (('amber_task_started', {'name': 'not mounted'}), ('amber_task_finished', {}), ('amber_task_finished', {'failed': True}),
              ('amber_checkpoint_request', {'name': 'not mounted'}), ('amber_report_result', {'kind': 'tests', 'passed': True}),
              ('amber_report_result', {'kind': 'benchmark', 'name': 'x', 'value': '1'}), ('amber_restore_propose', {'ref': 's1', 'note': 'x'}))


def unmounted():
    s = Server(client='late')
    text, error = s.call('amber_task_started', {'name': 'open at the unmount'})
    ref = session_ref(text)
    check('the workspace is unmounted under a registered server', ref is not None and unmount())
    before = snapshot()
    for name, arguments in CONTROLLED:
        text, error = s.call(name, arguments)
        check('%s fails loudly when the workspace is not mounted' % name, error and "isn't mounted" in text, text)
    fresh = Server(client='fresh')
    for name, arguments in CONTROLLED:
        text, error = fresh.call(name, arguments)
        check('%s of a server that never registered fails as loudly' % name, error and "isn't mounted" in text, text)
    check('and none of them changed anything', snapshot() == before)
    text, error = s.call('amber_status')
    check('the read tools still work', not error and 'status: not protected' in text, text)
    facts, error = s.call('amber_session', {'ref': ref})
    check('and show the session that was open', not error and 'open at the unmount' in facts, facts)
    check('both servers end cleanly with nothing mounted', s.close()[0] == 0 and fresh.close()[0] == 0)
    check('and changed nothing as they left', snapshot() == before)
    no_token_leaked('an unmounted workspace')


def daemon_refuses_apply():
    # Straight to the daemon, past the command's own check.
    path = STATE + '/control'
    if len(path) > 100:
        print('skip the daemon\'s own refusal of restore.apply: the socket path is too long')
        return
    before = snapshot()
    replies = []
    for capabilities in (b'restore.apply', b'task.started,restore.apply', b'no.such.thing'):
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as link:
            link.connect(path)
            link.sendall(b'amber2 0 adapter-register evil ' + capabilities + b'\n')
            data = b''
            while True:
                chunk = link.recv(4096)
                if not chunk:
                    break
                data += chunk
            replies.append(data)
    check('the daemon itself refuses an integration that declares restore.apply',
          b"restore.apply isn't a capability" in replies[0] and b"restore.apply isn't a capability" in replies[1] and b'token' not in replies[0] + replies[1], replies)
    check('and one that declares a capability that does not exist', b'unknown capability' in replies[2], replies)
    check('and registers nothing', snapshot() == before)


def tool(name, arguments):
    s = Server()
    text, error = s.call(name, json.loads(arguments))
    s.close()
    sys.stdout.write(text)
    sys.exit(1 if error else 0)


def main():
    name = sys.argv[1]
    if name == 'tool':
        tool(sys.argv[2], sys.argv[3])
    try:
        {'protocol': protocol, 'tools': tools, 'read': read, 'session': session, 'eof': eof, 'kill': kill, 'after_kill': after_kill,
         'remount': remount, 'stale': stale, 'hostile': hostile, 'unmounted': unmounted, 'daemon_refuses_apply': daemon_refuses_apply}[name](*sys.argv[2:])
    except Exception as error:
        import traceback
        traceback.print_exc()
        check('%s ran to its end' % name, False, error)
    sys.exit(min(failures, 100))


main()
PY
py() { python3 "$work/mcp.py" "$@" || failures=$((failures + $?)); }
tool() { python3 "$work/mcp.py" tool "$@" || true; }
# A session's facts, once they hold a file.
facts_with() {
    local text=
    for _ in $(seq 50); do
        text=$(tool amber_session "{\"ref\": \"$1\"}")
        has "$text" "$2" && break
        sleep 0.1
    done
    printf '%s' "$text"
}

start
check "it mounts" mountpoint -q "$mnt"
mountpoint -q "$mnt" || exit 1

# Some history: a file made and changed, one modified, one deleted, a binary one and two strange names.
printf 'one\ntwo\nthree\n' > "$mnt/notes.txt"
printf 'seed\nmore\n' > "$mnt/seed.txt"
printf 'gone\n' > "$mnt/doomed.txt"
printf 'bin\0ary\n' > "$mnt/blob.bin"
printf 'bin\0ary again\n' > "$mnt/blob.bin"
printf 'x\033[31mred\n' > "$mnt/$(printf 'bad\033[31m\nname.txt')"
printf 'latin\n' > "$mnt/$(printf 'caf\351.txt')"
rm "$mnt/doomed.txt"
stop
printf 'changed outside the mount\n' >> "$backing/seed.txt"
start
# That mount found the change. The one after it finds nothing new.
stop
start

py protocol
py tools
py read mounted
check "the read tools and the handshake left no session and no integration behind" \
    has "$(counts)" "adapters=0 sessions=0 checkpoints=0 results=0 proposals=0 restores=0"

# A process that is no descendant of the driver writes while the driver's session is open.
(
    wait_for "$work/go-unrelated"
    printf 'unrelated\n' > "$mnt/unrelated.txt"
    touch "$work/done-unrelated"
) &
py session

# The same with the commands, for an application that has only hooks.
out=$("$amber" adapter register hook --state "$state")
token=$(sed -n 's/^token: //p' <<< "$out")
check "adapter register prints the integration's number" matches "$out" '^adapter: [0-9]+'
check "adapter register prints a token" matches "$token" '^[0-9a-f]{32}$'
check "adapter list shows it as connected" matches "$("$amber" adapter list --state "$state")" 'hook +task\.started,[a-z.,]+ +yes +process [0-9]+ at registration'

# The worker stands for the agent. Its hook registers it, as an integration confirms only its own
# process tree. It writes, and a child of it writes, once the session is open.
bash -c '"$3" notify task-started --token "$4" --name "hook task" --task "from a hook" --pid $$ --state "$5" > "$1/hook-out"
         touch "$1/worker-ready"
         while [ ! -e "$1/go-worker" ]; do sleep 0.05; done
         printf "worker\n" > "$2/worker.txt"
         sh -c "printf \"child\\n\" > \"\$1/worker-child.txt\"" _ "$2"
         touch "$1/done-worker"
         while [ ! -e "$1/stop-worker" ]; do sleep 0.05; done' _ "$work" "$mnt" "$amber" "$token" "$state" &
worker=$!
wait_for "$work/worker-ready"
out=$(cat "$work/hook-out")
check "a session of the integration's own process tree is confirmed outright" lacks "$out" "unconfirmed"
session=$(sed -n 's/^session: //p' <<< "$out")
check "notify task-started prints the session" matches "$session" '^s[0-9]+$'
check "notify task-started says which process it tied" has "$out" "tied: changes by process $worker (bash) and by what it starts"
printf 'by the test script\n' > "$mnt/hook-unrelated.txt"
touch "$work/go-worker"
check "the worker wrote" wait_for "$work/done-worker"
check "notify test-result records a result" exits 0 "$amber" notify test-result --token "$token" --pass --name unit --summary "12 passed" --session "$session" --state "$state"
check "notify benchmark-result records a result, with the session as a number" exits 0 \
    "$amber" notify benchmark-result --token "$token" --name parse --value "3.2 ms" --session "${session#s}" --state "$state"
out=$("$amber" notify checkpoint --token "$token" "after the hook" --state "$state")
check "notify checkpoint records a checkpoint" matches "$out" '^checkpoint: c[0-9]+'
check "and says whether it is complete" matches "$out" 'complete: (yes|no)'
out=$({ "$amber" notify checkpoint --token "$token" --state "$state" | head -1; } 2>&1)
check "a script that reads one line and leaves gets it, and no complaint" matches "$out" '^checkpoint: c[0-9]+$'
out=$("$amber" notify propose-restore --token "$token" "$session" --note "the tests regressed" --state "$state")
check "notify propose-restore records a proposal" matches "$out" '^proposal: [0-9]+'
check "and says that nothing was changed" has "$out" "nothing was changed"
check "and that the user applies it after reviewing" has "$out" "only the user can apply it, at Amber's own interface: after reviewing it, with \`amber undo $session\`"
check "and changed no file" test "$(cat "$backing/worker.txt")" = worker

other=$("$amber" adapter register other --state "$state" | sed -n 's/^token: //p')
check "another integration can't end the session" exits 1 "$amber" notify task-completed --token "$other" --session "$session" --state "$state"
check "and is told why" said "belongs to another integration"
check "notify task-completed ends the session" exits 0 "$amber" notify task-completed --token "$token" --session "$session" --state "$state"
check "a session ends once" exits 1 "$amber" notify task-failed --token "$token" --session "$session" --state "$state"
touch "$work/stop-worker"
wait "$worker" 2>/dev/null || true

facts=$(facts_with "$session" "worker-child.txt")
check "the session holds what the registered process wrote" has "$facts" "created  worker.txt"
check "and what its child wrote" has "$facts" "created  worker-child.txt"
check "and not what an unrelated process wrote in between" lacks "$facts" "hook-unrelated.txt"
check "its attribution is confirmed" has "$facts" "attribution: confirmed"
check "it ended as completed" has "$facts" "state: ended, reported as completed"
check "it shows the results reported for it" has "$facts" "reported result: tests passed | unit | 12 passed"
check "the proposal is recorded for the user, open" test "$(python3 -c "
import os, sqlite3
db = sqlite3.connect('file:%s/amber.db?mode=ro' % os.environ['STATE'], uri=True)
print(db.execute('select count(*) from proposals where state = 0 and adapter is not null').fetchone()[0])")" -ge 2
check "no restoration was ever begun" has "$(counts)" "restores=0"

# With no --pid, the process that ran the command is the one tied: here, a shell.
out=$(bash -c '"$1" notify task-started --token "$2" --name "default pid" --state "$3"; printf "d\n" > "$4/default-pid.txt"; sleep 0.3' _ "$amber" "$token" "$state" "$mnt")
session2=$(sed -n 's/^session: //p' <<< "$out")
check "notify task-started ties the process that ran it by default" has "$out" "(bash)"
check "notify task-failed ends a session as failed" exits 0 "$amber" notify task-failed --token "$token" --session "$session2" --state "$state"
facts=$(facts_with "$session2" "default-pid.txt")
check "the shell's own write is in the session" has "$facts" "created  default-pid.txt"
check "and the session ended as failed" has "$facts" "state: ended, reported as failed"

sleep 300 &
idle=$!
before=$(counts)
never=0123456789abcdef0123456789abcdef
check "a token that was never issued can't start a session" exits 1 "$amber" notify task-started --token "$never" --name x --pid "$idle" --state "$state"
check "and is told so" said "no integration is registered with that token"
check "a token that was never issued can't end one" exits 1 "$amber" notify task-completed --token "$never" --session "$session" --state "$state"
check "nor report a result" exits 1 "$amber" notify test-result --token "$never" --pass --state "$state"
check "nor ask for a checkpoint" exits 1 "$amber" notify checkpoint --token "$never" --state "$state"
check "nor propose a restoration" exits 1 "$amber" notify propose-restore --token "$never" "$session" --state "$state"
check "nor disconnect anything" exits 1 "$amber" adapter disconnect --token "$never" --state "$state"
check "an empty token is refused here, since the daemon would take it for none" exits 1 "$amber" notify checkpoint --token "" --state "$state"
check "and is told so" said "--token is empty"
check "a missing token is a usage error" exits 2 "$amber" notify checkpoint --state "$state"
check "none of that changed anything" test "$(counts)" = "$before"

narrow=$("$amber" adapter register narrow --capabilities task.started --state "$state" | sed -n 's/^token: //p')
before=$(counts)
check "a capability that wasn't declared is refused: a checkpoint" exits 1 "$amber" notify checkpoint --token "$narrow" --state "$state"
check "and is told which" said "didn't declare checkpoint.request"
check "a capability that wasn't declared is refused: a result" exits 1 "$amber" notify test-result --token "$narrow" --pass --state "$state"
check "and is told which" said "didn't declare test.result"
check "a capability that wasn't declared is refused: a proposal" exits 1 "$amber" notify propose-restore --token "$narrow" "$session" --state "$state"
check "and is told which" said "didn't declare restore.propose"
check "none of that changed anything" test "$(counts)" = "$before"
out=$("$amber" notify task-started --token "$narrow" --name "narrow task" --pid "$idle" --state "$state")
left=$(sed -n 's/^session: //p' <<< "$out")
check "the capability that was declared is served" matches "$left" '^s[0-9]+$'
check "it can't end its session without task.completed" exits 1 "$amber" notify task-completed --token "$narrow" --session "$left" --state "$state"
check "an integration may always leave" exits 0 "$amber" adapter disconnect --token "$narrow" --state "$state"
facts=$(facts_with "$left" "abandoned")
check "a session whose integration left is closed without an outcome" has "$facts" "state: ended without an outcome (abandoned)"
check "and its coverage is partial" has "$facts" "coverage: partial"
check "a disconnected integration's token is refused" exits 1 "$amber" notify task-started --token "$narrow" --name again --pid "$idle" --state "$state"
check "and is told so" said "is disconnected"

before=$(counts)
check "restore.apply in --capabilities is refused" exits 1 "$amber" adapter register evil --capabilities restore.apply --state "$state"
check "and is told why" said "restore.apply isn't a capability that an integration can have"
check "restore.apply among others is refused" exits 1 "$amber" adapter register evil --capabilities task.started,restore.apply --state "$state"
check "an unknown capability is refused" exits 1 "$amber" adapter register evil --capabilities task.started,history.delete --state "$state"
check "none of them registered" test "$(counts)" = "$before"
py daemon_refuses_apply

check "a PID that is no process's is refused" exits 1 "$amber" notify task-started --token "$token" --name x --pid 1 --state "$state"
check "a process that isn't running is refused" exits 1 "$amber" notify task-started --token "$token" --name x --pid 4194000 --state "$state"
check "and is told so" said "isn't running"
check "an unknown event is a usage error" exits 2 "$amber" notify task-paused --token "$token" --state "$state"
check "a test result needs --pass or --fail" exits 2 "$amber" notify test-result --token "$token" --state "$state"
check "and not both" exits 2 "$amber" notify test-result --token "$token" --pass --fail --state "$state"
check "a flag that the event doesn't take is a usage error" exits 2 "$amber" notify checkpoint --token "$token" --pid "$idle" --state "$state"
check "there is no notify event that applies a restoration" exits 2 "$amber" notify apply-restore --token "$token" "$session" --state "$state"
check "--help explains what task-started ties" has "$("$amber" notify --help)" "by the processes that it starts"

evil=$(printf 'evil\033[31m\nname')
out=$("$amber" notify task-started --token "$token" --name "$evil" --pid "$idle" --state "$state")
session3=$(sed -n 's/^session: //p' <<< "$out")
check "a session name with an escape sequence and a newline is taken" matches "$session3" '^s[0-9]+$'
check "and ends" exits 0 "$amber" notify task-completed --token "$token" --session "$session3" --state "$state"
facts=$(tool amber_session "{\"ref\": \"$session3\"}")
check "and is shown escaped" has "$facts" "$session3: evil\\u{1b}[31m\\u{a}name"
check "with no escape character" lacks "$facts" $'\033'
long=$(head -c 100000 /dev/zero | tr '\0' a)
before=$(counts)
check "a session name of 100000 bytes is refused" exits 1 "$amber" notify task-started --token "$token" --name "$long" --pid "$idle" --state "$state"
check "and is told the limit" said "at most 200 bytes"
check "an integration name of 100000 bytes is refused" exits 1 "$amber" adapter register "$long" --state "$state"
check "a note of 100000 bytes is refused" exits 1 "$amber" notify propose-restore --token "$token" "$session" --note "$long" --state "$state"
check "none of them changed anything" test "$(counts)" = "$before"

listing=$("$amber" adapter list --state "$state")
leaked=0
for each in $(tokens); do
    has "$listing" "$each" && leaked=1
done
check "adapter list never prints a token" test "$leaked" -eq 0
check "adapter list shows who left" matches "$listing" 'narrow +task\.started +no '

py eof

py kill
stop
start
py after_kill

py remount
py stale
py hostile

# Without a daemon. The index still holds these integrations as connected, so only asking for the
# daemon first keeps the requests from being served from the index alone.
late=$("$amber" adapter register late-hook --state "$state" | sed -n 's/^token: //p')
out=$("$amber" notify task-started --token "$late" --name "open at the unmount" --pid "$idle" --state "$state")
open=$(sed -n 's/^session: //p' <<< "$out")
py unmounted
check "it is unmounted, and its daemon is gone" bash -c "! mountpoint -q '$mnt' && [ ! -e '$state/control' ]"
before=$(counts)
not_mounted() {
    local name=$1
    shift
    check "$name fails loudly when the workspace is not mounted" exits 6 "$amber" "$@" --state "$state"
    check "and says that it isn't mounted" said "the workspace isn't mounted"
}
not_mounted "adapter register" adapter register nobody
not_mounted "adapter disconnect" adapter disconnect --token "$late"
not_mounted "notify task-started" notify task-started --token "$late" --name x --pid "$idle"
not_mounted "notify task-completed" notify task-completed --token "$late" --session "$open"
not_mounted "notify task-failed" notify task-failed --token "$late" --session "$open"
not_mounted "notify test-result" notify test-result --token "$late" --pass --session "$open"
not_mounted "notify benchmark-result" notify benchmark-result --token "$late" --name x --value 1
not_mounted "notify checkpoint" notify checkpoint --token "$late" "not mounted"
not_mounted "notify propose-restore" notify propose-restore --token "$late" "$open"
check "none of them changed anything" test "$(counts)" = "$before"
check "adapter list still reads the index" matches "$("$amber" adapter list --state "$state")" 'late-hook +[a-z.,]+ +no '
py read unmounted
check "the backing directory holds the files, with nothing mounted" test "$(cat "$backing/worker.txt")" = worker

echo "$failures failed"
[ "$failures" -eq 0 ]
