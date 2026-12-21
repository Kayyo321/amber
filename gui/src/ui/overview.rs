//! A workspace at a glance: capture and protection as Amber gives them, the
//! current Git branch, active applications, recent activity, storage and
//! exclusions, with the actions that lead on from here.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Msg, Screen, State};
use crate::protocol::Call;

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("overview").show(ui, |ui| {
        let w = st
            .overview
            .overview
            .as_ref()
            .map(|o| o.workspace.clone())
            .or_else(|| st.current_workspace().cloned());
        ui.horizontal(|ui| {
            title(ui, &format!("Overview of {ws}"));
        });
        if let Some(w) = &w {
            ui.horizontal_wrapped(|ui| {
                match &w.git {
                    Some(g) => {
                        ui.label(RichText::new("Current branch").weak());
                        git_chip(ui, g);
                    }
                    None => {
                        ui.label(RichText::new("not a Git repository").weak());
                    }
                }
                if let Some(p) = &w.experiment_of {
                    chip(ui, &format!("experiment of {p}"), BLUE);
                }
            });
            protection_line(ui, &w.protection, &w.notes, w.mounted);
            egui::Grid::new("ov-facts").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
                ui.label(RichText::new("Capture").weak());
                ui.label(format!("{} (Amber's word for this workspace)", w.protection));
                ui.end_row();
                ui.label(RichText::new("Mountpoint").weak());
                ui.monospace(&w.mountpoint);
                ui.end_row();
                ui.label(RichText::new("Backing folder").weak());
                ui.monospace(&w.backing);
                ui.end_row();
            });
        }

        // Actions.
        ui.add_space(4.0);
        let mounted = w.as_ref().is_some_and(|w| w.mounted);
        let mountpoint = w.as_ref().map(|w| w.mountpoint.clone()).unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            if btn_enabled(ui, mounted, "Open workspace", "Open workspace").clicked() {
                out.push(Msg::OpenFolder(mountpoint.clone()));
            }
            if btn(ui, "Create checkpoint", "Create checkpoint").clicked() {
                out.push(Msg::Call(Call::CheckpointsCreate { workspace: ws.clone(), name: None }));
            }
            if btn(ui, "Review changes", "Review changes").clicked() {
                out.push(Msg::Go(Screen::Activity));
            }
            if btn(ui, "View history", "View history").clicked() {
                out.push(Msg::Go(Screen::FileHistory));
            }
            if btn_enabled(ui, w.as_ref().is_some_and(|w| w.git.is_some()), "View Git state", "View Git state")
                .on_hover_text("Runs git status (read-only) in the backing folder.")
                .clicked()
            {
                out.push(Msg::GitStatus);
            }
            if btn(ui, "Inspect exclusions", "Inspect exclusions").clicked() {
                st.overview.show_exclusions = !st.overview.show_exclusions;
            }
            if btn(ui, "Open recovery center", "Open recovery center").clicked() {
                out.push(Msg::Go(Screen::Recovery));
            }
            if mounted
                && btn(ui, "Unmount safely", "Unmount safely")
                    .on_hover_text("Amber records pending changes, then detaches. Open files keep it mounted.")
                    .clicked()
            {
                out.push(Msg::Call(Call::WorkspacesUnmount { name: ws.clone() }));
            }
        });
        super::workspaces::unmount_result(st, ui);

        if let Some(job) = &st.overview.git {
            card(ui, |ui| {
                ui.label(RichText::new("Git's output, not Amber's record").strong());
                ui.monospace(job.argv.display());
                match job.result() {
                    None => loading(ui, "git status"),
                    Some(c) => {
                        let mut text = String::from_utf8_lossy(&c.stdout).into_owned();
                        text.push_str(&c.stderr);
                        if !c.ok {
                            ui.label(RichText::new(format!("git {}", c.status)).color(RED));
                        }
                        egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(6.0).show(ui, |ui| {
                            ui.monospace(if text.trim().is_empty() { "(no output)" } else { text.trim_end() });
                        });
                    }
                }
            });
        }

        if let Some(e) = &st.overview.error {
            error_box(ui, &format!("Amber didn't give an overview: {e}"));
        }
        let Some(o) = st.overview.overview.clone() else {
            if st.overview.error.is_none() {
                loading(ui, "the overview");
            }
            return;
        };

        subtitle(ui, "Active applications");
        ui.label(RichText::new("Labels as Amber records them, not identities.").weak().small());
        if o.applications.is_empty() {
            ui.label(RichText::new("None seen in the last day.").weak());
        }
        for a in &o.applications {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&a.label).strong());
                match a.connected {
                    Some(true) => chip(ui, "connected integration", GREEN),
                    Some(false) => chip(ui, "integration, not connected", GREY),
                    None => chip(ui, "observed process name", BLUE),
                };
                if let Some(t) = &a.last_seen {
                    ui.label(RichText::new(format!("last seen {}", t.text)).weak());
                }
            });
        }

        subtitle(ui, "Recent activity");
        match &o.recent {
            Some(r) => {
                ui.label(format!(
                    "{} modified, {} created, {} deleted{}",
                    r.modified,
                    r.created,
                    r.deleted,
                    r.since.as_ref().map_or(String::new(), |t| format!(" since {}", t.text))
                ));
            }
            None => {
                ui.label(RichText::new("Amber gave no counts.").weak());
            }
        }

        subtitle(ui, "Storage");
        match &o.storage {
            Some(s) => {
                egui::Grid::new("ov-storage").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
                    ui.label(RichText::new("Logical").weak());
                    ui.label(format!("{}: every recorded version", human_bytes(s.logical)));
                    ui.end_row();
                    ui.label(RichText::new("Physical").weak());
                    ui.label(format!("{}: what the object store holds for them", human_bytes(s.physical)));
                    ui.end_row();
                });
            }
            None => {
                ui.label(RichText::new("Amber gave no storage figures.").weak());
            }
        }

        if !o.branches.is_empty() {
            subtitle(ui, "Branches with recorded changes");
            ui.horizontal_wrapped(|ui| {
                for b in &o.branches {
                    chip(ui, b, BLUE);
                }
            });
        }

        subtitle(ui, &format!("Exclusions ({})", o.exclusions.len()));
        if st.overview.show_exclusions {
            ui.label(RichText::new("The patterns in effect that keep files out of history.").weak());
            if o.exclusions.is_empty() {
                ui.label(RichText::new("None.").weak());
            }
            lines_box(ui, &o.exclusions);
        } else {
            ui.label(RichText::new("Choose \"Inspect exclusions\" to list them.").weak());
        }
    });
}
