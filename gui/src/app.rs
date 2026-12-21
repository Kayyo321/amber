//! The interface's state, the requests it sends and what it does with the
//! answers. Rendering is in `ui/`; it reads [`State`] and returns [`Msg`]s.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

use serde_json::Value;

use crate::client::{Client, Event, find_amber};
use crate::launch::{CaptureJob, GitSide, Launcher, MountJob, StepState, StepsJob, git_text};
use crate::protocol::*;

/// The screens of the main navigation (section 7.1 of the requirements).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Screen {
    Workspaces,
    Overview,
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
    pub const ALL: [Screen; 10] = [
        Screen::Workspaces,
        Screen::Overview,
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
            Screen::Overview => "Overview",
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
    /// Open a folder with a given command, such as an experiment's
    /// preferred application.
    OpenWith { command: String, folder: String },
    Restart,
    DismissError(usize),
    DismissNotice(usize),
    StatusMore,
    LoadSessionSubject(String),
    /// Send the timeline filter's fields as `filter`.
    ApplyFilter,
    ClearFilter,
    /// Preview, with the user's files chosen and every other file kept.
    OpenPreviewSelect(PreviewRequest, Vec<String>),
    /// Preview the shown restore again with only these hunks.
    PreviewHunks(Vec<u64>),
    /// The three-way view of one file of the shown preview.
    OpenDetail(String),
    CloseDetail,
    /// A diff in the review: a revision's own change.
    ReviewRevision { reference: String, path: String },
    /// A diff in the review between two ENDs.
    ReviewCompare { path: String, from: End, to: End, title: String },
    LoadRevisions,
    OpenExport { workspace: String, reference: String, format: Format, suggested: String },
    GitStatus,
    HistoryCompare { from: End, to: End, title: String },
    /// Compare Git's version of the history's file with `to`.
    HistoryGit { side: GitSide, to: End, title: String },
    /// Open the new-experiment form, starting from a checkpoint or now.
    NewExperiment { from: Option<String>, note: Option<String> },
    CreateExperiment,
    KeepExperiment(String),
    LoadCheckpointsFor(String),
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
    /// What is compared, in words: a ref, or "FROM to TO".
    pub reference: String,
    /// Where each side comes from, said plainly (Amber's record, Git's output).
    pub sources: Vec<String>,
    /// The request whose answer this view waits for.
    pub request: Option<u64>,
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
    /// What an undo would do now: Amber's preview of the same ref.
    pub recovery: Option<Result<Preview, String>>,
    pub recovery_request: Option<PreviewRequest>,
    pub revisions: Option<Result<Vec<Revision>, String>>,
    pub checkpoints: Vec<Checkpoint>,
    /// The checkpoint chosen to compare with.
    pub checkpoint: Option<String>,
    /// For an experiment's review: the workspace it imports into.
    pub import_into: Option<String>,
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
    /// Files the user chose before the preview; the others are kept.
    pub preselect: Option<BTreeSet<String>>,
    /// Hunks ticked for a partial restore of a revision.
    pub hunk_pick: BTreeSet<u64>,
    /// The user's own text per file, seen in full and confirmed.
    pub edited: BTreeMap<String, String>,
    pub detail: Option<DetailView>,
}

/// The three-way view of one file of a preview, and the editor.
#[derive(Clone, Debug, Default)]
pub struct DetailView {
    pub path: String,
    pub request: Option<u64>,
    pub detail: Option<Detail>,
    pub error: Option<String>,
    pub editor: Option<Editor>,
}

#[derive(Clone, Debug, Default)]
pub struct Editor {
    pub text: String,
    /// The user confirmed keeping conflict marker lines.
    pub allow_markers: bool,
    /// The full text is shown for the last confirmation.
    pub reviewing: bool,
}

/// Lines of `text` that are conflict markers.
pub fn marker_lines(text: &str) -> Vec<usize> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| l.starts_with("<<<<<<<") || l.starts_with("=======") || l.starts_with(">>>>>>>"))
        .map(|(i, _)| i + 1)
        .collect()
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
            preselect: None,
            hunk_pick: BTreeSet::new(),
            edited: BTreeMap::new(),
            detail: None,
        }
    }

    /// The files that the chosen choices would change.
    pub fn changing(&self) -> usize {
        self.choices
            .iter()
            .filter(|(path, c)| match c {
                Choice::Keep | Choice::Other(_) => false,
                // Without text the user confirmed, the file is kept.
                Choice::Edited => self.edited.contains_key(*path),
                _ => true,
            })
            .count()
    }

    /// A checkbox edits a draft. Only a new server preview can change the token's scope.
    pub fn hunks_changed(&self) -> bool {
        !self.hunk_pick.iter().eq(self.request.hunks.iter().flatten())
    }

    /// The `apply` request for the current choices.
    pub fn apply_request(&self) -> Option<ApplyRequest> {
        if self.hunks_changed() || self.changing() == 0 { return None; }
        let p = self.preview.as_ref()?;
        let mut a = ApplyRequest {
            preview: self.request.clone(),
            token: p.token.clone(),
            select: vec![],
            earlier: vec![],
            theirs: vec![],
            keep: vec![],
            edited: BTreeMap::new(),
        };
        for f in &p.files {
            match self.choices.get(&f.path).unwrap_or(&f.default) {
                Choice::Keep => a.keep.push(f.path.clone()),
                Choice::Apply => a.select.push(f.path.clone()),
                Choice::Earlier => a.earlier.push(f.path.clone()),
                Choice::Theirs => a.theirs.push(f.path.clone()),
                Choice::Edited => match self.edited.get(&f.path) {
                    Some(t) => {
                        a.edited.insert(f.path.clone(), t.clone());
                    }
                    // No confirmed text: the file is left as it is.
                    None => a.keep.push(f.path.clone()),
                },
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

#[derive(Default)]
pub struct HistoryView {
    pub input: String,
    pub path: Option<String>,
    pub revisions: Option<Vec<Revision>>,
    pub error: Option<String>,
    pub diff: Option<DiffView>,
    pub mode: DiffMode,
    pub limit: u64,
    /// Continue under the names the file was renamed from.
    pub follow: bool,
    /// The revision chosen for comparing and exporting.
    pub selected: Option<String>,
    /// Another revision to compare the chosen one with.
    pub other: Option<String>,
    /// Git's version being read, and what it is compared with.
    pub git: Option<(CaptureJob, GitSide, End, String)>,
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

#[derive(Default)]
pub struct NewExperimentForm {
    pub name: String,
    /// The workspace it copies.
    pub source: String,
    /// The starting checkpoint; none means the files as they are now.
    pub from: Option<String>,
    /// Why the starting point was chosen, said plainly.
    pub from_note: Option<String>,
    pub checkpoints: Option<Vec<Checkpoint>>,
    pub worktree: bool,
    pub overlay: bool,
    pub dir: String,
    pub mountpoint: String,
    pub application: String,
    pub picker: Option<crate::ui::picker::Picker>,
    /// `git worktree add`, shown, then run before the experiment is made.
    pub worktree_job: Option<StepsJob>,
    pub pending: Option<NewExperiment>,
    pub result: Option<Vec<String>>,
    pub error: Option<String>,
    pub busy: bool,
}

/// Writing a version or a patch to a file outside every workspace.
#[derive(Clone, Debug, Default)]
pub struct ExportForm {
    pub workspace: String,
    pub reference: String,
    pub format: Format,
    pub to: String,
    pub picker: Option<crate::ui::picker::Picker>,
    pub busy: bool,
    pub result: Option<Exported>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct OverviewView {
    pub overview: Option<Overview>,
    pub error: Option<String>,
    pub show_exclusions: bool,
    /// `git status` as Git printed it.
    pub git: Option<CaptureJob>,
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

/// The timeline's filter form. `text` searches the entries shown; every
/// other field is sent as `filter` and the server selects.
#[derive(Clone, Debug, Default)]
pub struct TimelineFilter {
    pub open: bool,
    pub text: String,
    pub participant: Option<String>,
    pub application: String,
    pub session: String,
    pub path: String,
    pub change: Option<ChangeKind>,
    pub confidence: Option<Confidence>,
    pub coverage: Option<Coverage>,
    pub result: Option<String>,
    pub branch: Option<String>,
    pub from: String,
    pub to: String,
    /// The filter last sent.
    pub applied: Filter,
    /// A time range picked on the timeline: (WHEN, shown text).
    pub range_from: Option<(String, String)>,
    pub range_to: Option<(String, String)>,
    pub range_name: String,
}

impl TimelineFilter {
    pub fn form(&self) -> Filter {
        let o = |s: &str| {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        };
        Filter {
            participant: self.participant.clone(),
            application: o(&self.application),
            session: o(&self.session),
            path: (!self.path.is_empty()).then(|| self.path.clone()),
            change: self.change.clone(),
            confidence: self.confidence.clone(),
            coverage: self.coverage.clone(),
            result: self.result.clone(),
            branch: self.branch.clone(),
            from: o(&self.from),
            to: o(&self.to),
        }
    }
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
    pub overview: OverviewView,
    pub export: Option<ExportForm>,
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
                overview: OverviewView::default(),
                export: None,
                review: None,
                preview: None,
                applied: None,
                history: HistoryView { limit: 200, follow: true, ..Default::default() },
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
        let message = format!("{what}: {e}");
        if !self.st.errors.contains(&message) { self.st.errors.push(message); }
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
                Event::Unmatched(e) => {
                    // Protocol 1 answers lines in order. A parse error (including an
                    // oversized request) has a null id and still consumes one request.
                    if let Some(id) = self.pending.keys().copied().min()
                        && let Some(call) = self.pending.remove(&id)
                    {
                        self.st.busy = self.st.busy.saturating_sub(1);
                        self.on_reply(id, call, Err(e));
                    } else {
                        self.err("The server reported an error", e);
                    }
                }
                Event::Exited { status } => {
                    let tail = self.st.server_stderr.trim().to_string();
                    self.st.conn = Conn::Down {
                        why: if tail.is_empty() {
                            format!("amber client {status}.")
                        } else {
                            format!("amber client {status}. Its last output:\n{tail}")
                        },
                    };
                    self.clear_workspace_views();
                    self.st.new_experiment = None;
                    self.st.add_workspace = None;
                    self.st.export = None;
                    self.st.workspaces = None;
                    self.pending.clear();
                    self.st.busy = 0;
                    self.client = None;
                }
            }
        }
        for job in self.st.mounts.values_mut() {
            job.poll();
        }
        self.poll_jobs();
        self.st.launch_log = self.launcher.log_lines();
        if self.ready() && now - self.last_poll >= REFRESH_EVERY {
            self.last_poll = now;
            self.refresh_quietly();
        }
    }

    /// Acts on Git commands that ended.
    fn poll_jobs(&mut self) {
        // Git's version of a file, read for a comparison.
        if let Some((job, side, _, _)) = &self.st.history.git
            && let Some(c) = job.result()
        {
            let side = *side;
            let Some((_, _, to, title)) = self.st.history.git.take() else { return };
            self.settle = 8;
            match git_text(&c) {
                Ok(text) => self.handle(Msg::HistoryCompare { from: End::Text(text), to, title }),
                Err(why) => {
                    let path = self.st.history.path.clone().unwrap_or_default();
                    self.st.history.diff = Some(DiffView {
                        path,
                        reference: title,
                        error: Some(format!("{} can't be compared here: {why}.", side.words())),
                        ..Default::default()
                    });
                }
            }
        }
        // The worktree for a new experiment: when it was made, make the
        // experiment in it.
        if let Some(f) = &mut self.st.new_experiment
            && let Some(job) = &f.worktree_job
            && job.finished()
        {
            let steps = job.snapshot();
            f.worktree_job = None;
            self.settle = 8;
            let ok = steps.iter().all(|s| matches!(s.state, StepState::Done { ok: true, .. }));
            if ok {
                if let Some(x) = f.pending.take() {
                    self.send(Call::ExperimentsNew(x));
                }
            } else {
                f.busy = false;
                f.pending = None;
                let out: Vec<String> = steps
                    .iter()
                    .filter_map(|s| match &s.state {
                        StepState::Done { ok: false, status, output } => {
                            Some(format!("{} ({status})\n{}", s.argv.display(), output.trim()))
                        }
                        _ => None,
                    })
                    .collect();
                f.error = Some(format!("Git didn't make the worktree, so no experiment was created:\n{}", out.join("\n")));
            }
        }
    }

    /// The timeline request for the current screen: the Activity screen
    /// sends the filter; the others list everything.
    fn status_call(&self, ws: String) -> Call {
        let filter = if self.st.screen == Screen::Activity && !self.st.filter.applied.is_empty() {
            Some(self.st.filter.applied.clone())
        } else {
            None
        };
        Call::Status { workspace: ws, days: None, limit: Some(if self.st.screen == Screen::Overview { 3 } else { self.st.status_limit }), filter }
    }

    /// Refreshes the workspace list and the timeline without disturbing
    /// what the user is doing; skipped while the server is busy.
    fn refresh_quietly(&mut self) {
        if self.st.busy > 0 {
            return;
        }
        self.send(Call::WorkspacesList);
        if matches!(self.st.screen, Screen::Activity | Screen::Overview)
            && self.st.review.is_none()
            && let Some(ws) = self.st.current.clone()
        {
            if self.st.screen == Screen::Overview {
                self.send(Call::Overview { workspace: ws.clone() });
            }
            let c = self.status_call(ws);
            self.send(c);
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
            Screen::Overview => {
                self.send(self.status_call(ws.clone()));
                self.send(Call::Overview { workspace: ws });
            }
            Screen::Activity => {
                let c = self.status_call(ws.clone());
                self.send(c);
                // The branches and participants the filter offers.
                self.send(Call::Overview { workspace: ws.clone() });
                self.send(Call::IntegrationsList { workspace: ws });
            }
            Screen::Sessions => {
                let c = self.status_call(ws);
                self.send(c);
            }
            Screen::FileHistory => {
                self.send(Call::CheckpointsList { workspace: ws.clone() });
                if let Some(p) = self.st.history.path.clone() {
                    self.send(Call::History {
                        workspace: ws,
                        path: p,
                        limit: Some(self.st.history.limit),
                        follow: self.st.history.follow,
                    });
                }
            }
            Screen::Checkpoints => {
                self.send(Call::CheckpointsList { workspace: ws });
            }
            Screen::Experiments => {
                self.send(Call::ExperimentsList { workspace: ws });
            }
            Screen::Recovery => {
                let c = self.status_call(ws.clone());
                self.send(c);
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
        st.applied = None;
        st.confirm = None;
        st.preview = None;
        st.review = None;
        st.history = HistoryView { limit: st.history.limit, follow: st.history.follow, ..Default::default() };
        st.overview = OverviewView::default();
        st.filter = TimelineFilter::default();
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
                self.st.review = None;
                self.st.applied = None;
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
                if self.st.screen != screen {
                    self.st.status = None;
                    self.st.status_error = None;
                }
                self.st.applied = None;
                self.st.screen = screen;
                self.st.review = None;
                self.load_screen();
            }
            Msg::Refresh => {
                if let Some(r) = &self.st.review {
                    let call = Call::Subject { workspace: r.workspace.clone(), reference: r.reference.clone() };
                    let recovery = r.recovery_request.clone();
                    self.send(call);
                    if let Some(request) = recovery { self.send(Call::Preview(request)); }
                }
                self.load_screen();
            }
            Msg::OpenReview { workspace, reference, actions, compare } => {
                let import_into = if reference == "experiment" {
                    self.st
                        .workspaces
                        .as_ref()
                        .and_then(|l| l.iter().find(|w| w.name == workspace))
                        .and_then(|w| w.experiment_of.clone())
                } else {
                    None
                };
                // What an undo would do now, from Amber's own preview of the
                // same ref. Nothing is applied by asking.
                let recovery_request = (actions.contains(&Action::Undo)
                    && matches!(reference.chars().next(), Some('s') | Some('g')))
                .then(|| PreviewRequest::new(&workspace, RestoreKind::Undo, &reference));
                self.st.review = Some(Review {
                    workspace: workspace.clone(),
                    reference: reference.clone(),
                    actions,
                    compare,
                    recovery_request: recovery_request.clone(),
                    import_into,
                    ..Default::default()
                });
                self.send(Call::Subject { workspace: workspace.clone(), reference });
                if let Some(r) = recovery_request {
                    self.send(Call::Preview(r));
                }
                self.send(Call::CheckpointsList { workspace });
            }
            Msg::LoadRevisions => {
                if let Some(r) = &mut self.st.review {
                    r.revisions = None;
                    let c = Call::Revisions { workspace: r.workspace.clone(), reference: r.reference.clone() };
                    self.send(c);
                }
            }
            Msg::ReviewRevision { reference, path } => {
                let Some(r) = &self.st.review else { return };
                let call = Call::Diff { workspace: r.workspace.clone(), reference: reference.clone(), path: path.clone() };
                let id = self.send(call);
                if let Some(r) = &mut self.st.review {
                    r.diff = Some(DiffView {
                        path,
                        reference: format!("{reference}, one change"),
                        sources: vec!["Both sides are Amber's record of this revision.".into()],
                        request: id,
                        loading: true,
                        ..Default::default()
                    });
                }
            }
            Msg::ReviewCompare { path, from, to, title } => {
                let Some(r) = &self.st.review else { return };
                let call = Call::Compare { workspace: r.workspace.clone(), path: path.clone(), from, to };
                let id = self.send(call);
                if let Some(r) = &mut self.st.review {
                    r.diff = Some(DiffView {
                        path,
                        reference: title,
                        sources: vec!["Both sides are Amber's record; the comparison is Amber's.".into()],
                        request: id,
                        loading: true,
                        ..Default::default()
                    });
                }
            }
            Msg::CloseReview => self.st.review = None,
            Msg::OpenDiff { path } => {
                let Some(r) = &self.st.review else { return };
                let call = Call::Diff { workspace: r.workspace.clone(), reference: r.reference.clone(), path: path.clone() };
                let id = self.send(call);
                if let Some(r) = &mut self.st.review {
                    r.diff = Some(DiffView {
                        path,
                        reference: r.reference.clone(),
                        request: id,
                        loading: true,
                        ..Default::default()
                    });
                }
            }
            Msg::OpenPreview(req) => {
                self.st.applied = None;
                self.st.preview = Some(PreviewState::new(req.clone()));
                self.send(Call::Preview(req));
            }
            Msg::OpenPreviewSelect(req, paths) => {
                self.st.applied = None;
                let mut p = PreviewState::new(req.clone());
                p.preselect = Some(paths.into_iter().collect());
                self.st.preview = Some(p);
                self.send(Call::Preview(req));
            }
            Msg::PreviewHunks(hunks) => {
                let Some(p) = &self.st.preview else { return };
                let mut req = p.request.clone();
                let Some(preview) = &p.preview else { return };
                req.hunks = (!hunks.is_empty()).then(|| hunks.clone());
                req.base_token = req.hunks.as_ref().map(|_| {
                    p.request.base_token.clone().unwrap_or_else(|| preview.token.clone())
                });
                self.handle(Msg::OpenPreview(req));
                // The new plan lists every hunk again, numbered as before:
                // the ones it takes stay ticked.
                if let Some(p) = &mut self.st.preview {
                    p.hunk_pick = hunks.into_iter().collect();
                }
            }
            Msg::OpenDetail(path) => {
                let Some(p) = &self.st.preview else { return };
                let Some(preview) = &p.preview else { return };
                let call = Call::PreviewFile { request: p.request.clone(), path: path.clone(), token: preview.token.clone() };
                let id = self.send(call);
                if let Some(p) = &mut self.st.preview {
                    p.detail = Some(DetailView { path, request: id, ..Default::default() });
                }
            }
            Msg::CloseDetail => {
                if let Some(p) = &mut self.st.preview {
                    p.detail = None;
                }
            }
            Msg::ApplyFilter => {
                self.st.filter.applied = self.st.filter.form();
                self.load_screen();
            }
            Msg::ClearFilter => {
                let text = std::mem::take(&mut self.st.filter.text);
                self.st.filter = TimelineFilter { open: true, text, ..Default::default() };
                self.load_screen();
            }
            Msg::OpenExport { workspace, reference, format, suggested } => {
                self.st.export = Some(ExportForm { workspace, reference, format, to: suggested, ..Default::default() });
            }
            Msg::GitStatus => {
                let Some(w) = self.st.current_workspace().cloned() else { return };
                let job = self.launcher.capture(Launcher::git_status_argv(&w.backing));
                self.st.overview.git = Some(job);
            }
            Msg::HistoryCompare { from, to, title } => {
                let Some(path) = self.st.history.path.clone() else { return };
                let Some(ws) = self.st.current.clone() else { return };
                let mut sources = vec![];
                for (side, e) in [("Left", &from), ("Right", &to)] {
                    sources.push(match e {
                        End::Text(_) => format!("{side}: Git's output (git show), not Amber's record."),
                        End::Named(n) if n == "current" => format!("{side}: the file now, as Amber reads it."),
                        End::Named(n) => format!("{side}: Amber's record ({n})."),
                    });
                }
                let id = self.send(Call::Compare { workspace: ws, path: path.clone(), from, to });
                self.st.history.diff = Some(DiffView {
                    path,
                    reference: title,
                    sources,
                    request: id,
                    loading: true,
                    ..Default::default()
                });
            }
            Msg::HistoryGit { side, to, title } => {
                let Some(path) = self.st.history.path.clone() else { return };
                let Some(w) = self.st.current_workspace().cloned() else { return };
                let job = self.launcher.capture(Launcher::git_show_argv(&w.backing, side, &path));
                self.st.history.diff = Some(DiffView {
                    path,
                    reference: title.clone(),
                    loading: true,
                    ..Default::default()
                });
                self.st.history.git = Some((job, side, to, title));
                self.poll_jobs();
            }
            Msg::NewExperiment { from, note } => {
                let source = self
                    .st
                    .current_workspace()
                    .map(|w| w.experiment_of.clone().unwrap_or(w.name.clone()))
                    .unwrap_or_default();
                self.st.new_experiment = Some(NewExperimentForm {
                    source: source.clone(),
                    from,
                    from_note: note,
                    ..Default::default()
                });
                self.handle(Msg::LoadCheckpointsFor(source));
            }
            Msg::LoadCheckpointsFor(ws) => {
                if let Some(f) = &mut self.st.new_experiment {
                    f.checkpoints = None;
                }
                self.send(Call::CheckpointsList { workspace: ws });
            }
            Msg::CreateExperiment => self.create_experiment(),
            Msg::KeepExperiment(name) => {
                self.st.review = None;
                self.st.notices.push(format!("Kept experiment {name} as it is; nothing changed."));
            }
            Msg::ClosePreview => {
                if !self.st.preview.as_ref().is_some_and(|p| p.applying) { self.st.preview = None; }
            }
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
                if let Some(review) = &self.st.review && self.st.current.as_ref() != Some(&review.workspace) {
                    self.st.current = Some(review.workspace.clone());
                    self.clear_workspace_views();
                }
                self.st.screen = Screen::FileHistory;
                self.st.review = None;
                let h = &mut self.st.history;
                h.input = path.clone();
                h.path = Some(path.clone());
                h.revisions = None;
                h.error = None;
                h.diff = None;
                h.selected = None;
                h.other = None;
                h.git = None;
                self.load_screen();
            }
            Msg::HistoryDiff { reference } => {
                let Some(path) = self.st.history.path.clone() else { return };
                let Some(ws) = self.st.current.clone() else { return };
                // A revision recorded under an earlier name is asked for
                // under that name.
                let rpath = self
                    .st
                    .history
                    .revisions
                    .as_ref()
                    .and_then(|l| l.iter().find(|r| r.reference == reference))
                    .and_then(|r| r.path.clone())
                    .unwrap_or(path);
                let id = self.send(Call::Diff { workspace: ws, reference: reference.clone(), path: rpath.clone() });
                self.st.history.selected = Some(reference.clone());
                self.st.history.diff = Some(DiffView {
                    path: rpath,
                    reference: format!("{reference}, its own change"),
                    sources: vec!["Both sides are Amber's record of this revision.".into()],
                    request: id,
                    loading: true,
                    ..Default::default()
                });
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
            Msg::OpenWith { command, folder } => match self.launcher.open_folder(&command, &folder) {
                Ok(cmd) => self.st.notices.push(format!("Started: {cmd}")),
                Err(e) => self.st.errors.push(e),
            },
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
        // Workspaces can change while requests are in flight. Never populate the new
        // workspace's controls (especially Forget) from the old workspace's data.
        match &call {
            Call::RestoresList { workspace }
            | Call::History { workspace, .. }
            | Call::ExperimentsList { workspace }
            | Call::ExperimentsCompare { workspace, .. }
            | Call::Coverage { workspace }
            | Call::Privacy { workspace }
            | Call::IntegrationsList { workspace }
            | Call::ForgetPreview { workspace, .. }
                if self.st.current.as_ref() != Some(workspace) => return,
            _ => {}
        }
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
                    let selecting = self.st.current.is_none();
                    if selecting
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
                    if selecting && self.st.current.is_some() && self.st.screen.per_workspace() {
                        self.load_screen();
                    }
                }
                Err(e) => {
                    self.st.workspaces = None;
                    self.err("Listing workspaces failed", e);
                }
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
            Call::Status { ref workspace, .. } => {
                if self.st.current.as_ref() != Some(workspace) || self.status_call(workspace.clone()) != call {
                    return;
                }
                match result.and_then(decode::<Status>) {
                    Ok(s) => {
                        self.st.status = Some(s);
                        self.st.status_error = None;
                    }
                    Err(e) => { self.st.status = None; self.st.status_error = Some(e.to_string()); }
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
            Call::Diff { .. } | Call::Compare { .. } => {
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
                    if d.request == Some(id) {
                        d.loading = false;
                        match &r {
                            Ok(x) => d.diff = Some(x.clone()),
                            Err(e) => d.error = Some(e.to_string()),
                        }
                    }
                }
            }
            Call::Overview { workspace } => {
                if self.st.current.as_deref() != Some(&workspace) {
                    return;
                }
                match result.and_then(decode::<Overview>) {
                    Ok(o) => {
                        self.st.overview.overview = Some(o);
                        self.st.overview.error = None;
                    }
                    Err(e) => { self.st.overview.overview = None; self.st.overview.error = Some(e.to_string()); }
                }
            }
            Call::Revisions { workspace, reference } => {
                if let Some(rv) = &mut self.st.review
                    && rv.workspace == workspace
                    && rv.reference == reference
                {
                    rv.revisions = Some(result.and_then(decode::<History>).map(|h| h.revisions).map_err(|e| e.to_string()));
                }
            }
            Call::Export { reference, .. } => {
                let r = result.and_then(decode::<Exported>);
                match &mut self.st.export {
                    Some(f) if f.reference == reference => {
                        f.busy = false;
                        match r {
                            Ok(x) => {
                                f.result = Some(x);
                                f.error = None;
                            }
                            Err(e) => f.error = Some(e.to_string()),
                        }
                    }
                    _ => {
                        if let Err(e) = r {
                            self.err(&format!("Exporting {reference} failed"), e);
                        }
                    }
                }
            }
            Call::PreviewFile { .. } => {
                let Some(p) = &mut self.st.preview else { return };
                let Some(d) = &mut p.detail else { return };
                if d.request != Some(id) {
                    return;
                }
                match result.and_then(decode::<Detail>) {
                    Ok(x) => d.detail = Some(x),
                    Err(e) => d.error = Some(e.to_string()),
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
                let r = result.and_then(decode::<Preview>);
                if let Some(rv) = &mut self.st.review
                    && rv.recovery_request.as_ref() == Some(&req)
                {
                    rv.recovery = Some(r.clone().map_err(|e| e.to_string()));
                }
                let Some(p) = &mut self.st.preview else { return };
                if p.request != req {
                    return;
                }
                match r {
                    Ok(pv) => {
                        p.choices = pv
                            .files
                            .iter()
                            .map(|f| {
                                let c = match &p.preselect {
                                    // The user chose these files before the
                                    // preview: each takes "apply" where the
                                    // server offers it; every other file is kept.
                                    Some(sel) if sel.contains(&f.path) && f.choices.contains(&Choice::Apply) => Choice::Apply,
                                    Some(sel) if sel.contains(&f.path) => f.default.clone(),
                                    Some(_) => Choice::Keep,
                                    None => f.default.clone(),
                                };
                                (f.path.clone(), c)
                            })
                            .collect();
                        p.preview = Some(pv);
                        p.error = None;
                        p.edited.clear();
                    }
                    Err(e) if e.code == ErrorCode::Stale && req.base_token.is_some() => {
                        p.stale = Some(e.message);
                        p.request.hunks = None;
                        p.request.base_token = None;
                        p.hunk_pick.clear();
                        let whole = p.request.clone();
                        self.send(Call::Preview(whole));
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
                                let recovery = r.recovery_request.clone();
                                self.send(c);
                                if let Some(request) = recovery { self.send(Call::Preview(request)); }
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
                        p.request.hunks = None;
                        p.request.base_token = None;
                        p.hunk_pick.clear();
                        p.detail = None;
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
            Call::CheckpointsList { workspace } => {
                let r = result.and_then(decode::<Checkpoints>);
                if let Some(review) = &mut self.st.review && review.workspace == workspace {
                    review.checkpoints = r.as_ref().map(|c| c.checkpoints.clone()).unwrap_or_default();
                }
                if let Some(f) = &mut self.st.new_experiment
                    && f.source == workspace
                {
                    f.checkpoints = Some(r.as_ref().map(|c| c.checkpoints.clone()).unwrap_or_default());
                }
                if self.st.current.as_deref() != Some(&workspace) {
                    return;
                }
                match r {
                    Ok(c) => {
                        self.st.checkpoints.list = Some(c.checkpoints);
                        self.st.checkpoints.error = None;
                    }
                    Err(e) => self.st.checkpoints.error = Some(e.to_string()),
                }
            }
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
            Call::ExperimentsNew(_) => {
                let r = result.and_then(decode::<ExperimentCreated>);
                match (&mut self.st.new_experiment, r) {
                    (Some(f), Ok(x)) => {
                        f.busy = false;
                        let mut lines = vec![format!("Created experiment {} in {}.", x.experiment.name, x.experiment.dir)];
                        if let Some(c) = &x.experiment.started {
                            lines.push(format!("Started {}.", c.text));
                        }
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
                        if self.st.review.as_ref().is_some_and(|rv| rv.workspace == name) {
                            self.st.review = None;
                        }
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

    /// Makes the experiment the form describes: with a worktree, Git makes
    /// it first (the form showed the command), then Amber registers it.
    fn create_experiment(&mut self) {
        let Some(f) = &mut self.st.new_experiment else { return };
        if f.busy {
            return;
        }
        let o = |s: &str| {
            let t = s.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        };
        let x = NewExperiment {
            workspace: f.source.clone(),
            name: f.name.trim().to_string(),
            dir: (!f.dir.is_empty()).then(|| f.dir.clone()),
            mountpoint: (!f.mountpoint.is_empty()).then(|| f.mountpoint.clone()),
            from: f.from.clone(),
            overlay: f.worktree && f.overlay,
            application: o(&f.application),
        };
        f.error = None;
        f.busy = true;
        if f.worktree {
            let backing = self
                .st
                .workspaces
                .as_ref()
                .and_then(|l| l.iter().find(|w| w.name == x.workspace))
                .map(|w| w.backing.clone());
            let (Some(backing), Some(dir)) = (backing, x.dir.clone()) else {
                f.busy = false;
                f.error = Some("A worktree needs the source workspace's folder and a folder for the worktree.".into());
                return;
            };
            let mut job = Launcher::plan_steps("Make a Git worktree", vec![Launcher::worktree_argv(&backing, &dir)]);
            f.pending = Some(x);
            self.launcher.start_steps(&mut job);
            f.worktree_job = Some(job);
            self.poll_jobs();
        } else {
            self.send(Call::ExperimentsNew(x));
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
