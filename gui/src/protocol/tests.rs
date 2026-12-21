//! (De)serialization against JSON shaped as `docs/client-protocol.md` writes it.

use super::*;
use serde_json::json;

fn t(unix: i64, text: &str) -> Value {
    json!({"unix": unix, "text": text})
}

#[test]
fn request_lines_have_the_documented_framing() {
    let line = request_line(1, Call::Hello.method(), &Call::Hello.params());
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v, json!({"id": 1, "method": "hello", "params": {"client": "amber-gui"}}));
    assert!(!line.contains('\n'));

    // `params` is left out when there are none.
    let line = request_line(2, "workspaces.list", &Call::WorkspacesList.params());
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v, json!({"id": 2, "method": "workspaces.list"}));
}

#[test]
fn every_workspace_method_but_workspaces_takes_workspace() {
    let calls = [
        Call::Status { workspace: "w".into(), days: None, limit: Some(50) },
        Call::Subject { workspace: "w".into(), reference: "s1".into() },
        Call::CheckpointsList { workspace: "w".into() },
        Call::Coverage { workspace: "w".into() },
    ];
    for c in calls {
        assert_eq!(c.params()["workspace"], json!("w"), "{}", c.method());
    }
    let p = Call::Status { workspace: "w".into(), days: None, limit: Some(50) }.params();
    assert_eq!(p, json!({"workspace": "w", "limit": 50}));
}

#[test]
fn apply_sends_choices_and_leaves_out_empty_lists() {
    let preview = PreviewRequest {
        workspace: "neura".into(),
        kind: RestoreKind::Undo,
        reference: "s3".into(),
        paths: Some(vec!["a.rs".into()]),
    };
    let call = Call::Apply(ApplyRequest {
        preview,
        token: "abc".into(),
        select: vec!["a.rs".into()],
        earlier: vec![],
        theirs: vec![],
        keep: vec!["b\\x80.rs".into()],
    });
    assert!(call.needs_confirmation());
    assert_eq!(
        call.params(),
        json!({"workspace": "neura", "kind": "undo", "ref": "s3", "paths": ["a.rs"],
               "token": "abc", "select": ["a.rs"], "keep": ["b\\x80.rs"]})
    );
}

#[test]
fn destructive_requests_need_confirmation() {
    let ws = || "w".to_string();
    assert!(Call::Forget { workspace: ws(), path: "p".into() }.needs_confirmation());
    assert!(Call::CheckpointsDelete { workspace: ws(), reference: "c1".into() }.needs_confirmation());
    assert!(Call::SessionsDelete { workspace: ws(), reference: "s1".into() }.needs_confirmation());
    assert!(Call::WorkspacesRemove { name: ws() }.needs_confirmation());
    assert!(Call::ExperimentsDiscard { workspace: ws(), name: "e".into() }.needs_confirmation());
    assert!(!Call::ForgetPreview { workspace: ws(), path: "p".into() }.needs_confirmation());
    assert!(!Call::Preview(PreviewRequest {
        workspace: ws(),
        kind: RestoreKind::Restore,
        reference: "c1".into(),
        paths: None
    })
    .needs_confirmation());
}

#[test]
fn replies_parse_success_failure_and_garbage() {
    let ok = Reply::parse(r#"{"id": 1, "ok": true, "result": {"protocol": 1, "amber": "0.1"}}"#)
        .unwrap();
    let hello: Hello = decode(ok.into_result().unwrap()).unwrap();
    assert_eq!(hello, Hello { protocol: 1, amber: "0.1".into() });

    let err = Reply::parse(
        r#"{"id": 7, "ok": false, "error": {"code": "stale", "message": "the plan changed"}}"#,
    )
    .unwrap();
    assert_eq!(err.id, Some(7));
    let e = err.into_result().unwrap_err();
    assert_eq!(e.code, ErrorCode::Stale);
    assert_eq!(e.to_string(), "stale: the plan changed");

    let parse = Reply::parse(r#"{"id": null, "ok": false, "error": {"code": "parse", "message": "x"}}"#)
        .unwrap();
    assert_eq!(parse.id, None);

    assert_eq!(Reply::parse("not json").unwrap_err().code, ErrorCode::Parse);

    let odd = Reply::parse(r#"{"id": 3, "ok": false, "error": {"code": "new-code"}}"#).unwrap();
    assert_eq!(odd.into_result().unwrap_err().code, ErrorCode::Other("new-code".into()));
}

#[test]
fn workspace_parses_and_unknown_fields_are_ignored() {
    let v = json!({
        "name": "neura", "backing": "/home/u/Projects/neura", "mountpoint": "/home/u/Amber/neura",
        "state": "/home/u/.local/state/amber/neura", "automount": true, "hide_history": false,
        "application": null, "experiment_of": null, "mounted": true, "protection": "degraded",
        "notes": ["2 files changed outside the mount"],
        "git": {"branch": "main", "commit": "abc123"},
        "a_future_field": {"x": 1}
    });
    let w: Workspace = decode(v).unwrap();
    assert_eq!(w.protection, Protection::Degraded);
    assert_eq!(w.git.unwrap().branch.as_deref(), Some("main"));
    assert_eq!(w.notes.len(), 1);

    let v = json!({"name": "x", "backing": "b", "mountpoint": "m", "state": "s", "automount": false,
        "hide_history": true, "application": "Codex", "experiment_of": "neura", "mounted": false,
        "protection": "sideways", "notes": [], "git": null});
    let w: Workspace = decode(v).unwrap();
    // A value the document doesn't name is kept as given, never read as protected.
    assert_eq!(w.protection, Protection::Other("sideways".into()));
    assert_ne!(w.protection, Protection::Protected);
    assert!(w.git.is_none());
}

#[test]
fn status_with_entries_and_proposals() {
    let v = json!({
        "workspace": {"name": "n", "backing": "b", "mountpoint": "m", "state": "s", "automount": false,
            "hide_history": false, "application": null, "experiment_of": null, "mounted": true,
            "protection": "protected", "notes": [], "git": {"branch": null, "commit": "deadbeef"}},
        "entries": [
            {"ref": "s4", "kind": "session", "time": t(1_800_000_000, "2026-12-21 14:32"), "who": "Codex",
             "title": "Runtime optimization", "summary": "24 files changed · 112 revisions",
             "confidence": "confirmed", "coverage": "complete", "in_progress": false,
             "lines": ["tests passed"], "actions": ["review", "diff", "undo"]},
            {"ref": null, "kind": "first-record", "time": t(1_799_990_000, "2026-12-21 11:00"), "who": "You",
             "title": "First recorded", "summary": "3 files", "confidence": null, "coverage": null,
             "in_progress": false, "lines": [], "actions": []}
        ],
        "proposals": [{"id": 2, "ref": "s4", "note": null, "by": "Codex"}]
    });
    let s: Status = decode(v).unwrap();
    assert_eq!(s.entries[0].reference.as_deref(), Some("s4"));
    assert_eq!(s.entries[0].actions, vec![Action::Review, Action::Diff, Action::Undo]);
    assert_eq!(s.entries[0].time.day(), "2026-12-21");
    assert_eq!(s.entries[0].time.clock(), "14:32");
    assert_eq!(s.entries[1].kind, EntryKind::FirstRecord);
    assert_eq!(s.entries[1].confidence, None);
    assert_eq!(s.proposals[0].by, "Codex");
}

#[test]
fn subject_diff_history() {
    let v = json!({"ref": "g12", "kind": "group", "title": "editor", "who": "code", "from": t(1, "2026-12-21 10:00"),
        "to": null, "confidence": "mixed", "coverage": "partial", "notes": ["a gap"],
        "files": [{"path": "a\\\\b", "change": "modified", "added": 3, "removed": 1, "revisions": 4,
                   "outside": true, "writers": ["code", "?"]}],
        "results": [{"kind": "tests", "passed": true, "name": null, "value": null, "summary": "157/157",
                     "time": t(2, "2026-12-21 10:05")}],
        "pinned": null});
    let s: Subject = decode(v).unwrap();
    assert_eq!(s.files[0].path, "a\\\\b");
    assert_eq!(s.confidence, Some(Confidence::Mixed));
    assert_eq!(s.results[0].passed, Some(true));

    let v = json!({"path": "img.png",
        "before": {"state": "present", "text": null, "binary": true, "bytes": 2048},
        "after": {"state": "absent", "text": null, "binary": false, "bytes": 0},
        "hunks": [{"before_start": 1, "after_start": 1, "lines": [
            {"kind": " ", "text": "a"}, {"kind": "-", "text": "b"}, {"kind": "+", "text": "c"}]}]});
    let d: Diff = decode(v).unwrap();
    assert!(d.before.binary);
    assert_eq!(d.after.state, SideState::Absent);
    let kinds: Vec<_> = d.hunks[0].lines.iter().map(|l| l.kind.clone()).collect();
    assert_eq!(kinds, vec![LineKind::Context, LineKind::Removed, LineKind::Added]);

    let v = json!({"revisions": [{"ref": "v9", "time": t(3, "2026-12-21 10:07"), "what": "modified",
        "bytes": null, "writer": "Codex", "session": "s4", "outside": false, "held": true}]});
    let h: History = decode(v).unwrap();
    assert_eq!(h.revisions[0].bytes, None);
}

#[test]
fn preview_and_applied() {
    let v = json!({"token": "tok", "title": "Undo session s4", "facts": ["A checkpoint is taken first"],
        "mounted": false, "text": "...",
        "files": [
            {"path": "a.rs", "decision": "exact", "note": "", "added": 1, "removed": 2, "conflicts": 0,
             "choices": ["keep", "apply"], "default": "apply"},
            {"path": "b.rs", "decision": "conflict", "note": "overlaps a later change", "added": 0,
             "removed": 0, "conflicts": 2, "choices": ["keep", "earlier"], "default": "keep"},
            {"path": "c.rs", "decision": "merged", "note": "", "added": 0, "removed": 0, "conflicts": 0,
             "choices": ["keep", "apply", "theirs"], "default": "keep"}
        ]});
    let p: Preview = decode(v).unwrap();
    assert!(!p.mounted);
    assert_eq!(p.files[0].default, Choice::Apply);
    assert_eq!(p.files[1].decision, Decision::Conflict);
    assert_eq!(p.files[2].choices[2], Choice::Theirs);

    let v = json!({"restoration": "r3", "checkpoint": "c9", "applied": 1, "total": 2,
        "files": [{"path": "a.rs", "outcome": "restored", "reason": null},
                  {"path": "b.rs", "outcome": "left", "reason": "changed during apply"}],
        "lines": []});
    let a: Applied = decode(v).unwrap();
    assert_eq!(a.files[1].outcome, Outcome::Left);
}

#[test]
fn lists_and_misc_results() {
    let c: Checkpoints = decode(json!({"checkpoints": [{"ref": "c1", "kind": "manual", "name": null,
        "time": t(1, "x"), "files": 10, "complete": false, "results": []}]}))
    .unwrap();
    assert!(!c.checkpoints[0].complete);

    let r: Restorations = decode(json!({"restorations": [{"ref": "r1", "time": t(1, "x"), "kind": "undo",
        "source": "s4", "state": "applied", "applied": 3, "steps": 3, "checkpoint": "c2"}]}))
    .unwrap();
    assert_eq!(r.restorations[0].checkpoint.as_deref(), Some("c2"));

    let e: Experiments = decode(json!({"experiments": [{"name": "fast", "dir": "/d", "mountpoint": "/m",
        "mounted": false, "protection": "inactive", "changed": null, "results": []}]}))
    .unwrap();
    assert_eq!(e.experiments[0].protection, Protection::Inactive);

    let cmp: Comparison = decode(json!({"columns": ["a", "b"], "rows": [{"label": "Tests", "cells": ["ok", "-"]}],
        "files": [{"path": "x", "cells": ["modified", ""]}]}))
    .unwrap();
    assert_eq!(cmp.rows[0].cells.len(), 2);

    let cov: CoverageReport = decode(json!({"places": [{"place": "the mount", "sight": "partially observed",
        "notes": []}]}))
    .unwrap();
    assert_eq!(cov.places[0].sight, Sight::PartiallyObserved);

    let p: Privacy = decode(json!({"revisions": 1, "objects": 2, "bytes": 3, "state": "/s",
        "history_hidden": null, "task_text": true, "lines": []}))
    .unwrap();
    assert!(p.task_text);

    let i: Integrations = decode(json!({"integrations": [{"id": 1, "name": "Codex", "capabilities": ["task"],
        "connected": true, "verified": false}], "participants": []}))
    .unwrap();
    assert_eq!(i.integrations[0].name, "Codex");

    let u: Unmounted = decode(json!({"lines": [], "open_files": ["a"]})).unwrap();
    assert_eq!(u.open_files, vec!["a".to_string()]);

    // An empty result for `{}` methods.
    let _: Lines = decode(json!({})).unwrap();
}

#[test]
fn a_reply_missing_required_fields_is_an_error_not_a_guess() {
    let e = decode::<Workspace>(json!({"name": "x"})).unwrap_err();
    assert_eq!(e.code, ErrorCode::Parse);
}

#[test]
fn merged_server_shapes() {
    // `busy` from workspaces.unmount carries the open files.
    let r = Reply::parse(
        r#"{"id": 4, "ok": false, "error": {"code": "busy", "message": "files are open", "open_files": ["a.txt", "b\\x80"]}}"#,
    )
    .unwrap();
    let e = r.into_result().unwrap_err();
    assert_eq!(e.code, ErrorCode::Busy);
    assert_eq!(e.open_files, vec!["a.txt".to_string(), "b\\x80".to_string()]);

    // Nothing selected: no restoration.
    let a: Applied = decode(json!({"restoration": null, "checkpoint": null, "applied": 0, "total": 0,
        "files": [], "lines": []}))
    .unwrap();
    assert_eq!(a.restoration, None);

    // New entry and subject kinds.
    let e: Entry = decode(json!({"ref": null, "kind": "gap", "time": t(1, "x"), "who": "", "title": "",
        "summary": "", "confidence": null, "coverage": null, "in_progress": false, "lines": [], "actions": []}))
    .unwrap();
    assert_eq!(e.kind, EntryKind::Gap);
    let s: Subject = decode(json!({"ref": "v3", "kind": "revision", "title": "", "who": "", "from": t(1, "x"),
        "to": null, "confidence": null, "coverage": null, "notes": [], "files": [], "results": [], "pinned": null}))
    .unwrap();
    assert_eq!(s.kind, EntryKind::Revision);
    let e: Entry = decode(json!({"ref": null, "kind": "something-new", "time": t(1, "x")})).unwrap();
    assert_eq!(e.kind, EntryKind::Other("something-new".into()));
}
