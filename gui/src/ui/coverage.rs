//! Coverage (where Amber sees changes and where it doesn't), privacy facts
//! and settings, integrations, and forgetting a path.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Confirm, Msg, State};
use crate::protocol::Call;

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        title(ui, "Coverage & Privacy");
        if let Some(e) = &st.coverage.error {
            error_box(ui, e);
        }

        subtitle(ui, "Where Amber sees changes");
        ui.label(
            RichText::new("Amber records only what passes through its mount on this machine.").weak(),
        );
        match &st.coverage.coverage {
            None => loading(ui, "coverage"),
            Some(c) if c.places.is_empty() => {
                ui.label(RichText::new("Amber listed no places.").weak());
            }
            Some(c) => {
                egui::Grid::new("coverage").striped(true).num_columns(3).spacing([14.0, 4.0]).show(ui, |ui| {
                    for p in &c.places {
                        ui.label(&p.place);
                        sight_chip(ui, &p.sight);
                        ui.label(p.notes.join("; "));
                        ui.end_row();
                    }
                });
            }
        }
        ui.horizontal(|ui| {
            if btn(ui, "Check for outside changes", "Check for outside changes")
                .on_hover_text("Compares the backing folder with Amber's record (amber check).")
                .clicked()
            {
                out.push(Msg::Call(Call::Check { workspace: ws.clone(), full: false }));
            }
            if btn(ui, "Full check", "Full check")
                .on_hover_text("Reads every file, not only those whose size or time changed.")
                .clicked()
            {
                out.push(Msg::Call(Call::Check { workspace: ws.clone(), full: true }));
            }
        });
        if let Some(c) = &st.coverage.checked {
            ui.label(format!("{} changes found outside the mount.", c.changed));
            lines_box(ui, &c.lines);
        }

        subtitle(ui, "Privacy");
        match &st.coverage.privacy {
            None => loading(ui, "privacy facts"),
            Some(p) => {
                let p = p.clone();
                egui::Grid::new("privacy").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
                    ui.label(RichText::new("Recorded revisions").weak());
                    ui.label(p.revisions.to_string());
                    ui.end_row();
                    ui.label(RichText::new("Stored objects").weak());
                    ui.label(format!("{} ({})", p.objects, human_bytes(p.bytes)));
                    ui.end_row();
                    ui.label(RichText::new("State folder").weak());
                    ui.monospace(&p.state);
                    ui.end_row();
                    ui.label(RichText::new(".amber/ in the mount").weak());
                    ui.label(match p.history_hidden {
                        Some(true) => "hidden",
                        Some(false) => "visible and readable",
                        None => "not known",
                    });
                    ui.end_row();
                });
                let mut on = p.task_text;
                if ui
                    .checkbox(&mut on, "Store task names, descriptions and notes that integrations send")
                    .changed()
                {
                    out.push(Msg::Call(Call::PrivacySet { workspace: ws.clone(), task_text: on }));
                }
                lines_box(ui, &p.lines);
                info_box(
                    ui,
                    "None of this is access control: any program running as you can read Amber's state \
                     folder and a visible .amber/ folder.",
                );
            }
        }

        subtitle(ui, "Forget a path");
        ui.label(
            RichText::new(
                "Removes a path's recorded versions and what checkpoints hold of it. The index \
                 keeps the last recorded version of a file it considers present. Run a full check first if files changed outside the mount.",
            )
            .weak(),
        );
        ui.horizontal_wrapped(|ui| {
            let l = ui.label("Path to forget");
            ui.add(egui::TextEdit::singleline(&mut st.coverage.forget_path).desired_width(360.0))
                .labelled_by(l.id);
            let ok = !st.coverage.forget_path.is_empty();
            if btn_enabled(ui, ok, "Preview forget", "Preview forget").clicked() {
                out.push(Msg::Call(Call::ForgetPreview {
                    workspace: ws.clone(),
                    path: st.coverage.forget_path.clone(),
                }));
            }
        });
        if let Some((path, p)) = &st.coverage.forget_preview && *path == st.coverage.forget_path {
            card(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "Forgetting {path} removes {} revisions and its versions in {} checkpoints.",
                        p.revisions, p.checkpoints
                    ))
                    .strong(),
                );
                lines_box(ui, &p.lines);
                if btn(ui, "Forget...", &format!("Forget {path}")).clicked() {
                    out.push(Msg::Ask(Confirm {
                        title: format!("Forget the history of {path}?"),
                        body: vec![
                            format!("{} revisions and {} checkpoint versions go.", p.revisions, p.checkpoints),
                            "This can't be undone.".into(),
                        ],
                        button: format!("Forget {path}"),
                        call: Call::Forget { workspace: ws.clone(), path: path.clone(), token: p.token.clone() },
                    }));
                }
            });
        }
        if let Some(f) = &st.coverage.forgotten {
            ui.label(format!(
                "Forgot {} revisions; {} objects ({}) deleted.",
                f.revisions,
                f.objects,
                human_bytes(f.bytes)
            ));
        }

        subtitle(ui, "Integrations");
        match &st.coverage.integrations {
            None => loading(ui, "integrations"),
            Some(i) => {
                if i.integrations.is_empty() {
                    ui.label(RichText::new("No integration is registered. Amber still records every change.").weak());
                }
                for g in &i.integrations {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&g.name).strong());
                        chip(ui, if g.connected { "connected" } else { "not connected" }, if g.connected { GREEN } else { GREY });
                        chip(ui, if g.verified { "verified" } else { "not verified" }, if g.verified { GREEN } else { GREY });
                        ui.label(RichText::new(g.capabilities.join(", ")).weak());
                    });
                }
                subtitle(ui, "Participants");
                ui.label(
                    RichText::new("A label is a profile's name, an integration's name or a process name. A label isn't an identity.")
                        .weak(),
                );
                if i.participants.is_empty() {
                    ui.label(RichText::new("Amber lists no participants.").weak());
                }
                for p in &i.participants {
                    card(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&p.label).strong());
                            ui.label(RichText::new(&p.id).monospace().weak());
                            if !p.kind.is_empty() {
                                chip(ui, &p.kind, GREY);
                            }
                            confidence_chip(ui, Some(&p.confidence));
                        });
                        egui::Grid::new(("participant", &p.id)).num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
                            ui.label(RichText::new("Method").weak());
                            ui.label(if p.method.is_empty() { "-" } else { &p.method });
                            ui.end_row();
                            ui.label(RichText::new("Processes").weak());
                            ui.label(if p.processes.is_empty() { "-".to_string() } else { p.processes.join(", ") });
                            ui.end_row();
                            ui.label(RichText::new("Sessions").weak());
                            ui.label(if p.sessions.is_empty() { "-".to_string() } else { p.sessions.join(", ") });
                            ui.end_row();
                            if let Some(n) = p.revisions {
                                ui.label(RichText::new("Revisions").weak());
                                ui.label(n.to_string());
                                ui.end_row();
                            }
                            ui.label(RichText::new("Seen").weak());
                            ui.label(format!("{} to {}", p.first_seen.text, p.last_seen.text));
                            ui.end_row();
                        });
                        notes_box(ui, &p.notes, GREY);
                    });
                }
            }
        }
    });
}
