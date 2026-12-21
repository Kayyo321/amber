//! Review of a session, group, checkpoint, restoration or experiment: the
//! facts, attribution and coverage with their notes, what an undo would do
//! now, the files, results, revisions, and a diff per file.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Confirm, Msg, State};
use crate::protocol::{
    Action, Call, ChangeKind, Decision, End, EntryKind, Format, PreviewRequest, RestoreKind, UpdateSession,
};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let current = st.current.clone().unwrap_or_default();
    let Some(rv) = &mut st.review else { return };
    ui.horizontal_wrapped(|ui| {
        if btn(ui, "Back", "Back").on_hover_text("Escape").clicked() {
            out.push(Msg::CloseReview);
        }
        ui.label(RichText::new(format!("Review {}", rv.reference)).size(20.0).strong());
        if rv.workspace != current {
            chip(ui, &format!("in {}", rv.workspace), BLUE);
        }
    });
    if let Some(e) = &rv.error {
        error_box(ui, &format!("Amber could not describe {}: {e}", rv.reference));
        return;
    }
    egui::ScrollArea::vertical().id_salt(("review", &rv.workspace, &rv.reference)).auto_shrink([false, true]).show(
        ui,
        |ui| {
            review_body(ui, rv, &current, out);
        },
    );
}

fn review_body(ui: &mut Ui, rv: &mut crate::app::Review, current: &str, out: &mut Vec<Msg>) {
    let checkpoints = &rv.checkpoints;
    let Some(s) = rv.subject.as_ref() else {
        loading(ui, &rv.reference);
        return;
    };
    let is_session = matches!(s.kind, EntryKind::Session | EntryKind::Group);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&s.title).size(21.).strong());
        if !s.who.is_empty() {
            ui.weak(&s.who).on_hover_text("A label alone cannot confirm identity.");
        }
        chip(ui, s.kind.as_str(), GREY);
        if s.pinned == Some(true) {
            chip(ui, "pinned", GREY);
        }
    });
    ui.weak(format!("{}  –  {}", s.from.text, s.to.as_ref().map_or("in progress", |t| t.text.as_str())));
    egui::Grid::new("facts")
        .num_columns(2)
        .spacing([14.0, 3.0])
        .max_col_width((ui.available_width() - 110.).max(160.))
        .show(ui, |ui| {
            ui.label(RichText::new("Files").weak());
            match &s.counts {
                Some(c) => ui.label(format!(
                    "{} modified, {} created, {} deleted; {} revisions",
                    c.modified, c.created, c.deleted, c.revisions
                )),
                None => ui.label(format!("{} files listed", s.files.len())),
            };
            ui.end_row();
            if let Some(a) = &s.attribution {
                ui.label(RichText::new("Attribution").weak());
                ui.label(format!(
                    "{} confirmed, {} observed, {} mixed, {} unattributed",
                    a.confirmed, a.observed, a.mixed, a.unattributed
                ));
                ui.end_row();
            }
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

    if rv.recovery_request.is_some() {
        card(ui, |ui| {
            ui.label(RichText::new("What an undo would do now").strong());
            match &rv.recovery {
                None => loading(ui, "the preview"),
                Some(Err(e)) => {
                    ui.label(RichText::new(format!("Amber didn't preview it: {e}")).color(ORANGE));
                }
                Some(Ok(pv)) => {
                    ui.horizontal_wrapped(|ui| {
                        for (d, words) in [
                            (Decision::Exact, "restore exactly"),
                            (Decision::Review, "need review"),
                            (Decision::Merged, "merge around later changes"),
                            (Decision::Conflict, "conflict"),
                            (Decision::AlreadyRestored, "already restored"),
                            (Decision::MissingHistory, "missing history"),
                        ] {
                            let n = pv.files.iter().filter(|f| f.decision == d).count();
                            if n > 0 {
                                let color = match d {
                                    Decision::Conflict => RED,
                                    Decision::MissingHistory => ORANGE,
                                    _ => GREY,
                                };
                                chip(ui, &format!("{n} {words}"), color);
                            }
                        }
                    });
                    for f in &pv.facts {
                        ui.label(RichText::new(f).weak());
                    }
                }
            }
        });
    }

    // Actions: restorations only where the timeline entry listed them.
    let ws = rv.workspace.clone();
    let reference = rv.reference.clone();
    let selected: Vec<String> = rv.selected.iter().cloned().collect();
    let n = selected.len();
    ui.horizontal_wrapped(|ui| {
        for a in &rv.actions {
            match a {
                Action::Undo => {
                    let text = if s.kind == EntryKind::Restoration { "Take back" } else { "Undo eligible changes" };
                    if primary(ui, true, "Preview undo", &format!("{text} {reference}")).clicked() {
                        out.push(Msg::OpenPreview(PreviewRequest::new(&ws, RestoreKind::Undo, &reference)));
                    }
                    if is_session
                        && btn_enabled(ui, n > 0, format!("Undo selected files ({n})"), "Undo selected files")
                            .on_hover_text("Previews the undo with only these files chosen; every other file is kept.")
                            .clicked()
                    {
                        out.push(Msg::OpenPreviewSelect(
                            PreviewRequest::new(&ws, RestoreKind::Undo, &reference),
                            selected.clone(),
                        ));
                    }
                }
                Action::Restore => {
                    if primary(ui, true, "Preview restore", &format!("Restore {reference}")).clicked() {
                        out.push(Msg::OpenPreview(PreviewRequest::new(&ws, RestoreKind::Restore, &reference)));
                    }
                    // Only a checkpoint's restore takes a list of paths.
                    if s.kind == EntryKind::Checkpoint
                        && btn_enabled(ui, n > 0, format!("Restore selected files ({n})"), "Restore selected files")
                            .clicked()
                    {
                        let mut req = PreviewRequest::new(&ws, RestoreKind::Restore, &reference);
                        req.paths = Some(selected.clone());
                        out.push(Msg::OpenPreview(req));
                    }
                }
                _ => {}
            }
        }
        if let Some(parent) = rv.import_into.clone() {
            if primary(ui, n > 0, &format!("Import selected changes ({n})"), "Import selected changes").clicked() {
                let mut req = PreviewRequest::new(&parent, RestoreKind::Import, &ws);
                req.paths = Some(selected.clone());
                out.push(Msg::OpenPreview(req));
            }
            if btn(ui, "Keep", &format!("Keep {ws}")).on_hover_text("Leaves the experiment as it is.").clicked() {
                out.push(Msg::KeepExperiment(ws.clone()));
            }
            if btn(ui, "Discard...", &format!("Discard {ws}")).clicked() {
                out.push(Msg::Ask(Confirm {
                    title: format!("Discard experiment {ws}?"),
                    body: vec!["Amber removes the registration. Its files and recorded history remain on disk.".into()],
                    button: format!("Discard {ws}"),
                    call: Call::ExperimentsDiscard { workspace: parent.clone(), name: ws.clone() },
                }));
            }
        } else if !rv.actions.iter().any(|a| matches!(a, Action::Undo | Action::Restore)) {
            ui.label(RichText::new("Amber offers no restoration for this entry.").weak());
        }
    });
    ui.horizontal_wrapped(|ui| {
        let exportable = matches!(reference.chars().next(), Some('s' | 'g' | 'c' | 'v')) || reference == "experiment";
        if exportable && btn(ui, "Export Git patch...", &format!("Export patch {reference}")).clicked() {
            out.push(Msg::OpenExport {
                workspace: ws.clone(),
                reference: reference.clone(),
                format: Format::Patch,
                suggested: String::new(),
            });
        }
        if is_session {
            if btn(ui, "Show revisions", &format!("Show revisions {reference}")).clicked() {
                out.push(Msg::LoadRevisions);
            }
            if ws == current && btn(ui, "Create an experiment...", &format!("Create experiment from {reference}")).clicked() {
                // The last checkpoint taken before the session began, if any.
                let start = checkpoints
                    .iter()
                    .filter(|c| c.time.unix <= s.from.unix)
                    .max_by_key(|c| c.time.unix);
                let (from, note) = match start {
                    Some(c) => (
                        Some(c.reference.clone()),
                        format!(
                            "Starts from checkpoint {}, taken {}: the last one before {} began at {}. \
                             Anything changed between the two is included.",
                            c.reference, c.time.text, reference, s.from.text
                        ),
                    ),
                    None => (
                        None,
                        format!(
                            "No checkpoint was taken before {} began, so the experiment starts from the files as they are now.",
                            reference
                        ),
                    ),
                };
                out.push(Msg::NewExperiment { from, note: Some(note) });
            }
        }
        if s.kind == EntryKind::Session && let Some(p) = s.pinned {
            let (text, lab) = if p { ("Unpin", "Unpin session") } else { ("Pin", "Pin session") };
            if btn(ui, text, lab).on_hover_text("Retention keeps a pinned session's revisions.").clicked() {
                out.push(Msg::Call(Call::SessionsUpdate(UpdateSession {
                    workspace: ws.clone(),
                    reference: reference.clone(),
                    pinned: Some(!p),
                    ..Default::default()
                })));
            }
        }
    });

    if let Some(revs) = &rv.revisions {
        subtitle(ui, "Revisions, oldest first (Amber's record)");
        match revs {
            Err(e) => error_box(ui, &format!("Amber didn't list the revisions: {e}")),
            Ok(list) if list.is_empty() => {
                ui.label(RichText::new("No revisions.").weak());
            }
            Ok(list) => {
                egui::ScrollArea::vertical().id_salt("review-revs").max_height(160.0).show(ui, |ui| {
                    for r in list {
                        ui.horizontal_wrapped(|ui| {
                            ui.monospace(&r.reference);
                            ui.label(RichText::new(&r.time.text).weak());
                            let path = r.path.clone().unwrap_or_default();
                            ui.monospace(&path);
                            if let Some(f) = &r.renamed_from {
                                chip(ui, &format!("renamed from {f}"), GREY);
                            }
                            ui.label(&r.what);
                            if !r.writer.is_empty() {
                                ui.label(RichText::new(format!("by {}", r.writer)).weak());
                            }
                            if let Some(b) = &r.branch {
                                chip(ui, &format!("on {b}"), BLUE);
                            }
                            if btn(ui, "Show change", &format!("Show change {}", r.reference)).clicked() {
                                out.push(Msg::ReviewRevision { reference: r.reference.clone(), path: path.clone() });
                            }
                            if btn(ui, "Undo this change", &format!("Undo change {}", r.reference)).clicked() {
                                out.push(Msg::OpenPreview(PreviewRequest::new(&ws, RestoreKind::Undo, &r.reference)));
                            }
                            if btn(ui, "Restore this version", &format!("Restore version {}", r.reference)).clicked() {
                                out.push(Msg::OpenPreview(PreviewRequest::new(&ws, RestoreKind::Restore, &r.reference)));
                            }
                        });
                    }
                });
            }
        }
    }

    subtitle(ui, "Files");
    if s.files.is_empty() {
        ui.label(RichText::new("No files.").weak());
    }
    let mut open_diff = None;
    let mut open_history = None;
    let list_h = if rv.diff.is_some() { 185.0 } else { 520.0 };
    let selectable = (s.kind == EntryKind::Checkpoint && rv.actions.contains(&Action::Restore))
        || (is_session && rv.actions.contains(&Action::Undo))
        || rv.import_into.is_some();
    egui::ScrollArea::vertical().id_salt("review-files").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
        for (i, f) in s.files.iter().enumerate() {
            let open = rv.diff.as_ref().is_some_and(|d| d.path == f.path);
            let bg = if open {
                ui.visuals().selection.bg_fill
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
                    let path = egui::Label::new(RichText::new(&f.path).monospace().strong()).wrap();
                    if ui.available_width() >= 690. {
                        ui.allocate_ui(egui::vec2(230., 22.), |ui| {
                            ui.set_width(230.);
                            ui.add(path);
                        });
                    } else {
                        ui.add(path);
                    }
                    let r = ui.add(egui::Button::selectable(open, "Diff"));
                    let lab = format!("Diff {}", f.path);
                    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, lab.clone()));
                    if r.clicked() {
                        open_diff = Some(f.path.clone());
                    }
                    if quiet(ui, "History", &format!("History of {}", f.path)).clicked() {
                        open_history = Some(f.path.clone());
                    }
                    let c = match f.change {
                        ChangeKind::Created => GREEN,
                        ChangeKind::Deleted => RED,
                        _ => BLUE,
                    };
                    ui.allocate_ui(egui::vec2(70., 20.), |ui| {
                        ui.set_width(70.);
                        ui.colored_label(c, f.change.as_str());
                    });
                    ui.label(RichText::new(format!("+{}", f.added)).color(GREEN).monospace());
                    ui.label(RichText::new(format!("-{}", f.removed)).color(RED).monospace());
                    ui.label(RichText::new(format!("{} rev.", f.revisions)).weak());
                    if f.outside {
                        chip(ui, "changed outside the mount", ORANGE);
                    }
                    if let Some(c) = &f.confidence {
                        chip(ui, &confidence_text(c), GREY);
                    }
                    if !f.writers.is_empty() {
                        ui.label(RichText::new(format!("by {}", f.writers.join(", "))).weak());
                    }

                    if let Some(old) = &f.renamed_from {
                        ui.label(RichText::new(format!("(renamed from {old})")).weak());
                    }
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
        let path = d.path.clone();
        let scroll_key = ui.scope_id().with("shown-diff");
        let last = ui.data(|data| data.get_temp::<u64>(scroll_key));
        if let Some(id) = d.request
            && last != Some(id)
            && !d.loading
        {
            ui.scroll_to_cursor(Some(egui::Align::TOP));
            ui.data_mut(|data| data.insert_temp(scroll_key, id));
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("Compare {path}:")).weak());
            let l = ui.label("Checkpoint");
            egui::ComboBox::from_id_salt("review-checkpoint")
                .selected_text(rv.checkpoint.clone().unwrap_or_else(|| "choose".into()))
                .show_ui(ui, |ui| {
                    for c in checkpoints {
                        let t = format!("{} {} ({})", c.reference, c.name.clone().unwrap_or_default(), c.time.text);
                        ui.selectable_value(&mut rv.checkpoint, Some(c.reference.clone()), t);
                    }
                })
                .response
                .labelled_by(l.id);
            if let Some(c) = rv.checkpoint.clone()
                && btn(ui, "Compare with checkpoint", "Compare with checkpoint").clicked()
            {
                out.push(Msg::ReviewCompare {
                    path: path.clone(),
                    from: End::Named(c.clone()),
                    to: End::current(),
                    title: format!("checkpoint {c} to the file now"),
                });
            }
            if s.kind == EntryKind::Session && btn(ui, "Session start to now", "Compare session start with now").clicked() {
                out.push(Msg::ReviewCompare {
                    path: path.clone(),
                    from: End::Named(format!("start:{reference}")),
                    to: End::current(),
                    title: format!("{path} when {reference} began, to the file now"),
                });
            }
            if !matches!(d.reference.as_str(), r if r == reference)
                && btn(ui, "This entry's change", "Show this entry's change").clicked()
            {
                out.push(Msg::OpenDiff { path: path.clone() });
            }
        });
        ui.separator();
        super::diff::show(ui, d, &mut rv.mode, "review");
    }
}
