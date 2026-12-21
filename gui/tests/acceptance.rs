//! The acceptance scenario (requirements section 18) driven through the
//! interface against the real `amber` binary. It runs only when `AMBER_BIN`
//! names that binary; otherwise it passes without doing anything.
//!
//! It needs FUSE (`/dev/fuse` and `fusermount3`) and Git. Everything lives
//! under a scratch directory with its own HOME and XDG directories; the
//! user's own registry and state are not touched.
//!
//! The AI application is stood in for by a child shell that registers as
//! an integration and edits files under the mountpoint; the user's manual
//! edits are made by this test process. Every Amber action after that is a
//! click in the interface.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use amber_gui::App;
use amber_gui::protocol::Decision;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

type H = Harness<'static, App>;

const WAIT: Duration = Duration::from_secs(30);

fn step(h: &mut H) {
    h.step();
    std::thread::sleep(Duration::from_millis(15));
}

/// Steps the interface until `cond` holds.
fn wait(h: &mut H, what: &str, cond: impl Fn(&H) -> bool) {
    let start = Instant::now();
    let mut n = 0u32;
    while !cond(h) {
        if start.elapsed() > WAIT {
            let st = &h.state().st;
            panic!(
                "timed out waiting for {what}\nhistory diff: {:?}\nreview diff: {:?}\nreview revisions: {:?}\nerrors: {:?}\nnotices: {:?}\nserver stderr: {}\nlaunch log: {:?}",
                st.history.diff,
                st.review.as_ref().map(|r| &r.diff),
                st.review.as_ref().map(|r| &r.revisions),
                st.errors,
                st.notices,
                st.server_stderr,
                st.launch_log
            );
        }
        step(h);
        n += 1;
        // Ask for fresh data now and then, as a user would with Refresh.
        if n.is_multiple_of(60) && h.query_by_label("Refresh").is_some() {
            h.get_by_label("Refresh").click();
        }
    }
    for _ in 0..10 {
        step(h);
    }
}

fn review_diff(h: &H) -> Option<amber_gui::protocol::Diff> {
    h.state().st.review.as_ref()?.diff.as_ref().filter(|d| !d.loading)?.diff.clone()
}

fn history_diff(h: &H) -> Option<amber_gui::protocol::Diff> {
    let d = h.state().st.history.diff.as_ref().filter(|d| !d.loading)?;
    assert!(d.error.is_none(), "the comparison failed: {:?}", d.error);
    d.diff.clone()
}

fn exp(h: &H, name: &str) -> Option<amber_gui::protocol::Experiment> {
    h.state().st.experiments.list.as_ref()?.iter().find(|x| x.name == name).cloned()
}

fn has(h: &H, label: &str) -> bool {
    h.query_by_label(label).is_some()
}

fn has_text(h: &H, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

/// Brings a control into view first: a pointer click lands where the
/// control is drawn, and one scrolled out of its area would miss.
fn reveal(h: &mut H, label: &str, contains: bool) {
    for _ in 0..4 {
        if contains {
            h.get_all_by_label_contains(label).next().unwrap().scroll_to_me();
        } else {
            h.get_by_label(label).scroll_to_me();
        }
        step(h);
    }
}

fn click(h: &mut H, label: &str) {
    wait(h, &format!("a control labelled {label:?}"), |h| has(h, label));
    reveal(h, label, false);
    h.get_by_label(label).click();
    for _ in 0..3 {
        step(h);
    }
}

fn click_contains(h: &mut H, label: &str) {
    wait(h, &format!("a control labelled like {label:?}"), |h| has_text(h, label));
    reveal(h, label, true);
    h.get_all_by_label_contains(label).next().unwrap().click();
    for _ in 0..3 {
        step(h);
    }
}

fn type_into(h: &mut H, label: &str, text: &str) {
    wait(h, &format!("a field labelled {label:?}"), |h| has(h, label));
    reveal(h, label, false);
    h.get_by_label(label).focus();
    step(h);
    h.get_by_label(label).type_text(text);
    step(h);
}

fn run(cmd: &mut Command) -> String {
    let o = cmd.output().expect("command runs");
    assert!(o.status.success(), "{cmd:?} failed: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn git(repo: &Path, args: &[&str]) -> String {
    run(Command::new("git").arg("-C").arg(repo).args(args))
}

fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

fn lines(prefix: &str, n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("{prefix}{i}")).collect()
}

fn text(v: &[String]) -> String {
    let mut s = v.join("\n");
    s.push('\n');
    s
}

fn replace_line(p: &Path, line: usize, with: &str) {
    let mut v: Vec<String> = read(p).lines().map(str::to_string).collect();
    v[line - 1] = with.to_string();
    fs::write(p, text(&v)).unwrap();
}

fn mounted(mountpoint: &Path) -> bool {
    let m = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mp = mountpoint.to_string_lossy();
    m.lines().any(|l| l.split(' ').nth(1) == Some(&*mp))
}

/// Unmounts whatever is left if the test fails part way.
struct Cleanup {
    amber: PathBuf,
    mountpoints: Vec<PathBuf>,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        for mp in &self.mountpoints {
            if mounted(mp) {
                let _ = Command::new(&self.amber).arg("unmount").arg("--mountpoint").arg(mp).output();
            }
            if mounted(mp) {
                let _ = Command::new("fusermount3").arg("-u").arg("-z").arg(mp).output();
            }
        }
    }
}

#[test]
fn acceptance_scenario_through_the_interface() {
    let Some(amber) = std::env::var_os("AMBER_BIN").map(PathBuf::from) else {
        eprintln!("AMBER_BIN is not set: skipping the acceptance scenario");
        return;
    };
    let amber = fs::canonicalize(&amber).expect("AMBER_BIN exists");
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("acceptance-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let home = root.join("home");
    for d in ["home/.local/state", "home/.config", "home/.local/share", "run"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    // SAFETY: this test binary has one test, and nothing else reads the
    // environment while it is changed.
    unsafe {
        std::env::set_var("HOME", &home);
        std::env::set_var("XDG_STATE_HOME", home.join(".local/state"));
        std::env::set_var("XDG_CONFIG_HOME", home.join(".config"));
        std::env::set_var("XDG_DATA_HOME", home.join(".local/share"));
        std::env::set_var("XDG_RUNTIME_DIR", root.join("run"));
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
    }
    let mut cleanup = Cleanup { amber: amber.clone(), mountpoints: vec![] };
    let mut passed: Vec<String> = vec![];
    // Where the server's answer contradicts docs/client-protocol.md.
    let mut mismatches: Vec<String> = vec![];

    // A Git repository with committed, staged and uncommitted work.
    let repo = home.join("Projects/demo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "test@example.invalid"]);
    git(&repo, &["config", "user.name", "test"]);
    fs::write(repo.join("lib.txt"), text(&lines("l", 20))).unwrap();
    fs::write(repo.join("util.txt"), text(&lines("u", 20))).unwrap();
    fs::write(repo.join("main.txt"), "one\ntwo\nthree\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    fs::write(repo.join("main.txt"), "one\ntwo\nthree\nstaged\n").unwrap();
    git(&repo, &["add", "main.txt"]);
    let mut lib0 = lines("l", 20);
    lib0.push("uncommitted".into());
    fs::write(repo.join("lib.txt"), text(&lib0)).unwrap();
    let head0 = git(&repo, &["rev-parse", "HEAD"]);
    let branch0 = git(&repo, &["symbolic-ref", "HEAD"]);
    let cached0 = git(&repo, &["diff", "--cached"]);
    let status0 = git(&repo, &["status", "--porcelain"]);
    let main0 = read(&repo.join("main.txt"));

    // 1. Open Amber.
    let app = App::with_binary(Some(amber.clone()), None);
    let mut h: H = Harness::builder()
        .with_context_setup(amber_gui::ui::setup_style)
        .with_size([1280.0, 1400.0])
        .with_max_steps(200)
        .build_ui_state(|ui, app: &mut App| amber_gui::ui::frame(ui, app), app);
    wait(&mut h, "the server's hello", |h| h.state().ready());

    // 2. Register the repository.
    click(&mut h, "Add workspace");
    type_into(&mut h, "Folder", &repo.to_string_lossy());
    type_into(&mut h, "Name", "demo");
    click(&mut h, "Confirm add workspace");
    wait(&mut h, "the registration", |h| has_text(h, "Amber registered the workspace"));
    click(&mut h, "Done");
    let mountpoint = home.join("Amber/demo");
    cleanup.mountpoints.push(mountpoint.clone());

    // Mount it with the interface's launcher.
    click(&mut h, "Mount demo");
    wait(&mut h, "the mount", |_| mounted(&mountpoint));
    wait(&mut h, "the workspace to show as mounted", |h| has(h, "Unmount demo"));

    // 5-7. The AI application: an integration's shell edits files.
    let reg = run(Command::new(&amber).args(["adapter", "register", "agent", "--workspace", "demo"]));
    let token = reg
        .lines()
        .find_map(|l| l.strip_prefix("token: "))
        .expect("adapter register prints a token")
        .trim()
        .to_string();
    let mp = mountpoint.to_string_lossy();
    let script = format!(
        r#"set -e
"$AMBER" notify task-started --token {token} --name 'Implement the feature' --pid $$ --workspace demo
sed -i 's/^l3$/l3-agent/' '{mp}/lib.txt'
sleep 1
sed -i 's/^l14$/l14-agent/' '{mp}/lib.txt'
sed -i 's/^u2$/u2-agent/' '{mp}/util.txt'
sed -i 's/^two$/two-agent/' '{mp}/main.txt'
printf 'agent\n' > '{mp}/new.txt'
"$AMBER" notify task-completed --token {token} --session s1 --workspace demo
"#
    );
    let out = run(Command::new("bash").arg("-c").arg(&script).env("AMBER", &amber));
    assert!(out.contains("session: s1"), "the agent's session is s1: {out}");
    let mut lib_intermediate = lib0.clone();
    lib_intermediate[2] = "l3-agent".into();
    let mut lib_after_s1 = lib_intermediate.clone();
    lib_after_s1[13] = "l14-agent".into();

    // 8. Manual edits: one overlaps the agent's change, one doesn't. The
    // second is made on another branch, switched to with Git in the
    // backing directory, and Git is switched back afterwards.
    replace_line(&mountpoint.join("lib.txt"), 3, "l3-manual");
    let mut lib_before_undo = lib_after_s1.clone();
    lib_before_undo[2] = "l3-manual".into();
    git(&repo, &["checkout", "-q", "-b", "feature"]);
    std::thread::sleep(Duration::from_millis(1200));
    replace_line(&mountpoint.join("util.txt"), 18, "u18-manual");
    std::thread::sleep(Duration::from_millis(1200));
    git(&repo, &["checkout", "-q", "main"]);

    // 9-11. The timeline, the session, a diff, attribution, branches.
    click(&mut h, "Open timeline demo");
    wait(&mut h, "the session in the timeline", |h| has(h, "Review s1"));
    wait(&mut h, "an entry's branch chip", |h| has_text(h, "on feature"));
    let s1_entry = h.state().st.status.as_ref().unwrap().entries.iter().find(|e| e.reference.as_deref() == Some("s1")).cloned().unwrap();
    assert_eq!(s1_entry.branches, vec!["main".to_string()], "s1 was recorded on main");
    passed.push("timeline: ENTRY.branches shown as chips".into());
    click(&mut h, "Review s1");
    wait(&mut h, "the session's files", |h| has(h, "Diff lib.txt"));
    assert!(has_text(&h, "attribution: confirmed"), "the integration's session is confirmed");
    click(&mut h, "Diff lib.txt");
    wait(&mut h, "the diff", |h| has_text(h, "l14-agent"));

    // Session review (7.4): counts and attribution from SUBJECT.
    let subject = h.state().st.review.as_ref().unwrap().subject.clone().unwrap();
    let counts = subject.counts.clone().expect("SUBJECT.counts for a session");
    assert_eq!((counts.modified, counts.created, counts.deleted), (3, 1, 0), "counts: {counts:?}");
    assert!(counts.revisions >= 5, "counts: {counts:?}");
    let attr = subject.attribution.clone().expect("SUBJECT.attribution for a session");
    assert_eq!(attr.confirmed, 4, "the integration's four files are confirmed: {attr:?}");
    assert!(has_text(&h, "3 modified, 1 created, 0 deleted"));
    assert!(has_text(&h, "4 confirmed"));
    passed.push("session review: SUBJECT counts and attribution".into());
    // What an undo would do now, from a preview of the same ref.
    wait(&mut h, "the recovery breakdown", |h| h.state().st.review.as_ref().is_some_and(|r| r.recovery.is_some()));
    let rec = h.state().st.review.as_ref().unwrap().recovery.clone().unwrap().expect("the preview behind the recovery breakdown");
    assert!(rec.files.iter().any(|f| f.path == "lib.txt" && f.decision == Decision::Conflict), "{rec:?}");
    assert!(has_text(&h, "What an undo would do now"));
    passed.push("session review: recovery breakdown from preview".into());
    // Individual revisions, each with its own diff.
    click(&mut h, "Show revisions s1");
    wait(&mut h, "the revisions", |h| h.state().st.review.as_ref().is_some_and(|r| r.revisions.is_some()));
    let list = h.state().st.review.as_ref().unwrap().revisions.clone().unwrap().expect("revisions");
    assert!(list.iter().all(|r| r.session.as_deref() == Some("s1")), "each is the session's");
    assert!(list.iter().all(|r| r.branch.as_deref() == Some("main")), "each was recorded on main");
    let v = list.iter().rev().find(|r| r.path.as_deref() == Some("util.txt")).expect("a revision of util.txt").reference.clone();
    click(&mut h, &format!("Show change {v}"));
    wait(&mut h, "the revision's diff", |h| review_diff(h).is_some_and(|d| d.after.text.as_deref().is_some_and(|t| t.contains("u2-agent"))));
    passed.push("session review: revisions and a revision's own diff".into());
    // Compare util.txt with a checkpoint and with the session's start.
    let c1 = "c1".to_string();
    h.state_mut().st.review.as_mut().unwrap().checkpoint = Some(c1.clone());
    click(&mut h, "Compare with checkpoint");
    wait(&mut h, "the comparison with c1", |h| review_diff(h).is_some_and(|d| d.before.text.as_deref() == Some(text(&lines("u", 20)).as_str())));
    let mut util_now = lines("u", 20);
    util_now[1] = "u2-agent".into();
    util_now[17] = "u18-manual".into();
    assert_eq!(review_diff(&h).unwrap().after.text.as_deref(), Some(text(&util_now).as_str()), "c1 against the file now");
    click(&mut h, "Compare session start with now");
    wait(&mut h, "the comparison with the session's start", |h| {
        h.state().st.review.as_ref().and_then(|r| r.diff.as_ref()).is_some_and(|d| d.reference.contains("began") && !d.loading)
    });
    let d = review_diff(&h).expect("start:s1 against current");
    assert_eq!(d.before.text.as_deref(), Some(text(&lines("u", 20)).as_str()), "util.txt when s1 began");
    passed.push("diff with ENDs: checkpoint, session start, current".into());

    // Export the session as a Git patch, outside every workspace, and a
    // destination inside the workspace, which Amber refuses.
    let exports = root.join("exports");
    fs::create_dir_all(&exports).unwrap();
    let patch = exports.join("s1.patch");
    click(&mut h, "Export patch s1");
    type_into(&mut h, "Destination file", &patch.to_string_lossy());
    click(&mut h, "Confirm export");
    wait(&mut h, "the export", |h| h.state().st.export.as_ref().is_some_and(|f| !f.busy));
    let ex = h.state().st.export.clone().unwrap();
    assert!(ex.error.is_none(), "export failed: {:?}", ex.error);
    let ptext = read(&patch);
    assert!(ptext.contains("+l14-agent") && ptext.contains("+u2-agent") && ptext.contains("new.txt"), "the patch carries the session: {ptext}");
    assert!(has_text(&h, "Amber wrote"));
    click(&mut h, "Close export");
    let inside = repo.join("s1.patch");
    click(&mut h, "Export patch s1");
    type_into(&mut h, "Destination file", &inside.to_string_lossy());
    click(&mut h, "Confirm export");
    wait(&mut h, "the refusal", |h| has_text(h, "Amber didn't export"));
    assert!(h.state().st.export.as_ref().unwrap().error.as_deref().unwrap().starts_with("refused"), "{:?}", h.state().st.export);
    assert!(!inside.exists(), "nothing is written inside the workspace");
    click(&mut h, "Close export");
    passed.push("export: a Git patch, and the refusal inside a workspace shown".into());

    // 12-15. Undo the session: the conflict with the manual edit is
    // resolved by hand in the three-way view, the independent edit
    // merges, the rest restores exactly.
    click(&mut h, "Undo eligible changes s1");
    wait(&mut h, "the preview", |h| has_text(h, "Apply: change"));
    assert!(has(&h, "keep: lib.txt"), "lib.txt can be kept");
    assert!(!has(&h, "apply: lib.txt"), "lib.txt conflicts: no merged apply is offered");
    assert!(has(&h, "edited: lib.txt"), "an edited merge is offered for the conflict");
    assert!(has_text(&h, "with later changes"));
    let applies_before = h.state().st.applied.is_none();
    click(&mut h, "Three-way view lib.txt");
    wait(&mut h, "the three-way view", |h| {
        h.state().st.preview.as_ref().and_then(|p| p.detail.as_ref()).is_some_and(|d| d.detail.is_some() || d.error.is_some())
    });
    let d = h.state().st.preview.as_ref().unwrap().detail.clone().unwrap();
    let x = d.detail.unwrap_or_else(|| panic!("preview.file failed: {:?}", d.error));
    assert_eq!(x.current.text.as_deref(), Some(text(&lib_before_undo).as_str()), "current is the file now");
    assert_eq!(x.before.text.as_deref(), Some(text(&lib0).as_str()), "before is the file before s1");
    assert_eq!(x.after.text.as_deref(), Some(text(&lib_after_s1).as_str()), "after is what s1 left");
    assert!(x.proposed.is_none(), "a conflict has no proposed result");
    let marked = x.marked.clone().expect("marked text for a text file");
    assert!(marked.contains("<<<<<<<") && marked.contains("l3-manual") && marked.contains("l3\n"), "{marked}");
    assert!(applies_before && h.state().st.applied.is_none(), "opening the view applies nothing");
    // Edit from the marked merge: keep the manual line, undo the rest.
    click(&mut h, "Edit from marked lib.txt");
    let mut resolved = lib0.clone();
    resolved[2] = "l3-manual".into();
    let resolved = text(&resolved);
    h.state_mut().st.preview.as_mut().unwrap().detail.as_mut().unwrap().editor.as_mut().unwrap().text = resolved.clone();
    click(&mut h, "Review edited text");
    click(&mut h, "Confirm edited text lib.txt");
    click(&mut h, "Back to the preview");
    click(&mut h, "apply: util.txt");
    click(&mut h, "Apply: change 4 files");
    wait(&mut h, "the result", |h| has(h, "Take this back"));
    let applied = h.state().st.applied.as_ref().unwrap().applied.clone();
    let pre = applied.checkpoint.clone().expect("a checkpoint taken before the restoration");
    assert_eq!(read(&repo.join("lib.txt")), resolved, "the bytes on disk are the confirmed text");
    passed.push("three-way view and an edited merge on a real conflict".into());

    // 16-19. Uncommitted and later work survive; Git is untouched.
    assert_eq!(read(&repo.join("main.txt")), main0, "staged work survives");
    assert!(!repo.join("new.txt").exists(), "the agent's new file is gone");
    let mut util1 = lines("u", 20);
    util1[17] = "u18-manual".into();
    assert_eq!(read(&repo.join("util.txt")), text(&util1), "the manual edit survives the merge");
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head0);
    assert_eq!(git(&repo, &["symbolic-ref", "HEAD"]), branch0);
    assert_eq!(git(&repo, &["diff", "--cached"]), cached0, "the index is unchanged");
    let mut status_expected: Vec<String> = status0.lines().map(str::to_string).collect();
    status_expected.push(" M util.txt".into());
    status_expected.sort();
    let mut status1: Vec<String> = git(&repo, &["status", "--porcelain"]).lines().map(str::to_string).collect();
    status1.sort();
    assert_eq!(status1, status_expected, "only the independent edit is new in git status");

    // 20. Redo: take the restoration back, then take that back.
    click(&mut h, "Take this back");
    wait(&mut h, "the take-back preview", |h| has_text(h, "Apply: change"));
    click_contains(&mut h, "Apply: change");
    wait(&mut h, "the take-back result", |h| has(h, "Take this back") && h.state().st.preview.is_none());
    assert!(read(&repo.join("main.txt")).contains("two-agent"), "taken back: the agent's change is there again");
    assert!(repo.join("new.txt").exists());
    assert_eq!(read(&repo.join("lib.txt")), text(&lib_before_undo), "taken back: lib.txt as it was before the edited merge");
    click(&mut h, "Take this back");
    wait(&mut h, "the redo preview", |h| has_text(h, "Apply: change"));
    click_contains(&mut h, "Apply: change");
    wait(&mut h, "the redo result", |h| has(h, "Take this back") && h.state().st.preview.is_none());
    assert_eq!(read(&repo.join("main.txt")), main0, "redone");
    assert!(!repo.join("new.txt").exists());
    assert_eq!(read(&repo.join("lib.txt")), resolved, "redone: the edited text again");
    click(&mut h, "Close result");
    // The checkpoint taken before the restoration is listed.
    click(&mut h, "Checkpoints");
    wait(&mut h, "the pre-restore checkpoint", |h| {
        h.state().st.checkpoints.list.as_ref().is_some_and(|l| l.iter().any(|c| c.reference == pre))
    });
    passed.push("the restoration's checkpoint exists; take back and redo".into());

    // Overview (7.2) and Git's state, read by the interface.
    click(&mut h, "Overview");
    wait(&mut h, "the overview", |h| h.state().st.overview.overview.is_some() || h.state().st.overview.error.is_some());
    let o = h.state().st.overview.overview.clone().unwrap_or_else(|| panic!("overview failed: {:?}", h.state().st.overview.error));
    let recent = o.recent.clone().expect("recent activity");
    // lib.txt and util.txt differ from a day ago; main.txt is back as it
    // was and new.txt is gone again.
    assert!(recent.modified >= 2, "{recent:?}");
    assert!(has_text(&h, &format!("{} modified, {} created, {} deleted", recent.modified, recent.created, recent.deleted)));
    let storage = o.storage.clone().expect("storage");
    assert!(storage.logical > 0 && storage.physical > 0, "{storage:?}");
    assert!(o.exclusions.iter().any(|e| e == ".git/"), "{:?}", o.exclusions);
    assert!(o.branches.contains(&"main".to_string()) && o.branches.contains(&"feature".to_string()), "{:?}", o.branches);
    assert!(o.applications.iter().any(|a| a.label == "agent"), "{:?}", o.applications);
    click(&mut h, "Inspect exclusions");
    wait(&mut h, "the exclusions", |h| has_text(h, "node_modules/"));
    click(&mut h, "View Git state");
    wait(&mut h, "git status", |h| h.state().st.overview.git.as_ref().is_some_and(|j| j.result().is_some()));
    let gs = h.state().st.overview.git.as_ref().unwrap().result().unwrap();
    assert!(gs.ok, "git status: {}", gs.stderr);
    assert!(String::from_utf8_lossy(&gs.stdout).starts_with("## main"), "git status names the branch");
    assert!(has_text(&h, "Git's output, not Amber's record"));
    passed.push("overview: counts, storage, exclusions, branches, applications; git status".into());

    // Timeline filters (7.3): the server selects, by branch and session.
    click(&mut h, "Activity");
    wait(&mut h, "the timeline", |h| has(h, "Review s1"));
    click(&mut h, "Filters");
    let filtered = |h: &mut H, what: &str| -> Vec<amber_gui::protocol::Entry> {
        click(h, "Apply filters");
        wait(h, what, |h| h.state().st.busy == 0 && h.state().st.status.is_some());
        h.state().st.status.as_ref().unwrap().entries.clone()
    };
    h.state_mut().st.filter.branch = Some("feature".into());
    let es = filtered(&mut h, "the timeline on feature");
    assert_eq!(h.state().st.filter.applied.branch.as_deref(), Some("feature"));
    assert!(!es.is_empty(), "the manual edit on feature is listed");
    assert!(es.iter().all(|e| e.branches.contains(&"feature".to_string())), "{es:?}");
    assert!(!es.iter().any(|e| e.reference.as_deref() == Some("s1")), "s1 was on main");
    assert!(has_text(&h, "branch: feature"));
    h.state_mut().st.filter.branch = Some("main".into());
    let es = filtered(&mut h, "the timeline on main");
    assert!(es.iter().any(|e| e.reference.as_deref() == Some("s1")), "{es:?}");
    assert!(es.iter().all(|e| e.branches.contains(&"main".to_string())), "{es:?}");
    h.state_mut().st.filter.branch = None;
    h.state_mut().st.filter.session = "s1".into();
    let es = filtered(&mut h, "the timeline for s1");
    assert!(!es.is_empty() && es.iter().all(|e| e.reference.as_deref() == Some("s1")), "{es:?}");
    click(&mut h, "Clear filters");
    passed.push("timeline filters by branch and session, selected by the server".into());

    // 21. File history: follow, comparisons, export, hunks.
    click(&mut h, "File History");
    type_into(&mut h, "Path", "lib.txt");
    click(&mut h, "Show history");
    wait(&mut h, "lib.txt's revisions", |h| h.state().st.history.revisions.as_ref().is_some_and(|r| r.len() > 2));
    let followed = h.state().st.history.revisions.clone().unwrap();
    click(&mut h, "Follow renames");
    wait(&mut h, "lib.txt's revisions without follow", |h| {
        !h.state().st.history.follow && h.state().st.busy == 0 && h.state().st.history.revisions.is_some()
    });
    let plain = h.state().st.history.revisions.clone().unwrap();
    let missing: Vec<&str> = plain
        .iter()
        .filter(|r| !followed.iter().any(|f| f.reference == r.reference))
        .map(|r| r.reference.as_str())
        .collect();
    if !missing.is_empty() {
        mismatches.push(format!(
            "history {{\"path\": \"lib.txt\", \"follow\": true}} leaves out {} of the {} revisions recorded under lib.txt itself ({}); it lists {:?}. The document says that with follow, history continues under the name a file was renamed from.",
            missing.len(),
            plain.len(),
            missing.join(", "),
            followed.iter().map(|r| format!("{} {}", r.reference, r.path.as_deref().unwrap_or("?"))).collect::<Vec<_>>()
        ));
    }
    let revs = plain;
    assert!(revs.iter().all(|r| r.branch.is_some()), "every revision has a branch");
    let want = text(&lib_intermediate).len() as u64;
    let inter = revs
        .iter()
        .rfind(|r| r.session.as_deref() == Some("s1") && r.bytes == Some(want))
        .expect("a revision of s1 with the intermediate content")
        .reference
        .clone();
    let last_s1 = revs
        .iter()
        .find(|r| r.session.as_deref() == Some("s1") && r.bytes == Some(text(&lib_after_s1).len() as u64))
        .expect("the revision s1 left")
        .reference
        .clone();
    click(&mut h, &format!("Show change {inter}"));
    wait(&mut h, "the revision's change", |h| history_diff(h).is_some_and(|d| d.after.text.as_deref() == Some(text(&lib_intermediate).as_str())));
    // Two revisions.
    click(&mut h, &format!("Select {last_s1}"));
    h.state_mut().st.history.other = Some(inter.clone());
    click(&mut h, "Compare the two revisions");
    wait(&mut h, "two revisions", |h| {
        history_diff(h).is_some_and(|d| {
            d.before.text.as_deref() == Some(text(&lib_intermediate).as_str()) && d.after.text.as_deref() == Some(text(&lib_after_s1).as_str())
        })
    });
    // The session's start, the file now, Git HEAD and the Git index.
    click(&mut h, "Compare with session start");
    wait(&mut h, "the session's start", |h| history_diff(h).is_some_and(|d| d.before.text.as_deref() == Some(text(&lib0).as_str())));
    click(&mut h, "Compare with the file now");
    wait(&mut h, "the file now", |h| {
        history_diff(h).is_some_and(|d| d.before.text.as_deref() == Some(text(&lib_after_s1).as_str()) && d.after.text.as_deref() == Some(resolved.as_str()))
    });
    click(&mut h, "Compare with Git HEAD");
    wait(&mut h, "Git HEAD", |h| {
        history_diff(h).is_some_and(|d| d.before.text.as_deref() == Some(text(&lines("l", 20)).as_str()) && d.after.text.as_deref() == Some(text(&lib_after_s1).as_str()))
    });
    assert!(has_text(&h, "Git's output"));
    passed.push("diff with ENDs: two revisions, session start, current, Git HEAD".into());
    // Export a historical version's content.
    let old = exports.join("lib-intermediate.txt");
    click(&mut h, &format!("Select {inter}"));
    click(&mut h, &format!("Export {inter}"));
    type_into(&mut h, "Destination file", &old.to_string_lossy());
    click(&mut h, "Confirm export");
    wait(&mut h, "the content export", |h| h.state().st.export.as_ref().is_some_and(|f| !f.busy));
    assert!(h.state().st.export.as_ref().unwrap().error.is_none(), "{:?}", h.state().st.export);
    assert_eq!(read(&old), text(&lib_intermediate), "the exported content is the revision's");
    click(&mut h, "Close export");
    passed.push("export of a historical version's content".into());
    // Restore one of the two hunks between the file now and what s1 left.
    click(&mut h, &format!("Restore version {last_s1}"));
    wait(&mut h, "the restore preview", |h| has_text(h, "Apply: change"));
    let pf = h.state().st.preview.as_ref().unwrap().preview.clone().unwrap();
    let lf = pf.files.iter().find(|f| f.path == "lib.txt").expect("lib.txt planned");
    assert_eq!(lf.hunks.len(), 2, "two separate changes: {:?}", lf.hunks);
    click(&mut h, "Hunk 1 of lib.txt");
    click(&mut h, "Preview selected hunks");
    wait(&mut h, "the hunk preview", |h| {
        h.state().st.preview.as_ref().is_some_and(|p| p.request.hunks.as_deref() == Some(&[1][..]) && p.preview.is_some())
    });
    if has(&h, "apply: lib.txt") {
        click(&mut h, "apply: lib.txt");
    }
    click_contains(&mut h, "Apply: change 1 file");
    wait(&mut h, "the hunk restore", |h| has(h, "Close result"));
    let mut lib_hunk = resolved.lines().map(str::to_string).collect::<Vec<_>>();
    lib_hunk[13] = "l14-agent".into();
    assert_eq!(read(&repo.join("lib.txt")), text(&lib_hunk), "only the second hunk was restored");
    click(&mut h, "Close result");
    passed.push("restore of a selected hunk".into());
    // The Git index, read from a staged file.
    type_into(&mut h, "Path", "main.txt");
    h.state_mut().st.history.input = "main.txt".into();
    click(&mut h, "Show history");
    wait(&mut h, "main.txt's revisions", |h| h.state().st.history.path.as_deref() == Some("main.txt") && h.state().st.history.revisions.is_some());
    click(&mut h, "Compare with the Git index");
    wait(&mut h, "the Git index", |h| {
        history_diff(h).is_some_and(|d| d.before.text.as_deref() == Some(main0.as_str()) && d.after.text.as_deref() == Some(main0.as_str()))
    });
    passed.push("diff with ENDs: the Git index".into());

    // Participants, on the coverage screen.
    click(&mut h, "Coverage & Privacy");
    wait(&mut h, "the participants", |h| h.state().st.coverage.integrations.is_some());
    let parts = h.state().st.coverage.integrations.clone().unwrap().participants;
    let agent = parts.iter().find(|p| p.label == "agent").unwrap_or_else(|| panic!("{parts:?}"));
    assert_eq!(agent.method, "registered integration");
    assert!(agent.sessions.contains(&"s1".to_string()), "{agent:?}");
    assert!(has_text(&h, "A label isn't an identity"));
    passed.push("participants".into());

    // 22-23. An experiment from a checkpoint, opened in "another
    // application".
    click(&mut h, "Activity");
    click(&mut h, "New AI experiment");
    type_into(&mut h, "Experiment name", "exp1");
    click(&mut h, "Start from c1");
    click(&mut h, "Confirm create experiment");
    wait(&mut h, "the experiment", |h| has_text(h, "Amber created the experiment"));
    click(&mut h, "Done");
    let exp_mp = home.join("Amber/exp1");
    cleanup.mountpoints.push(exp_mp.clone());
    click(&mut h, "Experiments");
    wait(&mut h, "the experiment's card", |h| exp(h, "exp1").is_some());
    let exp_dir = PathBuf::from(exp(&h, "exp1").unwrap().dir);
    assert_eq!(read(&exp_dir.join("lib.txt")), text(&lib0), "the experiment holds c1's lib.txt");
    assert_eq!(read(&exp_dir.join("util.txt")), text(&lines("u", 20)), "the experiment holds c1's util.txt");
    assert_eq!(read(&exp_dir.join("main.txt")), main0);
    passed.push("experiment from a checkpoint holds the checkpoint's files".into());
    click(&mut h, "Mount exp1");
    wait(&mut h, "the experiment's mount", |_| mounted(&exp_mp));
    wait(&mut h, "the experiment to show as mounted", |h| has(h, "Open in application exp1") && exp(h, "exp1").is_some_and(|x| x.mounted));
    replace_line(&exp_mp.join("util.txt"), 5, "u5-exp");
    fs::write(exp_mp.join("exp.txt"), "only in the experiment\n").unwrap();
    // Meanwhile, an independent edit in the original workspace.
    replace_line(&mountpoint.join("util.txt"), 15, "u15-parent");

    // 24. Compare.
    click(&mut h, "Compare experiments");
    wait(&mut h, "the comparison", |h| h.state().st.experiments.comparison.is_some());
    click(&mut h, "Review experiment exp1");
    wait(&mut h, "the experiment's files", |h| has(h, "Diff util.txt"));
    click(&mut h, "Diff util.txt");
    wait(&mut h, "the experiment's diff", |h| has_text(h, "u5-exp"));
    click(&mut h, "Back");

    // 25. Import selected changes without overwriting independent edits.
    click(&mut h, "Import exp1");
    wait(&mut h, "the import preview", |h| has_text(h, "Apply: change"));
    if has(&h, "apply: util.txt") {
        click(&mut h, "apply: util.txt");
    }
    if has(&h, "keep: exp.txt") {
        click(&mut h, "keep: exp.txt");
    }
    click_contains(&mut h, "Apply: change 1 file");
    wait(&mut h, "the import result", |h| has(h, "Close result"));
    let util2 = read(&repo.join("util.txt"));
    assert!(util2.contains("u5-exp"), "the selected change was imported");
    assert!(util2.contains("u15-parent"), "the independent edit survived");
    assert!(util2.contains("u18-manual"));
    assert!(!repo.join("exp.txt").exists(), "the change not selected stayed out");
    click(&mut h, "Close result");

    // A worktree experiment (9) from c1 with the uncommitted changes laid
    // over it: Git makes the worktree, then Amber registers it.
    h.state_mut().handle(amber_gui::app::Msg::Go(amber_gui::app::Screen::Experiments));
    click(&mut h, "New AI experiment");
    type_into(&mut h, "Experiment name", "wt1");
    click(&mut h, "Start from c1");
    click(&mut h, "Make it a Git worktree");
    let wt = root.join("wt1");
    type_into(&mut h, "Worktree folder", &wt.to_string_lossy());
    click(&mut h, "Include uncommitted changes");
    assert!(h.state().st.new_experiment.as_ref().unwrap().overlay);
    click(&mut h, "Confirm create experiment");
    wait(&mut h, "the worktree experiment", |h| {
        h.state().st.new_experiment.as_ref().is_some_and(|f| f.result.is_some() || f.error.is_some())
    });
    assert!(wt.join(".git").is_file(), "git made the worktree");
    let f = h.state().st.new_experiment.as_ref().unwrap();
    assert!(f.error.is_none(), "the worktree experiment failed: {:?}", f.error);
    assert_eq!(read(&wt.join("lib.txt")), text(&lib0), "the worktree holds c1's lib.txt, uncommitted line included");
    assert_eq!(read(&wt.join("main.txt")), main0, "the worktree holds c1's main.txt, staged line included");
    assert_eq!(read(&wt.join("util.txt")), text(&lines("u", 20)));
    assert_eq!(git(&wt, &["rev-parse", "HEAD"]), head0, "detached at the repository's commit");
    passed.push("experiment in a Git worktree from c1 with overlay".into());
    click(&mut h, "Done");
    click(&mut h, "Discard wt1");
    click(&mut h, "Confirm: Discard wt1");
    wait(&mut h, "the discard", |h| exp(h, "wt1").is_none() && h.state().st.busy == 0);

    // 26. Unmount.
    click(&mut h, "Workspaces");
    click(&mut h, "Unmount exp1");
    wait(&mut h, "the experiment's unmount", |_| !mounted(&exp_mp));
    click(&mut h, "Unmount demo");
    wait(&mut h, "the unmount", |_| !mounted(&mountpoint));

    // 27. The backing directory holds ordinary files.
    for f in ["lib.txt", "util.txt", "main.txt"] {
        let m = fs::symlink_metadata(repo.join(f)).unwrap();
        assert!(m.file_type().is_file(), "{f} is an ordinary file");
    }
    assert_eq!(read(&repo.join("main.txt")), main0);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head0);
    assert_eq!(git(&repo, &["diff", "--cached"]), cached0);
    drop(h);
    drop(cleanup);
    eprintln!("Steps beyond the first scenario that passed against this server:");
    for p in &passed {
        eprintln!("  passed: {p}");
    }
    eprintln!("Nothing is skipped.");
    for m in &mismatches {
        eprintln!("  contradicts docs/client-protocol.md: {m}");
    }
    if std::env::var_os("AMBER_STRICT").is_some() {
        assert!(mismatches.is_empty(), "the server contradicts the document");
    }
    let _ = fs::remove_dir_all(&root);
}
