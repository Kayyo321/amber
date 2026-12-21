//! Dialogs: adding a workspace, a new experiment, the login service
//! commands, and the confirmation that every destructive request needs.

use eframe::egui::{self, RichText};

use crate::app::{Msg, NewExperimentForm, State};
use crate::launch::StepState;
use crate::protocol::{AddWorkspace, Call};

use super::picker::Picker;
use super::widgets::*;

fn opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

pub fn add_workspace(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let Some(f) = &mut st.add_workspace else { return };
    let mut close = false;
    super::widgets::modal("add-workspace").show(ctx, |ui| {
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
                f.picker = Some(Picker::new(Some(std::path::Path::new(&f.dir))));
            }
        });
        if let Some(p) = &mut f.picker {
            let mut picked = None;
            card(ui, |ui| picked = p.show(ui));
            if let Some(d) = picked {
                f.dir = d.display().to_string();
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
                    dir: f.dir.trim().to_string(),
                    name: opt(&f.name),
                    mountpoint: opt(&f.mountpoint),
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
    let Some(f) = &mut st.new_experiment else { return };
    let Some(parent) = st.current.clone() else {
        st.new_experiment = None;
        return;
    };
    let mut close = false;
    super::widgets::modal("new-experiment").show(ctx, |ui| {
        ui.set_width(600.0);
        title(ui, "New AI experiment");
        if let Some(lines) = &f.result {
            ui.label(RichText::new("Amber created the experiment.").color(GREEN).strong());
            lines_box(ui, lines);
            info_box(
                ui,
                "Mount it and open its folder in the application that should try the change, from \
                 the Experiments screen. Making it a Git worktree is your step.",
            );
            if primary(ui, true, "Done", "Done").clicked() {
                close = true;
            }
            return;
        }
        ui.label(format!(
            "Amber checkpoints {parent}, copies that checkpoint's files into a new folder, and \
             registers it as a workspace with its own history. {parent} itself is not changed."
        ));
        field(ui, "Experiment name", &mut f.name, "e.g. faster-scheduler");
        field(ui, "Folder", &mut f.dir, "optional; Amber chooses one outside the workspace");
        field(ui, "Mountpoint", &mut f.mountpoint, "optional; default ~/Amber/NAME");
        if let Some(e) = &f.error {
            error_box(ui, e);
        }
        ui.horizontal(|ui| {
            let ok = !f.name.trim().is_empty() && !f.busy;
            if primary(ui, ok, "Create experiment", "Confirm create experiment").clicked() {
                f.busy = true;
                f.error = None;
                out.push(Msg::Call(Call::ExperimentsNew {
                    workspace: parent.clone(),
                    name: f.name.trim().to_string(),
                    dir: opt(&f.dir),
                    mountpoint: opt(&f.mountpoint),
                }));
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

pub fn open_new_experiment(st: &mut State) {
    st.new_experiment = Some(NewExperimentForm::default());
}

pub fn service(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let Some((name, job)) = &st.service else { return };
    let steps = job.snapshot();
    let started = job.started;
    let finished = job.finished();
    super::widgets::modal("service").show(ctx, |ui| {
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
    super::widgets::modal("confirm").show(ctx, |ui| {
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
