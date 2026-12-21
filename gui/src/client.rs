//! The connection to `amber client`: JSON lines over a child's standard
//! input and output, read and written on worker threads so that the
//! interface never waits for the server.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::Value;

use crate::protocol::{ProtoError, Reply, request_line};

/// The most of the server's standard error that is kept for display.
const STDERR_KEEP: usize = 64 * 1024;

/// What the connection reports to the interface.
#[derive(Debug)]
pub enum Event {
    /// The answer to request `id`.
    Reply { id: u64, result: Result<Value, ProtoError> },
    /// A reply that names no request (for example a `parse` error).
    Unmatched(ProtoError),
    /// The server ended. `status` describes how.
    Exited { status: String },
}

/// Something that answers one request line with one reply line, in the
/// interface's own thread. Used for tests and the demonstration server.
pub type Handler = Box<dyn FnMut(&str) -> String + Send>;

enum Transport {
    Process {
        lines: Sender<String>,
        events: Receiver<Event>,
        child: Child,
        exited: bool,
    },
    InProcess {
        handler: Handler,
        queue: VecDeque<Event>,
    },
}

pub struct Client {
    transport: Transport,
    next_id: u64,
    stderr: Arc<Mutex<String>>,
    /// How the server was started, for display.
    pub command: String,
}

/// Where the `amber` binary is: `--amber PATH`, else `AMBER_BIN`, else `amber`
/// beside this executable, else `amber` on `PATH`.
pub fn find_amber(flag: Option<&Path>) -> PathBuf {
    if let Some(p) = flag {
        return p.to_path_buf();
    }
    if let Some(p) = std::env::var_os("AMBER_BIN").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let beside = dir.join("amber");
        if beside.is_file() {
            return beside;
        }
    }
    PathBuf::from("amber")
}

impl Client {
    /// Starts `PROGRAM client` and connects to it. `wake` is called whenever
    /// something arrives, so that the interface can repaint.
    pub fn spawn(
        program: &Path,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Client> {
        let mut child = Command::new(program)
            .arg("client")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr_pipe = child.stderr.take().expect("piped stderr");
        let wake = Arc::new(wake);

        let (line_tx, line_rx) = channel::<String>();
        thread::Builder::new().name("amber-client-writer".into()).spawn(move || {
            let mut stdin = stdin;
            for line in line_rx {
                if stdin.write_all(line.as_bytes()).is_err()
                    || stdin.write_all(b"\n").is_err()
                    || stdin.flush().is_err()
                {
                    break;
                }
            }
        })?;

        let (ev_tx, ev_rx) = channel::<Event>();
        let w = wake.clone();
        thread::Builder::new().name("amber-client-reader".into()).spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let ev = match Reply::parse(&line) {
                    Ok(reply) => match reply.id {
                        Some(id) => Event::Reply { id, result: reply.into_result() },
                        None => match reply.into_result() {
                            Err(e) => Event::Unmatched(e),
                            Ok(_) => continue,
                        },
                    },
                    Err(e) => Event::Unmatched(e),
                };
                if ev_tx.send(ev).is_err() {
                    return;
                }
                w();
            }
            let _ = ev_tx.send(Event::Exited { status: "its output ended".into() });
            w();
        })?;

        let stderr = Arc::new(Mutex::new(String::new()));
        let keep = stderr.clone();
        let w = wake.clone();
        thread::Builder::new().name("amber-client-stderr".into()).spawn(move || {
            let mut pipe = stderr_pipe;
            let mut buf = [0u8; 4096];
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut s = keep.lock().unwrap_or_else(|p| p.into_inner());
                s.push_str(&String::from_utf8_lossy(&buf[..n]));
                if s.len() > STDERR_KEEP {
                    let cut = s.len() - STDERR_KEEP;
                    let cut = (cut..s.len()).find(|&i| s.is_char_boundary(i)).unwrap_or(0);
                    s.drain(..cut);
                }
                drop(s);
                w();
            }
        })?;

        Ok(Client {
            transport: Transport::Process {
                lines: line_tx,
                events: ev_rx,
                child,
                exited: false,
            },
            next_id: 1,
            stderr,
            command: format!("{} client", program.display()),
        })
    }

    /// A server that answers in this thread, one line for one line.
    pub fn in_process(handler: Handler) -> Client {
        Client {
            transport: Transport::InProcess { handler, queue: VecDeque::new() },
            next_id: 1,
            stderr: Arc::new(Mutex::new(String::new())),
            command: "built-in server".into(),
        }
    }

    /// Sends a request and returns its id. Never waits for the answer.
    pub fn send(&mut self, method: &str, params: &Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let line = request_line(id, method, params);
        match &mut self.transport {
            Transport::Process { lines, .. } => {
                // A closed writer shows up as the reader's end of output.
                let _ = lines.send(line);
            }
            Transport::InProcess { handler, queue } => {
                let out = handler(&line);
                for reply_line in out.lines().filter(|l| !l.trim().is_empty()) {
                    let ev = match Reply::parse(reply_line) {
                        Ok(r) => match r.id {
                            Some(id) => Event::Reply { id, result: r.into_result() },
                            None => match r.into_result() {
                                Err(e) => Event::Unmatched(e),
                                Ok(_) => continue,
                            },
                        },
                        Err(e) => Event::Unmatched(e),
                    };
                    queue.push_back(ev);
                }
            }
        }
        id
    }

    /// Everything that has arrived since the last call.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut out = Vec::new();
        match &mut self.transport {
            Transport::Process { events, child, exited, .. } => {
                while let Ok(ev) = events.try_recv() {
                    if let Event::Exited { .. } = ev {
                        if *exited {
                            continue;
                        }
                        *exited = true;
                        // Collect the exit status for the message.
                        let status = match child.wait() {
                            Ok(s) => describe_status(s),
                            Err(e) => format!("could not be waited for: {e}"),
                        };
                        out.push(Event::Exited { status });
                        continue;
                    }
                    out.push(ev);
                }
            }
            Transport::InProcess { queue, .. } => out.extend(queue.drain(..)),
        }
        out
    }

    /// Whether answers are waiting that arrived without waking the
    /// interface (the in-process server answers as it is asked).
    pub fn has_queued(&self) -> bool {
        matches!(&self.transport, Transport::InProcess { queue, .. } if !queue.is_empty())
    }

    /// The server's standard error so far (the last 64 KiB).
    pub fn stderr(&self) -> String {
        self.stderr.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Ends the server: closes its input (end of input ends it), then kills
    /// it if it hasn't ended.
    pub fn stop(&mut self) {
        if let Transport::Process { lines, child, exited, .. } = &mut self.transport {
            // Replacing the sender drops the old one, which closes stdin.
            let (dead, _) = channel();
            *lines = dead;
            if !*exited {
                for _ in 0..20 {
                    if let Ok(Some(_)) = child.try_wait() {
                        *exited = true;
                        return;
                    }
                    thread::sleep(std::time::Duration::from_millis(10));
                }
                let _ = child.kill();
                let _ = child.wait();
                *exited = true;
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn describe_status(s: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    if let Some(code) = s.code() {
        format!("exited with status {code}")
    } else if let Some(sig) = s.signal() {
        format!("was ended by signal {sig}")
    } else {
        "ended".into()
    }
}
