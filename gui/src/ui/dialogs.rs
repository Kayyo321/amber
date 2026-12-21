//! Dialogs: adding a workspace, a new experiment, the login service
//! commands, and the confirmation that every destructive request needs.

use eframe::egui::{self, RichText};

use crate::app::{Msg, State};
use crate::launch::StepState;
use crate::protocol::{AddWorkspace, Call};

use super::picker::{Picker, protocol_path};
use super::widgets::*;

fn opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

pub fn add_workspace(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let Some(f) = &mut st.add_workspace else { return };
    let mut close = false;
    super::widgets::show_modal(ctx, "add-workspace", |ui| {
        ui.set_width(640.0);
        title(ui, "Add a workspace");
        if let Some(lines) = &f.result {
            ui.label(RichText::new("Amber registered the workspace.").color(GREEN).strong());
            lines_box(ui, lines);
            info_box(
                ui,
                "Open the workspace's mountpoint in your applications, not the folder you added. \
                 Mount it from the Workspaces screen, or choose \"Mount at login\".",
            );
            if primary(ui, true, "Done", "Done").clicked() {
                close = true;
            }
            return;
        }
        ui.label(
            "Amber records what applications write through a mount of this folder. The folder stays \
             an ordinary folder; Amber's history is kept outside it.",
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let l = ui.label("Folder");
            ui.add(egui::TextEdit::singleline(&mut f.dir).hint_text("/home/you/Projects/app").desired_width(380.0))
                .labelled_by(l.id);
            if btn(ui, "Browse...", "Browse for folder").clicked() {
                f.picker = Some(Picker::new(Some(std::path::Path::new(&crate::launch::unescape_path(&f.dir)))));
            }
        });
        if let Some(p) = &mut f.picker {
            let mut picked = None;
            card(ui, |ui| picked = p.show(ui));
            if let Some(d) = picked {
                f.dir = protocol_path(&d);
                f.picker = None;
            }
        }
        field(ui, "Name", &mut f.name, "default: the folder's name");
        field(ui, "Mountpoint", &mut f.mountpoint, "default: ~/Amber/NAME");
        field(ui, "Application label", &mut f.application, "optional, e.g. the editor you use");
        ui.checkbox(&mut f.automount, "Mount automatically at login (Amber writes a user service)");
        ui.checkbox(&mut f.hide_history, "Hide history: serve the mount without the read-only .amber/ folder");
        ui.checkbox(&mut f.git_exclude, "Add /.amber/ to the repository's .git/info/exclude");
        info_box(
            ui,
            "Where applications must open it: the mountpoint (by default ~/Amber/NAME). \
             The .amber/ folder in the mount is read-only history that any program running as you \
             can read; hiding it keeps indexers out of it, and the Git exclusion only keeps it out of Git.",
        );
        if let Some(e) = &f.error {
            error_box(ui, e);
        }
        ui.horizontal(|ui| {
            let ok = !f.dir.trim().is_empty() && !f.busy;
            if primary(ui, ok, "Add workspace", "Confirm add workspace").clicked() {
                f.busy = true;
                f.error = None;
                out.push(Msg::Call(Call::WorkspacesAdd(AddWorkspace {
                    dir: f.dir.clone(),
                    name: opt(&f.name),
                    mountpoint: (!f.mountpoint.is_empty()).then(|| f.mountpoint.clone()),
                    automount: f.automount,
                    hide_history: f.hide_history,
                    application: opt(&f.application),
                    git_exclude: f.git_exclude,
                })));
            }
            if f.busy {
                ui.spinner();
            }
            if btn(ui, "Cancel", "Cancel add workspace").clicked() {
                close = true;
            }
        });
    });
    if close {
        st.add_workspace = None;
    }
}

pub fn new_experiment(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let sources: Vec<(String, String)> = st
        .workspaces
        .as_ref()
        .map(|l| l.iter().filter(|w| w.experiment_of.is_none()).map(|w| (w.name.clone(), w.backing.clone())).collect())
        .unwrap_or_default();
    let Some(f) = &mut st.new_experiment else { return };
    let mut close = false;
    super::widgets::show_modal(ctx, "new-experiment", |ui| {
        ui.set_width(680.0);
        title(ui, "New AI experiment");
        if let Some(lines) = &f.result {
            ui.label(RichText::new("Amber created the experiment.").color(GREEN).strong());
            lines_box(ui, lines);
            info_box(
                ui,
                "Mount it and open it in the application that should try the change, from the Experiments \
                 screen. Branches, commits and merges stay yours to make in Git.",
            );
            if primary(ui, true, "Done", "Done").clicked() {
                close = true;
            }
            return;
        }
        ui.label(
            "Amber registers a separate copy with its own mount and history. The source workspace is not changed.",
        );
        field(ui, "Experiment name", &mut f.name, "e.g. faster-scheduler");
        ui.horizontal(|ui| {
            let l = ui.label("Source workspace");
            let before = f.source.clone();
            egui::ComboBox::from_id_salt("x-source")
                .selected_text(f.source.clone())
                .show_ui(ui, |ui| {
                    for (n, _) in &sources {
                        ui.selectable_value(&mut f.source, n.clone(), n);
                    }
                })
                .response
                .labelled_by(l.id);
            if f.source != before {
                f.from = None;
                f.from_note = None;
                out.push(Msg::LoadCheckpointsFor(f.source.clone()));
            }
        });
        ui.label(RichText::new("Starting point").strong());
        if let Some(n) = &f.from_note {
            info_box(ui, n);
        }
        let r = ui.radio(f.from.is_none(), "Now: the files as they are");
        let on = f.from.is_none();
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, "Start from now"));
        if r.clicked() {
            f.from = None;
        }
        match &f.checkpoints {
            None => loading(ui, "checkpoints"),
            Some(list) => {
                for c in list {
                    let sel = f.from.as_deref() == Some(&c.reference);
                    let text = format!(
                        "Checkpoint {} {} ({}){}",
                        c.reference,
                        c.name.clone().unwrap_or_default(),
                        c.time.text,
                        if c.complete { "" } else { ", incomplete" }
                    );
                    let r = ui.radio(sel, text);
                    let lab = format!("Start from {}", c.reference);
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, lab.clone()));
                    if r.clicked() {
                        f.from = Some(c.reference.clone());
                    }
                }
            }
        }
        ui.add_space(4.0);
        ui.checkbox(&mut f.worktree, "Make it a Git worktree");
        let backing = sources.iter().find(|(n, _)| n == &f.source).map(|(_, b)| b.clone());
        if f.worktree {
            ui.horizontal(|ui| {
                let l = ui.label("Worktree folder");
                ui.add(egui::TextEdit::singleline(&mut f.dir).hint_text("a folder that doesn't exist yet").desired_width(380.0))
                    .labelled_by(l.id);
                if btn(ui, "Browse...", "Browse for worktree folder").clicked() {
                    f.picker = Some(Picker::new(None));
                }
            });
            ui.checkbox(&mut f.overlay, "Include uncommitted changes");
            ui.label(
                RichText::new(if f.overlay {
                    "Amber writes the starting point's files over the worktree, uncommitted changes included; \
                     files there that it doesn't have are left, and Amber lists them."
                } else {
                    "The worktree holds the commit only; uncommitted changes stay in the source workspace."
                })
                .weak()
                .small(),
            );
            let dir = f.dir.as_str();
            match (&backing, dir.is_empty()) {
                (Some(b), false) => {
                    ui.label(RichText::new("This command runs first, then Amber registers the worktree:").strong());
                    ui.monospace(crate::launch::Launcher::worktree_argv(b, dir).display());
                }
                _ => {
                    ui.label(RichText::new("Choose a folder for the worktree to see the Git command.").weak());
                }
            }
        } else {
            field(ui, "Folder", &mut f.dir, "optional; Amber chooses one outside the workspace");
            ui.label(
                RichText::new(
                    "Amber copies the files held by the starting checkpoint into an empty folder. A folder with files is registered as it is.",
                )
                .weak()
                .small(),
            );
        }
        if let Some(p) = &mut f.picker {
            let mut picked = None;
            card(ui, |ui| {
                ui.label(RichText::new("Choose the folder to put the worktree in; the experiment's name is added.").weak());
                picked = p.show(ui);
            });
            if let Some(d) = picked {
                let name = if f.name.trim().is_empty() { "experiment" } else { f.name.trim() };
                f.dir = protocol_path(&d.join(name));
                f.picker = None;
            }
        }
        field(ui, "Mountpoint", &mut f.mountpoint, "optional; default ~/Amber/NAME");
        field(ui, "Preferred application", &mut f.application, "the command that opens a folder, e.g. code");
        if let Some(job) = &f.worktree_job {
            for s in job.snapshot() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.monospace(s.argv.display());
                });
            }
        }
        if let Some(e) = &f.error {
            error_box(ui, e);
        }
        ui.horizontal(|ui| {
            let ok = !f.name.trim().is_empty() && !f.busy && !f.source.is_empty() && (!f.worktree || !f.dir.trim().is_empty());
            let text = if f.worktree { "Run Git, then create the experiment" } else { "Create experiment" };
            if primary(ui, ok, text, "Confirm create experiment").clicked() {
                out.push(Msg::CreateExperiment);
            }
            if f.busy {
                ui.spinner();
            }
            if btn(ui, "Cancel", "Cancel new experiment").clicked() {
                close = true;
            }
        });
    });
    if close {
        st.new_experiment = None;
    }
}

/// Writing a revision's content or a patch to a new file. Amber writes it;
/// this window only names the destination.
pub fn export(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let Some(f) = &mut st.export else { return };
    let mut close = false;
    super::widgets::show_modal(ctx, "export", |ui| {
        ui.set_width(640.0);
        let what = match f.format {
            crate::protocol::Format::Patch => format!("Export {} as a Git patch", f.reference),
            _ => format!("Export the content of {}", f.reference),
        };
        title(ui, &what);
        ui.label(
            "Amber writes a new file. It refuses a destination that exists, isn't absolute, or is inside a \
             workspace's folder, mount or state.",
        );
        if matches!(f.format, crate::protocol::Format::Patch) {
            ui.label(RichText::new("The patch is what `git apply` takes; a binary file's change is named, not carried.").weak().small());
        }
        ui.horizontal(|ui| {
            let l = ui.label("Destination file");
            ui.add(egui::TextEdit::singleline(&mut f.to).hint_text("/home/you/changes.patch").desired_width(400.0))
                .labelled_by(l.id);
            if btn(ui, "Browse...", "Browse for destination folder").clicked() {
                f.picker = Some(Picker::new(None));
            }
        });
        if let Some(p) = &mut f.picker {
            let mut picked = None;
            card(ui, |ui| picked = p.show(ui));
            if let Some(d) = picked {
                let name = std::path::Path::new(&crate::launch::unescape_path(&f.to)).file_name().map(|n| n.to_owned());
                let name = name.unwrap_or_else(|| format!("{}.patch", f.reference).into());
                f.to = protocol_path(&d.join(name));
                f.picker = None;
            }
        }
        if let Some(e) = &f.error {
            error_box(ui, &format!("Amber didn't export: {e}"));
        }
        if let Some(r) = &f.result {
            ui.label(RichText::new(format!("Amber wrote {} to {}.", human_bytes(r.bytes), f.to)).color(GREEN).strong());
            lines_box(ui, &r.lines);
        }
        ui.horizontal(|ui| {
            let ok = !f.to.trim().is_empty() && !f.busy && f.result.is_none();
            if primary(ui, ok, "Export", "Confirm export").clicked() {
                f.busy = true;
                f.error = None;
                out.push(Msg::Call(Call::Export {
                    workspace: f.workspace.clone(),
                    reference: f.reference.clone(),
                    to: f.to.clone(),
                    format: f.format.clone(),
                }));
            }
            if f.busy {
                ui.spinner();
            }
            if btn(ui, if f.result.is_some() { "Close" } else { "Cancel" }, "Close export").clicked() {
                close = true;
            }
        });
    });
    if close {
        st.export = None;
    }
}

pub fn service(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let Some((name, job)) = &st.service else { return };
    let steps = job.snapshot();
    let started = job.started;
    let finished = job.finished();
    super::widgets::show_modal(ctx, "service", |ui| {
        ui.set_width(640.0);
        title(ui, &format!("Mount {name} at login"));
        ui.label(
            "Amber can't start a process, so this window runs these commands for you, one after \
             another, stopping at the first that fails:",
        );
        ui.add_space(4.0);
        for (i, s) in steps.iter().enumerate() {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}.", i + 1)).strong());
                    ui.monospace(s.argv.display());
                });
                match &s.state {
                    StepState::Waiting => {
                        ui.label(RichText::new("not run yet").weak());
                    }
                    StepState::Running => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("running");
                        });
                    }
                    StepState::Skipped => {
                        ui.label(RichText::new("skipped: an earlier command failed").color(ORANGE));
                    }
                    StepState::Done { ok, status, output } => {
                        ui.label(
                            RichText::new(if *ok { format!("succeeded ({status})") } else { format!("failed ({status})") })
                                .color(if *ok { GREEN } else { RED }),
                        );
                        if !output.trim().is_empty() {
                            ui.monospace(output.trim_end());
                        }
                    }
                }
            });
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if !started && primary(ui, true, "Run these commands", "Run these commands").clicked() {
                out.push(Msg::RunService);
            }
            if started && !finished {
                ui.spinner();
            }
            let close_text = if started { "Close" } else { "Cancel" };
            if btn_enabled(ui, !started || finished, close_text, "Close login service").clicked() {
                out.push(Msg::CloseService);
            }
        });
    });
}

pub fn confirm(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let Some(c) = &st.confirm else { return };
    super::widgets::show_modal(ctx, "confirm", |ui| {
        ui.set_width(520.0);
        title(ui, &c.title);
        ui.add_space(4.0);
        for l in &c.body {
            ui.label(l);
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let r = ui.add(egui::Button::new(RichText::new(&c.button).color(egui::Color32::WHITE).strong()).fill(RED));
            let label = format!("Confirm: {}", c.button);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label.clone()));
            if r.clicked() {
                out.push(Msg::Confirmed);
            }
            if btn(ui, "Cancel", "Cancel confirmation").clicked() {
                out.push(Msg::CancelConfirm);
            }
        });
    });
}
