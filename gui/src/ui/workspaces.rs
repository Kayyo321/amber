//! The list of workspaces: protection, Git state, mountpoint, and the
//! actions that mount, unmount, register at login, open or remove them.

use eframe::egui::{self, RichText, Ui};

use crate::app::{AddWorkspaceForm, Confirm, Msg, State};
use crate::launch::MountState;
use crate::protocol::{Call, Workspace};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    ui.horizontal(|ui| {
        title(ui, "Workspaces");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary(ui, true, "+ Add workspace", "Add workspace").clicked() {
                st.add_workspace = Some(AddWorkspaceForm { git_exclude: false, ..Default::default() });
            }
        });
    });
    ui.label(
        RichText::new(
            "Applications must open a workspace's mountpoint. Changes made in the backing folder \
             directly are not recorded as they happen.",
        )
        .weak(),
    );
    ui.add_space(6.0);

    unmount_result(st, ui);

    let Some(list) = st.workspaces.clone() else {
        loading(ui, "workspaces");
        return;
    };
    if list.is_empty() {
        empty_state(
            ui,
            "No workspaces yet",
            "Add a folder, such as a Git repository, to start recording its history.",
        );
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for w in &list {
            workspace_card(st, ui, w, out);
            ui.add_space(8.0);
        }
    });
}

fn workspace_card(st: &mut State, ui: &mut Ui, w: &Workspace, out: &mut Vec<Msg>) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&w.name).size(18.0).strong());
            protection_badge(ui, &w.protection);
            if let Some(p) = &w.experiment_of {
                chip(ui, &format!("experiment of {p}"), BLUE);
            }
            if let Some(g) = &w.git {
                git_chip(ui, g);
                if let (Some(_), Some(c)) = (&g.branch, &g.commit) {
                    ui.label(RichText::new(short(c)).monospace().weak());
                }
            } else {
                ui.label(RichText::new("not a Git repository").weak());
            }
            if st.current.as_deref() == Some(&w.name) {
                chip(ui, "selected", AMBER);
            }
        });
        protection_line(ui, &w.protection, &w.notes, w.mounted);
        egui::Grid::new(("ws-grid", &w.name)).num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
            ui.label(RichText::new("Mountpoint").weak());
            ui.horizontal(|ui| {
                ui.monospace(&w.mountpoint);
                ui.label(RichText::new("(open applications here)").weak().small());
            });
            ui.end_row();
            ui.label(RichText::new("Backing folder").weak());
            ui.monospace(&w.backing);
            ui.end_row();
            ui.label(RichText::new("Options").weak());
            let mut opts = vec![];
            if w.automount {
                opts.push("mounts at login".to_string());
            }
            if w.hide_history {
                opts.push(".amber/ history hidden".to_string());
            }
            if let Some(a) = &w.application {
                opts.push(format!("application: {a}"));
            }
            ui.label(if opts.is_empty() { "none".to_string() } else { opts.join(", ") });
            ui.end_row();
        });

        if let Some(job) = st.mounts.get(&w.name) {
            mount_job(ui, job, w.mounted);
        }

        ui.horizontal_wrapped(|ui| {
            if primary(ui, true, "Open timeline", &format!("Open timeline {}", w.name)).clicked() {
                out.push(Msg::SelectWorkspace(w.name.clone()));
            }
            if btn(ui, "Overview", &format!("Overview of {}", w.name)).clicked() {
                out.push(Msg::SelectWorkspace(w.name.clone()));
                out.push(Msg::Go(crate::app::Screen::Overview));
            }
            if w.mounted {
                if btn(ui, "Unmount", &format!("Unmount {}", w.name))
                    .on_hover_text("Amber records pending changes, then detaches. Open files keep it mounted.")
                    .clicked()
                {
                    out.push(Msg::Call(Call::WorkspacesUnmount { name: w.name.clone() }));
                }
            } else {
                let running = st.mounts.get(&w.name).is_some_and(|j| j.state == MountState::Running);
                if btn_enabled(ui, !running, "Mount", &format!("Mount {}", w.name))
                    .on_hover_text("Starts `amber workspace open` in the background.")
                    .clicked()
                {
                    out.push(Msg::Mount(w.name.clone()));
                }
            }
            if btn(ui, "Mount at login...", &format!("Mount at login {}", w.name))
                .on_hover_text("Installs a systemd user service for this workspace.")
                .clicked()
            {
                out.push(Msg::PlanService(w.name.clone()));
            }
            let open = btn_enabled(ui, w.mounted, "Open in application", &format!("Open in application {}", w.name));
            if open.clicked() {
                out.push(Msg::OpenFolder(w.mountpoint.clone()));
            }
            if !w.mounted {
                open.on_disabled_hover_text("Mount the workspace first: an unmounted mountpoint records nothing.");
            }
            if btn(ui, "Remove...", &format!("Remove {}", w.name)).clicked() {
                out.push(Msg::Ask(Confirm {
                    title: format!("Remove workspace {}?", w.name),
                    body: vec![
                        format!("Amber stops managing {}.", w.name),
                        format!("The backing folder {} is not touched.", w.backing),
                        "Amber's answer will say what happens to its recorded history.".into(),
                    ],
                    button: format!("Remove {}", w.name),
                    call: Call::WorkspacesRemove { name: w.name.clone() },
                }));
            }
        });
    });
}

fn mount_job(ui: &mut Ui, job: &crate::launch::MountJob, mounted: bool) {
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| match &job.state {
                MountState::Running if mounted => {
                    chip(ui, "mount running", GREEN);
                    ui.monospace(job.argv.display());
                }
                MountState::Running => {
                    ui.spinner();
                    ui.label("Mounting:");
                    ui.monospace(job.argv.display());
                }
                MountState::Ended(s) => {
                    chip(ui, "mount process ended", if mounted { GREY } else { RED });
                    ui.label(format!("{} {s}", job.argv.display()));
                }
                MountState::FailedToStart(e) => {
                    chip(ui, "could not start", RED);
                    ui.label(format!("{}: {e}", job.argv.display()));
                }
            });
            if !job.log.trim().is_empty() {
                ui.label(RichText::new("Its output:").weak());
                egui::ScrollArea::vertical().max_height(120.0).stick_to_bottom(true).id_salt(("mountlog", &job.workspace)).show(ui, |ui| {
                    ui.monospace(job.log.trim_end());
                });
            }
        });
}

/// What the last unmount answered: open files keep a workspace mounted.
pub fn unmount_result(st: &mut State, ui: &mut Ui) {
    if let Some((name, u)) = st.unmount_result.clone() {
        let mut close = false;
        card(ui, |ui| {
            if u.open_files.is_empty() {
                ui.label(RichText::new(format!("Unmount of {name}")).strong());
            } else {
                ui.label(
                    RichText::new(format!("{name} stays mounted: these files are open")).color(ORANGE).strong(),
                );
                for f in &u.open_files {
                    ui.monospace(f);
                }
            }
            lines_box(ui, &u.lines);
            close = btn(ui, "Close", "Close unmount result").clicked();
        });
        if close {
            st.unmount_result = None;
        }
    }
}
