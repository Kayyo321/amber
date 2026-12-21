//! Review of a session, group, checkpoint, restoration or experiment: the
//! facts, attribution and coverage with their notes, the files, results,
//! and a diff per file.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Msg, State};
use crate::protocol::{Action, ChangeKind, EntryKind, PreviewRequest, RestoreKind};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(rv) = &mut st.review else { return };
    ui.horizontal(|ui| {
        if btn(ui, "< Back", "Back").on_hover_text("Escape").clicked() {
            out.push(Msg::CloseReview);
        }
        ui.label(RichText::new(format!("Review {}", rv.reference)).size(20.0).strong());
        if rv.workspace != st.current.clone().unwrap_or_default() {
            chip(ui, &format!("in {}", rv.workspace), BLUE);
        }
    });
    if let Some(e) = &rv.error {
        error_box(ui, &format!("Amber could not describe {}: {e}", rv.reference));
        return;
    }
    let Some(s) = rv.subject.clone() else {
        loading(ui, &rv.reference);
        return;
    };

    card(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&s.who).strong().color(AMBER).size(16.0));
            ui.label(RichText::new("-").weak());
            ui.label(RichText::new(&s.title).strong().size(16.0));
            chip(ui, s.kind.as_str(), GREY);
            if s.pinned == Some(true) {
                chip(ui, "pinned", AMBER);
            }
        });
        egui::Grid::new("facts").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
            ui.label(RichText::new("Ref").weak());
            ui.monospace(&s.reference);
            ui.end_row();
            ui.label(RichText::new("Who").weak());
            ui.label(format!("{} (a label, not an identity)", s.who));
            ui.end_row();
            ui.label(RichText::new("From").weak());
            ui.label(&s.from.text);
            ui.end_row();
            ui.label(RichText::new("To").weak());
            ui.label(s.to.as_ref().map_or("not ended", |t| t.text.as_str()));
            ui.end_row();
            let created = s.files.iter().filter(|f| f.change == ChangeKind::Created).count();
            let modified = s.files.iter().filter(|f| f.change == ChangeKind::Modified).count();
            let deleted = s.files.iter().filter(|f| f.change == ChangeKind::Deleted).count();
            let revs: u64 = s.files.iter().map(|f| f.revisions).sum();
            ui.label(RichText::new("Files").weak());
            ui.label(format!(
                "{} files: {modified} modified, {created} created, {deleted} deleted; {revs} revisions",
                s.files.len()
            ));
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            confidence_chip(ui, s.confidence.as_ref());
            coverage_chip(ui, s.coverage.as_ref());
        });
        let color = match (&s.confidence, &s.coverage) {
            (Some(crate::protocol::Confidence::Confirmed), Some(crate::protocol::Coverage::Complete)) => GREY,
            _ => ORANGE,
        };
        notes_box(ui, &s.notes, color);
        if !s.results.is_empty() {
            ui.label(RichText::new("Recorded results").strong());
            for r in &s.results {
                result_line(ui, r);
            }
        }
    });

    // Actions: only those the timeline entry listed.
    let ws = rv.workspace.clone();
    let reference = rv.reference.clone();
    let selected: Vec<String> = rv.selected.iter().cloned().collect();
    ui.horizontal_wrapped(|ui| {
        for a in &rv.actions {
            match a {
                Action::Undo => {
                    let text = if s.kind == EntryKind::Restoration { "Take back" } else { "Undo eligible changes" };
                    if primary(ui, true, text, &format!("{text} {reference}")).clicked() {
                        out.push(Msg::OpenPreview(PreviewRequest {
                            workspace: ws.clone(),
                            kind: RestoreKind::Undo,
                            reference: reference.clone(),
                            paths: None,
                        }));
                    }
                }
                Action::Restore => {
                    if primary(ui, true, "Restore", &format!("Restore {reference}")).clicked() {
                        out.push(Msg::OpenPreview(PreviewRequest {
                            workspace: ws.clone(),
                            kind: RestoreKind::Restore,
                            reference: reference.clone(),
                            paths: None,
                        }));
                    }
                    // Only a checkpoint's restore takes a list of paths.
                    let n = selected.len();
                    if s.kind == EntryKind::Checkpoint
                        && btn_enabled(ui, n > 0, format!("Restore selected files ({n})"), "Restore selected files").clicked()
                    {
                        out.push(Msg::OpenPreview(PreviewRequest {
                            workspace: ws.clone(),
                            kind: RestoreKind::Restore,
                            reference: reference.clone(),
                            paths: Some(selected.clone()),
                        }));
                    }
                }
                _ => {}
            }
        }
        if !rv.actions.iter().any(|a| matches!(a, Action::Undo | Action::Restore)) {
            ui.label(RichText::new("Amber offers no restoration for this entry.").weak());
        }
    });

    subtitle(ui, "Files");
    if s.files.is_empty() {
        ui.label(RichText::new("No files.").weak());
    }
    let mut open_diff = None;
    let mut open_history = None;
    let list_h = if rv.diff.is_some() { 180.0 } else { ui.available_height() - 10.0 };
    egui::ScrollArea::vertical().id_salt("review-files").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
        let selectable = s.kind == EntryKind::Checkpoint && rv.actions.contains(&Action::Restore);
        for (i, f) in s.files.iter().enumerate() {
            let open = rv.diff.as_ref().is_some_and(|d| d.path == f.path);
            let bg = if open {
                AMBER.linear_multiply(0.12)
            } else if i % 2 == 1 {
                ui.visuals().faint_bg_color
            } else {
                egui::Color32::TRANSPARENT
            };
            egui::Frame::new().fill(bg).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if selectable {
                        let mut on = rv.selected.contains(&f.path);
                        let r = ui.checkbox(&mut on, "");
                        let p = f.path.clone();
                        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, format!("Select {p}")));
                        if r.changed() {
                            if on {
                                rv.selected.insert(f.path.clone());
                            } else {
                                rv.selected.remove(&f.path);
                            }
                        }
                    }
                    let r = ui.add(egui::Button::selectable(open, "Diff"));
                    let lab = format!("Diff {}", f.path);
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, lab.clone()));
                    if r.clicked() {
                        open_diff = Some(f.path.clone());
                    }
                    if btn(ui, "History", &format!("History of {}", f.path)).clicked() {
                        open_history = Some(f.path.clone());
                    }
                    let c = match f.change {
                        ChangeKind::Created => GREEN,
                        ChangeKind::Deleted => RED,
                        _ => BLUE,
                    };
                    chip(ui, f.change.as_str(), c);
                    ui.label(RichText::new(format!("+{}", f.added)).color(GREEN).monospace());
                    ui.label(RichText::new(format!("-{}", f.removed)).color(RED).monospace());
                    ui.label(RichText::new(format!("{} rev.", f.revisions)).weak());
                    if f.outside {
                        chip(ui, "changed outside the mount", ORANGE);
                    }
                    if !f.writers.is_empty() {
                        ui.label(RichText::new(format!("by {}", f.writers.join(", "))).weak());
                    }
                    ui.add(egui::Label::new(RichText::new(&f.path).monospace().strong()).wrap());
                });
            });
        }
    });
    if let Some(p) = open_diff {
        out.push(Msg::OpenDiff { path: p });
    }
    if let Some(p) = open_history {
        out.push(Msg::OpenHistory { path: p });
    }
    if let Some(d) = &rv.diff {
        ui.separator();
        super::diff::show(ui, d, &mut rv.mode, "review");
    }
}
