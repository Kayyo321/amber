//! A workspace at a glance: capture and protection as Amber gives them, the
//! current Git branch, active applications, recent activity, storage and
//! exclusions, with the actions that lead on from here.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Msg, Screen, State};
use crate::protocol::Call;

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    let Some(w) = st.current_workspace().cloned() else {
        loading(ui, "workspace");
        return;
    };
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("overview", &ws)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            title(ui, &ws);
            if let Some(p) = &w.experiment_of {
                chip(ui, &format!("experiment of {p}"), BLUE);
            }
            protection_line(ui, &w.protection, &w.notes, w.mounted);
        });
        ui.horizontal_wrapped(|ui| {
            ui.monospace(&w.mountpoint);
            if btn_enabled(ui, w.mounted, "Open workspace", "Open workspace").clicked() {
                out.push(Msg::OpenFolder(w.mountpoint.clone()));
            }
            if btn(ui, "Create checkpoint", "Create checkpoint").clicked() {
                out.push(Msg::Call(Call::CheckpointsCreate { workspace: ws.clone(), name: None }));
            }
            if w.mounted
                && btn(ui, "Unmount safely", "Unmount safely")
                    .on_hover_text("Record pending changes and detach. Open files keep the workspace mounted.")
                    .clicked()
            {
                out.push(Msg::Call(Call::WorkspacesUnmount { name: ws.clone() }));
            }
        });
        super::workspaces::unmount_result(st, ui);
        ui.add_space(6.);
        ui.separator();
        if let Some(e) = &st.overview.error {
            error_box(ui, &format!("Amber didn't give an overview: {e}"));
        }
        let width = ui.available_width();
        if width >= 820. {
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(width - 338.);
                    recent(st, ui, out, &ws);
                });
                ui.add_space(10.);
                ui.vertical(|ui| {
                    ui.set_width(310.);
                    details(st, ui, out, &w);
                });
            });
        } else {
            recent(st, ui, out, &ws);
            details(st, ui, out, &w);
        }
    });
}

fn recent(st: &State, ui: &mut Ui, out: &mut Vec<Msg>, ws: &str) {
    subtitle(ui, "Recent activity");
    if let Some(r) = st.overview.overview.as_ref().and_then(|o| o.recent.as_ref()) {
        ui.label(format!(
            "{} modified, {} created, {} deleted{}",
            r.modified,
            r.created,
            r.deleted,
            r.since.as_ref().map_or(String::new(), |t| format!(" since {}", t.text))
        ));
    }
    if let Some(e) = &st.status_error {
        error_box(ui, e);
    } else if let Some(status) = &st.status {
        if status.entries.is_empty() {
            ui.weak("No changes recorded yet.");
        }
        for e in status.entries.iter().take(3) {
            ui.add_space(6.);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(e.time.clock()).monospace().weak()).on_hover_text(&e.time.text);
                ui.label(RichText::new(&e.title).size(16.).strong());
                if !e.who.is_empty() {
                    ui.weak(&e.who);
                }
                if let Some(r) = &e.reference {
                    ui.weak(r);
                }
            });
            if !e.summary.is_empty() {
                ui.label(&e.summary);
            }
            ui.horizontal_wrapped(|ui| {
                confidence_chip(ui, e.confidence.as_ref());
                coverage_chip(ui, e.coverage.as_ref());
            });
            if let Some(r) = &e.reference {
                ui.horizontal_wrapped(|ui| {
                    for a in &e.actions {
                        super::timeline::action_button(ui, ws, r, e, a, out);
                    }
                });
            }
        }
    } else {
        loading(ui, "recent activity");
    }
    ui.add_space(8.);
    ui.horizontal_wrapped(|ui| {
        if primary(ui, true, "View all activity", "Review changes").clicked() {
            out.push(Msg::Go(Screen::Activity));
        }
        if btn(ui, "File history", "View history").clicked() {
            out.push(Msg::Go(Screen::FileHistory));
        }
        if btn(ui, "Recovery", "Open recovery center").clicked() {
            out.push(Msg::Go(Screen::Recovery));
        }
    });
}

fn details(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>, w: &crate::protocol::Workspace) {
    subtitle(ui, "Workspace details");
    ui.weak("Backing folder");
    ui.monospace(&w.backing);
    if w.git.is_some() {
        if btn(ui, "View Git state", "View Git state").clicked() {
            out.push(Msg::GitStatus);
        }
    } else {
        ui.weak("No Git repository");
    }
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

    let Some(o) = &st.overview.overview else {
        if st.overview.error.is_none() {
            loading(ui, "workspace details");
        }
        return;
    };
    if !o.branches.is_empty() {
        ui.weak("Branches with recorded changes");
        for b in &o.branches {
            ui.monospace(b);
        }
    }
    subtitle(ui, "Active applications");
    if o.applications.is_empty() {
        ui.weak("None seen in the last day.");
    }
    for a in &o.applications {
        ui.horizontal_wrapped(|ui| {
            ui.strong(&a.label);
            match a.connected {
                Some(true) => chip(ui, "connected integration", GREY),
                Some(false) => chip(ui, "integration disconnected", GREY),
                None => chip(ui, "observed process name", BLUE),
            }
            .on_hover_text("Application labels alone cannot confirm who made a change.");
        });
        if let Some(t) = &a.last_seen {
            ui.weak(format!("Last seen {}", t.text));
        }
    }
    subtitle(ui, "Storage");
    if let Some(storage) = &o.storage {
        ui.label(format!("{} on disk", human_bytes(storage.physical)));
        ui.weak(format!("{} across every recorded version", human_bytes(storage.logical)));
    } else {
        ui.weak("Storage figures unavailable");
    }
    let label = if st.overview.show_exclusions { "Hide exclusions" } else { "Inspect exclusions" };
    if btn(ui, format!("{label} ({})", o.exclusions.len()), "Inspect exclusions").clicked() {
        st.overview.show_exclusions = !st.overview.show_exclusions;
    }
    if st.overview.show_exclusions {
        lines_box(ui, &o.exclusions);
    }
}
