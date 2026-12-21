//! Rendering. Each screen reads [`State`] and pushes [`Msg`]s; nothing here
//! sends a request or starts a process itself.

pub mod checkpoints;
pub mod coverage;
pub mod dialogs;
pub mod diff;
pub mod experiments;
pub mod history;
pub mod overview;
pub mod picker;
pub mod restore;
pub mod review;
pub mod sessions;
mod shell;
pub use shell::{icon, setup_style};
pub mod settings;
pub mod timeline;
pub mod widgets;
pub mod workspaces;

use eframe::egui::{self, Key, Modifiers, RichText, Ui};

use crate::app::{App, Conn, Msg, Screen, State};
use widgets::*;

/// One frame: read what arrived, draw, then act on what the user did.
pub fn frame(ui: &mut Ui, app: &mut App) {
    let now = ui.input(|i| i.time);
    app.tick(now);
    let mut out = Vec::new();
    shortcuts(ui, &app.st, &mut out);
    render(&mut app.st, ui, &mut out);
    for m in out {
        app.handle(m);
    }
    if app.wants_frame() {
        ui.ctx().request_repaint();
    }
    // Keep reading the server and the launched processes.
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
}

fn shortcuts(ui: &Ui, st: &State, out: &mut Vec<Msg>) {
    if st.add_workspace.is_some()
        || st.new_experiment.is_some()
        || st.export.is_some()
        || st.service.is_some()
        || st.preview.as_ref().is_some_and(|p| p.applying)
    {
        return;
    }
    ui.input(|i| {
        if i.key_pressed(Key::Escape) {
            if st.confirm.is_some() {
                out.push(Msg::CancelConfirm);
            } else if st.preview.as_ref().is_some_and(|p| p.detail.is_some()) {
                out.push(Msg::CloseDetail);
            } else if st.preview.is_some() {
                out.push(Msg::ClosePreview);
            } else if st.applied.is_some() {
                out.push(Msg::CloseResult);
            } else if st.review.is_some() {
                out.push(Msg::CloseReview);
            }
        }
        if st.preview.is_some() || st.confirm.is_some() {
            return;
        }
        if i.key_pressed(Key::F5) {
            out.push(Msg::Refresh);
        }
        if i.modifiers.matches_logically(Modifiers::COMMAND) {
            let keys = [
                Key::Num1,
                Key::Num2,
                Key::Num3,
                Key::Num4,
                Key::Num5,
                Key::Num6,
                Key::Num7,
                Key::Num8,
                Key::Num9,
                Key::Num0,
            ];
            for (k, s) in keys.iter().zip(Screen::ALL) {
                if i.key_pressed(*k) {
                    out.push(Msg::Go(s));
                }
            }
        }
    });
}

fn render(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    match st.conn.clone() {
        Conn::Ready { .. } => {}
        Conn::Starting => {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(80.0);
                    ui.heading(RichText::new("Amber").color(AMBER).strong());
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("Connecting to {}...", st.server_command));
                    });
                });
            });
            return;
        }
        Conn::Incompatible { protocol, amber } => {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.add_space(40.0);
                ui.heading("This version of Amber speaks another client protocol");
                ui.add_space(8.0);
                warn_box(
                    ui,
                    &format!(
                        "The server ({}) speaks protocol {protocol}. This interface speaks protocol 1 only, \
                         so it stopped the session without sending anything else. Use an interface built \
                         for this version of Amber.",
                        if amber.is_empty() { "amber client".to_string() } else { format!("amber {amber}") }
                    ),
                );
                ui.add_space(8.0);
                ui.label(format!("Server: {}", st.server_command));
                if btn(ui, "Try again", "Try again").clicked() {
                    out.push(Msg::Restart);
                }
            });
            return;
        }
        Conn::Down { why } => {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.add_space(40.0);
                ui.heading("Amber's client server isn't running");
                ui.add_space(8.0);
                error_box(ui, &why);
                ui.add_space(8.0);
                ui.label(format!("Amber binary: {}", st.amber_bin.display()));
                ui.label(
                    "Start the interface with --amber PATH, or set AMBER_BIN, to use another binary. \
                     If a request was interrupted, check its outcome before retrying.",
                );
                ui.add_space(8.0);
                if btn(ui, "Restart server", "Restart server").clicked() {
                    out.push(Msg::Restart);
                }
            });
            return;
        }
    }

    shell::navigation(st, ui, out);
    shell::toolbar(st, ui, out);
    let margin = if ui.available_width() < 720.0 { 14 } else { 26 };

    egui::CentralPanel::default()
        .frame(egui::Frame::central_panel(ui.style()).inner_margin(egui::Margin::symmetric(margin, 16)))
        .show(ui, |ui| {
            if !st.errors.is_empty() || !st.notices.is_empty() {
                egui::ScrollArea::vertical()
                    .id_salt("notifications")
                    .max_height(ui.available_height() * 0.32)
                    .show(ui, |ui| banners(st, ui, out));
            }
            if st.applied.is_some() {
                restore::result_screen(st, ui, out);
            } else if st.review.is_some() {
                review::show(st, ui, out);
            } else if st.screen.per_workspace() && st.current.is_none() {
                empty_state(ui, "No workspace selected", "Add a workspace on the Workspaces screen, or choose one above.");
                if btn(ui, "Go to Workspaces", "Go to Workspaces").clicked() {
                    out.push(Msg::Go(Screen::Workspaces));
                }
            } else {
                match st.screen {
                    Screen::Workspaces => workspaces::show(st, ui, out),
                    Screen::Overview => overview::show(st, ui, out),
                    Screen::Activity => timeline::show(st, ui, out),
                    Screen::Sessions => sessions::show(st, ui, out),
                    Screen::FileHistory => history::show(st, ui, out),
                    Screen::Checkpoints => checkpoints::show(st, ui, out),
                    Screen::Experiments => experiments::show(st, ui, out),
                    Screen::Recovery => restore::recovery_screen(st, ui, out),
                    Screen::Coverage => coverage::show(st, ui, out),
                    Screen::Settings => settings::show(st, ui, out),
                }
            }
        });

    let ctx = ui.ctx().clone();
    restore::preview_dialog(st, &ctx, out);
    dialogs::add_workspace(st, &ctx, out);
    dialogs::new_experiment(st, &ctx, out);
    dialogs::export(st, &ctx, out);
    dialogs::service(st, &ctx, out);
    dialogs::confirm(st, &ctx, out);
}

fn banners(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    for (i, e) in st.errors.iter().enumerate() {
        egui::Frame::new()
            .fill(RED.linear_multiply(0.18))
            .stroke(egui::Stroke::new(1.0, RED))
            .corner_radius(6.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Error").color(RED).strong());
                    ui.label(e);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if btn(ui, "Dismiss", &format!("Dismiss error {}", i + 1)).clicked() {
                            out.push(Msg::DismissError(i));
                        }
                    });
                });
            });
    }
    for (i, n) in st.notices.iter().enumerate().rev().take(4) {
        egui::Frame::new().fill(ui.visuals().faint_bg_color).corner_radius(6.0).inner_margin(6.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(n);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if btn(ui, "OK", &format!("Dismiss notice {}", i + 1)).clicked() {
                        out.push(Msg::DismissNotice(i));
                    }
                });
            });
        });
    }
}

impl State {
    pub fn current_workspace(&self) -> Option<&crate::protocol::Workspace> {
        let cur = self.current.as_ref()?;
        self.workspaces.as_ref()?.iter().find(|w| &w.name == cur)
    }
}
