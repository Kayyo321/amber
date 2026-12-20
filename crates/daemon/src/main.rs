//! The `amber` command: mount, unmount, status and gc. See section 9 of docs/amber.md.
//!
//! This is a first draft of all of v1: the passthrough mount with the reserved, read-only `.amber`
//! namespace (M1), history capture into the CAS and SQLite index (M2), the four history views with
//! process attribution and `.amberignore` (M3), and retention and garbage collection (M4). A mounted
//! daemon also answers `gc`, `status` and `unmount` on a control socket in its state directory. It
//! hasn't been compiled or proved yet.

mod backend;
mod capture;
mod collection;
mod control;
mod fs;
mod history;
mod mounting;
mod sqlite;
mod store;
mod sys;
mod zstd;

use amber_blake3 as blake3;
use backend::{LinuxFuse, Received, VfsBackend};
use amber_core::control::{Request, BUSY, DEGRADED};
use amber_core::filesystems::{self, Belonging, Identity, Refusal};
use amber_core::{ignore, mountinfo, paths};
use amber_wire::BUFFER_LEN;

const USAGE: &str = "usage:
  amber mount   --backing DIR --mountpoint DIR [--state DIR] [--foreground]
  amber unmount --mountpoint DIR [--state DIR]
  amber status  [--state DIR]
  amber gc      [--state DIR] [--max-bytes N] [--grace SECS]";

struct Options {
    backing: Option<Vec<u8>>,
    mountpoint: Option<Vec<u8>>,
    state: Option<Vec<u8>>,
    max_bytes: Option<u64>,
    grace: u64,
}

/// How old a leftover temp file has to be before `gc` removes it, by default.
const DEFAULT_GRACE: u64 = 3600;

fn number(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() {
        return None;
    }
    let mut value: u64 = 0;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((byte - b'0') as u64)?;
    }
    Some(value)
}

fn show(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

fn describe(errno: i32) -> &'static str {
    match errno {
        sys::EPERM => "operation not permitted",
        sys::EACCES => "permission denied",
        sys::ENOENT => "no such file or directory",
        sys::EAGAIN => "resource temporarily unavailable",
        sys::EEXIST => "file exists",
        sys::ENODEV => "no such device",
        sys::ENOTDIR => "not a directory",
        sys::EINVAL => "invalid argument",
        sys::ELOOP => "a symlink is in the way",
        sys::EBUSY => "device or resource busy",
        13 => "permission denied",
        _ => "system error",
    }
}

fn fail(message: &str) -> u8 {
    eprintln!("amber: {}", message);
    1
}

fn main() -> u8 {
    // Paths are bytes, and need not be UTF-8.
    let mut rest = std::env::args();
    let mut args: Vec<Vec<u8>> = Vec::new();
    while let Some(bytes) = rest.next_bytes() {
        args.push(bytes.to_vec());
    }
    if args.len() < 2 {
        eprintln!("{}", USAGE);
        return 2;
    }
    let command = args[1].clone();
    let mut options = Options { backing: None, mountpoint: None, state: None, max_bytes: None, grace: DEFAULT_GRACE };
    let mut foreground = false;
    let mut i = 2;
    while i < args.len() {
        let flag = args[i].as_slice();
        if flag == b"--foreground" {
            foreground = true;
            i += 1;
            continue;
        }
        if i + 1 >= args.len() {
            eprintln!("amber: {} needs a value\n{}", show(flag), USAGE);
            return 2;
        }
        let value = args[i + 1].clone();
        match flag {
            b"--backing" => options.backing = Some(value),
            b"--mountpoint" => options.mountpoint = Some(value),
            b"--state" => options.state = Some(value),
            b"--max-bytes" | b"--grace" => match number(&value) {
                Some(it) if flag == b"--max-bytes" => options.max_bytes = Some(it),
                Some(it) => options.grace = it,
                None => {
                    eprintln!("amber: {} needs a whole number", show(flag));
                    return 2;
                }
            },
            _ => {
                eprintln!("amber: unknown option {}\n{}", show(flag), USAGE);
                return 2;
            }
        }
        i += 2;
    }
    match command.as_slice() {
        b"mount" => mount(options, foreground),
        b"unmount" => unmount(options),
        b"status" => status(options),
        b"gc" => collect(options),
        _ => {
            eprintln!("{}", USAGE);
            2
        }
    }
}

/// Refuses a network or FUSE filesystem under `fd`, which `what` names.
fn check_filesystem(fd: u32, what: &str) -> Result<(), String> {
    let info = sys::fstatfs(fd).map_err(|errno| format!("can't read {}'s filesystem: {}", what, describe(errno)))?;
    match filesystems::refusal(info.kind) {
        None => Ok(()),
        Some(Refusal::Network) => Err(format!(
            "{} is on a network filesystem (type {:#x}), and Amber needs a local one for its rename, locking and sync guarantees",
            what, info.kind
        )),
        Some(Refusal::Fuse) => Err(format!("{} is on a FUSE filesystem, which may be another Amber mount; use a local one", what)),
    }
}

/// The state directory has to be the mounting user's, and no one else's to read. A directory with
/// looser permissions is made private; one that another user owns is refused.
fn check_state_privacy(state_dir: u32, state: &[u8]) -> Result<(), String> {
    let stat = sys::stat_at(state_dir, b"").map_err(|errno| format!("can't read the state directory: {}", describe(errno)))?;
    if stat.uid != sys::uid() {
        return Err(format!("the state directory {} belongs to another user", show(state)));
    }
    if stat.mode & 0o077 != 0 {
        sys::chmod_at(sys::AT_FDCWD, state, 0o700)
            .map_err(|errno| format!("can't make the state directory private: {}", describe(errno)))?;
        eprintln!("amber: made the state directory {} private to you", show(state));
    }
    Ok(())
}

/// A descriptor of `path` and its canonical absolute path, as the kernel resolves it.
fn canonical(path: &[u8]) -> Result<(u32, Vec<u8>), i32> {
    let fd = sys::open_absolute(path, sys::O_PATH | sys::O_DIRECTORY, 0)?;
    let mut link = b"/proc/self/fd/".to_vec();
    link.extend_from_slice(fd.to_string().as_bytes());
    let mut buffer = [0u8; 4096];
    match sys::read_link(&link, &mut buffer) {
        Ok(count) => Ok((fd, buffer[..count].to_vec())),
        Err(errno) => {
            sys::close(fd);
            Err(errno)
        }
    }
}

/// `$XDG_STATE_HOME/amber/ID`, or `$HOME/.local/state/amber/ID`, where ID names the backing tree.
fn default_state(backing: &[u8]) -> Option<Vec<u8>> {
    let mut base = match std::env::var_bytes(b"XDG_STATE_HOME") {
        Some(dir) if dir.first() == Some(&b'/') => dir.to_vec(),
        _ => {
            let mut home = std::env::var_bytes(b"HOME")?.to_vec();
            home.extend_from_slice(b"/.local/state");
            home
        }
    };
    let digest = blake3::to_hex(&blake3::hash(backing));
    base.extend_from_slice(b"/amber/");
    base.extend_from_slice(&digest[..32]);
    Some(base)
}

/// Makes `path` and any missing parents, private to the user.
fn make_dirs(path: &[u8]) -> Result<(), i32> {
    let mut at = 1;
    while at <= path.len() {
        if at == path.len() || path[at] == b'/' {
            match sys::mkdir_at(sys::AT_FDCWD, &path[..at], 0o700) {
                Ok(()) | Err(sys::EEXIST) => {}
                Err(errno) => return Err(errno),
            }
        }
        at += 1;
    }
    Ok(())
}

fn mount(options: Options, foreground: bool) -> u8 {
    let (backing, mountpoint) = match (options.backing, options.mountpoint) {
        (Some(backing), Some(mountpoint)) => (backing, mountpoint),
        _ => return fail("mount needs --backing and --mountpoint"),
    };
    if !foreground {
        eprintln!("amber: this version always runs in the foreground; run it under a service manager to detach it");
    }
    let (backing_path_fd, backing) = match canonical(&backing) {
        Ok(it) => it,
        Err(errno) => return fail(&format!("can't open the backing directory {}: {}", show(&backing), describe(errno))),
    };
    sys::close(backing_path_fd);
    let (mountpoint_fd, mountpoint) = match canonical(&mountpoint) {
        Ok(it) => it,
        Err(errno) => return fail(&format!("can't open the mountpoint {}: {}", show(&mountpoint), describe(errno))),
    };
    sys::close(mountpoint_fd);

    let state = match options.state {
        Some(state) => state,
        None => match default_state(&backing) {
            Some(state) => state,
            None => return fail("set --state, or HOME or XDG_STATE_HOME for the default"),
        },
    };
    if state.first() != Some(&b'/') {
        return fail("--state has to be an absolute path");
    }
    if let Err(errno) = make_dirs(&state) {
        return fail(&format!("can't make the state directory {}: {}", show(&state), describe(errno)));
    }
    let (state_fd, state) = match canonical(&state) {
        Ok(it) => it,
        Err(errno) => return fail(&format!("can't open the state directory {}: {}", show(&state), describe(errno))),
    };
    sys::close(state_fd);

    match paths::check_layout(&backing, &state, &mountpoint) {
        Ok(()) => {}
        Err(paths::LayoutError::NotAbsolute) => return fail("a path didn't resolve to an absolute path"),
        Err(paths::LayoutError::BackingAndState) => return fail("the state directory and the backing directory overlap"),
        Err(paths::LayoutError::BackingAndMountpoint) => return fail("the mountpoint and the backing directory overlap"),
        Err(paths::LayoutError::StateAndMountpoint) => return fail("the state directory and the mountpoint overlap"),
    }

    // The lock keeps two Amber daemons off one state directory. It is held until the process ends.
    let state_dir = match sys::open_absolute(&state, sys::O_PATH | sys::O_DIRECTORY, 0) {
        Ok(fd) => fd,
        Err(errno) => return fail(&format!("can't open the state directory: {}", describe(errno))),
    };
    let lock = match sys::open_beneath(state_dir, b"lock", sys::O_RDWR | sys::O_CREAT, 0o600) {
        Ok(fd) => fd,
        Err(errno) => return fail(&format!("can't open the state lock: {}", describe(errno))),
    };
    match sys::lock_exclusive(lock) {
        Ok(()) => {}
        Err(sys::EAGAIN) => return fail("another Amber daemon is using this state directory"),
        Err(errno) => return fail(&format!("can't lock the state directory: {}", describe(errno))),
    }
    if let Err(message) = check_state_privacy(state_dir, &state) {
        return fail(&message);
    }

    let root_fd = match sys::open_absolute(&backing, sys::O_RDONLY | sys::O_DIRECTORY, 0) {
        Ok(fd) => fd,
        Err(errno) => return fail(&format!("can't open the backing directory: {}", describe(errno))),
    };
    let root = match sys::stat_at(root_fd, b"") {
        Ok(stat) => stat,
        Err(errno) => return fail(&format!("can't read the backing directory: {}", describe(errno))),
    };
    let backing_fs = match sys::fstatfs(root_fd) {
        Ok(it) => it,
        Err(errno) => return fail(&format!("can't read the backing directory's filesystem: {}", describe(errno))),
    };
    if let Err(message) = check_filesystem(root_fd, "the backing directory").and(check_filesystem(state_dir, "the state directory")) {
        return fail(&message);
    }
    match sys::stat_at(root_fd, amber_core::names::RESERVED) {
        Err(sys::ENOENT) => {}
        Ok(_) => return fail("the backing directory has its own .amber, which Amber reserves; rename it first"),
        Err(errno) => return fail(&format!("can't check for .amber in the backing directory: {}", describe(errno))),
    }
    let rules = match read_ignore_file(root_fd) {
        Ok(rules) => rules,
        Err(message) => return fail(&message),
    };

    // Settle what a crash left before anything changes the backing tree through the mount.
    let mut store = match store::Store::open(state_dir, &state) {
        Ok(store) => store,
        Err(message) => return fail(&message),
    };
    let here = Identity { fsid: backing_fs.fsid, ino: root.ino };
    let recorded = match store.backing() {
        Ok(it) => it,
        Err(errno) => return fail(&format!("can't read which backing tree the state belongs to: {}", describe(errno))),
    };
    let stored = recorded.as_ref().map(|(fsid, ino, path)| (Identity { fsid: *fsid, ino: *ino }, path.as_slice()));
    match filesystems::belongs(stored, here, &backing) {
        Belonging::Same => {}
        Belonging::Other => {
            let path = recorded.map(|it| it.2).unwrap_or_default();
            return fail(&format!(
                "the state directory {} holds the history of another backing tree, {}; give this one its own --state",
                show(&state),
                show(&path)
            ));
        }
        found => {
            if let Belonging::Moved = found {
                eprintln!("amber: the backing directory moved here from {}", show(&recorded.map(|it| it.2).unwrap_or_default()));
            }
            if let Err(errno) = store.set_backing(here.fsid, here.ino, &backing) {
                return fail(&format!("can't record which backing tree the state belongs to: {}", describe(errno)));
            }
        }
    }
    match store.recover() {
        Ok(0) => {}
        Ok(gaps) => eprintln!("amber: {} interrupted changes are recorded as history gaps", gaps),
        Err(errno) => return fail(&format!("can't recover the state directory: {}", describe(errno))),
    }
    let mut history = history::History::new();
    match store.revisions() {
        Ok(revisions) => history.add(&revisions, |digest| store.logical_size(digest)),
        Err(errno) => return fail(&format!("can't read history: {}", describe(errno))),
    }

    // Listening before the mount exists means a client that finds the mount also finds its daemon.
    let server = match control::Server::start(state_dir) {
        Ok(server) => server,
        Err(errno) => return fail(&format!("can't listen on the control socket: {}", describe(errno))),
    };

    let mut session = LinuxFuse::new();
    let uid = sys::uid();
    let gid = sys::gid();
    // The mount's source is the state directory, so `amber unmount` can find the control socket.
    if let Err(errno) = session.mount(&state, &mountpoint, uid, gid) {
        let why = match errno {
            sys::ENOENT => "mounting needs CAP_SYS_ADMIN, or fusermount3 installed".to_string(),
            sys::EINVAL => "fusermount3 can't take a state path with a comma or backslash; choose another --state".to_string(),
            sys::EPERM => "fusermount3 refused, and said why above".to_string(),
            _ => describe(errno).to_string(),
        };
        return fail(&format!("can't mount at {}: {}", show(&mountpoint), why));
    }
    eprintln!("amber: mounted {} at {}", show(&backing), show(&mountpoint));

    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|it| it.as_secs())
        .unwrap_or(0);
    let mut fs = fs::Fs::<backend::LinuxBacking>::new(root_fd, &root, uid, gid, started, capture::Capture::new(store, rules), history);
    serve(&mut session, &mut fs, server)
}

/// Reads `.amberignore`, if there is one, once per mount. A bad rule blocks the mount, so history
/// never follows rules that the user didn't mean.
fn read_ignore_file(root_fd: u32) -> Result<ignore::Rules, String> {
    let mut text = Vec::new();
    match sys::open_beneath(root_fd, amber_core::names::IGNORE_FILE, sys::O_RDONLY, 0) {
        Err(sys::ENOENT) => {}
        Err(errno) => return Err(format!("can't read .amberignore: {}", describe(errno))),
        Ok(fd) => {
            let mut buffer = [0u8; 4096];
            loop {
                match sys::read(fd, &mut buffer) {
                    Ok(0) => break,
                    Ok(count) => text.extend_from_slice(&buffer[..count]),
                    Err(errno) => {
                        sys::close(fd);
                        return Err(format!("can't read .amberignore: {}", describe(errno)));
                    }
                }
                if text.len() > 1 << 20 {
                    sys::close(fd);
                    return Err(".amberignore is larger than 1 MiB".to_string());
                }
            }
            sys::close(fd);
        }
    }
    match ignore::Rules::new(&text) {
        Ok(rules) => Ok(rules),
        Err(error) => {
            let what = match error.kind {
                ignore::ParseErrorKind::TrailingEscape => "it ends with a backslash",
                ignore::ParseErrorKind::CharacterClass => "character classes ([...]) aren't supported",
                ignore::ParseErrorKind::Empty => "the pattern is empty",
                ignore::ParseErrorKind::EmptyComponent => "it has two slashes in a row",
            };
            Err(format!(".amberignore line {}: {}", error.line, what))
        }
    }
}

/// Answers requests until the mount goes away.
fn serve<V: VfsBackend>(session: &mut V, fs: &mut fs::Fs<V::Backing>, server: control::Server) -> u8 {
    let mut buffer = vec![0u8; BUFFER_LEN];
    let code = loop {
        let (fuse_ready, control_ready) = match sys::poll_two(session.request_fd(), server.fd()) {
            Ok(it) => it,
            Err(sys::EINTR) => continue,
            Err(errno) => break fail(&format!("waiting for requests failed: {}", describe(errno))),
        };
        // FUSE goes first, so a release that the kernel queued as a file was closed is settled before a
        // drain counts what is open.
        if fuse_ready {
            match serve_one(session, fs, &mut buffer) {
                Ok(true) => {}
                Ok(false) => break 0,
                Err(code) => break code,
            }
        }
        if control_ready {
            if let Some(connection) = server.accept() {
                answer_control(fs, connection);
            }
        }
    };
    fs.shutdown();
    server.stop();
    code
}

/// Reads and answers one request. `Ok(false)` once the mount is gone.
fn serve_one<V: VfsBackend>(session: &mut V, fs: &mut fs::Fs<V::Backing>, buffer: &mut [u8]) -> Result<bool, u8> {
    let count = match session.receive(buffer) {
        Ok(Received::Request(count)) => count,
        Ok(Received::Retry) => return Ok(true),
        Ok(Received::Gone) => {
            eprintln!("amber: unmounted");
            return Ok(false);
        }
        Err(errno) => return Err(fail(&format!("reading a request failed: {}", describe(errno)))),
    };
    match fs.handle(&buffer[..count]) {
        Some(reply) => session.send(&reply).map_err(|errno| fail(&format!("sending a reply failed: {}", describe(errno)))),
        None => Ok(true),
    }
}

/// Serves one control request, between two FUSE requests.
fn answer_control<B: backend::Backing>(fs: &mut fs::Fs<B>, mut connection: control::Connection) {
    let request = match connection.request() {
        Some(request) => request,
        None => return connection.answer(&["amber: not a control request".to_string()], 2),
    };
    match request {
        Request::Status => {
            let (files, dirs, past) = fs.open_handles();
            let mut lines = open_lines(&files, dirs, past);
            lines.push(format!("capture: {}", if fs.is_suspended() { "suspended until the next mount" } else { "on" }));
            connection.answer(&lines, 0);
        }
        Request::Drain => {
            let failed = fs.capture_pending("a file's pending changes couldn't be recorded before unmount");
            let (files, dirs, past) = fs.open_handles();
            let mut lines = open_lines(&files, dirs, past);
            for path in &failed {
                lines.push(format!("unrecorded: {}", show(path)));
            }
            if fs.is_suspended() {
                lines.push("capture: suspended since a change couldn't be recorded".to_string());
            }
            let code = if files.len() as u64 + dirs + past > 0 {
                BUSY
            } else if fs.is_suspended() || !failed.is_empty() {
                DEGRADED
            } else {
                0
            };
            connection.answer(&lines, code);
        }
        Request::Collect { max_bytes, grace } => match fs.collect(max_bytes, grace) {
            Ok(report) => connection.answer(&report.lines(), report.code()),
            Err(errno) => connection.answer(&[format!("amber: can't collect: {}", describe(errno))], 1),
        },
    }
}

fn open_lines(files: &[Vec<u8>], dirs: u64, past: u64) -> Vec<String> {
    let mut lines = vec![
        format!("open files: {}", files.len()),
        format!("open directories: {}", dirs),
        format!("open history files: {}", past),
    ];
    for path in files.iter().take(20) {
        lines.push(format!("  open: {}", show(path)));
    }
    lines
}

fn print_lines(lines: &[Vec<u8>]) {
    for line in lines {
        println!("{}", show(line));
    }
}

/// The state directory of the Amber mount at `mountpoint`, from the mount's source.
fn state_of_mount(mountpoint: &[u8]) -> Option<Vec<u8>> {
    let fd = sys::open_absolute(b"/proc/self/mountinfo", sys::O_RDONLY, 0).ok()?;
    let table = store::read_all(fd, 1 << 22);
    sys::close(fd);
    mountinfo::find_source(&table.ok()?, mountpoint, mountinfo::FSTYPE)
}

/// Asks the daemon to record every pending batch and say what is still open, then detaches. A busy
/// mount stays mounted, and the open files are listed. A degraded one is detached, with exit status 3.
fn unmount(options: Options) -> u8 {
    let given = match options.mountpoint {
        Some(it) => it,
        None => return fail("unmount needs --mountpoint"),
    };
    // Resolving the mountpoint looks through the mount, so the descriptor is closed at once. A daemon
    // that is gone leaves a mount that can't be resolved; its path is then taken as given.
    let mountpoint = match canonical(&given) {
        Ok((fd, path)) => {
            sys::close(fd);
            path
        }
        Err(_) => given.clone(),
    };
    let state = match options.state {
        Some(state) => Some(state),
        None => state_of_mount(&mountpoint),
    };
    let mut code = 0;
    match state.as_ref().and_then(|state| sys::open_absolute(state, sys::O_PATH | sys::O_DIRECTORY, 0).ok()) {
        Some(dir) => {
            // A file closed just before this may still have its release on the way to the daemon,
            // so a busy answer is asked again a few times before it counts.
            let mut answer = control::ask(dir, Request::Drain);
            let mut tries = 0;
            while tries < 10 && matches!(answer, Some((_, BUSY))) {
                std::thread::sleep(std::time::Duration::from_millis(100));
                answer = control::ask(dir, Request::Drain);
                tries += 1;
            }
            sys::close(dir);
            match answer {
                Some((lines, BUSY)) => {
                    print_lines(&lines);
                    return fail("the mount is busy, so it stays mounted; close what is open under it and try again");
                }
                Some((lines, reply)) => {
                    if reply != 0 {
                        print_lines(&lines);
                    }
                    if reply == DEGRADED {
                        eprintln!("amber: some history couldn't be recorded; `amber status` lists the gaps");
                    }
                    code = reply;
                }
                None => eprintln!("amber: no Amber daemon answers for {}; detaching without draining", show(&mountpoint)),
            }
        }
        None => eprintln!("amber: {} isn't a mount that Amber can find; detaching without draining", show(&mountpoint)),
    }
    match LinuxFuse::unmount(&mountpoint) {
        Ok(()) => code,
        Err(sys::EBUSY) => fail("the mount is busy: something under it was opened after the drain"),
        Err(errno) => fail(&format!("can't unmount {}: {}", show(&mountpoint), describe(errno))),
    }
}

/// Opens the state directory and takes its lock, or says that a daemon holds it.
fn lock_state(state: &[u8]) -> Result<(u32, bool), String> {
    let dir = sys::open_absolute(state, sys::O_PATH | sys::O_DIRECTORY, 0)
        .map_err(|errno| format!("can't open {}: {}", show(state), describe(errno)))?;
    let lock = sys::open_beneath(dir, b"lock", sys::O_RDWR | sys::O_CREAT, 0o600)
        .map_err(|errno| format!("can't open the state lock: {}", describe(errno)))?;
    match sys::lock_exclusive(lock) {
        Ok(()) => Ok((dir, false)),
        Err(sys::EAGAIN) => Ok((dir, true)),
        Err(errno) => Err(format!("can't lock the state directory: {}", describe(errno))),
    }
}

fn status(options: Options) -> u8 {
    let state = match options.state {
        Some(it) => it,
        None => return fail("status needs --state"),
    };
    let (dir, mounted) = match lock_state(&state) {
        Ok(it) => it,
        Err(message) => return fail(&message),
    };
    // SQLite's WAL lets this read while a mounted daemon writes.
    let store = match store::Store::open(dir, &state) {
        Ok(store) => store,
        Err(message) => return fail(&message),
    };
    let [revisions, objects, stored, pending, gaps, queued] = match store.counts() {
        Ok(it) => it,
        Err(errno) => return fail(&format!("can't read amber.db: {}", describe(errno))),
    };
    println!("state: {}", show(&state));
    println!("mounted: {}", if mounted { "yes" } else { "no" });
    println!("revisions: {}", revisions);
    println!("objects: {}", objects);
    println!("stored bytes: {}", stored);
    println!("pending recovery: {}", pending);
    println!("queued deletions: {}", queued);
    println!("known history gaps: {}", gaps);
    if let Ok(latest) = store.gaps(5) {
        for (paths, reason) in latest {
            let names: Vec<String> = paths.split(|byte| *byte == 0).filter(|it| !it.is_empty()).map(show).collect();
            println!("  gap: {} ({})", show(&reason), names.join(", "));
        }
    }
    if mounted {
        match control::ask(dir, Request::Status) {
            Some((lines, _)) => print_lines(&lines),
            None => println!("daemon: not answering on its control socket"),
        }
    }
    if gaps > 0 || pending > 0 { 3 } else { 0 }
}

/// Retention and collection. A mounted daemon runs it between requests; otherwise it runs here, under
/// the same state lock.
fn collect(options: Options) -> u8 {
    let state = match options.state {
        Some(it) => it,
        None => return fail("gc needs --state"),
    };
    let (dir, mounted) = match lock_state(&state) {
        Ok(it) => it,
        Err(message) => return fail(&message),
    };
    if mounted {
        return match control::ask(dir, Request::Collect { max_bytes: options.max_bytes, grace: options.grace }) {
            Some((lines, code)) => {
                print_lines(&lines);
                code
            }
            None => fail("a daemon holds this state directory but doesn't answer on its control socket"),
        };
    }
    let mut store = match store::Store::open(dir, &state) {
        Ok(store) => store,
        Err(message) => return fail(&message),
    };
    if let Err(errno) = store.recover() {
        return fail(&format!("can't recover the state directory: {}", describe(errno)));
    }
    match collection::run(&mut store, options.max_bytes, options.grace, &[]) {
        Ok(report) => {
            for line in report.lines() {
                println!("{}", line);
            }
            report.code()
        }
        Err(errno) => fail(&format!("can't collect: {}", describe(errno))),
    }
}
