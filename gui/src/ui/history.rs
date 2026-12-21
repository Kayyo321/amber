//! The history of one file: its revisions, each revision's change, and
//! restoring or undoing one through a preview.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Msg, State};
use crate::protocol::{PreviewRequest, RestoreKind};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    title(ui, "File History");
    ui.horizontal(|ui| {
        let l = ui.label("Path");
        let r = ui
            .add(
                egui::TextEdit::singleline(&mut st.history.input)
                    .hint_text("path inside the workspace, as Amber writes it")
                    .desired_width(420.0),
            )
            .labelled_by(l.id);
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (btn(ui, "Show history", "Show history").clicked() || enter) && !st.history.input.trim().is_empty() {
            out.push(Msg::OpenHistory { path: st.history.input.trim().to_string() });
        }
    });
    ui.label(
        RichText::new("Tip: open a file's history from a review with its History button.").weak().small(),
    );

    let Some(path) = st.history.path.clone() else {
        empty_state(ui, "Choose a file", "Type a path above to see every recorded version of it.");
        return;
    };
    if let Some(e) = &st.history.error {
        error_box(ui, &format!("The history of {path} could not be read: {e}"));
        return;
    }
    let Some(revs) = st.history.revisions.clone() else {
        loading(ui, "the history");
        return;
    };
    subtitle(ui, &path);
    if revs.is_empty() {
        empty_state(ui, "No recorded versions", "Amber has no revision of this path.");
        return;
    }
    let list_h = if st.history.diff.is_some() { 220.0 } else { ui.available_height() - 10.0 };
    egui::ScrollArea::vertical().max_height(list_h).auto_shrink([false, true]).id_salt("history").show(ui, |ui| {
        egui::Grid::new("revisions").striped(true).num_columns(7).spacing([12.0, 4.0]).show(ui, |ui| {
            for h in ["Time", "Revision", "What", "Size", "Writer", "Session", ""] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for r in &revs {
                ui.label(&r.time.text);
                ui.monospace(&r.reference);
                ui.horizontal(|ui| {
                    ui.label(&r.what);
                    if r.outside {
                        chip(ui, "outside the mount", ORANGE);
                    }
                    if !r.held {
                        chip(ui, "content not held", GREY);
                    }
                });
                ui.label(r.bytes.map_or("-".to_string(), human_bytes));
                ui.label(if r.writer.is_empty() { "-" } else { &r.writer });
                ui.label(r.session.as_deref().unwrap_or("-"));
                ui.horizontal(|ui| {
                    if btn(ui, "Show change", &format!("Show change {}", r.reference)).clicked() {
                        out.push(Msg::HistoryDiff { reference: r.reference.clone() });
                    }
                    if btn(ui, "Restore this version", &format!("Restore version {}", r.reference))
                        .on_hover_text("Previews returning the file to this revision.")
                        .clicked()
                    {
                        out.push(Msg::OpenPreview(PreviewRequest {
                            workspace: ws.clone(),
                            kind: RestoreKind::Restore,
                            reference: r.reference.clone(),
                            paths: None,
                        }));
                    }
                    if btn(ui, "Undo this change", &format!("Undo change {}", r.reference))
                        .on_hover_text("Previews reversing only this revision's change.")
                        .clicked()
                    {
                        out.push(Msg::OpenPreview(PreviewRequest {
                            workspace: ws.clone(),
                            kind: RestoreKind::Undo,
                            reference: r.reference.clone(),
                            paths: None,
                        }));
                    }
                });
                ui.end_row();
            }
        });
        if revs.len() as u64 >= st.history.limit && btn(ui, "Show older versions", "Show older versions").clicked() {
            st.history.limit = st.history.limit.saturating_mul(2);
            out.push(Msg::OpenHistory { path: path.clone() });
        }
    });
    if let Some(d) = &st.history.diff {
        ui.separator();
        ui.label(
            RichText::new("The change this revision made: before it, and what it wrote.").weak(),
        );
        super::diff::show(ui, d, &mut st.history.mode, "history");
    }
}
