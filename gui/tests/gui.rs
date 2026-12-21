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
        .with_context_setup(amber_gui::ui::setup_style)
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


// Second round: overview, filters, ranges, session review, history
// comparisons, hunks, the three-way view, worktrees and participants.

#[test]
fn overview_shows_what_amber_gives_and_git_state_as_gits() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Overview of neura").click();
    h.run();
    h.get_by_label_contains("31 modified, 4 created, 2 deleted");
    h.get_by_label_contains("every recorded version");
    h.get_by_label_contains("observed process name");
    h.get_by_label_contains("Working directory protected");
    assert!(h.query_by_label_contains("node_modules/").is_none(), "exclusions are listed on request");
    h.get_by_label("Inspect exclusions").click();
    h.run();
    h.get_by_label_contains("node_modules/");
    h.state().launcher.respond(
        "git --no-optional-locks -C /home/user/Projects/neura status --porcelain=v1 --branch",
        amber_gui::launch::Captured::success("## experiment/concurrent-gc\n M src/main.rs\n"),
    );
    h.get_by_label("View Git state").click();
    h.run();
    h.get_by_label_contains("Git's output, not Amber's record");
    h.get_by_label_contains("M src/main.rs");
    h.get_by_label("Unmount safely").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("workspaces.unmount").len(), 1);
    assert_eq!(
        h.state().launcher.recorded(),
        vec!["git --no-optional-locks -C /home/user/Projects/neura status --porcelain=v1 --branch"],
        "git only reads"
    );
}

#[test]
fn an_older_server_without_overview_is_said_plainly() {
    let mut f = Fake::demo();
    f.unknown = vec!["overview".into()];
    let (mut h, _) = harness(f);
    h.get_by_label("Overview of neura").click();
    h.run();
    h.get_by_label_contains("Amber didn't give an overview: unknown-method");
    h.get_by_label("Activity").click();
    h.run();
    h.get_by_label("Filters").click();
    h.run();
    h.get_by_label_contains("Amber offered no branches to filter by (unknown-method");
    h.get_by_label("Review s4");
}

#[test]
fn filters_are_sent_for_the_server_to_select() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    // Branches are shown only where Amber recorded them.
    assert_eq!(h.query_all_by_label("on main").count(), 2);
    assert!(h.query_by_label("on detached:9f5ab5f").is_none());
    h.get_by_label("Filters").click();
    h.run();
    h.get_by_label_contains("a checkout's own writes are recorded on the branch it left");
    h.get_by_label("Branch").click();
    h.run();
    h.get_by_label("main").click();
    h.run();
    type_into(&mut h, "File or folder", "src/");
    h.get_by_label("Apply filters").click();
    h.run();
    let last = fake.lock().unwrap().requests("status").last().cloned().unwrap();
    assert_eq!(last["params"]["filter"], json!({"branch": "main", "path": "src/"}));
    // The server selected: s4 (another branch) isn't listed.
    assert!(h.query_by_label("Review s4").is_none());
    h.get_by_label("Review s3");
    h.get_by_label_contains("branch: main");
    h.get_by_label("Clear filters").click();
    h.run();
    let last = fake.lock().unwrap().requests("status").last().cloned().unwrap();
    assert!(last["params"].get("filter").is_none());
    h.get_by_label("Review s4");
}

#[test]
fn a_time_range_on_the_timeline_makes_a_session() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Range from s3").click();
    h.run();
    h.get_by_label("Range to s4").click();
    h.run();
    type_into(&mut h, "Range session name", "Afternoon refactor");
    h.get_by_label("Create session from range").click();
    h.run();
    let f = fake.lock().unwrap();
    let c = &f.requests("sessions.create")[0]["params"];
    assert_eq!(c["name"], "Afternoon refactor");
    assert_eq!(c["from"], "@1797000000");
    assert_eq!(c["to"], "@1797000000");
}

#[test]
fn session_review_counts_recovery_revisions_and_selected_undo() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Review s4").click();
    h.run();
    h.get_by_label_contains("4 modified, 1 created, 1 deleted; 61 revisions");
    h.get_by_label_contains("5 confirmed, 0 observed, 1 mixed, 0 unattributed");
    h.get_by_label_contains("What an undo would do now");
    h.get_by_label_contains("2 restore exactly");
    assert!(fake.lock().unwrap().requests("apply").is_empty());

    h.get_by_label("Show revisions s4").click();
    h.run();
    h.get_by_label("Show change v182").click();
    h.run();
    {
        let f = fake.lock().unwrap();
        let d = f.requests("diff").last().cloned().unwrap();
        assert_eq!(d["params"]["ref"], "v182");
        assert_eq!(d["params"]["path"], "src/scheduler.rs");
    }
    h.state_mut().st.review.as_mut().unwrap().checkpoint = Some("c182".into());
    h.run();
    h.get_by_label("Compare with checkpoint").click();
    h.run();
    {
        let f = fake.lock().unwrap();
        let d = f.requests("diff").last().cloned().unwrap();
        assert_eq!(d["params"]["from"], "c182");
        assert_eq!(d["params"]["to"], "current");
    }
    h.get_by_label("Compare session start with now").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("diff").last().unwrap()["params"]["from"], "start:s4");

    h.get_by_label("Select src/runtime.rs").click();
    h.run();
    h.get_by_label("Undo selected files").click();
    h.run();
    h.get_by_label("Apply: change 1 file").click();
    h.run();
    let f = fake.lock().unwrap();
    let a = &f.requests("apply")[0]["params"];
    assert_eq!(a["select"], json!(["src/runtime.rs"]));
    assert!(a["keep"].as_array().unwrap().contains(&json!("src/pool.rs")), "an exact file not chosen is kept");
}

#[test]
fn undo_of_one_revision_from_a_session_review() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Review s4").click();
    h.run();
    h.get_by_label("Show revisions s4").click();
    h.run();
    assert!(h.query_all_by_label_contains("on experiment/concurrent-gc").count() >= 2);
    h.get_by_label("Undo change v184").click();
    h.run();
    let p = fake.lock().unwrap().requests("preview").last().cloned().unwrap();
    assert_eq!(p["params"]["kind"], "undo");
    assert_eq!(p["params"]["ref"], "v184");
}

#[test]
fn export_names_a_destination_and_shows_refusals_as_given() {
    let mut f = Fake::demo();
    f.existing = vec!["/tmp/s4.patch".into()];
    let (mut h, fake) = harness(f);
    open_timeline(&mut h);
    h.get_by_label("Review s4").click();
    h.run();
    h.get_by_label("Export patch s4").click();
    h.run();
    type_into(&mut h, "Destination file", "/tmp/s4.patch");
    h.get_by_label("Confirm export").click();
    h.run();
    h.get_by_label_contains("Amber didn't export: refused: /tmp/s4.patch exists");
    type_into(&mut h, "Destination file", "-2");
    h.get_by_label("Confirm export").click();
    h.run();
    h.get_by_label_contains("Amber wrote 2.0 KiB to /tmp/s4.patch-2");
    let f = fake.lock().unwrap();
    let e = f.requests("export");
    assert_eq!(e.len(), 2);
    assert_eq!(e[1]["params"], json!({"workspace": "neura", "ref": "s4", "to": "/tmp/s4.patch-2", "format": "patch"}));
}

#[test]
fn an_experiment_from_a_session_starts_at_the_checkpoint_before_it() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Review s4").click();
    h.run();
    h.get_by_label("Create experiment from s4").click();
    h.run();
    h.get_by_label_contains("Starts from checkpoint c182");
    type_into(&mut h, "Experiment name", "retry-s4");
    h.get_by_label("Confirm create experiment").click();
    h.run();
    let f = fake.lock().unwrap();
    let x = &f.requests("experiments.new")[0]["params"];
    assert_eq!(x["from"], "c182");
    assert_eq!(x["workspace"], "neura");
    assert!(x.get("overlay").is_none());
}

#[test]
fn history_follows_renames_and_compares_with_git() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("File History").click();
    h.run();
    type_into(&mut h, "Path", "src/scheduler.rs");
    h.get_by_label("Show history").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("history").last().unwrap()["params"]["follow"], true);
    h.get_by_label_contains("renamed from src/sched.rs");
    h.get_by_label_contains("recorded as src/sched.rs");
    h.get_by_label_contains("Amber's record, newest first");

    h.get_by_label("Select v183").click();
    h.run();
    h.state().launcher.respond(
        "git -C /home/user/Projects/neura show HEAD:./src/scheduler.rs",
        amber_gui::launch::Captured::success("head version\n"),
    );
    h.get_by_label("Compare with Git HEAD").click();
    h.run();
    {
        let f = fake.lock().unwrap();
        let d = f.requests("diff").last().cloned().unwrap();
        assert_eq!(d["params"]["from"], json!({"text": "head version\n"}));
        assert_eq!(d["params"]["to"], "v183");
    }
    h.get_by_label_contains("Left: Git's output (git show), not Amber's record.");
    h.get_by_label_contains("+ v183 of src/scheduler.rs");

    // Content that isn't UTF-8 is not compared here.
    let n = fake.lock().unwrap().requests("diff").len();
    h.state().launcher.respond(
        "git -C /home/user/Projects/neura show :./src/scheduler.rs",
        amber_gui::launch::Captured::success(vec![0xff, 0x00, 0xfe]),
    );
    h.get_by_label("Compare with the Git index").click();
    h.run();
    h.get_by_label_contains("can't be compared here: Git's version isn't UTF-8 text");
    assert_eq!(fake.lock().unwrap().requests("diff").len(), n);

    h.get_by_label("Compare with the file now").click();
    h.run();
    assert!(h.query_by_label("Compare with session start").is_none(), "v183 has no session");
}

#[test]
fn history_compares_two_revisions_and_exports_one() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("File History").click();
    h.run();
    type_into(&mut h, "Path", "src/scheduler.rs");
    h.get_by_label("Show history").click();
    h.run();
    h.get_by_label("Select v184").click();
    h.run();
    h.get_by_label("Compare with session start").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("diff").last().unwrap()["params"]["from"], "start:s4");
    h.state_mut().st.history.other = Some("v182".into());
    h.run();
    h.get_by_label("Compare the two revisions").click();
    h.run();
    {
        let f = fake.lock().unwrap();
        let d = f.requests("diff").last().cloned().unwrap();
        assert_eq!((d["params"]["from"].clone(), d["params"]["to"].clone()), (json!("v182"), json!("v184")));
    }
    h.get_by_label("Export v184").click();
    h.run();
    type_into(&mut h, "Destination file", "/tmp/old-scheduler.rs");
    h.get_by_label("Confirm export").click();
    h.run();
    let f = fake.lock().unwrap();
    assert_eq!(f.requests("export")[0]["params"]["format"], "content");
    assert_eq!(f.requests("export")[0]["params"]["ref"], "v184");
}

#[test]
fn restoring_selected_hunks_previews_again() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("File History").click();
    h.run();
    type_into(&mut h, "Path", "src/scheduler.rs");
    h.get_by_label("Show history").click();
    h.run();
    h.get_by_label("Restore version v183").click();
    h.run();
    h.get_by_label("Hunk 1 of src/scheduler.rs").click();
    h.run();
    h.get_by_label("Preview selected hunks").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("preview").last().unwrap()["params"]["hunks"], json!([1]));
    h.get_by_label_contains("Only hunks 1 of this revision");
    h.get_by_label_contains("takes 1 of its 2 changes");
    // Both hunks are still listed, numbered as before; the one taken is ticked.
    h.get_by_label("Hunk 0 of src/scheduler.rs");
    assert!(h.state().st.preview.as_ref().unwrap().hunk_pick.contains(&1));
    assert!(fake.lock().unwrap().requests("apply").is_empty());
    h.get_by_label("apply: src/scheduler.rs").click();
    h.run();
    h.get_by_label("Apply: change 1 file").click();
    h.run();
    let f = fake.lock().unwrap();
    let a = &f.requests("apply")[0]["params"];
    assert_eq!(a["hunks"], json!([1]));
    assert_eq!(a["ref"], "v183");
}

#[test]
fn the_three_way_view_applies_nothing_and_edits_are_confirmed_in_full() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    h.get_by_label("Three-way view src/scheduler.rs").click();
    h.run();
    h.get_by_label_contains("Opening this view changes nothing");
    assert!(h.query_all_by_label_contains("queue.take_batch(128)").count() >= 1);
    h.get_by_label_contains("none: Amber proposes no result for a conflict");
    assert!(h.query_by_label("Accept proposed merge src/scheduler.rs").is_none(), "a conflict has no proposed result");
    {
        let f = fake.lock().unwrap();
        assert!(f.requests("apply").is_empty());
        assert_eq!(f.requests("preview.file")[0]["params"]["path"], "src/scheduler.rs");
        assert_eq!(f.requests("preview.file")[0]["params"]["ref"], "s4");
    }
    h.get_by_label("Edit from marked src/scheduler.rs").click();
    h.run();
    h.get_by_label_contains("conflict marker lines remain");
    // Leftover markers: the full-text step is refused without an explicit yes.
    h.get_by_label("Review edited text").click();
    h.run();
    assert!(h.query_by_label("Confirm edited text src/scheduler.rs").is_none());
    h.get_by_label("Keep the marker lines: I mean to write them into the file").click();
    h.run();
    h.get_by_label("Review edited text").click();
    h.run();
    h.get_by_label_contains("This exact text is written to src/scheduler.rs");
    h.get_by_label("Confirm edited text src/scheduler.rs").click();
    h.run();
    h.get_by_label_contains("Your choice for this file: your edited text");

    // A merge: start from the proposed result, no markers.
    h.get_by_label("Back to the preview").click();
    h.run();
    h.get_by_label_contains("Your text (10 lines) is written to this file when you apply.");
    h.get_by_label("Three-way view src/main.rs").click();
    h.run();
    h.get_by_label("Edit from proposed src/main.rs").click();
    h.run();
    assert!(h.query_by_label_contains("conflict marker lines remain").is_none());
    h.get_by_label("Review edited text").click();
    h.run();
    h.get_by_label("Confirm edited text src/main.rs").click();
    h.run();
    h.get_by_label("Back to the preview").click();
    h.run();
    assert!(fake.lock().unwrap().requests("apply").is_empty());
    h.get_by_label("Apply: change 4 files").click();
    h.run();
    let f = fake.lock().unwrap();
    let a = &f.requests("apply")[0]["params"];
    assert_eq!(a["edited"]["src/main.rs"], "a\nb\nc\n");
    assert!(a["edited"]["src/scheduler.rs"].as_str().unwrap().contains("<<<<<<< now"));
    assert!(!a["keep"].as_array().unwrap().contains(&json!("src/main.rs")));
}

#[test]
fn skip_and_cancel_in_the_three_way_view() {
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    h.get_by_label("Three-way view src/main.rs").click();
    h.run();
    h.get_by_label("Accept proposed merge src/main.rs").click();
    h.run();
    h.get_by_label_contains("Your choice for this file: apply");
    h.get_by_label("Skip src/main.rs").click();
    h.run();
    h.get_by_label("Three-way view src/scheduler.rs").click();
    h.run();
    h.get_by_label("Cancel everything").click();
    h.run();
    assert!(h.state().st.preview.is_none());
    assert!(fake.lock().unwrap().requests("apply").is_empty());
}

#[test]
fn a_worktree_experiment_runs_git_first_then_registers_it() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Experiments").click();
    h.run();
    h.get_by_label("New AI experiment").click();
    h.run();
    type_into(&mut h, "Experiment name", "wt-exp");
    h.get_by_label("Make it a Git worktree").click();
    h.run();
    type_into(&mut h, "Worktree folder", "/home/user/wt/wt-exp");
    h.get_by_label_contains("git -C /home/user/Projects/neura worktree add --detach /home/user/wt/wt-exp");
    h.get_by_label("Include uncommitted changes").click();
    h.run();
    type_into(&mut h, "Preferred application", "code");
    assert!(h.state().launcher.recorded().is_empty(), "shown before it runs");
    h.get_by_label("Confirm create experiment").click();
    h.run();
    assert_eq!(h.state().launcher.recorded(), vec!["git -C /home/user/Projects/neura worktree add --detach /home/user/wt/wt-exp"]);
    let f = fake.lock().unwrap();
    let x = &f.requests("experiments.new")[0]["params"];
    assert_eq!(x["dir"], "/home/user/wt/wt-exp");
    assert_eq!(x["overlay"], true);
    assert_eq!(x["application"], "code");
    drop(f);
    h.get_by_label_contains("Amber created the experiment.");
    h.get_by_label("Done").click();
    h.run();
}

#[test]
fn a_failed_worktree_creates_no_experiment() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Experiments").click();
    h.run();
    h.get_by_label("New AI experiment").click();
    h.run();
    type_into(&mut h, "Experiment name", "wt-bad");
    h.get_by_label("Make it a Git worktree").click();
    h.run();
    type_into(&mut h, "Worktree folder", "/home/user/wt/bad");
    h.state().launcher.respond(
        "git -C /home/user/Projects/neura worktree add --detach /home/user/wt/bad",
        amber_gui::launch::Captured::failure("fatal: '/home/user/wt/bad' already exists"),
    );
    h.get_by_label("Confirm create experiment").click();
    h.run();
    h.get_by_label_contains("already exists");
    assert!(fake.lock().unwrap().requests("experiments.new").is_empty());
}

#[test]
fn experiment_cards_show_application_and_keep_changes_nothing() {
    let mut f = Fake::demo();
    f.ws_mut("faster-scheduler").application = Some("code -n".into());
    let (mut h, fake) = harness(f);
    h.get_by_label("Experiments").click();
    h.run();
    assert!(h.query_all_by_label_contains(" ago)").count() >= 1, "how long it has run");
    h.get_by_label("Open in application faster-scheduler").click();
    h.run();
    assert_eq!(h.state().launcher.recorded(), vec!["code -n /home/user/Amber/faster-scheduler"]);
    h.get_by_label("Import selected changes faster-scheduler").click();
    h.run();
    h.get_by_label("Select src/pool.rs").click();
    h.run();
    h.get_by_label("Import selected changes").click();
    h.run();
    {
        let p = fake.lock().unwrap().requests("preview").last().cloned().unwrap();
        assert_eq!(p["params"]["kind"], "import");
        assert_eq!(p["params"]["workspace"], "neura");
        assert_eq!(p["params"]["paths"], json!(["src/pool.rs"]));
    }
    h.get_by_label("Cancel preview").click();
    h.run();
    h.get_by_label("Keep faster-scheduler").click();
    h.run();
    h.get_by_label_contains("Kept experiment faster-scheduler as it is; nothing changed.");
    let f = fake.lock().unwrap();
    assert!(f.requests("apply").is_empty() && f.requests("experiments.discard").is_empty());
}

#[test]
fn participants_are_labels_not_identities() {
    let (mut h, _) = harness(Fake::demo());
    h.get_by_label("Coverage & Privacy").click();
    h.run();
    h.get_by_label_contains("A label isn't an identity");
    h.get_by_label_contains("registered integration");
    h.get_by_label_contains("the name of a process, not who ran it");
    h.get_by_label_contains("112");
}

#[test]
fn a_reply_without_the_documented_shape_is_shown_not_waited_for() {
    let mut f = Fake::demo();
    f.malformed = vec!["diff".into(), "revisions".into(), "history".into(), "preview.file".into(), "overview".into()];
    let (mut h, _) = harness(f);
    open_timeline(&mut h);
    h.get_by_label("Review s4").click();
    h.run();
    h.get_by_label("Diff src/scheduler.rs").click();
    h.run();
    h.get_by_label_contains("The diff could not be read: parse: the reply didn't have the documented shape");
    let d = h.state().st.review.as_ref().unwrap().diff.clone().unwrap();
    assert!(!d.loading && d.error.is_some());
    h.get_by_label("Show revisions s4").click();
    h.run();
    h.get_by_label_contains("Amber didn't list the revisions: parse: the reply didn't have the documented shape");

    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    h.get_by_label("Three-way view src/scheduler.rs").click();
    h.run();
    h.get_by_label_contains("Amber could not describe src/scheduler.rs: parse: the reply didn't have the documented shape");
    h.get_by_label("Back to the preview").click();
    h.run();
    h.get_by_label("Cancel preview").click();
    h.run();
    assert!(h.state().st.preview.is_none());

    h.get_by_label("File History").click();
    h.run();
    type_into(&mut h, "Path", "src/scheduler.rs");
    h.get_by_label("Show history").click();
    h.run();
    h.get_by_label_contains("The history of src/scheduler.rs could not be read: parse: the reply didn't have the documented shape");
    h.get_by_label("Overview").click();
    h.run();
    h.get_by_label_contains("Amber didn't give an overview: parse: the reply didn't have the documented shape");
    assert_eq!(h.state().st.busy, 0, "nothing is left waiting");
}

#[test]
fn a_refused_comparison_is_shown_in_the_diff() {
    let mut f = Fake::demo();
    f.fail = Some(("diff".into(), "refused".into(), "start:s4 names no version of this file".into()));
    let (mut h, _) = harness(f);
    h.get_by_label("File History").click();
    h.run();
    type_into(&mut h, "Path", "src/scheduler.rs");
    h.get_by_label("Show history").click();
    h.run();
    h.get_by_label("Select v184").click();
    h.run();
    h.get_by_label("Compare with session start").click();
    h.run();
    h.get_by_label_contains("The diff could not be read: refused: start:s4 names no version of this file");
    assert!(!h.state().st.history.diff.as_ref().unwrap().loading);
}

#[test]
/// A dialog that changes size settles before the next click lands.
fn the_preview_can_be_cancelled_after_the_three_way_view() {
    let (mut h, _) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    h.get_by_label("Three-way view src/scheduler.rs").click();
    h.run();
    h.get_by_label("Back to the preview").click();
    h.run();
    h.get_by_label("Cancel preview").click();
    h.run();
    assert!(h.state().st.preview.is_none(), "after back");
}

#[test]
fn changing_hunks_cannot_apply_the_previous_plan() {
    use amber_gui::app::Msg;
    let (mut h, fake) = harness(Fake::demo());
    h.state_mut().handle(Msg::OpenHistory { path: "src/scheduler.rs".into() });
    h.run();
    h.get_by_label("Restore version v183").click();
    h.run();
    h.get_by_label("apply: src/scheduler.rs").click();
    h.run();
    assert!(h.state().st.preview.as_ref().unwrap().apply_request().is_some());
    h.get_by_label("Hunk 1 of src/scheduler.rs").click();
    h.run();
    h.get_by_label_contains("Hunk selection changed");
    h.state_mut().handle(Msg::Apply);
    assert!(fake.lock().unwrap().requests("apply").is_empty());
    h.get_by_label("Preview selected hunks").click();
    h.run();
    h.get_by_label("apply: src/scheduler.rs").click();
    h.run();
    h.get_by_label("Hunk 1 of src/scheduler.rs").click();
    h.run();
    assert!(h.state().st.preview.as_ref().unwrap().apply_request().is_none());
    h.get_by_label("Preview selected hunks").click();
    h.run();
    assert!(fake.lock().unwrap().requests("preview").last().unwrap()["params"].get("hunks").is_none());
}

#[test]
fn a_late_forget_preview_cannot_follow_a_workspace_switch() {
    use amber_gui::{app::Msg, protocol::Call};
    let (mut h, fake) = harness(Fake::demo());
    h.state_mut().handle(Msg::Call(Call::ForgetPreview {
        workspace: "neura".into(), path: "src/scheduler.rs".into(),
    }));
    h.state_mut().handle(Msg::SelectWorkspace("website".into()));
    h.run();
    assert_eq!(h.state().st.current.as_deref(), Some("website"));
    assert!(h.state().st.coverage.forget_preview.is_none());
    assert!(fake.lock().unwrap().requests("forget").is_empty());
}

#[test]
fn do_not_lose_an_in_flight_apply_to_escape() {
    use amber_gui::app::Msg;
    let (mut h, fake) = harness(Fake::demo());
    open_timeline(&mut h);
    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    h.state_mut().handle(Msg::Apply);
    h.state_mut().handle(Msg::ClosePreview);
    assert!(h.state().st.preview.as_ref().unwrap().applying);
    h.run();
    h.get_by_label("Take this back");
    assert_eq!(fake.lock().unwrap().requests("apply").len(), 1);
}

#[test]
fn compact_overview_can_review_and_cancel_without_applying() {
    let (mut h, fake) = harness(Fake::demo());
    h.set_size(eframe::egui::vec2(760.,480.));
    h.run();
    h.get_by_label("Overview").click();
    h.run();
    h.get_by_label("Undo eligible changes s4").click();
    h.run();
    h.get_by_label("Cancel preview").click();
    h.run();
    assert!(h.state().st.preview.is_none());
    assert!(fake.lock().unwrap().requests("apply").is_empty());
}

#[test]
fn experiment_review_opens_its_own_history() {
    let (mut h, fake) = harness(Fake::demo());
    h.get_by_label("Experiments").click();
    h.run();
    h.get_by_label("Review experiment faster-scheduler").click();
    h.run();
    h.get_by_label("History of src/runtime.rs").click();
    h.run();
    assert_eq!(fake.lock().unwrap().requests("history")[0]["params"]["workspace"], "faster-scheduler");
}

#[test]
fn picker_preserves_raw_path_bytes() {
    use std::os::unix::ffi::OsStrExt;
    use std::ffi::OsStr;
    let raw = OsStr::from_bytes(b"/tmp/literal\\x41/\xff\n/caf\xc3\xa9 ");
    let encoded = amber_gui::ui::picker::protocol_path(raw.as_ref());
    assert_eq!(amber_gui::launch::unescape_path(&encoded), raw);
    assert!(!encoded.contains('\n'));
}

#[test]
fn null_id_parse_error_finishes_the_request() {
    use amber_gui::{App, client::Client, launch::Launcher};
    let mut app = App::new("amber".into(), Box::new(|| Ok(Client::in_process(Box::new(|_| {
        json!({"id":null,"ok":false,"error":{"code":"parse","message":"bad line"}}).to_string()
    })))), Launcher::recording());
    app.tick(0.);
    assert_eq!(app.st.busy, 0);
    assert!(matches!(app.st.conn, amber_gui::app::Conn::Down { .. }));
}
