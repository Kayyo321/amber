//! The history of one file: its revisions (following renames), each
//! revision's change, comparisons with other revisions, Git's versions, a
//! session's start and the file now, exporting a version, and restoring or
//! undoing one through a preview.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Msg, State};
use crate::launch::GitSide;
use crate::protocol::{End, Format, PreviewRequest, RestoreKind};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    let git = st.current_workspace().is_some_and(|w| w.git.is_some());
    egui::ScrollArea::vertical().id_salt("history-screen").auto_shrink([false, false]).show(ui, |ui| {
        title(ui, "File History");
        ui.horizontal_wrapped(|ui| {
            let l = ui.label("Path");
            let r = ui
                .add(
                    egui::TextEdit::singleline(&mut st.history.input)
                        .hint_text("path inside the workspace, as Amber writes it")
                        .desired_width((ui.available_width() - 285.).clamp(180., 420.)),
                )
                .labelled_by(l.id);
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (btn(ui, "Show history", "Show history").clicked() || enter) && !st.history.input.is_empty() {
                out.push(Msg::OpenHistory { path: st.history.input.clone() });
            }
            if ui.checkbox(&mut st.history.follow, "Follow renames").changed()
                && let Some(p) = st.history.path.clone()
            {
                out.push(Msg::OpenHistory { path: p });
            }
        });
        ui.label(RichText::new("Tip: open a file's history from a review with its History button.").weak().small());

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
        ui.label(RichText::new("Amber's record, newest first.").weak().small());
        let list_h = if st.history.diff.is_some() { 260.0 } else { (ui.available_height() - 145.0).max(140.) };
        egui::ScrollArea::vertical().max_height(list_h).auto_shrink([false, true]).id_salt("history").show(ui, |ui| {
            for (i, r) in revs.iter().enumerate() {
                let sel = st.history.selected.as_deref() == Some(&r.reference);
                let bg = if sel {
                    ui.visuals().selection.bg_fill
                } else if i % 2 == 1 {
                    ui.visuals().faint_bg_color
                } else {
                    egui::Color32::TRANSPARENT
                };
                egui::Frame::new().fill(bg).inner_margin(egui::Margin::symmetric(4, 2)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let width = ui.available_width();
                    let wide = width >= 740.;
                    let layout = if wide {
                        egui::Layout::left_to_right(egui::Align::Center)
                    } else {
                        egui::Layout::top_down(egui::Align::Min)
                    };
                    ui.allocate_ui_with_layout(egui::vec2(width, 28.), layout, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width(if wide { width - 330. } else { width });
                            ui.horizontal_wrapped(|ui| {
                                let s = ui.add(egui::Button::selectable(sel, RichText::new(&r.reference).monospace()));
                                let lab = format!("Select {}", r.reference);
                                s.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, sel, lab.clone()));
                                if s.clicked() {
                                    st.history.selected = Some(r.reference.clone());
                                }
                                ui.label(&r.time.text);
                                ui.label(&r.what);
                                ui.weak(r.bytes.map_or("size not recorded".to_string(), human_bytes));
                            });
                            ui.horizontal_wrapped(|ui| {
                                if let Some(p) = &r.path
                                    && p != &path
                                {
                                    chip(ui, &format!("recorded as {p}"), GREY);
                                }
                                if let Some(f) = &r.renamed_from {
                                    chip(ui, &format!("renamed from {f}"), GREY);
                                }
                                if r.outside {
                                    chip(ui, "outside the mount", ORANGE);
                                }
                                if !r.held {
                                    chip(ui, "content not held", GREY);
                                }

                                if !r.writer.is_empty() {
                                    ui.label(RichText::new(format!("by {}", r.writer)).weak());
                                }
                                if let Some(s) = &r.session {
                                    ui.label(RichText::new(format!("session {s}")).weak());
                                }
                                if let Some(b) = &r.branch {
                                    chip(ui, &format!("on {b}"), BLUE);
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            if btn(ui, "Diff", &format!("Show change {}", r.reference)).clicked() {
                                out.push(Msg::HistoryDiff { reference: r.reference.clone() });
                            }
                            if btn(ui, "Preview restore", &format!("Restore version {}", r.reference))
                                .on_hover_text("Previews returning the file to this revision; you can pick hunks there.")
                                .clicked()
                            {
                                out.push(Msg::OpenPreview(PreviewRequest::new(&ws, RestoreKind::Restore, &r.reference)));
                            }
                            if btn(ui, "Preview undo", &format!("Undo change {}", r.reference))
                                .on_hover_text("Previews reversing only this revision's change.")
                                .clicked()
                            {
                                out.push(Msg::OpenPreview(PreviewRequest::new(&ws, RestoreKind::Undo, &r.reference)));
                            }
                        });
                    });
                });
            }
            if revs.len() as u64 >= st.history.limit && btn(ui, "Show older versions", "Show older versions").clicked() {
                st.history.limit = st.history.limit.saturating_mul(2);
                out.push(Msg::OpenHistory { path: path.clone() });
            }
        });

        // Comparisons of the chosen revision, or of the file now.
        let chosen = st.history.selected.clone().and_then(|s| revs.iter().find(|r| r.reference == s).cloned());
        card(ui, |ui| {
            let (subject, end) = match &chosen {
                Some(r) => (r.reference.clone(), End::Named(r.reference.clone())),
                None => ("the file now".to_string(), End::current()),
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("Compare {subject} with")).strong());
                if chosen.is_some() && btn(ui, "the file now", "Compare with the file now").clicked() {
                    out.push(Msg::HistoryCompare {
                        from: end.clone(),
                        to: End::current(),
                        title: format!("{subject} to the file now"),
                    });
                }
                for side in [GitSide::Head, GitSide::Index] {
                    let (text, lab) = match side {
                        GitSide::Head => ("Git HEAD", "Compare with Git HEAD"),
                        GitSide::Index => ("the Git index", "Compare with the Git index"),
                    };
                    if btn_enabled(ui, git, text, lab)
                        .on_hover_text("Reads Git's version with git show (read-only).")
                        .clicked()
                    {
                        out.push(Msg::HistoryGit {
                            side,
                            to: end.clone(),
                            title: format!("{} (Git's output) to {subject}", side.words()),
                        });
                    }
                }
                if let Some(s) = chosen.as_ref().and_then(|r| r.session.clone())
                    && btn(ui, format!("the start of {s}"), "Compare with session start").clicked()
                {
                    out.push(Msg::HistoryCompare {
                        from: End::Named(format!("start:{s}")),
                        to: end.clone(),
                        title: format!("{path} when {s} began, to {subject}"),
                    });
                }
            });
            if let Some(r) = &chosen {
                ui.horizontal_wrapped(|ui| {
                    let l = ui.label("Another revision");
                    egui::ComboBox::from_id_salt("history-other")
                        .selected_text(st.history.other.clone().unwrap_or_else(|| "choose".into()))
                        .show_ui(ui, |ui| {
                            for o in revs.iter().filter(|o| o.reference != r.reference) {
                                let t = format!("{} ({})", o.reference, o.time.text);
                                ui.selectable_value(&mut st.history.other, Some(o.reference.clone()), t);
                            }
                        })
                        .response
                        .labelled_by(l.id);
                    if let Some(o) = st.history.other.clone().and_then(|o| revs.iter().find(|x| x.reference == o).cloned())
                        && btn(ui, "Compare the two", "Compare the two revisions").clicked()
                    {
                        // Older first.
                        let (a, b) = if o.time.unix <= r.time.unix { (&o, r) } else { (r, &o) };
                        out.push(Msg::HistoryCompare {
                            from: End::Named(a.reference.clone()),
                            to: End::Named(b.reference.clone()),
                            title: format!("{} to {}", a.reference, b.reference),
                        });
                    }
                    if btn(ui, "Export this version...", &format!("Export {}", r.reference)).clicked() {
                        out.push(Msg::OpenExport {
                            workspace: ws.clone(),
                            reference: r.reference.clone(),
                            format: Format::Content,
                            suggested: String::new(),
                        });
                    }
                });
            } else {
                ui.label(RichText::new("Select a revision to compare it, export it or compare two.").weak().small());
            }
            if !git {
                ui.label(
                    RichText::new("This workspace isn't a Git repository, so there is no Git version to compare.")
                        .weak()
                        .small(),
                );
            }
        });

        if let Some(d) = &st.history.diff {
            ui.separator();
            super::diff::show(ui, d, &mut st.history.mode, "history");
        }
    });
}
