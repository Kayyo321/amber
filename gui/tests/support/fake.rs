//! A scripted stand-in for `amber client`: it speaks protocol 1 from state
//! held in memory, and logs every request so that tests can check what the
//! interface sent. Shared by the tests and `examples/fake_amber.rs`.

#![allow(dead_code, clippy::field_reassign_with_default)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use amber_gui::protocol::*;
use serde_json::{Value, json};

pub fn t(unix: i64, text: &str) -> Time {
    Time { unix, text: text.into() }
}

fn hl(k: &str, s: &str) -> HunkLine {
    HunkLine { kind: k.into(), text: s.into() }
}

fn text_side(s: &str) -> Side {
    Side { state: SideState::Present, text: Some(s.into()), binary: false, bytes: s.len() as u64 }
}

#[derive(Clone, Default)]
pub struct WsData {
    pub branches: Vec<String>,
    pub revisions: BTreeMap<String, Vec<Revision>>,
    pub details: BTreeMap<String, Detail>,
    pub entries: Vec<Entry>,
    pub proposals: Vec<Proposal>,
    pub subjects: BTreeMap<String, Subject>,
    pub diffs: BTreeMap<(String, String), Diff>,
    pub history: BTreeMap<String, Vec<Revision>>,
    pub previews: BTreeMap<String, Preview>,
    pub checkpoints: Vec<Checkpoint>,
    pub restorations: Vec<Restoration>,
    pub experiments: Vec<String>,
    pub coverage: Vec<Place>,
    pub privacy: Option<Privacy>,
    pub integrations: Integrations,
}

#[derive(Clone)]
struct Issued {
    key: String,
    paths: Option<Vec<String>>,
    hunks: Option<Vec<u64>>,
    token: String,
    files: Vec<Planned>,
}

pub struct Fake {
    pub log: Vec<Value>,
    pub protocol: u64,
    pub workspaces: Vec<Workspace>,
    pub data: BTreeMap<String, WsData>,
    /// The next `apply` fails with `stale`, once.
    pub stale_next_apply: bool,
    /// `(method, code, message)`: that method fails.
    pub fail: Option<(String, String, String)>,
    /// Methods answered with `unknown-method`, as an older server would.
    pub unknown: Vec<String>,
    /// Paths that exist, for `export`'s refusal.
    pub existing: Vec<String>,
    /// Methods whose successful result is replaced by one that doesn't
    /// have the documented shape.
    pub malformed: Vec<String>,
    hello: bool,
    seq: u64,
    issued: Option<Issued>,
}

fn key(kind: &str, r: &str) -> String {
    format!("{kind}:{r}")
}

impl Fake {
    pub fn empty() -> Fake {
        Fake {
            log: vec![],
            protocol: 1,
            workspaces: vec![],
            data: BTreeMap::new(),
            stale_next_apply: false,
            fail: None,
            unknown: vec![],
            existing: vec![],
            malformed: vec![],
            hello: false,
            seq: 100,
            issued: None,
        }
    }

    /// The handler for [`amber_gui::client::Client::in_process`], and the
    /// shared state to inspect or change during a test.
    pub fn into_shared(self) -> (Arc<Mutex<Fake>>, amber_gui::client::Handler) {
        let shared = Arc::new(Mutex::new(self));
        let s = shared.clone();
        (shared, Box::new(move |line| s.lock().unwrap().handle(line)))
    }

    /// A new connection must say hello again.
    pub fn reset(&mut self) {
        self.hello = false;
    }

    pub fn methods(&self) -> Vec<String> {
        self.log.iter().map(|v| v["method"].as_str().unwrap_or("").to_string()).collect()
    }

    pub fn requests(&self, method: &str) -> Vec<Value> {
        self.log.iter().filter(|v| v["method"] == method).cloned().collect()
    }

    pub fn ws_mut(&mut self, name: &str) -> &mut Workspace {
        self.workspaces.iter_mut().find(|w| w.name == name).expect("workspace")
    }

    pub fn handle(&mut self, line: &str) -> String {
        let req: Value = match serde_json::from_str(line) {
            Ok(v @ Value::Object(_)) => v,
            _ => return json!({"id": null, "ok": false, "error": {"code": "parse", "message": "not an object"}}).to_string(),
        };
        self.log.push(req.clone());
        let id = req["id"].clone();
        let method = req["method"].as_str().unwrap_or("").to_string();
        let p = req.get("params").cloned().unwrap_or(json!({}));
        let r = self.dispatch(&method, &p);
        match r {
            Ok(_) if self.malformed.contains(&method) => {
                json!({"id": id, "ok": true, "result": {"revisions": 3, "path": 7, "before": "text", "workspace": []}}).to_string()
            }
            Ok(v) => json!({"id": id, "ok": true, "result": v}).to_string(),
            Err((code, msg)) => json!({"id": id, "ok": false, "error": {"code": code, "message": msg}}).to_string(),
        }
    }

    fn dispatch(&mut self, method: &str, p: &Value) -> Result<Value, (String, String)> {
        let e = |c: &str, m: &str| Err((c.to_string(), m.to_string()));
        if method == "hello" {
            self.hello = true;
            return Ok(json!({"protocol": self.protocol, "amber": "0.1.0-fake"}));
        }
        if !self.hello {
            return e("usage", "the first request is hello");
        }
        if let Some((m, c, msg)) = &self.fail
            && m == method
        {
            return Err((c.clone(), msg.clone()));
        }
        if self.unknown.iter().any(|m| m == method) {
            return e("unknown-method", method);
        }
        let s = |k: &str| p[k].as_str().map(str::to_string);
        let wsname = s("workspace").unwrap_or_default();
        if !method.starts_with("workspaces.") && !self.workspaces.iter().any(|w| w.name == wsname) {
            return e("usage", &format!("no workspace named {wsname}"));
        }
        let to = |v: &dyn erased::Ser| v.to_value();
        match method {
            "workspaces.list" => Ok(json!({"workspaces": self.workspaces})),
            "workspaces.add" => {
                let dir = s("dir").unwrap_or_default();
                let name = s("name").unwrap_or_else(|| dir.rsplit('/').next().unwrap_or("w").to_string());
                if self.workspaces.iter().any(|w| w.name == name) {
                    return e("refused", &format!("a workspace named {name} exists"));
                }
                let w = Workspace {
                    name: name.clone(),
                    backing: dir,
                    mountpoint: s("mountpoint").unwrap_or(format!("/home/user/Amber/{name}")),
                    state: format!("/home/user/.local/state/amber/{name}"),
                    automount: p["automount"].as_bool().unwrap_or(false),
                    hide_history: p["hide_history"].as_bool().unwrap_or(false),
                    application: s("application"),
                    experiment_of: None,
                    mounted: false,
                    protection: Protection::Inactive,
                    notes: vec!["not mounted".into()],
                    git: Some(Git { branch: Some("main".into()), commit: Some("0123456789abcdef".into()) }),
                };
                self.workspaces.push(w.clone());
                self.data.insert(name.clone(), WsData::default());
                Ok(json!({"workspace": w, "lines": [format!("registered {name}"), format!("open {} in your applications", w.mountpoint)]}))
            }
            "workspaces.remove" => {
                let n = s("name").unwrap_or_default();
                self.workspaces.retain(|w| w.name != n);
                Ok(json!({"lines": [format!("removed {n}")]}))
            }
            "workspaces.unmount" => {
                let n = s("name").unwrap_or_default();
                let w = self.ws_mut(&n);
                w.mounted = false;
                w.protection = Protection::Inactive;
                w.notes = vec!["not mounted".into()];
                Ok(json!({"lines": ["unmounted"], "open_files": []}))
            }
            "status" => {
                let w = self.workspaces.iter().find(|w| w.name == wsname).unwrap().clone();
                let d = self.data.entry(wsname).or_default();
                let limit = p["limit"].as_u64().unwrap_or(u64::MAX) as usize;
                let f = &p["filter"];
                let entries: Vec<_> = d
                    .entries
                    .iter()
                    .filter(|e| f["branch"].as_str().is_none_or(|b| e.branches.iter().any(|x| x == b)))
                    .filter(|e| f["confidence"].as_str().is_none_or(|c| e.confidence.as_ref().is_some_and(|x| x.as_str() == c)))
                    .filter(|e| f["coverage"].as_str().is_none_or(|c| e.coverage.as_ref().is_some_and(|x| x.as_str() == c)))
                    .filter(|e| f["session"].as_str().is_none_or(|r| e.reference.as_deref() == Some(r)))
                    .take(limit)
                    .cloned()
                    .collect();
                Ok(json!({"workspace": w, "entries": entries, "proposals": d.proposals}))
            }
            "subject" => {
                let r = s("ref").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                match d.subjects.get(&r) {
                    Some(x) => Ok(to(x)),
                    None => e("usage", &format!("no such ref {r}")),
                }
            }
            "overview" => {
                let w = self.workspaces.iter().find(|w| w.name == wsname).unwrap().clone();
                let d = self.data.entry(wsname).or_default();
                Ok(json!({
                    "workspace": w,
                    "branches": d.branches,
                    "applications": [
                        {"label": "Codex", "connected": true, "last_seen": t(9, "2026-12-21 14:32")},
                        {"label": "claude", "connected": null, "last_seen": t(8, "2026-12-21 13:50")}
                    ],
                    "recent": {"since": t(0, "2026-12-20 14:40"), "modified": 31, "created": 4, "deleted": 2},
                    "storage": {"logical": 2_400_000_000u64, "physical": 640_000_000u64},
                    "exclusions": ["target/", "node_modules/", "*.log"]
                }))
            }
            "revisions" => {
                let r = s("ref").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                Ok(json!({"revisions": d.revisions.get(&r).cloned().unwrap_or_default()}))
            }
            "export" => {
                let to = s("to").unwrap_or_default();
                if !to.starts_with('/') {
                    return e("refused", &format!("{to} isn't absolute"));
                }
                if self.existing.contains(&to) {
                    return e("refused", &format!("{to} exists"));
                }
                if self.workspaces.iter().any(|w| to.starts_with(&w.backing) || to.starts_with(&w.mountpoint)) {
                    return e("refused", &format!("{to} is inside a workspace"));
                }
                self.existing.push(to.clone());
                Ok(json!({"bytes": 2048, "lines": [format!("wrote {to}")]}))
            }
            "preview.file" => {
                let path = s("path").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                match d.details.get(&path) {
                    Some(x) => Ok(to(x)),
                    None => e("usage", &format!("{path} isn't in the plan")),
                }
            }
            "diff" if p.get("from").is_some() => {
                let path = s("path").unwrap_or_default();
                let side = |v: &Value| match v {
                    Value::String(n) => text_side(&format!("{n} of {path}\n")),
                    v => text_side(v["text"].as_str().unwrap_or("")),
                };
                let (before, after) = (side(&p["from"]), side(&p["to"]));
                let first = |x: &Side| x.text.clone().unwrap_or_default().lines().next().unwrap_or("").to_string();
                let hunks = vec![Hunk { before_start: 1, after_start: 1, lines: vec![hl("-", &first(&before)), hl("+", &first(&after))] }];
                Ok(to(&Diff { path, before, after, hunks }))
            }
            "diff" => {
                let r = s("ref").unwrap_or_default();
                let path = s("path").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                match d.diffs.get(&(r.clone(), path.clone())) {
                    Some(x) => Ok(to(x)),
                    None => Ok(to(&Diff {
                        path,
                        before: text_side("old\n"),
                        after: text_side("new\n"),
                        hunks: vec![Hunk { before_start: 1, after_start: 1, lines: vec![hl("-", "old"), hl("+", "new")] }],
                    })),
                }
            }
            "history" => {
                let path = s("path").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                Ok(json!({"revisions": d.history.get(&path).cloned().unwrap_or_default()}))
            }
            "check" => Ok(json!({"lines": ["0 changes outside the mount"], "changed": 0})),
            "preview" => {
                let kind = s("kind").unwrap_or_default();
                let r = s("ref").unwrap_or_default();
                let paths: Option<Vec<String>> = p.get("paths").and_then(|v| serde_json::from_value(v.clone()).ok());
                let hunks: Option<Vec<u64>> = p.get("hunks").and_then(|v| serde_json::from_value(v.clone()).ok());
                let mounted = self.workspaces.iter().find(|w| w.name == wsname).is_some_and(|w| w.mounted);
                let d = self.data.entry(wsname).or_default();
                let Some(mut pv) = d.previews.get(&key(&kind, &r)).cloned() else {
                    return e("refused", &format!("{kind} doesn't take {r}"));
                };
                if let Some(ps) = &paths {
                    pv.files.retain(|f| ps.contains(&f.path));
                }
                // As the real server does: the plan takes only those hunks,
                // and PLANNED still lists every hunk, numbered as before.
                if let Some(hs) = &hunks {
                    if let Some(bad) = hs.iter().find(|n| pv.files.iter().all(|f| **n as usize >= f.hunks.len())) {
                        return e("usage", &format!("there is no hunk {bad}"));
                    }
                    pv.title = format!("{}: changes {} of {}", pv.title, hs.len(), pv.files.first().map_or(0, |f| f.hunks.len()));
                    for f in &mut pv.files {
                        f.added = hs.len() as u64;
                        f.removed = hs.len() as u64;
                        f.note = format!("takes {} of its {} changes", hs.len(), f.hunks.len());
                    }
                }
                self.seq += 1;
                pv.token = format!("token-{}", self.seq);
                pv.mounted = mounted;
                self.issued = Some(Issued { key: key(&kind, &r), paths, hunks, token: pv.token.clone(), files: pv.files.clone() });
                Ok(to(&pv))
            }
            "apply" => self.apply(&wsname, p),
            "restores.list" => Ok(json!({"restorations": self.data.entry(wsname).or_default().restorations})),
            "checkpoints.list" => Ok(json!({"checkpoints": self.data.entry(wsname).or_default().checkpoints})),
            "checkpoints.create" => {
                self.seq += 1;
                let r = format!("c{}", self.seq);
                let name = s("name");
                let d = self.data.entry(wsname).or_default();
                d.checkpoints.insert(0, Checkpoint {
                    reference: r.clone(),
                    kind: "manual".into(),
                    name: name.clone(),
                    time: t(1_797_900_000, "2026-12-21 15:00"),
                    files: 42,
                    complete: true,
                    results: vec![],
                });
                d.entries.insert(0, entry(&r, EntryKind::Checkpoint, "2026-12-21 15:00", "You", &name.unwrap_or("Checkpoint".into()), "42 files", None, None, vec![Action::Diff, Action::Restore]));
                Ok(json!({"ref": r, "complete": true, "lines": ["checked 42 files"]}))
            }
            "checkpoints.rename" => {
                let r = s("ref").unwrap_or_default();
                let n = s("name");
                let d = self.data.entry(wsname).or_default();
                if let Some(c) = d.checkpoints.iter_mut().find(|c| c.reference == r) {
                    c.name = n;
                }
                Ok(json!({}))
            }
            "checkpoints.delete" => {
                let r = s("ref").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                d.checkpoints.retain(|c| c.reference != r);
                d.entries.retain(|c| c.reference.as_deref() != Some(&r));
                Ok(json!({}))
            }
            "sessions.create" => {
                self.seq += 1;
                let r = format!("s{}", self.seq);
                let name = s("name").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                d.entries.insert(0, entry(&r, EntryKind::Session, "2026-12-21 15:05", "You", &name, "made from a time window", Some(Confidence::Unattributed), Some(Coverage::Partial), vec![Action::Review, Action::Undo]));
                d.subjects.insert(r.clone(), Subject {
                    reference: r.clone(),
                    kind: EntryKind::Session,
                    title: name,
                    who: "You".into(),
                    from: t(1, "2026-12-21 14:00"),
                    to: Some(t(2, "2026-12-21 15:05")),
                    confidence: Some(Confidence::Unattributed),
                    coverage: Some(Coverage::Partial),
                    notes: vec!["made after the fact; claims nothing about who made the changes".into()],
                    files: vec![],
                    results: vec![],
                    pinned: Some(false),
                    counts: Some(Counts::default()),
                    attribution: Some(AttributionCounts::default()),
                });
                Ok(json!({"ref": r}))
            }
            "sessions.update" => {
                let r = s("ref").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                if let Some(x) = d.subjects.get_mut(&r) {
                    if let Some(n) = s("name") {
                        x.title = n.clone();
                        if let Some(en) = d.entries.iter_mut().find(|e| e.reference.as_deref() == Some(&r)) {
                            en.title = n;
                        }
                    }
                    if let Some(pin) = p["pinned"].as_bool() {
                        x.pinned = Some(pin);
                    }
                    if p.get("end").is_some() {
                        x.to = Some(t(3, "2026-12-21 15:10"));
                    }
                    if let Some(n) = s("note") {
                        x.notes.push(n);
                    }
                }
                Ok(json!({}))
            }
            "sessions.delete" => {
                let r = s("ref").unwrap_or_default();
                let d = self.data.entry(wsname).or_default();
                d.entries.retain(|c| c.reference.as_deref() != Some(&r));
                d.subjects.remove(&r);
                Ok(json!({}))
            }
            "proposals.dismiss" => {
                let n = p["id"].as_u64().unwrap_or(0);
                self.data.entry(wsname).or_default().proposals.retain(|x| x.id != n);
                Ok(json!({}))
            }
            "experiments.list" => {
                let names = self.data.entry(wsname.clone()).or_default().experiments.clone();
                let list: Vec<Experiment> = names.iter().filter_map(|n| self.experiment(n)).collect();
                Ok(json!({"experiments": list}))
            }
            "experiments.new" => {
                let name = s("name").unwrap_or_default();
                if p.get("overlay").is_some() && p.get("dir").is_none() {
                    return e("usage", "overlay needs a dir");
                }
                if self.workspaces.iter().any(|w| w.name == name) {
                    return e("refused", &format!("{name} exists"));
                }
                let w = Workspace {
                    name: name.clone(),
                    backing: s("dir").unwrap_or(format!("/home/user/.local/share/amber/experiments/{name}")),
                    mountpoint: s("mountpoint").unwrap_or(format!("/home/user/Amber/{name}")),
                    state: format!("/home/user/.local/state/amber/{name}"),
                    automount: false,
                    hide_history: false,
                    application: s("application"),
                    experiment_of: Some(wsname.clone()),
                    mounted: false,
                    protection: Protection::Inactive,
                    notes: vec!["not mounted".into()],
                    git: None,
                };
                self.workspaces.push(w);
                self.data.insert(name.clone(), WsData::default());
                self.data.entry(wsname).or_default().experiments.push(name.clone());
                let x = self.experiment(&name).unwrap();
                Ok(json!({"experiment": x, "lines": ["copied 42 files", "baseline checkpoint c1"]}))
            }
            "experiments.compare" => {
                let all = self.data.entry(wsname).or_default().experiments.clone();
                let names: Vec<String> = p.get("names").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or(all);
                let rows = vec![
                    json!({"label": "Tests", "cells": names.iter().map(|n| if n.contains("claude") { "152/157 passed" } else { "157/157 passed" }).collect::<Vec<_>>()}),
                    json!({"label": "Throughput", "cells": names.iter().map(|n| if n.contains("claude") { "1.34x" } else { "1.26x" }).collect::<Vec<_>>()}),
                    json!({"label": "Files changed", "cells": names.iter().map(|_| "3").collect::<Vec<_>>()}),
                ];
                Ok(json!({"columns": names, "rows": rows, "files": [{"path": "src/scheduler.rs", "cells": names.iter().map(|_| "modified").collect::<Vec<_>>()}]}))
            }
            "experiments.discard" => {
                let n = s("name").unwrap_or_default();
                self.data.entry(wsname).or_default().experiments.retain(|x| x != &n);
                self.workspaces.retain(|w| w.name != n);
                Ok(json!({"lines": [format!("{n}'s folder is left in place")]}))
            }
            "coverage" => Ok(json!({"places": self.data.entry(wsname).or_default().coverage})),
            "privacy" => Ok(to(&self.data.entry(wsname).or_default().privacy.clone().unwrap_or(Privacy {
                revisions: 0,
                objects: 0,
                bytes: 0,
                state: "/s".into(),
                history_hidden: None,
                task_text: true,
                lines: vec![],
            }))),
            "privacy.set" => {
                let v = p["task_text"].as_bool().unwrap_or(true);
                if let Some(pr) = &mut self.data.entry(wsname).or_default().privacy {
                    pr.task_text = v;
                }
                Ok(json!({}))
            }
            "forget.preview" => Ok(json!({"token":"forget-reviewed","revisions": 3, "checkpoints": 1, "lines": ["3 revisions of this path go"]})),
            "forget" => Ok(json!({"revisions": 3, "objects": 2, "bytes": 4096})),
            "integrations.list" => Ok(to(&self.data.entry(wsname).or_default().integrations)),
            _ => e("unknown-method", method),
        }
    }

    fn experiment(&self, name: &str) -> Option<Experiment> {
        let w = self.workspaces.iter().find(|w| w.name == name)?;
        Some(Experiment {
            name: w.name.clone(),
            dir: w.backing.clone(),
            mountpoint: w.mountpoint.clone(),
            mounted: w.mounted,
            protection: w.protection.clone(),
            application: w.application.clone(),
            started: Some(t(1_797_000_000, "2026-12-21 13:00")),
            changed: Some(3),
            results: vec![RunResult {
                kind: ResultKind::Tests,
                passed: Some(true),
                name: Some("cargo test".into()),
                value: None,
                summary: Some("157/157".into()),
                time: t(1, "2026-12-21 13:30"),
            }],
        })
    }

    fn apply(&mut self, wsname: &str, p: &Value) -> Result<Value, (String, String)> {
        let kind = p["kind"].as_str().unwrap_or("").to_string();
        let r = p["ref"].as_str().unwrap_or("").to_string();
        let paths: Option<Vec<String>> = p.get("paths").and_then(|v| serde_json::from_value(v.clone()).ok());
        let hunks: Option<Vec<u64>> = p.get("hunks").and_then(|v| serde_json::from_value(v.clone()).ok());
        let edited: BTreeMap<String, String> = p.get("edited").and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default();
        let list = |k: &str| -> Vec<String> { p.get(k).and_then(|v| serde_json::from_value(v.clone()).ok()).unwrap_or_default() };
        if self.stale_next_apply {
            self.stale_next_apply = false;
            return Err(("stale".into(), "src/scheduler.rs changed after the preview".into()));
        }
        let Some(iss) = self.issued.clone() else {
            return Err(("stale".into(), "no preview".into()));
        };
        if iss.key != key(&kind, &r) || iss.paths != paths || iss.hunks != hunks || Some(iss.token.as_str()) != p["token"].as_str() {
            return Err(("stale".into(), "the plan token no longer matches".into()));
        }
        if !self.workspaces.iter().any(|w| w.name == wsname && w.mounted) {
            return Err(("unmounted".into(), "the workspace isn't mounted".into()));
        }
        let (select, earlier, theirs, keep) = (list("select"), list("earlier"), list("theirs"), list("keep"));
        let mut files = vec![];
        let mut applied = 0;
        let mut back = vec![];
        for f in &iss.files {
            let choice = if select.contains(&f.path) {
                Choice::Apply
            } else if earlier.contains(&f.path) {
                Choice::Earlier
            } else if theirs.contains(&f.path) {
                Choice::Theirs
            } else if edited.contains_key(&f.path) {
                Choice::Edited
            } else if keep.contains(&f.path) {
                Choice::Keep
            } else if f.decision == Decision::Exact {
                Choice::Apply
            } else {
                Choice::Keep
            };
            if choice != Choice::Keep && !f.choices.contains(&choice) {
                return Err(("usage".into(), format!("{} can't take {}", f.path, choice)));
            }
            if choice == Choice::Keep {
                files.push(AppliedFile { path: f.path.clone(), outcome: Outcome::Left, reason: Some("kept".into()) });
            } else {
                applied += 1;
                files.push(AppliedFile { path: f.path.clone(), outcome: Outcome::Restored, reason: None });
                back.push(Planned {
                    path: f.path.clone(),
                    decision: Decision::Exact,
                    note: String::new(),
                    added: f.removed,
                    removed: f.added,
                    conflicts: 0,
                    choices: vec![Choice::Keep, Choice::Apply],
                    default: Choice::Apply,
                    hunks: vec![],
                });
            }
        }
        self.seq += 1;
        let rr = format!("r{}", self.seq);
        let cc = format!("c{}", self.seq);
        let total = iss.files.len() as u64;
        let d = self.data.entry(wsname.to_string()).or_default();
        d.restorations.insert(0, Restoration {
            reference: rr.clone(),
            time: t(1_797_900_100, "2026-12-21 15:02"),
            kind: kind.clone(),
            source: r.clone(),
            state: "applied".into(),
            applied,
            steps: applied,
            checkpoint: Some(cc.clone()),
        });
        d.entries.insert(0, entry(&rr, EntryKind::Restoration, "2026-12-21 15:02", "You", &format!("{kind} {r}"), &format!("{applied} files restored"), None, None, vec![Action::Review, Action::Undo]));
        d.subjects.insert(rr.clone(), Subject {
            reference: rr.clone(),
            kind: EntryKind::Restoration,
            title: format!("{kind} {r}"),
            who: "You".into(),
            from: t(1, "2026-12-21 15:02"),
            to: Some(t(1, "2026-12-21 15:02")),
            confidence: None,
            coverage: None,
            notes: vec![],
            files: vec![],
            results: vec![],
            pinned: None,
            counts: None,
            attribution: None,
        });
        d.previews.insert(key("undo", &rr), Preview {
            token: String::new(),
            title: format!("Take back restoration {rr}"),
            facts: vec![format!("Reverses exactly the {applied} steps {rr} applied")],
            mounted: true,
            files: back,
            text: String::new(),
        });
        Ok(json!({
            "restoration": rr, "checkpoint": cc, "applied": applied, "total": total,
            "files": files, "lines": [format!("pre-restore checkpoint {cc}")]
        }))
    }

    /// The demonstration state: a workspace shaped like the mock-up.
    pub fn demo() -> Fake {
        let mut f = Fake::empty();
        f.workspaces.push(Workspace {
            name: "neura".into(),
            backing: "/home/user/Projects/neura".into(),
            mountpoint: "/home/user/Amber/neura".into(),
            state: "/home/user/.local/state/amber/neura".into(),
            automount: true,
            hide_history: false,
            application: Some("VS Code".into()),
            experiment_of: None,
            mounted: true,
            protection: Protection::Protected,
            notes: vec![],
            git: Some(Git { branch: Some("experiment/concurrent-gc".into()), commit: Some("9f5ab5f0ba0955bc".into()) }),
        });
        f.workspaces.push(Workspace {
            name: "website".into(),
            backing: "/home/user/Projects/website".into(),
            mountpoint: "/home/user/Amber/website".into(),
            state: "/home/user/.local/state/amber/website".into(),
            automount: false,
            hide_history: true,
            application: None,
            experiment_of: None,
            mounted: false,
            protection: Protection::Inactive,
            notes: vec!["not mounted: changes in /home/user/Projects/website are not recorded".into()],
            git: Some(Git { branch: None, commit: Some("abcdef0123456789".into()) }),
        });
        for (name, mounted) in [("faster-scheduler", true), ("claude-scheduler", false)] {
            f.workspaces.push(Workspace {
                name: name.into(),
                backing: format!("/home/user/.local/share/amber/experiments/{name}"),
                mountpoint: format!("/home/user/Amber/{name}"),
                state: format!("/home/user/.local/state/amber/{name}"),
                automount: false,
                hide_history: false,
                application: None,
                experiment_of: Some("neura".into()),
                mounted,
                protection: if mounted { Protection::Protected } else { Protection::Inactive },
                notes: if mounted { vec![] } else { vec!["not mounted".into()] },
                git: None,
            });
            let mut xd = WsData::default();
            xd.subjects.insert("experiment".into(), subject_s4("experiment", "Everything this experiment changed", "faster-scheduler"));
            f.data.insert(name.into(), xd);
        }
        f.data.insert("website".into(), WsData::default());

        let mut d = WsData { entries: Vec::new(), ..Default::default() };
        d.entries = vec![
            entry("s4", EntryKind::Session, "2026-12-21 14:32", "Codex", "Runtime optimization", "24 files changed · 112 revisions", Some(Confidence::Confirmed), Some(Coverage::Complete), vec![Action::Review, Action::Diff, Action::Undo]),
            entry("s3", EntryKind::Session, "2026-12-21 13:48", "Claude", "Scheduler refactor", "12 files changed · 64 revisions", Some(Confidence::Observed), Some(Coverage::Partial), vec![Action::Review, Action::Diff, Action::Undo]),
            entry("g120", EntryKind::Group, "2026-12-21 12:20", "You", "Manual edits", "5 files changed", Some(Confidence::Mixed), Some(Coverage::Complete), vec![Action::Review, Action::Diff, Action::Undo]),
            {
                let mut e = entry("c182", EntryKind::Checkpoint, "2026-12-21 11:45", "Codex", "All tests passed", "Checkpoint #182", None, None, vec![Action::Diff, Action::Restore]);
                e.lines = vec!["tests passed: 157/157".into()];
                e
            },
            entry("g110", EntryKind::External, "2026-12-21 10:02", "unknown", "Changed outside the mount", "1 file", Some(Confidence::Unattributed), Some(Coverage::Partial), vec![Action::Review]),
            {
                let mut e = entry("", EntryKind::FirstRecord, "2026-12-20 18:00", "You", "First recorded", "312 files", None, None, vec![]);
                e.reference = None;
                e
            },
        ];
        d.entries[0].branches = vec!["experiment/concurrent-gc".into()];
        d.entries[1].branches = vec!["main".into()];
        d.entries[2].branches = vec!["main".into(), "experiment/concurrent-gc".into()];
        d.branches = vec!["experiment/concurrent-gc".into(), "main".into(), "detached:9f5ab5f".into()];
        d.revisions.insert("s4".into(), vec![
            Revision { reference: "v182".into(), path: Some("src/scheduler.rs".into()), renamed_from: None, branch: Some("experiment/concurrent-gc".into()), time: t(2, "2026-12-21 14:02"), what: "modified".into(), bytes: Some(3950), writer: "codex".into(), session: Some("s4".into()), outside: false, held: true },
            Revision { reference: "v184".into(), path: Some("src/scheduler.rs".into()), renamed_from: None, branch: Some("experiment/concurrent-gc".into()), time: t(4, "2026-12-21 14:07"), what: "modified".into(), bytes: Some(4188), writer: "codex".into(), session: Some("s4".into()), outside: false, held: true },
        ]);
        let side = |x: &str| text_side(x);
        d.details.insert("src/scheduler.rs".into(), Detail {
            path: "src/scheduler.rs".into(),
            decision: Decision::Conflict,
            note: "you edited lines 40-44 after the session; the reversal overlaps them".into(),
            before: side("fn schedule() {\n    for task in queue.drain() {\n        run(task);\n    }\n}\n"),
            after: side("fn schedule() {\n    let batch = queue.take_batch(64);\n    batch.par_iter().for_each(run);\n}\n"),
            current: side("fn schedule() {\n    let batch = queue.take_batch(128);\n    batch.par_iter().for_each(run);\n}\n"),
            proposed: None,
            marked: Some("fn schedule() {\n<<<<<<< now\n    let batch = queue.take_batch(128);\n    batch.par_iter().for_each(run);\n=======\n    for task in queue.drain() {\n        run(task);\n    }\n>>>>>>> restored\n}\n".into()),
            conflicts: 1,
        });
        d.details.insert("src/main.rs".into(), Detail {
            path: "src/main.rs".into(),
            decision: Decision::Merged,
            note: "your later edit at line 12 is kept".into(),
            before: side("a\nb\n"),
            after: side("a\nB\n"),
            current: side("a\nB\nc\n"),
            proposed: Some(side("a\nb\nc\n")),
            marked: Some("a\nb\nc\n".into()),
            conflicts: 0,
        });
        d.proposals = vec![Proposal { id: 1, reference: "s3".into(), note: Some("go back to the previous scheduler".into()), by: "Claude".into() }];
        d.subjects.insert("s4".into(), subject_s4("s4", "Runtime optimization", "Codex"));
        let mut s3 = subject_s4("s3", "Scheduler refactor", "Claude");
        s3.confidence = Some(Confidence::Observed);
        s3.coverage = Some(Coverage::Partial);
        s3.notes = vec!["observed process name only: not confirmed by an integration".into(), "src/io.rs changed outside the mount during this window".into()];
        d.subjects.insert("s3".into(), s3);
        d.subjects.insert("g120".into(), subject_s4("g120", "Manual edits", "You"));
        let mut c = subject_s4("c182", "All tests passed", "Codex");
        c.kind = EntryKind::Checkpoint;
        d.subjects.insert("c182".into(), c);
        d.subjects.insert("g110".into(), subject_s4("g110", "Changed outside the mount", "unknown"));

        d.diffs.insert(("s4".into(), "src/scheduler.rs".into()), Diff {
            path: "src/scheduler.rs".into(),
            before: text_side("..."),
            after: text_side("..."),
            hunks: vec![
                Hunk { before_start: 38, after_start: 38, lines: vec![
                    hl(" ", "fn schedule(queue: &mut Queue) {"),
                    hl("-", "    for task in queue.drain() {"),
                    hl("-", "        run(task);"),
                    hl("+", "    let batch = queue.take_batch(64);"),
                    hl("+", "    batch.par_iter().for_each(run);"),
                    hl("+", "    queue.release(batch);"),
                    hl(" ", "    }"),
                    hl(" ", "}"),
                ] },
                Hunk { before_start: 90, after_start: 91, lines: vec![
                    hl(" ", "const WORKERS: usize = 4;"),
                    hl("-", "const BATCH: usize = 1;"),
                    hl("+", "const BATCH: usize = 64;"),
                ] },
            ],
        });
        d.diffs.insert(("s4".into(), "assets/logo\\x80.png".into()), Diff {
            path: "assets/logo\\x80.png".into(),
            before: Side { state: SideState::Present, text: None, binary: true, bytes: 48_213 },
            after: Side { state: SideState::Present, text: None, binary: true, bytes: 51_002 },
            hunks: vec![],
        });

        d.history.insert("src/scheduler.rs".into(), vec![
            Revision { reference: "v185".into(), path: Some("src/scheduler.rs".into()), renamed_from: None, branch: Some("experiment/concurrent-gc".into()), time: t(5, "2026-12-21 14:10"), what: "modified".into(), bytes: Some(4210), writer: "unknown".into(), session: None, outside: true, held: true },
            Revision { reference: "v184".into(), path: Some("src/scheduler.rs".into()), renamed_from: None, branch: Some("experiment/concurrent-gc".into()), time: t(4, "2026-12-21 14:07"), what: "modified".into(), bytes: Some(4188), writer: "codex".into(), session: Some("s4".into()), outside: false, held: true },
            Revision { reference: "v183".into(), path: Some("src/scheduler.rs".into()), renamed_from: None, branch: Some("experiment/concurrent-gc".into()), time: t(3, "2026-12-21 14:04"), what: "modified".into(), bytes: Some(4002), writer: "code".into(), session: None, outside: false, held: true },
            Revision { reference: "v182".into(), path: Some("src/scheduler.rs".into()), renamed_from: None, branch: Some("experiment/concurrent-gc".into()), time: t(2, "2026-12-21 14:02"), what: "modified".into(), bytes: Some(3950), writer: "codex".into(), session: Some("s4".into()), outside: false, held: true },
            Revision { reference: "v101".into(), path: Some("src/scheduler.rs".into()), renamed_from: Some("src/sched.rs".into()), branch: Some("main".into()), time: t(1, "2026-12-21 14:01"), what: "renamed".into(), bytes: Some(3900), writer: "git".into(), session: None, outside: false, held: true },
            Revision { reference: "v100".into(), path: Some("src/sched.rs".into()), renamed_from: None, branch: None, time: t(1, "2026-12-21 14:00"), what: "first recorded".into(), bytes: Some(3900), writer: "".into(), session: None, outside: false, held: false },
        ]);

        let undo_s4 = Preview {
            token: String::new(),
            title: "Undo Codex session s4: Runtime optimization".into(),
            facts: vec![
                "2 files can be restored exactly.".into(),
                "Your staged Git changes are not touched: Amber never writes the Git index, HEAD or branches.".into(),
                "A checkpoint of the files that change is taken first.".into(),
            ],
            mounted: true,
            text: "undo s4\n  exact     src/runtime.rs\n  conflict  src/scheduler.rs\n  ...".into(),
            files: vec![
                planned("src/runtime.rs", Decision::Exact, "", 12, 30, 0, &[Choice::Keep, Choice::Apply], Choice::Apply),
                planned("src/pool.rs", Decision::Exact, "", 4, 9, 0, &[Choice::Keep, Choice::Apply], Choice::Apply),
                planned("src/scheduler.rs", Decision::Conflict, "you edited lines 40-44 after the session; the reversal overlaps them", 6, 3, 2, &[Choice::Keep, Choice::Earlier, Choice::Edited], Choice::Keep),
                planned("src/main.rs", Decision::Merged, "your later edit at line 12 is kept; the session's change is reversed around it", 2, 5, 0, &[Choice::Keep, Choice::Apply, Choice::Earlier, Choice::Edited], Choice::Keep),
                planned("README.md", Decision::Review, "written by a shared editor process: attribution is mixed", 1, 1, 0, &[Choice::Keep, Choice::Apply], Choice::Keep),
                planned("docs/old-notes.md", Decision::MissingHistory, "the earlier state isn't recorded", 0, 0, 0, &[], Choice::Keep),
                planned("assets/logo\\x80.png", Decision::AlreadyRestored, "already holds the earlier state", 0, 0, 0, &[], Choice::Keep),
            ],
        };
        d.previews.insert(key("undo", "s4"), undo_s4.clone());
        let mut undo_s3 = undo_s4.clone();
        undo_s3.title = "Undo Claude session s3: Scheduler refactor".into();
        d.previews.insert(key("undo", "s3"), undo_s3.clone());
        d.previews.insert(key("undo", "g120"), undo_s3);
        d.previews.insert(key("restore", "c182"), Preview {
            token: String::new(),
            title: "Restore checkpoint c182".into(),
            facts: vec!["Every file of a checkpoint restore needs review.".into()],
            mounted: true,
            text: String::new(),
            files: vec![
                planned("src/scheduler.rs", Decision::Review, "differs from the checkpoint", 3, 6, 0, &[Choice::Keep, Choice::Apply], Choice::Keep),
                planned("src/runtime.rs", Decision::Review, "differs from the checkpoint", 30, 12, 0, &[Choice::Keep, Choice::Apply], Choice::Keep),
            ],
        });
        for v in ["v185", "v184", "v183", "v182", "v100"] {
            d.previews.insert(key("restore", v), Preview {
                token: String::new(),
                title: format!("Restore src/scheduler.rs to {v}"),
                facts: vec![],
                mounted: true,
                text: String::new(),
                files: vec![{
                    let mut f = planned("src/scheduler.rs", Decision::Review, "", 2, 2, 0, &[Choice::Keep, Choice::Apply], Choice::Keep);
                    f.hunks = vec![
                        Hunk { before_start: 38, after_start: 38, lines: vec![hl("-", "    let batch = queue.take_batch(64);"), hl("+", "    for task in queue.drain() {")] },
                        Hunk { before_start: 91, after_start: 91, lines: vec![hl("-", "const BATCH: usize = 64;"), hl("+", "const BATCH: usize = 1;")] },
                    ];
                    f
                }],
            });
        }
        for x in ["faster-scheduler", "claude-scheduler"] {
            d.previews.insert(key("import", x), Preview {
                token: String::new(),
                title: format!("Import {x} into neura"),
                facts: vec!["A three-way merge per file, with the experiment's baseline as the base.".into()],
                mounted: true,
                text: String::new(),
                files: vec![
                    planned("src/scheduler.rs", Decision::Merged, "your independent edit at line 12 is kept", 20, 8, 0, &[Choice::Keep, Choice::Apply, Choice::Theirs], Choice::Keep),
                    planned("src/pool.rs", Decision::Conflict, "both changed lines 3-9", 4, 4, 1, &[Choice::Keep, Choice::Theirs], Choice::Keep),
                    planned("bench/results.txt", Decision::Review, "new in the experiment", 10, 0, 0, &[Choice::Keep, Choice::Apply], Choice::Keep),
                ],
            });
        }
        d.checkpoints = vec![
            Checkpoint { reference: "c182".into(), kind: "manual".into(), name: Some("Last known green".into()), time: t(1, "2026-12-21 11:45"), files: 312, complete: true, results: vec![RunResult { kind: ResultKind::Tests, passed: Some(true), name: Some("cargo test".into()), value: None, summary: Some("157/157".into()), time: t(1, "2026-12-21 11:44") }] },
            Checkpoint { reference: "c1".into(), kind: "baseline".into(), name: None, time: t(0, "2026-12-20 18:00"), files: 312, complete: false, results: vec![] },
        ];
        d.restorations = vec![Restoration { reference: "r7".into(), time: t(1, "2026-12-20 19:12"), kind: "restore".into(), source: "v77".into(), state: "applied".into(), applied: 1, steps: 1, checkpoint: Some("c90".into()) }];
        d.experiments = vec!["faster-scheduler".into(), "claude-scheduler".into()];
        d.coverage = vec![
            Place { place: "The mounted workspace /home/user/Amber/neura".into(), sight: Sight::Protected, notes: vec![] },
            Place { place: "The backing folder /home/user/Projects/neura, written directly".into(), sight: Sight::Unobserved, notes: vec!["found afterwards as outside changes".into()] },
            Place { place: "Another Git worktree of the repository".into(), sight: Sight::Unregistered, notes: vec![] },
            Place { place: "A container that binds the mounted workspace".into(), sight: Sight::PartiallyObserved, notes: vec!["its processes can't be named".into()] },
            Place { place: "A remote machine, a cloud agent, a network copy".into(), sight: Sight::Unobserved, notes: vec![] },
        ];
        d.privacy = Some(Privacy { revisions: 1840, objects: 1201, bytes: 640_000_000, state: "/home/user/.local/state/amber/neura".into(), history_hidden: Some(false), task_text: true, lines: vec![".amber/ is readable by any program running as you".into()] });
        d.integrations = Integrations {
            integrations: vec![Integration { id: 1, name: "Codex".into(), capabilities: vec!["task".into(), "result".into(), "propose".into()], connected: true, verified: true }],
            participants: vec![
                Participant { id: "p1".into(), label: "Codex".into(), kind: "integration".into(), method: "registered integration".into(), confidence: Confidence::Confirmed, processes: vec!["codex".into()], first_seen: t(1, "2026-12-20 18:00"), last_seen: t(9, "2026-12-21 14:32"), sessions: vec!["s4".into()], revisions: Some(112), notes: vec![] },
                Participant { id: "p2".into(), label: "claude".into(), kind: "".into(), method: "observed process name".into(), confidence: Confidence::Observed, processes: vec!["claude (process 4121 started at tick 90122)".into()], first_seen: t(1, "2026-12-21 13:40"), last_seen: t(8, "2026-12-21 13:50"), sessions: vec!["s3".into()], revisions: Some(64), notes: vec!["the name of a process, not who ran it".into()] },
            ],
        };
        f.data.insert("neura".into(), d);
        f
    }
}

#[allow(clippy::too_many_arguments)]
pub fn entry(r: &str, kind: EntryKind, time: &str, who: &str, title: &str, summary: &str, confidence: Option<Confidence>, coverage: Option<Coverage>, actions: Vec<Action>) -> Entry {
    Entry {
        reference: Some(r.into()),
        kind,
        time: t(1_797_000_000, time),
        who: who.into(),
        title: title.into(),
        summary: summary.into(),
        confidence,
        coverage,
        in_progress: false,
        branches: vec![],
        lines: vec![],
        actions,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn planned(path: &str, decision: Decision, note: &str, added: u64, removed: u64, conflicts: u64, choices: &[Choice], default: Choice) -> Planned {
    Planned { path: path.into(), decision, note: note.into(), added, removed, conflicts, choices: choices.to_vec(), default, hunks: vec![] }
}

fn subject_s4(r: &str, title: &str, who: &str) -> Subject {
    let fc = |p: &str, c: ChangeKind, a, rm, rv, outside, w: &[&str]| FileChange {
        path: p.into(),
        change: c,
        added: a,
        removed: rm,
        revisions: rv,
        outside,
        writers: w.iter().map(|s| s.to_string()).collect(),
        confidence: Some(Confidence::Confirmed),
        renamed_from: None,
    };
    Subject {
        reference: r.into(),
        kind: EntryKind::Session,
        title: title.into(),
        who: who.into(),
        from: t(1, "2026-12-21 14:02"),
        to: Some(t(2, "2026-12-21 14:18")),
        confidence: Some(Confidence::Confirmed),
        coverage: Some(Coverage::Complete),
        notes: vec![],
        files: vec![
            fc("src/scheduler.rs", ChangeKind::Modified, 3, 2, 14, false, &["codex"]),
            fc("src/runtime.rs", ChangeKind::Modified, 30, 12, 40, false, &["codex"]),
            fc("src/pool.rs", ChangeKind::Created, 9, 0, 3, false, &["codex"]),
            fc("docs/old-notes.md", ChangeKind::Deleted, 0, 20, 1, false, &["codex"]),
            fc("assets/logo\\x80.png", ChangeKind::Modified, 0, 0, 2, false, &["codex"]),
            fc("src/very/deeply/nested/module/path/that/goes/on/and/on/for/a/long/time/handlers.rs", ChangeKind::Modified, 1, 1, 1, true, &["codex", "?"]),
        ],
        results: vec![RunResult { kind: ResultKind::Tests, passed: Some(true), name: Some("cargo test".into()), value: None, summary: Some("157/157 passed".into()), time: t(3, "2026-12-21 14:17") }, RunResult { kind: ResultKind::Benchmark, passed: None, name: Some("throughput".into()), value: Some("+26.3%".into()), summary: None, time: t(3, "2026-12-21 14:18") }],
        pinned: Some(false),
        counts: Some(Counts { modified: 4, created: 1, deleted: 1, revisions: 61 }),
        attribution: Some(AttributionCounts { confirmed: 5, observed: 0, mixed: 1, unattributed: 0 }),
    }
}

mod erased {
    pub trait Ser {
        fn to_value(&self) -> serde_json::Value;
    }
    impl<T: serde::Serialize> Ser for T {
        fn to_value(&self) -> serde_json::Value {
            serde_json::to_value(self).expect("serializable")
        }
    }
}
