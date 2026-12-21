//! Types of Amber client protocol 1 (`docs/client-protocol.md`).
//!
//! These mirror the document field by field. Unknown fields are ignored, and
//! an enumerated value that the document doesn't name is kept as `Other(text)`
//! so that it can be shown as given; it is never mapped to a known value.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The only protocol version this client speaks.
pub const PROTOCOL: u64 = 1;

/// Declares a string-valued enumeration with a fallback for values the
/// document doesn't list.
macro_rules! text_enum {
    ($(#[$m:meta])* $name:ident { $($var:ident = $text:literal),* $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $($var,)*
            /// A value this client doesn't know, kept verbatim.
            Other(String),
        }

        impl $name {
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$var => $text,)*
                    Self::Other(s) => s,
                }
            }
        }

        impl From<String> for $name {
            fn from(s: String) -> Self {
                match s.as_str() {
                    $($text => Self::$var,)*
                    _ => Self::Other(s),
                }
            }
        }

        impl From<&str> for $name {
            fn from(s: &str) -> Self {
                Self::from(s.to_owned())
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Ok(Self::from(String::deserialize(d)?))
            }
        }
    };
}

text_enum!(
    /// `coverage::protection`'s answer for a workspace.
    Protection { Protected = "protected", Degraded = "degraded", Inactive = "inactive" }
);
text_enum!(Confidence {
    Confirmed = "confirmed",
    Observed = "observed",
    Mixed = "mixed",
    Unattributed = "unattributed",
});
text_enum!(Coverage { Complete = "complete", Partial = "partial", None = "none" });
text_enum!(Action { Review = "review", Diff = "diff", Undo = "undo", Restore = "restore" });
text_enum!(EntryKind {
    Session = "session",
    Group = "group",
    Checkpoint = "checkpoint",
    Restoration = "restoration",
    External = "external",
    FirstRecord = "first-record",
    Result = "result",
    Gap = "gap",
    Revision = "revision",
    Experiment = "experiment",
});
text_enum!(ChangeKind { Created = "created", Modified = "modified", Deleted = "deleted", Renamed = "renamed" });
text_enum!(Format { Content = "content", Patch = "patch" });

#[allow(clippy::derivable_impls)] // the enum comes from a macro
impl Default for Format {
    fn default() -> Self {
        Format::Content
    }
}
text_enum!(SideState { Absent = "absent", Present = "present", Unknown = "unknown" });
text_enum!(LineKind { Context = " ", Removed = "-", Added = "+" });
text_enum!(Decision {
    Exact = "exact",
    Review = "review",
    Merged = "merged",
    Conflict = "conflict",
    AlreadyRestored = "already-restored",
    MissingHistory = "missing-history",
});
text_enum!(Choice { Keep = "keep", Apply = "apply", Earlier = "earlier", Theirs = "theirs", Edited = "edited" });
text_enum!(Outcome { Restored = "restored", Left = "left" });
text_enum!(ResultKind { Tests = "tests", Benchmark = "benchmark" });
text_enum!(Sight {
    Protected = "protected",
    PartiallyObserved = "partially observed",
    Unregistered = "unregistered",
    Unobserved = "unobserved",
});
text_enum!(RestoreKind { Undo = "undo", Restore = "restore", Import = "import" });
text_enum!(SessionEnd { Completed = "completed", Failed = "failed" });
text_enum!(ErrorCode {
    Usage = "usage",
    Refused = "refused",
    Failed = "failed",
    Stale = "stale",
    Unmounted = "unmounted",
    Busy = "busy",
    UnknownMethod = "unknown-method",
    Parse = "parse",
});

/// `{"unix": SECONDS, "text": "2026-12-21 14:32"}`; `text` is shown as given.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Time {
    pub unix: i64,
    pub text: String,
}

impl Time {
    /// The part of `text` before the first space (the day), or all of it.
    pub fn day(&self) -> &str {
        self.text.split_once(' ').map_or(self.text.as_str(), |(d, _)| d)
    }

    /// The part of `text` after the first space (the time of day), or all of it.
    pub fn clock(&self) -> &str {
        self.text.split_once(' ').map_or(self.text.as_str(), |(_, t)| t)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u64,
    #[serde(default)]
    pub amber: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Git {
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    #[serde(default)]
    pub backing: String,
    #[serde(default)]
    pub mountpoint: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub automount: bool,
    #[serde(default)]
    pub hide_history: bool,
    #[serde(default)]
    pub application: Option<String>,
    #[serde(default)]
    pub experiment_of: Option<String>,
    #[serde(default)]
    pub mounted: bool,
    pub protection: Protection,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub git: Option<Git>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceList {
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceAdded {
    pub workspace: Workspace,
    #[serde(default)]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Lines {
    #[serde(default)]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Unmounted {
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub open_files: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(rename = "ref", default)]
    pub reference: Option<String>,
    pub kind: EntryKind,
    pub time: Time,
    #[serde(default)]
    pub who: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub confidence: Option<Confidence>,
    #[serde(default)]
    pub coverage: Option<Coverage>,
    #[serde(default)]
    pub in_progress: bool,
    /// The branches the entry's changes were recorded on; empty where none was.
    #[serde(default)]
    pub branches: Vec<String>,
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub actions: Vec<Action>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proposal {
    pub id: u64,
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub by: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub workspace: Workspace,
    #[serde(default)]
    pub entries: Vec<Entry>,
    #[serde(default)]
    pub proposals: Vec<Proposal>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub change: ChangeKind,
    #[serde(default)]
    pub added: u64,
    #[serde(default)]
    pub removed: u64,
    #[serde(default)]
    pub revisions: u64,
    #[serde(default)]
    pub outside: bool,
    #[serde(default)]
    pub writers: Vec<String>,
    #[serde(default)]
    pub confidence: Option<Confidence>,
    #[serde(default)]
    pub renamed_from: Option<String>,
}

/// `RESULT`: a recorded test or benchmark result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunResult {
    pub kind: ResultKind,
    #[serde(default)]
    pub passed: Option<bool>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    pub time: Time,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Subject {
    #[serde(rename = "ref")]
    pub reference: String,
    pub kind: EntryKind,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub who: String,
    pub from: Time,
    #[serde(default)]
    pub to: Option<Time>,
    #[serde(default)]
    pub confidence: Option<Confidence>,
    #[serde(default)]
    pub coverage: Option<Coverage>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub files: Vec<FileChange>,
    #[serde(default)]
    pub results: Vec<RunResult>,
    #[serde(default)]
    pub pinned: Option<bool>,
    /// A session's or group's file counts.
    #[serde(default)]
    pub counts: Option<Counts>,
    /// A session's or group's files by the confidence of their changes.
    #[serde(default)]
    pub attribution: Option<AttributionCounts>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Counts {
    #[serde(default)]
    pub modified: u64,
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub deleted: u64,
    #[serde(default)]
    pub revisions: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AttributionCounts {
    #[serde(default)]
    pub confirmed: u64,
    #[serde(default)]
    pub observed: u64,
    #[serde(default)]
    pub mixed: u64,
    #[serde(default)]
    pub unattributed: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Side {
    pub state: SideState,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub binary: bool,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HunkLine {
    pub kind: LineKind,
    #[serde(default)]
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hunk {
    pub before_start: u64,
    pub after_start: u64,
    #[serde(default)]
    pub lines: Vec<HunkLine>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Diff {
    pub path: String,
    pub before: Side,
    pub after: Side,
    #[serde(default)]
    pub hunks: Vec<Hunk>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Revision {
    #[serde(rename = "ref")]
    pub reference: String,
    /// The name the revision was recorded under.
    #[serde(default)]
    pub path: Option<String>,
    pub time: Time,
    #[serde(default)]
    pub what: String,
    #[serde(default)]
    pub bytes: Option<u64>,
    #[serde(default)]
    pub writer: String,
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub outside: bool,
    #[serde(default)]
    pub held: bool,
    #[serde(default)]
    pub renamed_from: Option<String>,
    /// The branch it was recorded on; null where none was.
    #[serde(default)]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct History {
    #[serde(default)]
    pub revisions: Vec<Revision>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checked {
    #[serde(default)]
    pub lines: Vec<String>,
    #[serde(default)]
    pub changed: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Planned {
    pub path: String,
    pub decision: Decision,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub added: u64,
    #[serde(default)]
    pub removed: u64,
    #[serde(default)]
    pub conflicts: u64,
    #[serde(default)]
    pub choices: Vec<Choice>,
    pub default: Choice,
    /// For the restore of a `v` ref: the changes from the file now to that
    /// revision, numbered from 0.
    #[serde(default)]
    pub hunks: Vec<Hunk>,
}

/// `DETAIL`: the versions a plan weighs for one file, and what it would write.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Detail {
    pub path: String,
    pub decision: Decision,
    #[serde(default)]
    pub note: String,
    pub before: Side,
    pub after: Side,
    pub current: Side,
    #[serde(default)]
    pub proposed: Option<Side>,
    #[serde(default)]
    pub marked: Option<String>,
    #[serde(default)]
    pub conflicts: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    pub token: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub facts: Vec<String>,
    pub mounted: bool,
    #[serde(default)]
    pub files: Vec<Planned>,
    #[serde(default)]
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppliedFile {
    pub path: String,
    pub outcome: Outcome,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Applied {
    /// Null when nothing was selected and nothing changed.
    #[serde(default)]
    pub restoration: Option<String>,
    #[serde(default)]
    pub checkpoint: Option<String>,
    #[serde(default)]
    pub applied: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub files: Vec<AppliedFile>,
    #[serde(default)]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Restoration {
    #[serde(rename = "ref")]
    pub reference: String,
    pub time: Time,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub applied: u64,
    #[serde(default)]
    pub steps: u64,
    #[serde(default)]
    pub checkpoint: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Restorations {
    #[serde(default)]
    pub restorations: Vec<Restoration>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub name: Option<String>,
    pub time: Time,
    #[serde(default)]
    pub files: u64,
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub results: Vec<RunResult>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Checkpoints {
    #[serde(default)]
    pub checkpoints: Vec<Checkpoint>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckpointCreated {
    #[serde(rename = "ref")]
    pub reference: String,
    #[serde(default)]
    pub complete: bool,
    #[serde(default)]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionCreated {
    #[serde(rename = "ref")]
    pub reference: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Experiment {
    pub name: String,
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub mountpoint: String,
    #[serde(default)]
    pub mounted: bool,
    pub protection: Protection,
    #[serde(default)]
    pub application: Option<String>,
    #[serde(default)]
    pub started: Option<Time>,
    #[serde(default)]
    pub changed: Option<u64>,
    #[serde(default)]
    pub results: Vec<RunResult>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Experiments {
    #[serde(default)]
    pub experiments: Vec<Experiment>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExperimentCreated {
    pub experiment: Experiment,
    #[serde(default)]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompareRow {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub cells: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CompareFile {
    pub path: String,
    #[serde(default)]
    pub cells: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comparison {
    #[serde(default)]
    pub columns: Vec<String>,
    #[serde(default)]
    pub rows: Vec<CompareRow>,
    #[serde(default)]
    pub files: Vec<CompareFile>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub place: String,
    pub sight: Sight,
    #[serde(default)]
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CoverageReport {
    #[serde(default)]
    pub places: Vec<Place>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Privacy {
    #[serde(default)]
    pub revisions: u64,
    #[serde(default)]
    pub objects: u64,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub history_hidden: Option<bool>,
    #[serde(default)]
    pub task_text: bool,
    #[serde(default)]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForgetPreview {
    pub token: String,
    #[serde(default)]
    pub revisions: u64,
    #[serde(default)]
    pub checkpoints: u64,
    #[serde(default)]
    pub lines: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Forgotten {
    #[serde(default)]
    pub revisions: u64,
    #[serde(default)]
    pub objects: u64,
    #[serde(default)]
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Integration {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub connected: bool,
    #[serde(default)]
    pub verified: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Participant {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub method: String,
    pub confidence: Confidence,
    #[serde(default)]
    pub processes: Vec<String>,
    #[serde(default)]
    pub first_seen: Time,
    #[serde(default)]
    pub last_seen: Time,
    #[serde(default)]
    pub sessions: Vec<String>,
    #[serde(default)]
    pub revisions: Option<u64>,
    #[serde(default)]
    pub notes: Vec<String>,
}

/// `OVERVIEW`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Overview {
    pub workspace: Workspace,
    /// The branches history has changes on, most recent first.
    #[serde(default)]
    pub branches: Vec<String>,
    #[serde(default)]
    pub applications: Vec<OverviewApplication>,
    #[serde(default)]
    pub recent: Option<Recent>,
    #[serde(default)]
    pub storage: Option<Storage>,
    #[serde(default)]
    pub exclusions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverviewApplication {
    #[serde(default)]
    pub label: String,
    /// Null for one that is only an observed process name.
    #[serde(default)]
    pub connected: Option<bool>,
    #[serde(default)]
    pub last_seen: Option<Time>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Recent {
    #[serde(default)]
    pub since: Option<Time>,
    #[serde(default)]
    pub modified: u64,
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub deleted: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Storage {
    #[serde(default)]
    pub logical: u64,
    #[serde(default)]
    pub physical: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Exported {
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub lines: Vec<String>,
}

/// `FILTER` of `status`: the server selects the entries. Absent fields are
/// not sent.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub participant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<ChangeKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<Confidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        *self == Filter::default()
    }

    /// The fields given, as `name: value` pairs, for showing.
    pub fn describe(&self) -> Vec<String> {
        let mut v = vec![];
        let mut add = |k: &str, x: Option<&str>| {
            if let Some(x) = x {
                v.push(format!("{k}: {x}"));
            }
        };
        add("participant", self.participant.as_deref());
        add("application", self.application.as_deref());
        add("session", self.session.as_deref());
        add("path", self.path.as_deref());
        add("change", self.change.as_ref().map(|c| c.as_str()));
        add("attribution", self.confidence.as_ref().map(|c| c.as_str()));
        add("coverage", self.coverage.as_ref().map(|c| c.as_str()));
        add("result", self.result.as_deref());
        add("branch", self.branch.as_deref());
        add("from", self.from.as_deref());
        add("to", self.to.as_deref());
        v
    }
}

/// `END`: one side of a comparison of a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// `v<N>`, `before:v<N>`, `c<N>`, `start:s<N>` or `current`.
    Named(String),
    /// Content the client supplies, such as Git's version of the file.
    Text(String),
}

impl End {
    pub fn current() -> End {
        End::Named("current".into())
    }
    pub fn to_value(&self) -> Value {
        match self {
            End::Named(s) => json!(s),
            End::Text(t) => json!({"text": t}),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Integrations {
    #[serde(default)]
    pub integrations: Vec<Integration>,
    #[serde(default)]
    pub participants: Vec<Participant>,
}

/// An error object of a failed reply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProtoError {
    pub code: ErrorCode,
    #[serde(default)]
    pub message: String,
    /// With `busy` from `workspaces.unmount`: the files that are open.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub open_files: Vec<String>,
}

impl std::fmt::Display for ProtoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.message.is_empty() {
            write!(f, "{}", self.code)
        } else {
            write!(f, "{}: {}", self.code, self.message)
        }
    }
}

impl ProtoError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        ProtoError { code, message: message.into(), open_files: vec![] }
    }
}

/// One reply line, before its result is given a type.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Reply {
    #[serde(default)]
    pub id: Option<u64>,
    pub ok: bool,
    #[serde(default)]
    pub result: Option<Value>,
    #[serde(default)]
    pub error: Option<ProtoError>,
}

impl Reply {
    /// Parses one line. A line that isn't a reply is an error of kind `parse`.
    pub fn parse(line: &str) -> Result<Reply, ProtoError> {
        serde_json::from_str::<Reply>(line).map_err(|e| ProtoError::new(ErrorCode::Parse, format!("the server sent a line that isn't a reply ({e})")))
    }

    /// The result, or the error. A failure without an error object, or a
    /// success without a result, is reported rather than guessed at.
    pub fn into_result(self) -> Result<Value, ProtoError> {
        if self.ok {
            Ok(self.result.unwrap_or(Value::Object(Map::new())))
        } else {
            Err(self.error.unwrap_or(ProtoError::new(
                ErrorCode::Failed,
                "the server reported a failure without an error",
            )))
        }
    }
}

/// Gives a JSON result its type.
pub fn decode<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, ProtoError> {
    serde_json::from_value(v)
        .map_err(|e| ProtoError::new(ErrorCode::Parse, format!("the reply didn't have the documented shape ({e})")))
}

/// A request: one line `{"id": N, "method": "NAME", "params": {...}}`.
pub fn request_line(id: u64, method: &str, params: &Value) -> String {
    let mut obj = Map::new();
    obj.insert("id".into(), json!(id));
    obj.insert("method".into(), json!(method));
    if !params.is_null() {
        obj.insert("params".into(), params.clone());
    }
    Value::Object(obj).to_string()
}

/// Every request this client sends, with its parameters.
#[derive(Clone, Debug, PartialEq)]
pub enum Call {
    Hello,
    WorkspacesList,
    WorkspacesAdd(AddWorkspace),
    WorkspacesRemove { name: String },
    WorkspacesUnmount { name: String },
    Overview { workspace: String },
    Status { workspace: String, days: Option<u64>, limit: Option<u64>, filter: Option<Filter> },
    Subject { workspace: String, reference: String },
    Revisions { workspace: String, reference: String },
    Diff { workspace: String, reference: String, path: String },
    /// `diff` of `path` between two ENDs.
    Compare { workspace: String, path: String, from: End, to: End },
    History { workspace: String, path: String, limit: Option<u64>, follow: bool },
    Export { workspace: String, reference: String, to: String, format: Format },
    Check { workspace: String, full: bool },
    Preview(PreviewRequest),
    PreviewFile { request: PreviewRequest, path: String, token: String },
    Apply(ApplyRequest),
    RestoresList { workspace: String },
    CheckpointsList { workspace: String },
    CheckpointsCreate { workspace: String, name: Option<String> },
    CheckpointsRename { workspace: String, reference: String, name: String },
    CheckpointsDelete { workspace: String, reference: String },
    SessionsCreate(CreateSession),
    SessionsUpdate(UpdateSession),
    SessionsDelete { workspace: String, reference: String },
    ProposalsDismiss { workspace: String, id: u64 },
    ExperimentsList { workspace: String },
    ExperimentsNew(NewExperiment),
    ExperimentsCompare { workspace: String, names: Option<Vec<String>> },
    ExperimentsDiscard { workspace: String, name: String },
    Coverage { workspace: String },
    Privacy { workspace: String },
    PrivacySet { workspace: String, task_text: bool },
    ForgetPreview { workspace: String, path: String },
    Forget { workspace: String, path: String, token: String },
    IntegrationsList { workspace: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AddWorkspace {
    pub dir: String,
    pub name: Option<String>,
    pub mountpoint: Option<String>,
    pub automount: bool,
    pub hide_history: bool,
    pub application: Option<String>,
    pub git_exclude: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PreviewRequest {
    pub workspace: String,
    pub kind: RestoreKind,
    pub reference: String,
    pub paths: Option<Vec<String>>,
    /// For the restore of a `v` ref: only these of its hunks.
    pub hunks: Option<Vec<u64>>,
    pub base_token: Option<String>,
}

impl PreviewRequest {
    pub fn new(workspace: &str, kind: RestoreKind, reference: &str) -> PreviewRequest {
        PreviewRequest { workspace: workspace.into(), kind, reference: reference.into(), paths: None, hunks: None, base_token: None }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NewExperiment {
    pub workspace: String,
    pub name: String,
    pub dir: Option<String>,
    pub mountpoint: Option<String>,
    /// A starting checkpoint, `c<N>`.
    pub from: Option<String>,
    pub overlay: bool,
    pub application: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApplyRequest {
    pub preview: PreviewRequest,
    pub token: String,
    pub select: Vec<String>,
    pub earlier: Vec<String>,
    pub theirs: Vec<String>,
    pub keep: Vec<String>,
    /// The user's own text for a file, seen in full before it is sent.
    pub edited: std::collections::BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CreateSession {
    pub workspace: String,
    pub from: String,
    pub to: Option<String>,
    pub name: String,
    pub process: Option<String>,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UpdateSession {
    pub workspace: String,
    pub reference: String,
    pub name: Option<String>,
    pub note: Option<String>,
    pub pinned: Option<bool>,
    pub end: Option<SessionEnd>,
}

/// Builds a params object, leaving out absent optional fields.
struct Params(Map<String, Value>);

impl Params {
    fn new() -> Self {
        Params(Map::new())
    }
    fn ws(workspace: &str) -> Self {
        let mut p = Self::new();
        p.0.insert("workspace".into(), json!(workspace));
        p
    }
    fn set(mut self, key: &str, v: impl Serialize) -> Self {
        self.0.insert(key.into(), json!(v));
        self
    }
    fn opt(self, key: &str, v: Option<impl Serialize>) -> Self {
        match v {
            Some(v) => self.set(key, v),
            None => self,
        }
    }
    /// A list sent only when it isn't empty.
    fn list(self, key: &str, v: &[String]) -> Self {
        if v.is_empty() { self } else { self.set(key, v) }
    }
    fn done(self) -> Value {
        Value::Object(self.0)
    }
}

impl Call {
    pub fn method(&self) -> &'static str {
        match self {
            Call::Hello => "hello",
            Call::WorkspacesList => "workspaces.list",
            Call::WorkspacesAdd(_) => "workspaces.add",
            Call::WorkspacesRemove { .. } => "workspaces.remove",
            Call::WorkspacesUnmount { .. } => "workspaces.unmount",
            Call::Overview { .. } => "overview",
            Call::Status { .. } => "status",
            Call::Subject { .. } => "subject",
            Call::Revisions { .. } => "revisions",
            Call::Diff { .. } | Call::Compare { .. } => "diff",
            Call::History { .. } => "history",
            Call::Export { .. } => "export",
            Call::Check { .. } => "check",
            Call::Preview(_) => "preview",
            Call::PreviewFile { .. } => "preview.file",
            Call::Apply(_) => "apply",
            Call::RestoresList { .. } => "restores.list",
            Call::CheckpointsList { .. } => "checkpoints.list",
            Call::CheckpointsCreate { .. } => "checkpoints.create",
            Call::CheckpointsRename { .. } => "checkpoints.rename",
            Call::CheckpointsDelete { .. } => "checkpoints.delete",
            Call::SessionsCreate(_) => "sessions.create",
            Call::SessionsUpdate(_) => "sessions.update",
            Call::SessionsDelete { .. } => "sessions.delete",
            Call::ProposalsDismiss { .. } => "proposals.dismiss",
            Call::ExperimentsList { .. } => "experiments.list",
            Call::ExperimentsNew { .. } => "experiments.new",
            Call::ExperimentsCompare { .. } => "experiments.compare",
            Call::ExperimentsDiscard { .. } => "experiments.discard",
            Call::Coverage { .. } => "coverage",
            Call::Privacy { .. } => "privacy",
            Call::PrivacySet { .. } => "privacy.set",
            Call::ForgetPreview { .. } => "forget.preview",
            Call::Forget { .. } => "forget",
            Call::IntegrationsList { .. } => "integrations.list",
        }
    }

    /// Whether the document requires the user's explicit confirmation for
    /// this one request before it is sent (rule 2).
    pub fn needs_confirmation(&self) -> bool {
        matches!(
            self,
            Call::Apply(_)
                | Call::Forget { .. }
                | Call::CheckpointsDelete { .. }
                | Call::SessionsDelete { .. }
                | Call::WorkspacesRemove { .. }
                | Call::ExperimentsDiscard { .. }
        )
    }

    pub fn params(&self) -> Value {
        match self {
            Call::Hello => Params::new().set("client", "amber-gui").done(),
            Call::WorkspacesList => Value::Null,
            Call::WorkspacesAdd(a) => Params::new()
                .set("dir", &a.dir)
                .opt("name", a.name.as_ref())
                .opt("mountpoint", a.mountpoint.as_ref())
                .set("automount", a.automount)
                .set("hide_history", a.hide_history)
                .opt("application", a.application.as_ref())
                .set("git_exclude", a.git_exclude)
                .done(),
            Call::WorkspacesRemove { name } | Call::WorkspacesUnmount { name } => {
                Params::new().set("name", name).done()
            }
            Call::Overview { workspace } => Params::ws(workspace).done(),
            Call::Status { workspace, days, limit, filter } => Params::ws(workspace)
                .opt("days", *days)
                .opt("limit", *limit)
                .opt("filter", filter.as_ref().filter(|f| !f.is_empty()))
                .done(),
            Call::Subject { workspace, reference } | Call::Revisions { workspace, reference } => {
                Params::ws(workspace).set("ref", reference).done()
            }
            Call::Diff { workspace, reference, path } => {
                Params::ws(workspace).set("ref", reference).set("path", path).done()
            }
            Call::Compare { workspace, path, from, to } => Params::ws(workspace)
                .set("path", path)
                .set("from", from.to_value())
                .set("to", to.to_value())
                .done(),
            Call::History { workspace, path, limit, follow } => {
                let p = Params::ws(workspace).set("path", path).opt("limit", *limit);
                // Sent only when asked for, so that a server without it isn't given it.
                if *follow { p.set("follow", true).done() } else { p.done() }
            }
            Call::Export { workspace, reference, to, format } => Params::ws(workspace)
                .set("ref", reference)
                .set("to", to)
                .set("format", format)
                .done(),
            Call::Check { workspace, full } => Params::ws(workspace).set("full", full).done(),
            Call::Preview(p) => preview_params(p).done(),
            Call::PreviewFile { request, path, token } => preview_params(request).set("path", path).set("token", token).done(),
            Call::Apply(a) => {
                let p = preview_params(&a.preview)
                    .set("token", &a.token)
                    .list("select", &a.select)
                    .list("earlier", &a.earlier)
                    .list("theirs", &a.theirs)
                    .list("keep", &a.keep);
                if a.edited.is_empty() { p.done() } else { p.set("edited", &a.edited).done() }
            }
            Call::RestoresList { workspace }
            | Call::CheckpointsList { workspace }
            | Call::ExperimentsList { workspace }
            | Call::Coverage { workspace }
            | Call::Privacy { workspace }
            | Call::IntegrationsList { workspace } => Params::ws(workspace).done(),
            Call::CheckpointsCreate { workspace, name } => {
                Params::ws(workspace).opt("name", name.as_ref()).done()
            }
            Call::CheckpointsRename { workspace, reference, name } => {
                Params::ws(workspace).set("ref", reference).set("name", name).done()
            }
            Call::CheckpointsDelete { workspace, reference }
            | Call::SessionsDelete { workspace, reference } => {
                Params::ws(workspace).set("ref", reference).done()
            }
            Call::SessionsCreate(s) => Params::ws(&s.workspace)
                .set("from", &s.from)
                .opt("to", s.to.as_ref())
                .set("name", &s.name)
                .opt("process", s.process.as_ref())
                .opt("note", s.note.as_ref())
                .done(),
            Call::SessionsUpdate(u) => Params::ws(&u.workspace)
                .set("ref", &u.reference)
                .opt("name", u.name.as_ref())
                .opt("note", u.note.as_ref())
                .opt("pinned", u.pinned)
                .opt("end", u.end.as_ref())
                .done(),
            Call::ProposalsDismiss { workspace, id } => Params::ws(workspace).set("id", id).done(),
            Call::ExperimentsNew(x) => {
                let p = Params::ws(&x.workspace)
                    .set("name", &x.name)
                    .opt("dir", x.dir.as_ref())
                    .opt("mountpoint", x.mountpoint.as_ref())
                    .opt("from", x.from.as_ref())
                    .opt("application", x.application.as_ref());
                if x.overlay { p.set("overlay", true).done() } else { p.done() }
            }
            Call::ExperimentsCompare { workspace, names } => {
                Params::ws(workspace).opt("names", names.as_ref()).done()
            }
            Call::ExperimentsDiscard { workspace, name } => {
                Params::ws(workspace).set("name", name).done()
            }
            Call::PrivacySet { workspace, task_text } => {
                Params::ws(workspace).set("task_text", task_text).done()
            }
            Call::Forget { workspace, path, token } => Params::ws(workspace).set("path", path).set("token", token).done(),
            Call::ForgetPreview { workspace, path } => {
                Params::ws(workspace).set("path", path).done()
            }
        }
    }
}

fn preview_params(p: &PreviewRequest) -> Params {
    Params::ws(&p.workspace)
        .set("kind", &p.kind)
        .set("ref", &p.reference)
        .opt("paths", p.paths.as_ref())
        .opt("hunks", p.hunks.as_ref())
        .opt("base_token", p.base_token.as_ref())
}

#[cfg(test)]
mod tests;
