//! The control channel's socket, for both ends. The format is `amber_core::control`.
//!
//! The daemon serves one client at a time, between FUSE requests, so a collection never overlaps a
//! publication or a history open. A client that is slow to send its line is dropped after a few
//! seconds, since the mount waits while it is served.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

use amber_core::control::{self, Request};

use crate::sys;

/// The socket's name in the state directory.
pub const NAME: &[u8] = b"control";

/// Reaches the socket through the state directory's descriptor, so a long state path doesn't run
/// past the 108 bytes that a socket address holds.
fn address(state_fd: u32) -> String {
    format!("/proc/self/fd/{}/control", state_fd)
}

pub struct Server {
    listener: UnixListener,
    state_fd: u32,
}

impl Server {
    /// Listens in the state directory. The caller holds the state lock, so a socket that is already
    /// there was left by a daemon that is gone.
    pub fn start(state_fd: u32) -> Result<Server, i32> {
        match sys::unlink_at(state_fd, NAME, false) {
            Ok(()) | Err(sys::ENOENT) => {}
            Err(errno) => return Err(errno),
        }
        let listener = UnixListener::bind(address(state_fd)).map_err(|_| sys::EIO)?;
        listener.set_nonblocking(true).map_err(|_| sys::EIO)?;
        sys::chmod_at(state_fd, NAME, 0o600)?;
        Ok(Server { listener, state_fd })
    }

    pub fn fd(&self) -> u32 {
        self.listener.as_raw_fd() as u32
    }

    /// A client that is waiting, if there is one.
    pub fn accept(&self) -> Option<Connection> {
        let (stream, _) = self.listener.accept().ok()?;
        stream.set_nonblocking(false).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        Some(Connection { stream })
    }

    /// Removes the socket, so clients find no daemon instead of a dead one.
    pub fn stop(self) {
        let _ = sys::unlink_at(self.state_fd, NAME, false);
    }
}

pub struct Connection {
    stream: UnixStream,
}

impl Connection {
    /// Reads the client's one line. `None` if it isn't a request.
    pub fn request(&mut self) -> Option<Request> {
        let mut line = Vec::new();
        let mut byte = [0u8; 1];
        while line.len() < control::MAX_LINE {
            match self.stream.read(&mut byte) {
                Ok(1) => {
                    line.push(byte[0]);
                    if byte[0] == b'\n' {
                        return control::parse_request(&line);
                    }
                }
                _ => return None,
            }
        }
        None
    }

    /// Sends the lines and the exit status. A client that went away misses them; nothing else changes.
    pub fn answer(mut self, lines: &[String], code: u8) {
        let mut out = Vec::new();
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.push(b'\n');
        }
        out.extend_from_slice(&control::encode_end(code));
        let _ = self.stream.write_all(&out);
    }
}

/// Sends `request` to the daemon on the state directory at `state_fd`. Returns the reply's lines and
/// its exit status, or `None` if no daemon is listening there.
pub fn ask(state_fd: u32, request: Request) -> Option<(Vec<Vec<u8>>, u8)> {
    let mut stream = UnixStream::connect(address(state_fd)).ok()?;
    stream.write_all(&control::encode_request(request)).ok()?;
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).ok()?;
    let mut lines = Vec::new();
    for line in reply.split(|byte| *byte == b'\n') {
        if let Some(code) = control::parse_end(line) {
            return Some((lines, code));
        }
        lines.push(line.to_vec());
    }
    // The daemon stopped partway, which `amber status` will show.
    Some((lines, 1))
}
