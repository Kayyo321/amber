//! The interface's state, the requests it sends and what it does with the
//! answers. Rendering is in `ui/`; it reads [`State`] and returns [`Msg`]s.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use serde_json::Value;

use crate::client::{Client, Event, find_amber};
use crate::launch::{Launcher, MountJob, StepsJob};
use crate::protocol::*;

/// The screens of the main navigation (section 7.1 of the requirements).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    Workspaces,
    Activity,
    Sessions,
    FileHistory,
    Checkpoints,
    Experiments,
    Recovery,
    Coverage,
    Settings,
}

impl Screen {
    pub const ALL: [Screen; 9] = [
        Screen::Workspaces,
        Screen::Activity,
        Screen::Sessions,
        Screen::FileHistory,
        Screen::Checkpoints,
        Screen::Experiments,
        Screen::Recovery,
        Screen::Coverage,
        Screen::Settings,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Screen::Workspaces => "Workspaces",
            Screen::Activity => "Activity",
            Screen::Sessions => "AI Sessions",
            Screen::FileHistory => "File History",
            Screen::Checkpoints => "Checkpoints",
            Screen::Experiments => "Experiments",
            Screen::Recovery => "Recovery",
            Screen::Coverage => "Coverage & Privacy",
            Screen::Settings => "Settings",
        }
    }

    /// Whether the screen shows one workspace.
    pub fn per_workspace(self) -> bool {
        !matches!(self, Screen::Workspaces | Screen::Settings)
    }
}

/// The state of the connection to `amber client`.
#[derive(Clone, Debug, PartialEq)]
pub enum Conn {
    Starting,
    Ready { amber: String },
    /// The server speaks another protocol version: the session ends.
    Incompatible { protocol: u64, amber: String },
    /// The server ended or never started.
    Down { why: String },
}

/// A request that waits for the user's confirmation.
#[derive(Clone, Debug, PartialEq)]
pub struct Confirm {
    pub title: String,
    pub body: Vec<String>,
    pub button: String,
    pub call: Call,
}

/// What the rendering asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Msg {
    /// Send a request that needs no confirmation.
    Call(Call),
    /// Ask the user to confirm one destructive request.
    Ask(Confirm),
    /// The user confirmed the request being asked about.
    Confirmed,
    CancelConfirm,
    SelectWorkspace(String),
    Go(Screen),
    Refresh,
    OpenReview { workspace: String, reference: String, actions: Vec<Action>, compare: bool },
    CloseReview,
    OpenDiff { path: String },
    OpenPreview(PreviewRequest),
    ClosePreview,
    /// Apply the shown preview with the chosen choices.
    Apply,
    CloseResult,
    OpenHistory { path: String },
    HistoryDiff { reference: String },
    Mount(String),
    PlanService(String),
    RunService,
    CloseService,
    OpenFolder(String),
    Restart,
    DismissError(usize),
    DismissNotice(usize),
    StatusMore,
    LoadSessionSubject(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DiffMode {
    #[default]
    Unified,
    SideBySide,
}

#[derive(Clone, Debug, Default)]
pub struct DiffView {
    pub path: String,
    pub reference: String,
    pub diff: Option<Diff>,
    pub loading: bool,
    pub error: Option<String>,
}

/// The review of one session, group, checkpoint, restoration or experiment.
#[derive(Clone, Debug, Default)]
pub struct Review {
    pub workspace: String,
    pub reference: String,
    pub actions: Vec<Action>,
    pub subject: Option<Subject>,
    pub error: Option<String>,
    pub selected: BTreeSet<String>,
    pub diff: Option<DiffView>,
    pub mode: DiffMode,
    /// Opened to compare: the first file's diff opens with the subject.
    pub compare: bool,
}

/// A restoration preview and the user's choices.
#[derive(Clone, Debug)]
pub struct PreviewState {
    pub request: PreviewRequest,
    pub preview: Option<Preview>,
    pub choices: BTreeMap<String, Choice>,
    pub error: Option<String>,
    /// Why the preview shown was taken again.
    pub stale: Option<String>,
    pub applying: bool,
    pub show_text: bool,
}

impl PreviewState {
    pub fn new(request: PreviewRequest) -> Self {
        PreviewState {
            request,
            preview: None,
            choices: BTreeMap::new(),
            error: None,
            stale: None,
            applying: false,
            show_text: false,
        }
    }

    /// The files that the chosen choices would change.
    pub fn changing(&self) -> usize {
        self.choices.values().filter(|c| **c != Choice::Keep).count()
    }

    /// The `apply` request for the current choices.
    pub fn apply_request(&self) -> Option<ApplyRequest> {
        let p = self.preview.as_ref()?;
        let mut a = ApplyRequest {
            preview: self.request.clone(),
            token: p.token.clone(),
            select: vec![],
            earlier: vec![],
            theirs: vec![],
            keep: vec![],
        };
        for f in &p.files {
            match self.choices.get(&f.path).unwrap_or(&f.default) {
                Choice::Keep => a.keep.push(f.path.clone()),
                Choice::Apply => a.select.push(f.path.clone()),
                Choice::Earlier => a.earlier.push(f.path.clone()),
                Choice::Theirs => a.theirs.push(f.path.clone()),
                Choice::Other(_) => a.keep.push(f.path.clone()),
            }
        }
        Some(a)
    }
}

#[derive(Clone, Debug)]
pub struct AppliedView {
    pub request: PreviewRequest,
    pub applied: Applied,
}

#[derive(Clone, Debug, Default)]
pub struct HistoryView {
    pub input: String,
    pub path: Option<String>,
    pub revisions: Option<Vec<Revision>>,
    pub error: Option<String>,
    pub diff: Option<DiffView>,
    pub mode: DiffMode,
    pub limit: u64,
}

#[derive(Clone, Debug, Default)]
pub struct AddWorkspaceForm {
    pub dir: String,
    pub name: String,
    pub mountpoint: String,
    pub automount: bool,
    pub hide_history: bool,
    pub git_exclude: bool,
    pub application: String,
    pub picker: Option<crate::ui::picker::Picker>,
    pub result: Option<Vec<String>>,
    pub error: Option<String>,
    pub busy: bool,
}

#[derive(Clone, Debug, Default)]
pub struct NewExperimentForm {
    pub name: String,
    pub dir: String,
    pub mountpoint: String,
    pub result: Option<Vec<String>>,
    pub error: Option<String>,
    pub busy: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SessionsView {
    pub selected: Option<String>,
    pub subject: Option<Subject>,
    pub error: Option<String>,
    pub rename: String,
    pub note: String,
    pub new_from: String,
    pub new_to: String,
    pub new_name: String,
    pub new_process: String,
    pub new_note: String,
}

#[derive(Clone, Debug, Default)]
pub struct CheckpointsView {
    pub list: Option<Vec<Checkpoint>>,
    pub error: Option<String>,
    pub new_name: String,
    pub renaming: Option<(String, String)>,
    pub created: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default)]
pub struct ExperimentsView {
    pub list: Option<Vec<Experiment>>,
    pub error: Option<String>,
    pub compare_with: BTreeSet<String>,
    pub comparison: Option<Comparison>,
    pub discarded: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default)]
pub struct CoverageView {
    pub coverage: Option<CoverageReport>,
    pub privacy: Option<Privacy>,
    pub integrations: Option<Integrations>,
    pub forget_path: String,
    pub forget_preview: Option<(String, ForgetPreview)>,
    pub forgotten: Option<Forgotten>,
    pub checked: Option<Checked>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct TimelineFilter {
    pub text: String,
    pub who: Option<String>,
    pub kind: Option<EntryKind>,
    pub confidence: Option<Confidence>,
}

/// Everything the rendering reads.
pub struct State {
    pub screen: Screen,
    pub workspaces: Option<Vec<Workspace>>,
    pub current: Option<String>,
    pub status: Option<Status>,
    pub status_error: Option<String>,
    pub status_limit: u64,
    pub filter: TimelineFilter,
    pub review: Option<Review>,
    pub preview: Option<PreviewState>,
    pub applied: Option<AppliedView>,
    pub history: HistoryView,
    pub checkpoints: CheckpointsView,
    pub experiments: ExperimentsView,
    pub restorations: Option<Vec<Restoration>>,
    pub restorations_error: Option<String>,
    pub sessions: SessionsView,
    pub coverage: CoverageView,
    pub add_workspace: Option<AddWorkspaceForm>,
    pub new_experiment: Option<NewExperimentForm>,
    pub confirm: Option<Confirm>,
    pub service: Option<(String, StepsJob)>,
    pub mounts: HashMap<String, MountJob>,
    pub unmount_result: Option<(String, Unmounted)>,
    pub errors: Vec<String>,
    pub notices: Vec<String>,
    pub open_with: String,
    pub amber_bin: PathBuf,
    pub server_stderr: String,
    pub server_command: String,
    pub launch_log: Vec<String>,
    pub conn: Conn,
    pub busy: usize,
}

pub struct App {
    pub st: State,
    client: Option<Client>,
    connect: Box<dyn FnMut() -> Result<Client, String>>,
    pending: HashMap<u64, Call>,
    pub launcher: Launcher,
    last_poll: f64,
    hello_id: Option<u64>,
    /// Frames still to draw after new data arrived, so that layouts which
    /// size themselves from the previous frame settle.
    settle: u8,
}

/// How long between refreshes of what is on screen, in seconds.
const REFRESH_EVERY: f64 = 5.0;

impl App {
    /// An interface connected through `connect`, which is called again to
    /// restart a server that ended.
    pub fn new(
        amber_bin: PathBuf,
        connect: Box<dyn FnMut() -> Result<Client, String>>,
        launcher: Launcher,
    ) -> App {
        let mut app = App {
            st: State {
                screen: Screen::Workspaces,
                workspaces: None,
                current: None,
                status: None,
                status_error: None,
                status_limit: 200,
                filter: TimelineFilter::default(),
                review: None,
                preview: None,
                applied: None,
                history: HistoryView { limit: 200, ..Default::default() },
                checkpoints: CheckpointsView::default(),
                experiments: ExperimentsView::default(),
                restorations: None,
                restorations_error: None,
                sessions: SessionsView { new_from: "-1h".into(), ..Default::default() },
                coverage: CoverageView::default(),
                add_workspace: None,
                new_experiment: None,
                confirm: None,
                service: None,
                mounts: HashMap::new(),
                unmount_result: None,
                errors: vec![],
                notices: vec![],
                open_with: String::new(),
                amber_bin,
                server_stderr: String::new(),
                server_command: String::new(),
                launch_log: vec![],
                conn: Conn::Starting,
                busy: 0,
            },
            client: None,
            connect,
            pending: HashMap::new(),
            launcher,
            last_poll: 0.0,
            hello_id: None,
            settle: 0,
        };
        app.start();
        app
    }

    /// The interface for a real `amber` binary.
    pub fn with_binary(flag: Option<PathBuf>, ctx: Option<eframe::egui::Context>) -> App {
        let bin = find_amber(flag.as_deref());
        let b = bin.clone();
        let c1 = ctx.clone();
        let connect = Box::new(move || {
            let c = c1.clone();
            Client::spawn(&b, move || {
                if let Some(c) = &c {
                    c.request_repaint();
                }
            })
            .map_err(|e| format!("could not start {} client: {e}", b.display()))
        });
        let launcher = Launcher::real(move || {
            if let Some(c) = &ctx {
                c.request_repaint();
            }
        });
        App::new(bin, connect, launcher)
    }

    fn start(&mut self) {
        self.pending.clear();
        self.st.busy = 0;
        self.hello_id = None;
        match (self.connect)() {
            Ok(c) => {
                self.st.server_command = c.command.clone();
                self.client = Some(c);
                self.st.conn = Conn::Starting;
                let id = self.send(Call::Hello);
                self.hello_id = id;
            }
            Err(e) => {
                self.client = None;
                self.st.conn = Conn::Down { why: e };
            }
        }
    }

    /// Whether another frame is wanted now: answers are waiting, or new
    /// data arrived and the layout should settle.
    pub fn wants_frame(&mut self) -> bool {
        if self.settle > 0 {
            self.settle -= 1;
            return true;
        }
        self.client.as_ref().is_some_and(Client::has_queued)
    }

    pub fn ready(&self) -> bool {
        matches!(self.st.conn, Conn::Ready { .. })
    }

    /// Sends a request. Rule 2 is enforced here as well as in the screens:
    /// a destructive request is sent only through [`Msg::Confirmed`] or the
    /// preview's own apply button.
    fn send(&mut self, call: Call) -> Option<u64> {
        let client = self.client.as_mut()?;
        let id = client.send(call.method(), &call.params());
        self.pending.insert(id, call);
        self.st.busy += 1;
        Some(id)
    }

    fn err(&mut self, what: &str, e: impl std::fmt::Display) {
        self.st.errors.push(format!("{what}: {e}"));
    }

    /// Reads what arrived and refreshes what is on screen when it is due.
    pub fn tick(&mut self, now: f64) {
        let events = match &mut self.client {
            Some(c) => {
                self.st.server_stderr = c.stderr();
                c.poll()
            }
            None => vec![],
        };
        if !events.is_empty() {
            self.settle = 8;
        }
        for ev in events {
            match ev {
                Event::Reply { id, result } => {
                    if let Some(call) = self.pending.remove(&id) {
                        self.st.busy = self.st.busy.saturating_sub(1);
                        self.on_reply(id, call, result);
                    } else {
                        self.err("The server answered a request that wasn't sent", id);
                    }
                }
                Event::Unmatched(e) => self.err("The server reported an error", e),
                Event::Exited { status } => {
                    let tail = self.st.server_stderr.trim().to_string();
                    self.st.conn = Conn::Down {
                        why: if tail.is_empty() {
                            format!("amber client {status}.")
                        } else {
                            format!("amber client {status}. Its last output:\n{tail}")
                        },
                    };
                    self.pending.clear();
                    self.st.busy = 0;
                    self.client = None;
                }
            }
        }
        for job in self.st.mounts.values_mut() {
            job.poll();
        }
        self.st.launch_log = self.launcher.log_lines();
        if self.ready() && now - self.last_poll >= REFRESH_EVERY {
            self.last_poll = now;
            self.refresh_quietly();
        }
    }

    /// Refreshes the workspace list and the timeline without disturbing
    /// what the user is doing; skipped while the server is busy.
    fn refresh_quietly(&mut self) {
        if self.st.busy > 0 {
            return;
        }
        self.send(Call::WorkspacesList);
        if self.st.screen == Screen::Activity
            && self.st.review.is_none()
            && let Some(ws) = self.st.current.clone()
        {
            self.send(Call::Status { workspace: ws, days: None, limit: Some(self.st.status_limit) });
        }
    }

    /// Loads what the current screen shows.
    pub fn load_screen(&mut self) {
        if !self.ready() {
            return;
        }
        self.send(Call::WorkspacesList);
        let Some(ws) = self.st.current.clone() else { return };
        match self.st.screen {
            Screen::Workspaces | Screen::Settings => {}
            Screen::Activity | Screen::Sessions => {
                self.send(Call::Status {
                    workspace: ws,
                    days: None,
                    limit: Some(self.st.status_limit),
                });
            }
            Screen::FileHistory => {
                if let Some(p) = self.st.history.path.clone() {
                    self.send(Call::History { workspace: ws, path: p, limit: Some(self.st.history.limit) });
                }
            }
            Screen::Checkpoints => {
                self.send(Call::CheckpointsList { workspace: ws });
            }
            Screen::Experiments => {
                self.send(Call::ExperimentsList { workspace: ws });
            }
            Screen::Recovery => {
                self.send(Call::Status { workspace: ws.clone(), days: None, limit: Some(self.st.status_limit) });
                self.send(Call::RestoresList { workspace: ws });
            }
            Screen::Coverage => {
                self.send(Call::Coverage { workspace: ws.clone() });
                self.send(Call::Privacy { workspace: ws.clone() });
                self.send(Call::IntegrationsList { workspace: ws });
            }
        }
    }

    fn clear_workspace_views(&mut self) {
        let st = &mut self.st;
        st.status = None;
        st.status_error = None;
        st.review = None;
        st.history = HistoryView { limit: st.history.limit, ..Default::default() };
        st.checkpoints = CheckpointsView::default();
        st.experiments = ExperimentsView::default();
        st.restorations = None;
        st.restorations_error = None;
        st.sessions = SessionsView { new_from: "-1h".into(), ..Default::default() };
        st.coverage = CoverageView::default();
    }

    pub fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Call(call) => {
                if call.needs_confirmation() {
                    // Never sent without a confirmation of its own.
                    self.err("Refused to send without confirmation", call.method());
                    return;
                }
                if let Call::CheckpointsCreate { .. } = call {
                    self.st.checkpoints.created = None;
                }
                self.send(call);
            }
            Msg::Ask(c) => self.st.confirm = Some(c),
            Msg::Confirmed => {
                if let Some(c) = self.st.confirm.take() {
                    self.send(c.call);
                }
            }
            Msg::CancelConfirm => self.st.confirm = None,
            Msg::SelectWorkspace(name) => {
                if self.st.current.as_deref() != Some(&name) {
                    self.st.current = Some(name);
                    self.clear_workspace_views();
                }
                if !self.st.screen.per_workspace() {
                    self.st.screen = Screen::Activity;
                }
                self.load_screen();
            }
            Msg::Go(screen) => {
                self.st.screen = screen;
                self.st.review = None;
                self.load_screen();
            }
            Msg::Refresh => {
                if let Some(r) = &self.st.review {
                    let call = Call::Subject { workspace: r.workspace.clone(), reference: r.reference.clone() };
                    self.send(call);
                }
                self.load_screen();
            }
            Msg::OpenReview { workspace, reference, actions, compare } => {
                self.st.review = Some(Review {
                    workspace: workspace.clone(),
                    reference: reference.clone(),
                    actions,
                    compare,
                    ..Default::default()
                });
                self.send(Call::Subject { workspace, reference });
            }
            Msg::CloseReview => self.st.review = None,
            Msg::OpenDiff { path } => {
                if let Some(r) = &mut self.st.review {
                    r.diff = Some(DiffView {
                        path: path.clone(),
                        reference: r.reference.clone(),
                        loading: true,
                        ..Default::default()
                    });
                    let call = Call::Diff { workspace: r.workspace.clone(), reference: r.reference.clone(), path };
                    self.send(call);
                }
            }
            Msg::OpenPreview(req) => {
                self.st.applied = None;
                self.st.preview = Some(PreviewState::new(req.clone()));
                self.send(Call::Preview(req));
            }
            Msg::ClosePreview => self.st.preview = None,
            Msg::Apply => {
                let Some(p) = &mut self.st.preview else { return };
                if p.applying {
                    return;
                }
                let Some(pv) = &p.preview else { return };
                if !pv.mounted {
                    p.error = Some("The workspace isn't mounted, so nothing can be applied.".into());
                    return;
                }
                if let Some(a) = p.apply_request() {
                    p.applying = true;
                    p.error = None;
                    // The preview's own button, which states what changes, is
                    // the user's confirmation for this one apply.
                    self.send(Call::Apply(a));
                }
            }
            Msg::CloseResult => self.st.applied = None,
            Msg::OpenHistory { path } => {
                self.st.screen = Screen::FileHistory;
                self.st.review = None;
                self.st.history.input = path.clone();
                self.st.history.path = Some(path.clone());
                self.st.history.revisions = None;
                self.st.history.error = None;
                self.st.history.diff = None;
                if let Some(ws) = self.st.current.clone() {
                    self.send(Call::History { workspace: ws, path, limit: Some(self.st.history.limit) });
                }
            }
            Msg::HistoryDiff { reference } => {
                let Some(path) = self.st.history.path.clone() else { return };
                let Some(ws) = self.st.current.clone() else { return };
                self.st.history.diff = Some(DiffView {
                    path: path.clone(),
                    reference: reference.clone(),
                    loading: true,
                    ..Default::default()
                });
                self.send(Call::Diff { workspace: ws, reference, path });
            }
            Msg::Mount(name) => {
                let job = self.launcher.mount(&self.st.amber_bin, &name);
                self.st.mounts.insert(name, job);
                self.last_poll = f64::MIN; // refresh soon
            }
            Msg::PlanService(name) => {
                let argvs = Launcher::service_argvs(&self.st.amber_bin, &name);
                let job = Launcher::plan_steps(&format!("Mount {name} at login"), argvs);
                self.st.service = Some((name, job));
            }
            Msg::RunService => {
                if let Some((_, job)) = &mut self.st.service {
                    self.launcher.start_steps(job);
                }
            }
            Msg::CloseService => {
                self.st.service = None;
                self.load_screen();
            }
            Msg::OpenFolder(folder) => match self.launcher.open_folder(&self.st.open_with, &folder) {
                Ok(cmd) => self.st.notices.push(format!("Started: {cmd}")),
                Err(e) => self.st.errors.push(e),
            },
            Msg::Restart => {
                if let Some(mut c) = self.client.take() {
                    c.stop();
                }
                self.start();
            }
            Msg::DismissError(i) => {
                if i < self.st.errors.len() {
                    self.st.errors.remove(i);
                }
            }
            Msg::DismissNotice(i) => {
                if i < self.st.notices.len() {
                    self.st.notices.remove(i);
                }
            }
            Msg::StatusMore => {
                self.st.status_limit = self.st.status_limit.saturating_mul(2);
                self.load_screen();
            }
            Msg::LoadSessionSubject(r) => {
                self.st.sessions.selected = Some(r.clone());
                self.st.sessions.subject = None;
                self.st.sessions.error = None;
                if let Some(ws) = self.st.current.clone() {
                    self.send(Call::Subject { workspace: ws, reference: r });
                }
            }
        }
    }

    fn on_reply(&mut self, id: u64, call: Call, result: Result<Value, ProtoError>) {
        let what = call.method();
        match call {
            Call::Hello => {
                if self.hello_id != Some(id) {
                    return;
                }
                match result.and_then(decode::<Hello>) {
                    Ok(h) if h.protocol == PROTOCOL => {
                        self.st.conn = Conn::Ready { amber: h.amber };
                        self.load_screen();
                    }
                    Ok(h) => {
                        self.st.conn = Conn::Incompatible { protocol: h.protocol, amber: h.amber };
                        // The session ends: stop the server.
                        if let Some(mut c) = self.client.take() {
                            c.stop();
                        }
                    }
                    Err(e) => {
                        self.st.conn = Conn::Down { why: format!("The server refused hello: {e}") };
                        if let Some(mut c) = self.client.take() {
                            c.stop();
                        }
                    }
                }
            }
            Call::WorkspacesList => match result.and_then(decode::<WorkspaceList>) {
                Ok(l) => {
                    if self.st.current.is_none()
                        && let Some(first) = l.workspaces.iter().find(|w| w.experiment_of.is_none())
                    {
                        self.st.current = Some(first.name.clone());
                    }
                    if let Some(cur) = &self.st.current
                        && !l.workspaces.iter().any(|w| &w.name == cur)
                    {
                        self.st.current = None;
                        self.clear_workspace_views();
                    }
                    // A mount that is up no longer needs its launch shown
                    // unless it failed.
                    self.st.workspaces = Some(l.workspaces);
                }
                Err(e) => self.err("Listing workspaces failed", e),
            },
            Call::WorkspacesAdd(_) => {
                let r = result.and_then(decode::<WorkspaceAdded>);
                if let Some(f) = &mut self.st.add_workspace {
                    f.busy = false;
                    match r {
                        Ok(a) => {
                            f.result = Some(a.lines);
                            f.error = None;
                            self.st.current = Some(a.workspace.name.clone());
                            self.clear_workspace_views();
                        }
                        Err(e) => f.error = Some(e.to_string()),
                    }
                } else if let Err(e) = r {
                    self.err("Adding the workspace failed", e);
                }
                self.send(Call::WorkspacesList);
            }
            Call::WorkspacesRemove { name } => {
                match result.and_then(decode::<Lines>) {
                    Ok(l) => {
                        self.st.notices.push(format!("Removed workspace {name}."));
                        self.st.notices.extend(l.lines);
                    }
                    Err(e) => self.err(&format!("Removing {name} failed"), e),
                }
                self.send(Call::WorkspacesList);
            }
            Call::WorkspacesUnmount { name } => {
                match result {
                    Ok(v) => match decode::<Unmounted>(v) {
                        Ok(u) => self.st.unmount_result = Some((name, u)),
                        Err(e) => self.err("Unmounting failed", e),
                    },
                    Err(e) if e.code == ErrorCode::Busy => {
                        let lines = vec![e.message.clone()];
                        self.st.unmount_result = Some((name, Unmounted { lines, open_files: e.open_files }));
                    }
                    Err(e) => self.err(&format!("Unmounting {name} failed"), e),
                }
                self.send(Call::WorkspacesList);
            }
            Call::Status { workspace, .. } => {
                if self.st.current.as_deref() != Some(&workspace) {
                    return;
                }
                match result.and_then(decode::<Status>) {
                    Ok(s) => {
                        self.st.status = Some(s);
                        self.st.status_error = None;
                    }
                    Err(e) => self.st.status_error = Some(e.to_string()),
                }
            }
            Call::Subject { workspace, reference } => {
                let r = result.and_then(decode::<Subject>);
                let mut used = false;
                if let Some(rv) = &mut self.st.review
                    && rv.workspace == workspace
                    && rv.reference == reference
                {
                    used = true;
                    match r.clone() {
                        Ok(s) => {
                            let first = s.files.first().map(|f| f.path.clone());
                            rv.subject = Some(s);
                            rv.error = None;
                            if rv.compare
                                && rv.diff.is_none()
                                && let Some(p) = first
                            {
                                self.handle(Msg::OpenDiff { path: p });
                            }
                        }
                        Err(e) => rv.error = Some(e.to_string()),
                    }
                }
                if self.st.sessions.selected.as_deref() == Some(&reference)
                    && self.st.current.as_deref() == Some(&workspace)
                {
                    match r {
                        Ok(s) => {
                            self.st.sessions.rename = s.title.clone();
                            self.st.sessions.subject = Some(s);
                        }
                        Err(e) => self.st.sessions.error = Some(e.to_string()),
                    }
                } else if !used && let Err(e) = r {
                    self.err(what, e);
                }
            }
            Call::Diff { reference, path, .. } => {
                let r = result.and_then(decode::<Diff>);
                let mut targets: Vec<&mut DiffView> = vec![];
                if let Some(rv) = &mut self.st.review
                    && let Some(d) = &mut rv.diff
                {
                    targets.push(d);
                }
                if let Some(d) = &mut self.st.history.diff {
                    targets.push(d);
                }
                for d in targets {
                    if d.path == path && d.reference == reference {
                        d.loading = false;
                        match &r {
                            Ok(x) => d.diff = Some(x.clone()),
                            Err(e) => d.error = Some(e.to_string()),
                        }
                    }
                }
            }
            Call::History { path, .. } => {
                if self.st.history.path.as_deref() != Some(&path) {
                    return;
                }
                match result.and_then(decode::<History>) {
                    Ok(h) => {
                        self.st.history.revisions = Some(h.revisions);
                        self.st.history.error = None;
                    }
                    Err(e) => self.st.history.error = Some(e.to_string()),
                }
            }
            Call::Check { .. } => match result.and_then(decode::<Checked>) {
                Ok(c) => {
                    self.st.coverage.checked = Some(c);
                    self.send(Call::WorkspacesList);
                    self.load_screen();
                }
                Err(e) => self.err("Checking for outside changes failed", e),
            },
            Call::Preview(req) => {
                let Some(p) = &mut self.st.preview else { return };
                if p.request != req {
                    return;
                }
                match result.and_then(decode::<Preview>) {
                    Ok(pv) => {
                        p.choices =
                            pv.files.iter().map(|f| (f.path.clone(), f.default.clone())).collect();
                        p.preview = Some(pv);
                        p.error = None;
                    }
                    Err(e) => p.error = Some(e.to_string()),
                }
            }
            Call::Apply(a) => {
                let Some(p) = &mut self.st.preview else {
                    if let Err(e) = result {
                        self.err("Applying failed", e);
                    }
                    return;
                };
                p.applying = false;
                match result {
                    Ok(v) => match decode::<Applied>(v) {
                        Ok(applied) => {
                            self.st.applied = Some(AppliedView { request: a.preview, applied });
                            self.st.preview = None;
                            self.load_screen();
                            if let Some(r) = &self.st.review {
                                let c = Call::Subject {
                                    workspace: r.workspace.clone(),
                                    reference: r.reference.clone(),
                                };
                                self.send(c);
                            }
                        }
                        Err(e) => p.error = Some(e.to_string()),
                    },
                    Err(e) if e.code == ErrorCode::Stale => {
                        // The plan changed: preview again and say why.
                        p.stale = Some(if e.message.is_empty() {
                            "The files changed since this preview was made.".into()
                        } else {
                            e.message.clone()
                        });
                        p.preview = None;
                        p.choices.clear();
                        let req = p.request.clone();
                        self.send(Call::Preview(req));
                    }
                    Err(e) => {
                        let hint = match e.code {
                            ErrorCode::Unmounted => " Mount the workspace, then preview again.",
                            ErrorCode::Busy => " Another restoration is in progress; try again when it ends.",
                            _ => "",
                        };
                        p.error = Some(format!("{e}.{hint}"));
                    }
                }
            }
            Call::RestoresList { .. } => match result.and_then(decode::<Restorations>) {
                Ok(r) => {
                    self.st.restorations = Some(r.restorations);
                    self.st.restorations_error = None;
                }
                Err(e) => self.st.restorations_error = Some(e.to_string()),
            },
            Call::CheckpointsList { .. } => match result.and_then(decode::<Checkpoints>) {
                Ok(c) => {
                    self.st.checkpoints.list = Some(c.checkpoints);
                    self.st.checkpoints.error = None;
                }
                Err(e) => self.st.checkpoints.error = Some(e.to_string()),
            },
            Call::CheckpointsCreate { .. } => {
                match result.and_then(decode::<CheckpointCreated>) {
                    Ok(c) => {
                        let mut lines = vec![format!(
                            "Created checkpoint {}{}",
                            c.reference,
                            if c.complete { "." } else { " (incomplete: some files are not held)." }
                        )];
                        lines.extend(c.lines);
                        self.st.checkpoints.created = Some(lines.clone());
                        self.st.checkpoints.new_name.clear();
                        self.st.notices.extend(lines);
                    }
                    Err(e) => self.err("Creating a checkpoint failed", e),
                }
                self.load_screen();
            }
            Call::CheckpointsRename { reference, .. } => {
                match result {
                    Ok(_) => self.st.checkpoints.renaming = None,
                    Err(e) => self.err(&format!("Renaming {reference} failed"), e),
                }
                self.load_screen();
            }
            Call::CheckpointsDelete { reference, .. } => {
                match result {
                    Ok(_) => self.st.notices.push(format!("Deleted checkpoint {reference}.")),
                    Err(e) => self.err(&format!("Deleting {reference} failed"), e),
                }
                self.load_screen();
            }
            Call::SessionsCreate(_) => {
                match result.and_then(decode::<SessionCreated>) {
                    Ok(s) => {
                        self.st.notices.push(format!("Created session {}.", s.reference));
                        self.st.sessions.new_name.clear();
                        self.st.sessions.new_note.clear();
                        self.st.sessions.new_process.clear();
                        self.handle(Msg::LoadSessionSubject(s.reference));
                    }
                    Err(e) => self.err("Creating the session failed", e),
                }
                self.load_screen();
            }
            Call::SessionsUpdate(u) => {
                match result {
                    Ok(_) => {
                        if self.st.sessions.selected.as_deref() == Some(&u.reference) {
                            self.handle(Msg::LoadSessionSubject(u.reference.clone()));
                        }
                    }
                    Err(e) => self.err(&format!("Changing session {} failed", u.reference), e),
                }
                self.load_screen();
            }
            Call::SessionsDelete { reference, .. } => {
                match result {
                    Ok(_) => {
                        self.st.notices.push(format!("Deleted session {reference}; its revisions are kept."));
                        if self.st.sessions.selected.as_deref() == Some(&reference) {
                            self.st.sessions.selected = None;
                            self.st.sessions.subject = None;
                        }
                    }
                    Err(e) => self.err(&format!("Deleting session {reference} failed"), e),
                }
                self.load_screen();
            }
            Call::ProposalsDismiss { id: n, .. } => {
                if let Err(e) = result {
                    self.err(&format!("Dismissing proposal {n} failed"), e);
                }
                self.load_screen();
            }
            Call::ExperimentsList { .. } => match result.and_then(decode::<Experiments>) {
                Ok(x) => {
                    self.st.experiments.list = Some(x.experiments);
                    self.st.experiments.error = None;
                }
                Err(e) => self.st.experiments.error = Some(e.to_string()),
            },
            Call::ExperimentsNew { .. } => {
                let r = result.and_then(decode::<ExperimentCreated>);
                match (&mut self.st.new_experiment, r) {
                    (Some(f), Ok(x)) => {
                        f.busy = false;
                        let mut lines = vec![format!("Created experiment {} in {}.", x.experiment.name, x.experiment.dir)];
                        lines.extend(x.lines);
                        f.result = Some(lines);
                    }
                    (Some(f), Err(e)) => {
                        f.busy = false;
                        f.error = Some(e.to_string());
                    }
                    (None, Ok(x)) => self.st.notices.push(format!("Created experiment {}.", x.experiment.name)),
                    (None, Err(e)) => self.err("Creating the experiment failed", e),
                }
                self.send(Call::WorkspacesList);
                self.load_screen();
            }
            Call::ExperimentsCompare { .. } => match result.and_then(decode::<Comparison>) {
                Ok(c) => self.st.experiments.comparison = Some(c),
                Err(e) => self.st.experiments.error = Some(e.to_string()),
            },
            Call::ExperimentsDiscard { name, .. } => {
                match result.and_then(decode::<Lines>) {
                    Ok(l) => {
                        let mut lines = vec![format!("Discarded experiment {name}.")];
                        lines.extend(l.lines);
                        self.st.experiments.discarded = Some(lines);
                        self.st.experiments.compare_with.remove(&name);
                    }
                    Err(e) => self.err(&format!("Discarding {name} failed"), e),
                }
                self.send(Call::WorkspacesList);
                self.load_screen();
            }
            Call::Coverage { .. } => match result.and_then(decode::<CoverageReport>) {
                Ok(c) => self.st.coverage.coverage = Some(c),
                Err(e) => self.st.coverage.error = Some(e.to_string()),
            },
            Call::Privacy { .. } => match result.and_then(decode::<Privacy>) {
                Ok(p) => self.st.coverage.privacy = Some(p),
                Err(e) => self.st.coverage.error = Some(e.to_string()),
            },
            Call::PrivacySet { .. } => {
                if let Err(e) = result {
                    self.err("Changing the privacy setting failed", e);
                }
                self.load_screen();
            }
            Call::IntegrationsList { .. } => match result.and_then(decode::<Integrations>) {
                Ok(i) => self.st.coverage.integrations = Some(i),
                Err(e) => self.st.coverage.error = Some(e.to_string()),
            },
            Call::ForgetPreview { path, .. } => match result.and_then(decode::<ForgetPreview>) {
                Ok(p) => {
                    self.st.coverage.forget_preview = Some((path, p));
                    self.st.coverage.forgotten = None;
                }
                Err(e) => self.err("Previewing forget failed", e),
            },
            Call::Forget { path, .. } => {
                match result.and_then(decode::<Forgotten>) {
                    Ok(f) => {
                        self.st.coverage.forgotten = Some(f);
                        self.st.coverage.forget_preview = None;
                        self.st.notices.push(format!("Forgot the history of {path}."));
                    }
                    Err(e) => self.err(&format!("Forgetting {path} failed"), e),
                }
                self.load_screen();
            }
        }
    }

    /// Ends the server.
    pub fn stop(&mut self) {
        if let Some(mut c) = self.client.take() {
            c.stop();
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The preview kind for a proposal's ref: checkpoints and revisions are
/// restored; sessions, groups and restorations are undone.
pub fn proposal_kind(reference: &str) -> RestoreKind {
    match reference.chars().next() {
        Some('c') | Some('v') => RestoreKind::Restore,
        _ => RestoreKind::Undo,
    }
}
