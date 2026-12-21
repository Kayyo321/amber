//! Checkpoints: create, rename, delete, compare with now, restore.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Confirm, Msg, State};
use crate::protocol::{Action, Call, PreviewRequest, RestoreKind};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    title(ui, "Checkpoints");
    ui.horizontal(|ui| {
        let l = ui.label("New checkpoint name");
        ui.add(egui::TextEdit::singleline(&mut st.checkpoints.new_name).hint_text("optional").desired_width(240.0))
            .labelled_by(l.id);
        if primary(ui, true, "Create checkpoint", "Create checkpoint").clicked() {
            let name = st.checkpoints.new_name.trim().to_string();
            out.push(Msg::Call(Call::CheckpointsCreate {
                workspace: ws.clone(),
                name: if name.is_empty() { None } else { Some(name) },
            }));
        }
    });
    if let Some(lines) = &st.checkpoints.created {
        lines_box(ui, lines);
    }
    if let Some(e) = &st.checkpoints.error {
        error_box(ui, e);
    }
    let Some(list) = st.checkpoints.list.clone() else {
        if st.checkpoints.error.is_none() {
            loading(ui, "checkpoints");
        }
        return;
    };
    if list.is_empty() {
        empty_state(ui, "No checkpoints", "A checkpoint records every tracked file at one moment.");
        return;
    }
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for c in &list {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&c.reference).monospace().strong());
                    ui.label(RichText::new(c.name.as_deref().unwrap_or("(unnamed)")).strong().size(15.0));
                    chip(ui, &c.kind, GREY);
                    ui.label(&c.time.text);
                    ui.label(format!("{} files", c.files));
                    if !c.complete {
                        chip(ui, "incomplete: some files are not held", ORANGE);
                    }
                });
                for r in &c.results {
                    result_line(ui, r);
                }
                let renaming = st.checkpoints.renaming.as_ref().is_some_and(|(r, _)| r == &c.reference);
                ui.horizontal_wrapped(|ui| {
                    if btn(ui, "Compare with now", &format!("Compare {} with now", c.reference)).clicked() {
                        out.push(Msg::OpenReview {
                            workspace: ws.clone(),
                            reference: c.reference.clone(),
                            actions: vec![Action::Diff, Action::Restore],
                            compare: true,
                        });
                    }
                    if btn(ui, "Preview restore", &format!("Restore {}", c.reference)).clicked() {
                        out.push(Msg::OpenPreview(PreviewRequest {
                            workspace: ws.clone(),
                            kind: RestoreKind::Restore,
                            reference: c.reference.clone(),
                            paths: None,
                            hunks: None,
                            base_token: None,
                        }));
                    }
                    if !renaming && btn(ui, "Rename", &format!("Rename {}", c.reference)).clicked() {
                        st.checkpoints.renaming = Some((c.reference.clone(), c.name.clone().unwrap_or_default()));
                    }
                    if btn(ui, "Delete...", &format!("Delete {}", c.reference)).clicked() {
                        out.push(Msg::Ask(Confirm {
                            title: format!("Delete checkpoint {}?", c.reference),
                            body: vec![
                                "The checkpoint's record is removed, and the versions only it holds may be \
                                 collected later."
                                    .into(),
                                "Your files are not changed.".into(),
                            ],
                            button: format!("Delete {}", c.reference),
                            call: Call::CheckpointsDelete { workspace: ws.clone(), reference: c.reference.clone() },
                        }));
                    }
                });
                if renaming && let Some((r, name)) = &mut st.checkpoints.renaming {
                    let r = r.clone();
                    ui.horizontal(|ui| {
                        let l = ui.label("New name");
                        ui.add(egui::TextEdit::singleline(name).desired_width(240.0)).labelled_by(l.id);
                        if btn_enabled(ui, !name.trim().is_empty(), "Save", "Save name").clicked() {
                            out.push(Msg::Call(Call::CheckpointsRename {
                                workspace: ws.clone(),
                                reference: r.clone(),
                                name: name.trim().to_string(),
                            }));
                        }
                    });
                    if btn(ui, "Cancel", "Cancel rename").clicked() {
                        st.checkpoints.renaming = None;
                    }
                }
            });
            ui.add_space(6.0);
        }
    });
}
