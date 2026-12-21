//! The interface driven through its accessible labels against the scripted
//! server in `support/fake.rs`.

mod support;

use amber_gui::protocol::{Protection, Workspace};
use egui_kittest::kittest::Queryable;
use serde_json::json;
use support::{Fake, harness, type_into};

fn open_timeline(h: &mut egui_kittest::Harness<'static, amber_gui::App>) {
    h.get_by_label("Open timeline neura").click();
    h.run();
}

#[test]
fn timeline_review_diff_preview_choices_apply_result_take_back() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    // The mock-up's entries, with their actions only.
    h.get_by_label_contains("Runtime optimization");
    h.get_by_label("Undo eligible changes s4");
    assert!(h.query_by_label("Undo eligible changes c182").is_none(), "c182 lists no undo");
    h.get_by_label("Restore c182");
    h.get_by_label_contains("Changed outside the mount");

    h.get_by_label("Review s4").click();
    h.run();
    h.get_by_label_contains("attribution: confirmed");
    h.get_by_label_contains("157/157 passed");
    h.get_by_label("Diff src/scheduler.rs").click();
    h.run();
    h.get_by_label_contains("batch.par_iter().for_each(run);");
    h.get_by_label("Side by side").click();
    h.run();
    h.get_by_label_contains("queue.take_batch(64)");
    // A binary file is described, not drawn.
    h.get_by_label("Diff assets/logo\\x80.png").click();
    h.run();
    h.get_by_label_contains("binary content is compared by size only");

    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    assert!(fake.lock().unwrap().requests("apply").is_empty(), "opening a preview applies nothing");
    h.get_by_label_contains("with later changes");
    h.get_by_label_contains("you edited lines 40-44");
    // Defaults as given: two exact files apply.
    h.get_by_label("Apply: change 2 files");
    // Choices are limited to what the server lists.
    assert!(h.query_by_label("apply: src/scheduler.rs").is_none());
    assert!(h.query_by_label("keep: docs/old-notes.md").is_none());
    h.get_by_label("earlier: src/scheduler.rs").click();
    h.run();
    h.get_by_label("apply: README.md").click();
    h.run();
    h.get_by_label("keep: src/pool.rs").click();
    h.run();
    h.get_by_label("Apply: change 3 files").click();
    h.run();

    let applies = fake.lock().unwrap().requests("apply");
    assert_eq!(applies.len(), 1);
    let p = &applies[0]["params"];
    assert_eq!(p["kind"], "undo");
    assert_eq!(p["ref"], "s4");
    assert!(p.get("paths").is_none());
    assert_eq!(p["select"], json!(["src/runtime.rs", "README.md"]));
    assert_eq!(p["earlier"], json!(["src/scheduler.rs"]));
    assert_eq!(p["keep"], json!(["src/pool.rs", "src/main.rs", "docs/old-notes.md", "assets/logo\\x80.png"]));

    h.get_by_label_contains("changed 3 of 7 files");
    h.get_by_label_contains("took checkpoint");
    h.get_by_label("Take this back").click();
    h.run();
    h.get_by_label_contains("Take back restoration");
    h.get_by_label("Apply: change 3 files").click();
    h.run();
    let applies = fake.lock().unwrap().requests("apply");
    assert_eq!(applies.len(), 2);
    assert!(applies[1]["params"]["ref"].as_str().unwrap().starts_with('r'));
}

fn all_unprotected(f: &mut Fake) {
    for w in &mut f.workspaces {
        if w.protection == Protection::Protected {
            w.protection = Protection::Degraded;
            w.notes = vec!["3 tracked files changed outside the mount".into()];
        }
    }
}

#[test]
fn never_shows_protected_unless_the_server_says_so() {
    let mut f = Fake::demo();
    all_unprotected(&mut f);
    f.workspaces.push(Workspace { name: "odd".into(), protection: "half".into(), ..f.workspaces[1].clone() });
    let (mut h, _) = harness(f);
    let protected = |h: &egui_kittest::Harness<'static, amber_gui::App>| {
        h.query_by_label("protected").is_some() || h.query_by_label_contains("directory protected").is_some()
    };
    assert!(!protected(&h));
    assert!(h.query_all_by_label_contains("3 tracked files changed outside the mount").count() >= 1);
    h.get_by_label_contains("Protection: half");
    open_timeline(&mut h);
    assert!(!protected(&h));
    h.get_by_label_contains("Degraded");
    assert!(h.query_all_by_label_contains("3 tracked files changed outside the mount").count() >= 1);
}

#[test]
fn protected_is_shown_when_the_server_says_so() {
    let (mut h, _) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Working directory protected");
}

#[test]
fn a_stale_token_previews_again_and_says_why() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    fake.lock().unwrap().stale_next_apply = true;
    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    h.get_by_label("Apply: change 2 files").click();
    h.run();
    h.get_by_label_contains("src/scheduler.rs changed after the preview");
    assert_eq!(fake.lock().unwrap().requests("preview").len(), 2, "a new preview was asked for");
    // Applying again uses the new token.
    h.get_by_label("Apply: change 2 files").click();
    h.run();
    let f = fake.lock().unwrap();
    let applies = f.requests("apply");
    assert_eq!(applies.len(), 2);
    assert_ne!(applies[0]["params"]["token"], applies[1]["params"]["token"]);
    drop(f);
    h.get_by_label("Take this back");
}

#[test]
fn an_unmounted_workspace_cannot_apply() {
    let mut f = Fake::demo();
    f.ws_mut("neura").mounted = false;
    let (mut h, fake) = harness(f);
    open_timeline(&mut h);
    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    h.get_by_label_contains("isn't mounted");
    h.get_by_label("Apply: change 2 files").click();
    h.run();
    assert!(fake.lock().unwrap().requests("apply").is_empty());
}

#[test]
fn errors_are_shown() {
    let mut f = Fake::demo();
    f.fail = Some(("checkpoints.create".into(), "refused".into(), "no space left for the checkpoint".into()));
    let (mut h, _) = harness(f);
    open_timeline(&mut h);
    h.get_by_label("Create checkpoint").click();
    h.run();
    h.get_by_label_contains("no space left for the checkpoint");
    h.get_by_label("Dismiss error 1").click();
    h.run();
    assert!(h.query_by_label_contains("no space left").is_none());
}

#[test]
fn preview_errors_are_shown() {
    let (mut h, _) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Review g110").click();
    h.run();
    // g110 has no undo listed; a refused preview from history is shown in the dialog.
    assert!(h.query_by_label("Undo eligible changes g110").is_none());
    h.get_by_label("History of src/scheduler.rs").click();
    h.run();
    h.get_by_label("Undo change v184").click();
    h.run();
    h.get_by_label_contains("refused");
}

#[test]
fn deleting_needs_a_confirmation_for_that_one_action() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Checkpoints").click();
    h.run();
    h.get_by_label("Delete c182").click();
    h.run();
    assert!(fake.lock().unwrap().requests("checkpoints.delete").is_empty());
    h.get_by_label("Cancel confirmation").click();
    h.run();
    assert!(fake.lock().unwrap().requests("checkpoints.delete").is_empty());
    h.get_by_label("Delete c182").click();
    h.run();
    h.get_by_label("Confirm: Delete c182").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("checkpoints.delete").len(), 1);
    assert!(h.query_by_label("Delete c182").is_none());
}

#[test]
fn destructive_requests_are_refused_without_confirmation() {
    let (mut h, fake) = harness(Fake::demo());
    h.state_mut().handle(amber_gui::app::Msg::Call(amber_gui::protocol::Call::WorkspacesRemove { name: "neura".into() }));
    h.run();
    assert!(fake.lock().unwrap().requests("workspaces.remove").is_empty());
    h.get_by_label_contains("Refused to send without confirmation");
}

#[test]
fn removing_a_workspace_and_discarding_an_experiment_are_confirmed() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Remove website").click();
    h.run();
    h.get_by_label("Confirm: Remove website").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("workspaces.remove").len(), 1);

    h.get_by_label("Experiments").click();
    h.run();
    h.get_by_label("Discard claude-scheduler").click();
    h.run();
    assert!(fake.lock().unwrap().requests("experiments.discard").is_empty());
    h.get_by_label("Confirm: Discard claude-scheduler").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("experiments.discard").len(), 1);
}

#[test]
fn forget_previews_then_confirms() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Coverage & Privacy").click();
    h.run();
    h.get_by_label_contains("A container that binds the mounted workspace");
    type_into(&mut h, "Path to forget", "secrets.env");
    h.get_by_label("Preview forget").click();
    h.run();
    h.get_by_label_contains("3 revisions of this path go");
    h.get_by_label("Forget secrets.env").click();
    h.run();
    assert!(fake.lock().unwrap().requests("forget").is_empty());
    h.get_by_label("Confirm: Forget secrets.env").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("forget").len(), 1);
}

#[test]
fn an_unknown_protocol_version_ends_the_session() {
    let mut f = Fake::demo();
    f.protocol = 2;
    let (mut h, fake) = harness(f);
    h.run();
    h.get_by_label_contains("another client protocol");
    assert_eq!(fake.lock().unwrap().methods(), vec!["hello"]);
}

#[test]
fn a_server_that_cannot_start_is_shown_and_can_be_restarted() {
    use amber_gui::{App, launch::Launcher};
    let mut tries = 0;
    let connect = Box::new(move || {
        tries += 1;
        if tries == 1 {
            Err("could not start amber client: No such file or directory".to_string())
        } else {
            let (_, handler) = Fake::demo().into_shared();
            Ok(amber_gui::client::Client::in_process(handler))
        }
    });
    let app = App::new("/nonexistent/amber".into(), connect, Launcher::recording());
    let mut h = egui_kittest::Harness::builder()
        .with_size([1280.0, 1400.0])
        .with_max_steps(40)
        .build_ui_state(|ui, app: &mut App| amber_gui::ui::frame(ui, app), app);
    h.run();
    h.get_by_label_contains("No such file or directory");
    h.get_by_label("Restart server").click();
    h.run();
    h.get_by_label("Open timeline neura");
}

#[test]
fn launcher_mounts_and_installs_the_login_service() {
    let (mut h, _) = harness(Fake::demo());
    h.get_by_label("Mount website").click();
    h.run();
    h.get_by_label("Mount at login neura").click();
    h.run();
    h.get_by_label_contains("systemctl --user enable --now amber-neura.service");
    h.get_by_label("Run these commands").click();
    h.run();
    h.get_by_label("Close login service").click();
    h.run();
    h.get_by_label("Open in application neura").click();
    h.run();
    let rec = h.state().launcher.recorded();
    assert_eq!(
        rec,
        vec![
            "/usr/bin/amber workspace open website",
            "/usr/bin/amber service install neura",
            "systemctl --user daemon-reload",
            "systemctl --user enable --now amber-neura.service",
            "xdg-open /home/user/Amber/neura",
        ]
    );
}

#[test]
fn experiments_compare_and_import_with_theirs() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Experiments").click();
    h.run();
    h.get_by_label("Compare experiments").click();
    h.run();
    h.get_by_label_contains("1.34x");
    h.get_by_label("Review experiment faster-scheduler").click();
    h.run();
    h.get_by_label("Diff src/runtime.rs").click();
    h.run();
    h.get_by_label("Back").click();
    h.run();
    h.get_by_label("Import faster-scheduler").click();
    h.run();
    h.get_by_label("theirs: src/pool.rs").click();
    h.run();
    h.get_by_label("apply: src/scheduler.rs").click();
    h.run();
    h.get_by_label("Apply: change 2 files").click();
    h.run();
    let f = fake.lock().unwrap();
    let a = &f.requests("apply")[0]["params"];
    assert_eq!(a["kind"], "import");
    assert_eq!(a["ref"], "faster-scheduler");
    assert_eq!(a["workspace"], "neura");
    assert_eq!(a["theirs"], json!(["src/pool.rs"]));
    assert_eq!(a["keep"], json!(["bench/results.txt"]));
    let d = f.requests("diff");
    assert_eq!(d[0]["params"]["workspace"], "faster-scheduler");
    assert_eq!(d[0]["params"]["ref"], "experiment");
}

#[test]
fn file_history_restores_a_version_through_a_preview() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("File History").click();
    h.run();
    type_into(&mut h, "Path", "src/scheduler.rs");
    h.get_by_label("Show history").click();
    h.run();
    h.get_by_label_contains("outside the mount");
    h.get_by_label("Show change v183").click();
    h.run();
    h.get_by_label("Restore version v183").click();
    h.run();
    h.get_by_label("apply: src/scheduler.rs").click();
    h.run();
    h.get_by_label("Apply: change 1 file").click();
    h.run();
    let f = fake.lock().unwrap();
    assert_eq!(f.requests("apply")[0]["params"]["ref"], "v183");
    assert_eq!(f.requests("apply")[0]["params"]["kind"], "restore");
}

#[test]
fn sessions_create_rename_pin_and_delete() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("AI Sessions").click();
    h.run();
    type_into(&mut h, "Session name", "Pairing on the parser");
    h.get_by_label("Create session").click();
    h.run();
    let f = fake.lock().unwrap();
    let c = &f.requests("sessions.create")[0]["params"];
    assert_eq!(c["from"], "-1h");
    assert_eq!(c["name"], "Pairing on the parser");
    drop(f);
    h.get_by_label("Pin session").click();
    h.run();
    h.get_by_label("Unpin session");
    let r = fake.lock().unwrap().requests("sessions.create").len();
    assert_eq!(r, 1);
    h.get_by_label_contains("Delete session s").click();
    h.run();
    assert!(fake.lock().unwrap().requests("sessions.delete").is_empty());
    h.get_by_label_contains("Confirm: Delete s").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("sessions.delete").len(), 1);
}

#[test]
fn proposals_are_only_proposals() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label_contains("Claude proposes restoring s3");
    h.get_by_label("Preview proposal 1").click();
    h.run();
    assert!(fake.lock().unwrap().requests("apply").is_empty());
    h.get_by_label("Cancel preview").click();
    h.run();
    h.get_by_label("Dismiss proposal 1").click();
    h.run();
    assert!(h.query_by_label("Dismiss proposal 1").is_none());
}

#[test]
fn add_workspace_explains_where_to_open_it() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Add workspace").click();
    h.run();
    h.get_by_label_contains("Where applications must open it");
    type_into(&mut h, "Folder", "/tmp/proj");
    h.get_by_label("Add /.amber/ to the repository's .git/info/exclude").click();
    h.run();
    h.get_by_label("Confirm add workspace").click();
    h.run();
    h.get_by_label_contains("registered proj");
    let f = fake.lock().unwrap();
    let a = &f.requests("workspaces.add")[0]["params"];
    assert_eq!(a["dir"], "/tmp/proj");
    assert_eq!(a["git_exclude"], true);
    assert_eq!(a["automount"], false);
}

#[test]
fn every_screen_renders_and_has_an_empty_state() {
    let mut f = Fake::demo();
    let d = f.data.get_mut("neura").unwrap();
    d.entries.clear();
    d.checkpoints.clear();
    d.restorations.clear();
    d.experiments.clear();
    d.proposals.clear();
    let (mut h, _) = harness(f);
    for (screen, text) in [
        ("Activity", "Nothing recorded yet"),
        ("AI Sessions", "No sessions in the timeline"),
        ("File History", "Choose a file"),
        ("Checkpoints", "No checkpoints"),
        ("Experiments", "No experiments"),
        ("Recovery", "No restorations yet"),
        ("Coverage & Privacy", "Where Amber sees changes"),
        ("Settings", "What this window may do"),
    ] {
        h.get_by_label(screen).click();
        h.run();
        h.get_by_label_contains(text);
    }
}
