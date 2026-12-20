//! The `amber` command: mount, unmount, status and gc. See section 9 of docs/amber.md.
//!
//! This is the first implementation, milestone M1: a passthrough mount of the backing tree with the
//! reserved, read-only `.amber` namespace. History capture (M2), the history views (M3), and retention
//! and garbage collection (M4) aren't implemented yet, and the commands that need them say so.

mod fs;
mod mounting;
mod sys;
mod virt;

use amber_blake3 as blake3;
use amber_core::{ignore, paths};
use amber_wire::BUFFER_LEN;

const USAGE: &str = "usage:
  amber mount   --backing DIR --mountpoint DIR [--state DIR] [--foreground]
  amber unmount --mountpoint DIR
  amber status  [--state DIR]
  amber gc      [--state DIR] [--max-bytes N] [--grace SECS]";

struct Options {
    backing: Option<Vec<u8>>,
    mountpoint: Option<Vec<u8>>,
    state: Option<Vec<u8>>,
}

fn show(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).to_string()
}

fn describe(errno: i32) -> &'static str {
    match errno {
        sys::EPERM => "operation not permitted",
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
    let mut options = Options { backing: None, mountpoint: None, state: None };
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
            b"--max-bytes" | b"--grace" => {}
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
        b"gc" => fail("gc comes with milestone M4, so it isn't available yet"),
        _ => {
            eprintln!("{}", USAGE);
            2
        }
    }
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

    let root_fd = match sys::open_absolute(&backing, sys::O_RDONLY | sys::O_DIRECTORY, 0) {
        Ok(fd) => fd,
        Err(errno) => return fail(&format!("can't open the backing directory: {}", describe(errno))),
    };
    let root = match sys::stat_at(root_fd, b"") {
        Ok(stat) => stat,
        Err(errno) => return fail(&format!("can't read the backing directory: {}", describe(errno))),
    };
    match sys::stat_at(root_fd, amber_core::names::RESERVED) {
        Err(sys::ENOENT) => {}
        Ok(_) => return fail("the backing directory has its own .amber, which Amber reserves; rename it first"),
        Err(errno) => return fail(&format!("can't check for .amber in the backing directory: {}", describe(errno))),
    }
    if let Err(message) = check_ignore_file(root_fd) {
        return fail(&message);
    }

    let fuse = match sys::open_absolute(b"/dev/fuse", sys::O_RDWR, 0) {
        Ok(fd) => fd,
        Err(errno) => return fail(&format!("can't open /dev/fuse: {}", describe(errno))),
    };
    let uid = sys::uid();
    let gid = sys::gid();
    if let Err(errno) = mounting::mount(&mountpoint, fuse, uid, gid) {
        return fail(&format!(
            "can't mount at {}: {} (this version calls mount(2) itself, so it needs CAP_SYS_ADMIN)",
            show(&mountpoint),
            describe(errno)
        ));
    }
    eprintln!("amber: mounted {} at {}", show(&backing), show(&mountpoint));

    let started = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|it| it.as_secs())
        .unwrap_or(0);
    let mut fs = fs::Fs::new(root_fd, &root, uid, gid, started);
    serve(fuse, &mut fs)
}

/// Reads `.amberignore`, if there is one, and checks that its rules parse. A bad rule blocks the
/// mount, so history never follows rules that the user didn't mean.
fn check_ignore_file(root_fd: u32) -> Result<(), String> {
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
        Ok(_) => Ok(()),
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
fn serve(fuse: u32, fs: &mut fs::Fs) -> u8 {
    let mut buffer = vec![0u8; BUFFER_LEN];
    loop {
        let count = match sys::read(fuse, &mut buffer) {
            Ok(count) => count,
            // The kernel dropped an interrupted request, or a signal arrived.
            Err(sys::ENOENT) | Err(sys::EINTR) | Err(sys::EAGAIN) => continue,
            Err(sys::ENODEV) => {
                eprintln!("amber: unmounted");
                return 0;
            }
            Err(errno) => return fail(&format!("reading /dev/fuse failed: {}", describe(errno))),
        };
        if let Some(reply) = fs.handle(&buffer[..count]) {
            match sys::write(fuse, &reply) {
                // The request was interrupted and is gone.
                Ok(_) | Err(sys::ENOENT) => {}
                Err(sys::ENODEV) => return 0,
                Err(errno) => return fail(&format!("writing to /dev/fuse failed: {}", describe(errno))),
            }
        }
    }
}

fn unmount(options: Options) -> u8 {
    let mountpoint = match options.mountpoint {
        Some(it) => it,
        None => return fail("unmount needs --mountpoint"),
    };
    // Writes go straight to the backing tree, so there is nothing to drain in this version.
    match mounting::unmount(&mountpoint) {
        Ok(()) => 0,
        Err(sys::EBUSY) => fail("the mount is busy: a file or directory under it is still open"),
        Err(errno) => fail(&format!("can't unmount {}: {}", show(&mountpoint), describe(errno))),
    }
}

fn status(options: Options) -> u8 {
    let state = match options.state {
        Some(it) => it,
        None => return fail("status needs --state in this version"),
    };
    let dir = match sys::open_absolute(&state, sys::O_PATH | sys::O_DIRECTORY, 0) {
        Ok(fd) => fd,
        Err(errno) => return fail(&format!("can't open {}: {}", show(&state), describe(errno))),
    };
    let mounted = match sys::open_beneath(dir, b"lock", sys::O_RDWR, 0) {
        Err(_) => false,
        Ok(fd) => matches!(sys::lock_exclusive(fd), Err(sys::EAGAIN)),
    };
    println!("state: {}", show(&state));
    println!("mounted: {}", if mounted { "yes" } else { "no" });
    println!("revisions: 0 (history capture comes with milestone M2)");
    println!("objects: 0");
    println!("stored bytes: 0");
    println!("pending recovery: none");
    println!("known history gaps: all changes (capture isn't implemented yet)");
    0
}
