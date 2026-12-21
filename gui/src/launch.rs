//! The only place that starts other processes. Amber can't start a process,
//! so the interface starts the mount (`amber workspace open NAME`), the login
//! service commands, and the application that opens a folder. It also runs
//! Git, only to read (`git status`, `git show`) and to make a worktree that
//! the user asked for. Nothing here goes through a shell.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

use crate::client::describe_status;

/// The most of a mount's log that is shown.
const LOG_KEEP: u64 = 32 * 1024;

/// Turns a path as the protocol writes it (`\xNN` for bytes that aren't
/// UTF-8 or are control bytes, `\\` for a backslash) back into its bytes.
pub fn unescape_path(s: &str) -> OsString {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            if b[i + 1] == b'\\' {
                out.push(b'\\');
                i += 2;
                continue;
            }
            let hex = |c: u8| (c as char).to_digit(16);
            if b[i + 1] == b'x'
                && i + 3 < b.len()
                && let (Some(h), Some(l)) = (hex(b[i + 2]), hex(b[i + 3]))
            {
                out.push((h * 16 + l) as u8);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    OsString::from_vec(out)
}

/// Splits a command line the user typed into words at whitespace. Quotes
/// group words; there is no other shell syntax.
pub fn split_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut have = false;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                have = true;
            }
            None if c.is_whitespace() => {
                if have || !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                    have = false;
                }
            }
            None => cur.push(c),
        }
    }
    if have || !cur.is_empty() {
        words.push(cur);
    }
    words
}

/// A command as shown to the user and as run.
#[derive(Clone, Debug, PartialEq)]
pub struct Argv(pub Vec<OsString>);

impl Argv {
    pub fn new<I: IntoIterator<Item = S>, S: Into<OsString>>(words: I) -> Argv {
        Argv(words.into_iter().map(Into::into).collect())
    }
    pub fn display(&self) -> String {
        self.0
            .iter()
            .map(|w| {
                let s = w.to_string_lossy();
                if s.is_empty() || s.contains(|c: char| c.is_whitespace() || c == '\'' || c == '"') {
                    format!("'{}'", s.replace('\'', "'\\''"))
                } else {
                    s.into_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// How a started mount is doing.
#[derive(Clone, Debug, PartialEq)]
pub enum MountState {
    Running,
    Ended(String),
    FailedToStart(String),
}

pub struct MountJob {
    pub workspace: String,
    pub argv: Argv,
    pub log_path: Option<PathBuf>,
    child: Option<Child>,
    pub state: MountState,
    pub log: String,
}

impl MountJob {
    /// Reaps the child if it ended and reads the end of its log.
    pub fn poll(&mut self) {
        if let Some(child) = &mut self.child
            && let Ok(Some(st)) = child.try_wait()
        {
            self.state = MountState::Ended(describe_status(st));
            self.child = None;
        }
        if let Some(p) = &self.log_path
            && let Ok(mut f) = File::open(p)
        {
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            if len > LOG_KEEP {
                use std::io::Seek;
                let _ = f.seek(std::io::SeekFrom::Start(len - LOG_KEEP));
            }
            let mut buf = Vec::new();
            let _ = f.read_to_end(&mut buf);
            self.log = String::from_utf8_lossy(&buf).into_owned();
        }
    }
}

/// One command of a sequence and how it went.
#[derive(Clone, Debug, PartialEq)]
pub enum StepState {
    Waiting,
    Running,
    Done { ok: bool, status: String, output: String },
    Skipped,
}

#[derive(Clone, Debug)]
pub struct Step {
    pub argv: Argv,
    pub state: StepState,
}

/// Commands that run one after another, stopping at the first failure.
pub struct StepsJob {
    pub title: String,
    pub steps: Arc<Mutex<Vec<Step>>>,
    pub started: bool,
}

impl StepsJob {
    pub fn snapshot(&self) -> Vec<Step> {
        self.steps.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
    pub fn finished(&self) -> bool {
        self.started
            && self
                .snapshot()
                .iter()
                .all(|s| matches!(s.state, StepState::Done { .. } | StepState::Skipped))
    }
}

/// What a command that ran to its end printed.
#[derive(Clone, Debug, PartialEq)]
pub struct Captured {
    pub ok: bool,
    pub status: String,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

impl Captured {
    pub fn success(stdout: impl Into<Vec<u8>>) -> Captured {
        Captured { ok: true, status: "exit status 0".into(), stdout: stdout.into(), stderr: String::new() }
    }
    pub fn failure(stderr: &str) -> Captured {
        Captured { ok: false, status: "exit status 128".into(), stdout: vec![], stderr: stderr.into() }
    }
}

/// A command whose output is read when it ends.
pub struct CaptureJob {
    pub argv: Argv,
    result: Arc<Mutex<Option<Captured>>>,
}

impl CaptureJob {
    /// The output, once the command ended.
    pub fn result(&self) -> Option<Captured> {
        self.result.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

/// Which of Git's versions of a file to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitSide {
    Head,
    Index,
}

impl GitSide {
    pub fn words(self) -> &'static str {
        match self {
            GitSide::Head => "Git HEAD",
            GitSide::Index => "the Git index",
        }
    }
}

/// The most of Git's text that is compared here, as for Amber's own diffs.
pub const GIT_TEXT_LIMIT: usize = 1024 * 1024;

/// Git's version of a file as text, or why it can't be compared here.
pub fn git_text(c: &Captured) -> Result<String, String> {
    if !c.ok {
        let e = c.stderr.trim();
        return Err(if e.is_empty() { format!("git {}", c.status) } else { format!("git {}: {e}", c.status) });
    }
    if c.stdout.len() > GIT_TEXT_LIMIT {
        return Err(format!("Git's version is {} bytes, over 1 MiB", c.stdout.len()));
    }
    String::from_utf8(c.stdout.clone()).map_err(|_| "Git's version isn't UTF-8 text".to_string())
}

/// Starts processes, or, in a test, records what it would start.
#[derive(Clone)]
pub struct Launcher {
    /// When set, nothing is started; each command is recorded here and
    /// treated as having succeeded.
    pub record: Option<Arc<Mutex<Vec<String>>>>,
    /// In recording mode: what a command prints, by its shown form. A
    /// command not listed succeeds and prints nothing.
    pub responses: Arc<Mutex<std::collections::HashMap<String, Captured>>>,
    /// What was started and how it went, newest last.
    pub log: Arc<Mutex<Vec<String>>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl Launcher {
    pub fn real(wake: impl Fn() + Send + Sync + 'static) -> Launcher {
        Launcher { record: None, responses: Arc::default(), log: Arc::default(), wake: Arc::new(wake) }
    }

    pub fn recording() -> Launcher {
        Launcher { record: Some(Arc::default()), responses: Arc::default(), log: Arc::default(), wake: Arc::new(|| ()) }
    }

    /// In recording mode, makes `shown` print `c`.
    pub fn respond(&self, shown: &str, c: Captured) {
        self.responses.lock().unwrap_or_else(|p| p.into_inner()).insert(shown.to_string(), c);
    }

    fn recorded_response(&self, shown: &str) -> Captured {
        self.responses
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(shown)
            .cloned()
            .unwrap_or_else(|| Captured::success(Vec::new()))
    }

    /// `git --no-optional-locks -C BACKING status --porcelain=v1 --branch`: read-only.
    pub fn git_status_argv(backing: &str) -> Argv {
        Argv::new([
            OsString::from("git"),
            "--no-optional-locks".into(),
            "-C".into(),
            unescape_path(backing),
            "status".into(),
            "--porcelain=v1".into(),
            "--branch".into(),
        ])
    }

    /// `git -C BACKING show HEAD:./PATH` or `show :./PATH`: read-only. The
    /// `./` makes the path relative to the backing folder, which may be a
    /// folder inside the repository.
    pub fn git_show_argv(backing: &str, side: GitSide, path: &str) -> Argv {
        let mut spec = OsString::from(match side {
            GitSide::Head => "HEAD:./",
            GitSide::Index => ":./",
        });
        spec.push(unescape_path(path));
        Argv::new([OsString::from("git"), "-C".into(), unescape_path(backing), "show".into(), spec])
    }

    /// `git -C BACKING worktree add --detach DIR`: run only when the user
    /// asked for a worktree, after it was shown.
    pub fn worktree_argv(backing: &str, dir: &str) -> Argv {
        Argv::new([
            OsString::from("git"),
            "-C".into(),
            unescape_path(backing),
            "worktree".into(),
            "add".into(),
            "--detach".into(),
            unescape_path(dir),
        ])
    }

    /// Runs a command to its end on a thread of its own and keeps what it
    /// printed.
    pub fn capture(&self, argv: Argv) -> CaptureJob {
        let result: Arc<Mutex<Option<Captured>>> = Arc::default();
        let shown = argv.display();
        if let Some(rec) = &self.record {
            rec.lock().unwrap_or_else(|p| p.into_inner()).push(shown.clone());
            *result.lock().unwrap_or_else(|p| p.into_inner()) = Some(self.recorded_response(&shown));
            return CaptureJob { argv, result };
        }
        self.note(format!("Running: {shown}"));
        let r2 = result.clone();
        let a2 = argv.clone();
        let me = self.clone();
        let spawned = thread::Builder::new().name("amber-gui-capture".into()).spawn(move || {
            let out = Command::new(&a2.0[0]).args(&a2.0[1..]).stdin(Stdio::null()).output();
            let c = match out {
                Ok(o) => Captured {
                    ok: o.status.success(),
                    status: describe_status(o.status),
                    stdout: o.stdout,
                    stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
                },
                Err(e) => Captured { ok: false, status: format!("could not start: {e}"), stdout: vec![], stderr: String::new() },
            };
            me.note(format!("{}: {}", a2.display(), c.status));
            *r2.lock().unwrap_or_else(|p| p.into_inner()) = Some(c);
            (me.wake)();
        });
        if let Err(e) = spawned {
            *result.lock().unwrap_or_else(|p| p.into_inner()) =
                Some(Captured { ok: false, status: format!("could not start a thread: {e}"), stdout: vec![], stderr: String::new() });
        }
        CaptureJob { argv, result }
    }

    fn note(&self, s: String) {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).push(s);
        (self.wake)();
    }

    pub fn log_lines(&self) -> Vec<String> {
        self.log.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The command that mounts a workspace.
    pub fn mount_argv(amber: &Path, workspace: &str) -> Argv {
        Argv::new([
            amber.as_os_str().to_owned(),
            "workspace".into(),
            "open".into(),
            unescape_path(workspace),
        ])
    }

    /// Starts `amber workspace open NAME` as a child in its own process
    /// group, so that it keeps serving the mount after the interface closes.
    /// Its output goes to a log file that the interface shows.
    pub fn mount(&self, amber: &Path, workspace: &str) -> MountJob {
        let argv = Self::mount_argv(amber, workspace);
        let mut job = MountJob {
            workspace: workspace.to_string(),
            argv: argv.clone(),
            log_path: None,
            child: None,
            state: MountState::Running,
            log: String::new(),
        };
        if let Some(rec) = &self.record {
            rec.lock().unwrap_or_else(|p| p.into_inner()).push(argv.display());
            job.state = MountState::Ended("not started (recording)".into());
            return job;
        }
        let log_path = log_dir().map(|d| d.join(format!("mount-{}.log", sanitize(workspace))));
        let out = match &log_path {
            Some(p) => File::create(p).map(Stdio::from).unwrap_or_else(|_| Stdio::null()),
            None => Stdio::null(),
        };
        let err = match &log_path {
            Some(p) => fs::OpenOptions::new()
                .append(true)
                .open(p)
                .map(Stdio::from)
                .unwrap_or_else(|_| Stdio::null()),
            None => Stdio::null(),
        };
        job.log_path = log_path;
        let mut cmd = Command::new(&argv.0[0]);
        cmd.args(&argv.0[1..]).stdin(Stdio::null()).stdout(out).stderr(err).process_group(0);
        match cmd.spawn() {
            Ok(child) => {
                self.note(format!("Started: {}", argv.display()));
                job.child = Some(child);
            }
            Err(e) => {
                self.note(format!("Could not start {}: {e}", argv.display()));
                job.state = MountState::FailedToStart(e.to_string());
            }
        }
        job
    }

    /// The commands that make a workspace mount at login.
    pub fn service_argvs(amber: &Path, workspace: &str) -> Vec<Argv> {
        let name = unescape_path(workspace);
        let mut unit = OsString::from("amber-");
        unit.push(&name);
        unit.push(".service");
        vec![
            Argv::new([amber.as_os_str().to_owned(), "service".into(), "install".into(), name]),
            Argv::new(["systemctl", "--user", "daemon-reload"]),
            Argv::new([
                OsString::from("systemctl"),
                "--user".into(),
                "enable".into(),
                "--now".into(),
                unit,
            ]),
        ]
    }

    /// A sequence of commands, not yet started: the interface shows them
    /// first and starts them with [`Launcher::start_steps`].
    pub fn plan_steps(title: &str, argvs: Vec<Argv>) -> StepsJob {
        StepsJob {
            title: title.to_string(),
            steps: Arc::new(Mutex::new(
                argvs.into_iter().map(|argv| Step { argv, state: StepState::Waiting }).collect(),
            )),
            started: false,
        }
    }

    pub fn start_steps(&self, job: &mut StepsJob) {
        if job.started {
            return;
        }
        job.started = true;
        let steps = job.steps.clone();
        let me = self.clone();
        let run = move || {
            let n = steps.lock().unwrap_or_else(|p| p.into_inner()).len();
            let mut failed = false;
            for i in 0..n {
                let argv = {
                    let mut s = steps.lock().unwrap_or_else(|p| p.into_inner());
                    if failed {
                        s[i].state = StepState::Skipped;
                        continue;
                    }
                    s[i].state = StepState::Running;
                    s[i].argv.clone()
                };
                (me.wake)();
                let state = me.run_to_end(&argv);
                if let StepState::Done { ok: false, .. } = state {
                    failed = true;
                }
                steps.lock().unwrap_or_else(|p| p.into_inner())[i].state = state;
                (me.wake)();
            }
        };
        if self.record.is_some() {
            run();
        } else if let Err(e) = thread::Builder::new().name("amber-gui-steps".into()).spawn(run) {
            self.note(format!("Could not start a thread to run commands: {e}"));
        }
    }

    fn run_to_end(&self, argv: &Argv) -> StepState {
        if let Some(rec) = &self.record {
            let shown = argv.display();
            rec.lock().unwrap_or_else(|p| p.into_inner()).push(shown.clone());
            let c = self.recorded_response(&shown);
            let mut output = String::from_utf8_lossy(&c.stdout).into_owned();
            output.push_str(&c.stderr);
            return StepState::Done { ok: c.ok, status: if c.ok { "recorded".into() } else { c.status }, output };
        }
        self.note(format!("Running: {}", argv.display()));
        let r = Command::new(&argv.0[0]).args(&argv.0[1..]).stdin(Stdio::null()).output();
        let state = match r {
            Ok(o) => {
                let mut output = String::from_utf8_lossy(&o.stdout).into_owned();
                output.push_str(&String::from_utf8_lossy(&o.stderr));
                StepState::Done { ok: o.status.success(), status: describe_status(o.status), output }
            }
            Err(e) => StepState::Done { ok: false, status: format!("could not start: {e}"), output: String::new() },
        };
        if let StepState::Done { status, .. } = &state {
            self.note(format!("{}: {status}", argv.display()));
        }
        state
    }

    /// The command that opens `folder`: the user's command, or `xdg-open`,
    /// with the folder as one more argument.
    pub fn open_argv(command: &str, folder: &str) -> Argv {
        let mut words: Vec<OsString> = split_words(command).into_iter().map(OsString::from).collect();
        if words.is_empty() {
            words.push("xdg-open".into());
        }
        words.push(unescape_path(folder));
        Argv(words)
    }

    /// Opens a folder in an application. Returns the command that was started.
    pub fn open_folder(&self, command: &str, folder: &str) -> Result<String, String> {
        let argv = Self::open_argv(command, folder);
        let shown = argv.display();
        if let Some(rec) = &self.record {
            rec.lock().unwrap_or_else(|p| p.into_inner()).push(shown.clone());
            return Ok(shown);
        }
        let mut cmd = Command::new(&argv.0[0]);
        cmd.args(&argv.0[1..])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0);
        match cmd.spawn() {
            Ok(child) => {
                self.note(format!("Started: {shown}"));
                let me = self.clone();
                let s = shown.clone();
                let _ = thread::Builder::new().name("amber-gui-open".into()).spawn(move || {
                    match child.wait_with_output() {
                        Ok(o) if o.status.success() => me.note(format!("{s}: done")),
                        Ok(o) => me.note(format!(
                            "{s}: {} {}",
                            describe_status(o.status),
                            String::from_utf8_lossy(&o.stderr).trim()
                        )),
                        Err(e) => me.note(format!("{s}: {e}")),
                    }
                });
                Ok(shown)
            }
            Err(e) => {
                let msg = format!("Could not start {shown}: {e}");
                self.note(msg.clone());
                Err(msg)
            }
        }
    }

    pub fn recorded(&self) -> Vec<String> {
        self.record
            .as_ref()
            .map(|r| r.lock().unwrap_or_else(|p| p.into_inner()).clone())
            .unwrap_or_default()
    }
}

fn sanitize(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

/// A private directory for logs of the processes this interface starts:
/// `$XDG_RUNTIME_DIR/amber-gui`, else one in the temporary directory.
fn log_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(|d| PathBuf::from(d).join("amber-gui"))
        .unwrap_or_else(|| {
            let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
            std::env::temp_dir().join(format!("amber-gui-{}", sanitize(&user)))
        });
    let mut b = fs::DirBuilder::new();
    b.recursive(true).mode(0o700);
    b.create(&base).ok()?;
    Some(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unescape() {
        assert_eq!(unescape_path("a/b c"), OsString::from("a/b c"));
        assert_eq!(unescape_path("a\\\\b"), OsString::from("a\\b"));
        assert_eq!(unescape_path("x\\x80y").into_vec(), vec![b'x', 0x80, b'y']);
        assert_eq!(unescape_path("\\x0a"), OsString::from("\n"));
        assert_eq!(unescape_path("bad\\xZZ"), OsString::from("bad\\xZZ"));
    }

    #[test]
    fn words() {
        assert_eq!(split_words("code --new-window"), vec!["code", "--new-window"]);
        assert_eq!(split_words("  'my editor' -a \"x y\" "), vec!["my editor", "-a", "x y"]);
        assert_eq!(split_words("a '' b"), vec!["a", "", "b"]);
        assert!(split_words("   ").is_empty());
    }

    #[test]
    fn open_passes_the_folder_as_one_argument() {
        let a = Launcher::open_argv("", "/home/u/Amber/my proj; rm -rf ~");
        assert_eq!(a.0, vec![OsString::from("xdg-open"), OsString::from("/home/u/Amber/my proj; rm -rf ~")]);
        let a = Launcher::open_argv("code -n", "/x");
        assert_eq!(a.0.len(), 3);
    }

    #[test]
    fn service_commands() {
        let v = Launcher::service_argvs(Path::new("/bin/amber"), "neura");
        let shown: Vec<String> = v.iter().map(Argv::display).collect();
        assert_eq!(
            shown,
            vec![
                "/bin/amber service install neura",
                "systemctl --user daemon-reload",
                "systemctl --user enable --now amber-neura.service"
            ]
        );
    }

    #[test]
    fn git_commands_only_read_or_add_a_worktree() {
        assert_eq!(
            Launcher::git_status_argv("/p/neura").display(),
            "git --no-optional-locks -C /p/neura status --porcelain=v1 --branch"
        );
        assert_eq!(Launcher::git_show_argv("/p", GitSide::Head, "src/a b.rs").display(), "git -C /p show 'HEAD:./src/a b.rs'");
        assert_eq!(Launcher::git_show_argv("/p", GitSide::Index, "a.rs").display(), "git -C /p show :./a.rs");
        assert_eq!(
            Launcher::worktree_argv("/p", "/w/exp").display(),
            "git -C /p worktree add --detach /w/exp"
        );
    }

    #[test]
    fn git_text_is_compared_only_when_utf8_and_small() {
        assert_eq!(git_text(&Captured::success("a\n")), Ok("a\n".to_string()));
        assert!(git_text(&Captured::success(vec![0xff, 0xfe])).unwrap_err().contains("UTF-8"));
        assert!(git_text(&Captured::success(vec![b'a'; GIT_TEXT_LIMIT + 1])).unwrap_err().contains("1 MiB"));
        assert!(git_text(&Captured::failure("fatal: path 'x' does not exist in 'HEAD'")).unwrap_err().contains("does not exist"));
    }

    #[test]
    fn capture_runs_to_the_end() {
        let l = Launcher::real(|| ());
        let job = l.capture(Argv::new(["echo", "hi"]));
        for _ in 0..200 {
            if job.result().is_some() {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(job.result().unwrap().stdout, b"hi\n");
    }

    #[test]
    fn recorded_steps_run_in_order() {
        let l = Launcher::recording();
        let mut job = Launcher::plan_steps("t", vec![Argv::new(["a"]), Argv::new(["b"])]);
        assert!(!job.finished());
        l.start_steps(&mut job);
        assert!(job.finished());
        assert_eq!(l.recorded(), vec!["a", "b"]);
    }

    #[test]
    fn a_failing_step_skips_the_rest() {
        let l = Launcher::real(|| ());
        let mut job = Launcher::plan_steps("t", vec![Argv::new(["false"]), Argv::new(["true"])]);
        l.start_steps(&mut job);
        for _ in 0..200 {
            if job.finished() {
                break;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        let s = job.snapshot();
        assert!(matches!(s[0].state, StepState::Done { ok: false, .. }));
        assert_eq!(s[1].state, StepState::Skipped);
    }
}
