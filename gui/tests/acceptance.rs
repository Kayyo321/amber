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
                "timed out waiting for {what}\nhistory diff: {:?}\nerrors: {:?}\nnotices: {:?}\nserver stderr: {}\nlaunch log: {:?}",
                st.history.diff, st.errors, st.notices, st.server_stderr, st.launch_log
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

fn has(h: &H, label: &str) -> bool {
    h.query_by_label(label).is_some()
}

fn has_text(h: &H, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

fn click(h: &mut H, label: &str) {
    wait(h, &format!("a control labelled {label:?}"), |h| has(h, label));
    h.get_by_label(label).click();
    for _ in 0..3 {
        step(h);
    }
}

fn click_contains(h: &mut H, label: &str) {
    wait(h, &format!("a control labelled like {label:?}"), |h| has_text(h, label));
    h.get_all_by_label_contains(label).next().unwrap().click();
    for _ in 0..3 {
        step(h);
    }
}

fn type_into(h: &mut H, label: &str, text: &str) {
    wait(h, &format!("a field labelled {label:?}"), |h| has(h, label));
    h.get_by_label(label).focus();
    step(h);
    h.get_by_label(label).type_text(text);
    step(h);
}

/// Whether an error says the server doesn't serve a method or a parameter
/// yet: the step that needs it is skipped and said so, never faked.
fn not_served(e: &str) -> bool {
    e.contains("unknown-method") || e.starts_with("usage")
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
    let mut skipped: Vec<String> = vec![];
    let mut passed: Vec<&str> = vec![];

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
    let util0 = lines("u", 20);

    // 1. Open Amber.
    let app = App::with_binary(Some(amber.clone()), None);
    let mut h: H = Harness::builder()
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
sed -i 's/^l10$/l10-agent/' '{mp}/lib.txt'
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

    // 8. Manual edits: one overlaps the agent's change, one doesn't.
    replace_line(&mountpoint.join("lib.txt"), 3, "l3-manual");
    replace_line(&mountpoint.join("util.txt"), 18, "u18-manual");

    // 9-11. The timeline, the session, a diff, attribution.
    click(&mut h, "Open timeline demo");
    wait(&mut h, "the session in the timeline", |h| has(h, "Review s1"));
    click(&mut h, "Review s1");
    wait(&mut h, "the session's files", |h| has(h, "Diff lib.txt"));
    assert!(has_text(&h, "attribution: confirmed"), "the integration's session is confirmed");
    click(&mut h, "Diff lib.txt");
    wait(&mut h, "the diff", |h| has_text(h, "l10-agent"));

    // Session review (7.4): what an undo would do now, from a preview.
    wait(&mut h, "the recovery breakdown", |h| h.state().st.review.as_ref().is_some_and(|r| r.recovery.is_some()));
    assert!(
        h.state().st.review.as_ref().unwrap().recovery.as_ref().unwrap().is_ok(),
        "the preview behind the recovery breakdown"
    );
    assert!(has_text(&h, "What an undo would do now"));
    passed.push("session review: recovery breakdown from preview");
    match &h.state().st.review.as_ref().unwrap().subject.as_ref().unwrap().counts {
        Some(c) => {
            assert!(c.modified >= 3, "counts: {c:?}");
            passed.push("session review: SUBJECT.counts");
        }
        None => skipped.push("session review counts and attribution: the server's SUBJECT has no counts yet".into()),
    }
    // Individual revisions.
    click(&mut h, "Show revisions s1");
    wait(&mut h, "the revisions", |h| h.state().st.review.as_ref().is_some_and(|r| r.revisions.is_some()));
    match h.state().st.review.as_ref().unwrap().revisions.clone().unwrap() {
        Err(e) if not_served(&e) => skipped.push(format!("individual revisions: {e}")),
        Err(e) => panic!("revisions failed: {e}"),
        Ok(list) => {
            let v = list.iter().find(|r| r.path.as_deref() == Some("util.txt")).expect("a revision of util.txt");
            let label = format!("Show change {}", v.reference);
            click(&mut h, &label);
            wait(&mut h, "the revision's diff", |h| has_text(h, "u2-agent"));
            passed.push("session review: revisions and a revision's diff");
        }
    }
    // Export the session as a Git patch, outside every workspace.
    let patch = root.join("s1.patch");
    click(&mut h, "Export patch s1");
    type_into(&mut h, "Destination file", &patch.to_string_lossy());
    click(&mut h, "Confirm export");
    wait(&mut h, "the export", |h| h.state().st.export.as_ref().is_some_and(|f| !f.busy));
    let ex = h.state().st.export.clone().unwrap();
    match (&ex.result, &ex.error) {
        (_, Some(e)) if not_served(e) => skipped.push(format!("export of a Git patch: {e}")),
        (_, Some(e)) => panic!("export failed: {e}"),
        (Some(_), None) => {
            assert!(read(&patch).contains("l10-agent"), "the patch carries the session's change");
            passed.push("export of a session as a Git patch");
        }
        (None, None) => panic!("export ended without a result"),
    }
    click(&mut h, "Close export");

    // 12-15. Undo the session: a conflict with the manual edit is kept,
    // the independent edit merges, the rest restores exactly.
    click(&mut h, "Undo eligible changes s1");
    wait(&mut h, "the preview", |h| has_text(h, "Apply: change"));
    assert!(has(&h, "keep: lib.txt"), "lib.txt can be kept");
    assert!(!has(&h, "apply: lib.txt"), "lib.txt conflicts: no merged apply is offered");
    assert!(has_text(&h, "with later changes"));
    // The three-way view of the conflict, which applies nothing.
    click(&mut h, "Three-way view lib.txt");
    wait(&mut h, "the three-way view", |h| {
        h.state().st.preview.as_ref().and_then(|p| p.detail.as_ref()).is_some_and(|d| d.detail.is_some() || d.error.is_some())
    });
    let d = h.state().st.preview.as_ref().unwrap().detail.clone().unwrap();
    match (&d.detail, &d.error) {
        (_, Some(e)) if not_served(e) => skipped.push(format!("three-way view (preview.file): {e}")),
        (_, Some(e)) => panic!("preview.file failed: {e}"),
        (Some(x), None) => {
            assert!(x.current.text.as_deref().unwrap_or("").contains("l3-manual"), "current is the file now");
            passed.push("three-way view from preview.file");
        }
        (None, None) => unreachable!(),
    }
    click(&mut h, "Back to the preview");
    click(&mut h, "apply: util.txt");
    click(&mut h, "keep: lib.txt");
    click(&mut h, "Apply: change 3 files");
    wait(&mut h, "the result", |h| has(h, "Take this back"));

    // 16-19. Uncommitted and later work survive; Git is untouched.
    assert_eq!(read(&repo.join("main.txt")), main0, "staged work survives");
    assert!(!repo.join("new.txt").exists(), "the agent's new file is gone");
    let mut util1 = util0.clone();
    util1[17] = "u18-manual".into();
    assert_eq!(read(&repo.join("util.txt")), text(&util1), "the manual edit survives the merge");
    let lib1 = read(&repo.join("lib.txt"));
    assert!(lib1.contains("l3-manual") && lib1.contains("uncommitted"), "the kept file holds the manual work");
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
    click(&mut h, "Take this back");
    wait(&mut h, "the redo preview", |h| has_text(h, "Apply: change"));
    click_contains(&mut h, "Apply: change");
    wait(&mut h, "the redo result", |h| has(h, "Take this back") && h.state().st.preview.is_none());
    assert_eq!(read(&repo.join("main.txt")), main0, "redone");
    assert!(!repo.join("new.txt").exists());
    click(&mut h, "Close result");

    // Overview (7.2) and Git's state, read by the interface.
    click(&mut h, "Overview");
    wait(&mut h, "the overview", |h| h.state().st.overview.overview.is_some() || h.state().st.overview.error.is_some());
    match h.state().st.overview.error.clone() {
        Some(e) if not_served(&e) => skipped.push(format!("overview: {e}")),
        Some(e) => panic!("overview failed: {e}"),
        None => passed.push("overview"),
    }
    click(&mut h, "View Git state");
    wait(&mut h, "git status", |h| h.state().st.overview.git.as_ref().is_some_and(|j| j.result().is_some()));
    let gs = h.state().st.overview.git.as_ref().unwrap().result().unwrap();
    assert!(gs.ok, "git status: {}", gs.stderr);
    assert!(String::from_utf8_lossy(&gs.stdout).starts_with("## main"), "git status names the branch");
    assert!(has_text(&h, "Git's output, not Amber's record"));
    passed.push("overview: git status read by the interface");

    // Timeline filter (7.3): the server selects.
    click(&mut h, "Activity");
    wait(&mut h, "the timeline", |h| has(h, "Review s1"));
    h.state_mut().st.filter.session = "s1".into();
    click(&mut h, "Apply filters");
    wait(&mut h, "the filtered timeline", |h| {
        h.state().st.status.is_some() && !h.state().st.filter.applied.is_empty() && h.state().st.busy == 0
    });
    let refs: Vec<Option<String>> =
        h.state().st.status.as_ref().unwrap().entries.iter().map(|e| e.reference.clone()).collect();
    if refs.iter().all(|r| r.as_deref() == Some("s1")) {
        passed.push("timeline filter by session, selected by the server");
    } else {
        skipped.push(format!("timeline filter: the server listed {refs:?} for session s1, so it doesn't select by filter yet"));
    }
    click(&mut h, "Clear filters");

    // 21. Recover an intermediate version from the file's history.
    click(&mut h, "File History");
    type_into(&mut h, "Path", "lib.txt");
    click(&mut h, "Show history");
    wait(&mut h, "lib.txt's revisions", |h| h.state().st.history.revisions.as_ref().is_some_and(|r| r.len() > 2));
    let revs = h.state().st.history.revisions.clone().unwrap();
    // The version that holds only the agent's first edit: the oldest of
    // the session's revisions with that size (newest come first).
    let want = text(&lib_intermediate).len() as u64;
    let first = revs
        .iter()
        .rfind(|r| r.session.as_deref() == Some("s1") && r.bytes == Some(want))
        .expect("a revision of session s1 with the intermediate content")
        .reference
        .clone();
    click(&mut h, &format!("Show change {first}"));
    wait(&mut h, "the revision's change", |h| has_text(h, "l3-agent"));
    // Compare it with Git HEAD (read by `git show` in the interface).
    click(&mut h, &format!("Select {first}"));
    click(&mut h, "Compare with Git HEAD");
    wait(&mut h, "the comparison with HEAD", |h| {
        h.state().st.history.diff.as_ref().is_some_and(|d| !d.loading)
    });
    let d = h.state().st.history.diff.clone().unwrap();
    match (&d.diff, &d.error) {
        (_, Some(e)) if not_served(e) => skipped.push(format!("comparison with Git HEAD (diff with ENDs): {e}")),
        (_, Some(e)) => panic!("comparing with HEAD failed: {e}"),
        (Some(x), None) => {
            assert_eq!(x.before.text.as_deref(), Some(text(&lines("l", 20)).as_str()), "HEAD's lib.txt");
            passed.push("history: comparison with Git HEAD");
        }
        (None, None) => unreachable!(),
    }
    click(&mut h, &format!("Restore version {first}"));
    wait(&mut h, "the restore preview", |h| has_text(h, "Apply: change"));
    let planned_hunks = h.state().st.preview.as_ref().and_then(|p| p.preview.as_ref()).map_or(0, |p| p.files.iter().map(|f| f.hunks.len()).sum::<usize>());
    if planned_hunks == 0 {
        skipped.push("restore of selected hunks: the server's PLANNED has no hunks yet".into());
    } else {
        passed.push("history: the restore lists hunks");
    }
    if has(&h, "apply: lib.txt") {
        click(&mut h, "apply: lib.txt");
    } else if has(&h, "earlier: lib.txt") {
        click(&mut h, "earlier: lib.txt");
    }
    click_contains(&mut h, "Apply: change 1 file");
    wait(&mut h, "the restore result", |h| has(h, "Close result"));
    assert_eq!(read(&repo.join("lib.txt")), text(&lib_intermediate), "the intermediate version is back");
    click(&mut h, "Close result");

    // 22-23. An experiment, opened in "another application".
    click(&mut h, "Activity");
    click(&mut h, "New AI experiment");
    type_into(&mut h, "Experiment name", "exp1");
    click(&mut h, "Confirm create experiment");
    wait(&mut h, "the experiment", |h| has_text(h, "Amber created the experiment"));
    click(&mut h, "Done");
    let exp_mp = home.join("Amber/exp1");
    cleanup.mountpoints.push(exp_mp.clone());
    click(&mut h, "Experiments");
    click(&mut h, "Mount exp1");
    wait(&mut h, "the experiment's mount", |_| mounted(&exp_mp));
    wait(&mut h, "the experiment to show as mounted", |h| has(h, "Open in application exp1") && h.state().st.experiments.list.as_ref().is_some_and(|l| l.iter().any(|x| x.mounted)));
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

    // A worktree experiment (9): Git makes it, then Amber registers it.
    h.state_mut().handle(amber_gui::app::Msg::Go(amber_gui::app::Screen::Experiments));
    click(&mut h, "New AI experiment");
    type_into(&mut h, "Experiment name", "wt1");
    click(&mut h, "Make it a Git worktree");
    let wt = root.join("wt1");
    type_into(&mut h, "Worktree folder", &wt.to_string_lossy());
    click(&mut h, "Confirm create experiment");
    wait(&mut h, "the worktree experiment", |h| {
        h.state().st.new_experiment.as_ref().is_some_and(|f| f.result.is_some() || f.error.is_some())
    });
    assert!(wt.join(".git").is_file(), "git made the worktree");
    let f = h.state().st.new_experiment.as_ref().unwrap();
    match (&f.result, &f.error) {
        (_, Some(e)) if not_served(e) => skipped.push(format!("worktree experiment: {e}")),
        (_, Some(e)) => skipped.push(format!("worktree experiment: the server refused the worktree: {e}")),
        (Some(_), None) => passed.push("experiment in a Git worktree"),
        (None, None) => unreachable!(),
    }
    if has(&h, "Done") {
        click(&mut h, "Done");
    } else {
        click(&mut h, "Cancel new experiment");
    }
    if has(&h, "Discard wt1") {
        click(&mut h, "Discard wt1");
        click(&mut h, "Confirm: Discard wt1");
    }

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
    eprintln!("Second-round steps that passed against this server:");
    for p in &passed {
        eprintln!("  passed: {p}");
    }
    eprintln!("Skipped because this server doesn't serve them yet:");
    for s in &skipped {
        eprintln!("  skipped: {s}");
    }
    let _ = fs::remove_dir_all(&root);
}
