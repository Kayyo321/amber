//! Restoration: the preview dialog with per-file choices, the result screen
//! with "Take this back", and the Recovery screen listing restorations.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Editor, Msg, PreviewState, State, marker_lines, proposal_kind};
use crate::protocol::{Choice, Decision, Outcome, PreviewRequest, RestoreKind, Side};

use super::widgets::*;

fn kind_words(k: &RestoreKind) -> &str {
    match k {
        RestoreKind::Undo => "Undo",
        RestoreKind::Restore => "Restore",
        RestoreKind::Import => "Import",
        RestoreKind::Other(s) => s,
    }
}

fn choice_words(c: &Choice) -> String {
    match c {
        Choice::Keep => "keep as it is".into(),
        Choice::Apply => "apply".into(),
        Choice::Earlier => "earlier state".into(),
        Choice::Theirs => "theirs (experiment's)".into(),
        Choice::Edited => "your edited text".into(),
        Choice::Other(s) => s.clone(),
    }
}

pub fn preview_dialog(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let Some(p) = &mut st.preview else { return };
    let screen = ctx.content_rect();
    super::widgets::show_modal(ctx, "preview", |ui| {
        ui.set_width((screen.width() - 80.0).clamp(400.0, 1100.0));
        let req = p.request.clone();
        if p.applying {
            loading(ui, &format!("the result of {} {} in {}", kind_words(&req.kind), req.reference, req.workspace));
            return;
        }
        let has_actions = p.preview.is_some() && p.detail.is_none();
        let max_h = screen.height() - if has_actions { 205. } else { 100. };
        let scroll = ("plan-body", &req.workspace, &req.reference, p.detail.as_ref().map(|d| d.path.clone()));
        egui::ScrollArea::vertical().id_salt(scroll).min_scrolled_height(max_h).max_height(max_h).show(ui, |ui| {
            preview_body(ui, p, &req, screen.height(), out);
        });
        if !has_actions {
            return;
        }
        let Some(pv) = &p.preview else { return };
        ui.separator();
        let n = p.changing();
        if p.hunks_changed() {
            ui.colored_label(ORANGE, "Hunk selection changed. Preview the new selection before applying.");
        }
        ui.horizontal_wrapped(|ui| {
            let text = format!("Apply: change {n} file{}", if n == 1 { "" } else { "s" });
            let ok = pv.mounted && n > 0 && !p.hunks_changed();
            let r = primary(ui, ok, &text, &text);
            if r.clicked() {
                out.push(Msg::Apply);
            }
            if btn(ui, "Cancel", "Cancel preview").clicked() {
                out.push(Msg::ClosePreview);
            }
        });
        ui.label(RichText::new("Amber takes a checkpoint of the selected files before applying.").weak().small());
    });
}

fn preview_body(ui: &mut Ui, p: &mut PreviewState, req: &PreviewRequest, height: f32, out: &mut Vec<Msg>) {
    ui.label(
        RichText::new(format!("Preview {} {}  /  {}", kind_words(&req.kind).to_lowercase(), req.reference, req.workspace))
            .size(20.0)
            .strong(),
    );
    if let Some(paths) = &req.paths {
        ui.label(RichText::new(format!("Only the {} selected files", paths.len())).weak());
    }
    if let Some(h) = &req.hunks {
        let list: Vec<String> = h.iter().map(|n| n.to_string()).collect();
        ui.label(RichText::new(format!("Only hunks {} of this revision", list.join(", "))).weak());
    }
    if let Some(sel) = &p.preselect {
        ui.label(
            RichText::new(format!(
                "You chose {} files before this preview; every other file is set to keep. Check each choice.",
                sel.len()
            ))
            .weak(),
        );
    }

    if let Some(why) = &p.stale {
        warn_box(
            ui,
            &format!(
                "The files changed after the last preview, so Amber refused to apply it: {why}\n\
                     This is a new preview. Check it again before applying."
            ),
        );
    }
    if let Some(e) = &p.error {
        error_box(ui, e);
    }
    let Some(pv) = p.preview.as_ref() else {
        if p.error.is_none() {
            loading(ui, "the preview");
        }
        if btn(ui, "Cancel", "Cancel preview").clicked() {
            out.push(Msg::ClosePreview);
        }
        return;
    };
    if p.detail.is_some() {
        detail_view(ui, p, req, out, height);
        return;
    }
    ui.label(RichText::new(&pv.title).size(16.0).strong());
    for f in &pv.facts {
        ui.weak(f);
    }
    if !pv.mounted {
        warn_box(
            ui,
            "This workspace isn't mounted. Amber applies a restoration only through its mount, so \
                 applying is not possible now. Mount it from the Workspaces screen, then preview again.",
        );
    }

    // Counts of the decisions as given.
    let count = |d: Decision| pv.files.iter().filter(|f| f.decision == d).count();
    let conflicts = count(Decision::Conflict);
    ui.horizontal_wrapped(|ui| {
        for d in [
            Decision::Exact,
            Decision::Review,
            Decision::Merged,
            Decision::Conflict,
            Decision::AlreadyRestored,
            Decision::MissingHistory,
        ] {
            let n = count(d.clone());
            if n > 0 {
                let ink = if d == Decision::Conflict { RED } else { GREY };
                ui.colored_label(ink, format!("{n} {}", d.as_str()));
            }
        }
    });
    if conflicts > 0 {
        egui::Frame::new()
            .fill(RED.gamma_multiply(0.06))
            .stroke(egui::Stroke::new(1.0, RED.gamma_multiply(0.45)))
            .corner_radius(6.0)
            .inner_margin(8.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{conflicts} {} with later changes. {} kept by default. \
                             Taking the earlier state discards those changes.",
                        if conflicts == 1 { "file conflicts" } else { "files conflict" },
                        if conflicts == 1 { "It is" } else { "They are" }
                    ))
                    .color(ui.visuals().strong_text_color()),
                );
            });
    }

    ui.add_space(4.0);
    ui.spacing_mut().interact_size.y = 22.;
    ui.spacing_mut().item_spacing.y = 4.;
    for f in &pv.files {
        let is_conflict = f.decision == Decision::Conflict;
        let frame = egui::Frame::new()
            .fill(if is_conflict { RED.gamma_multiply(0.05) } else { ui.visuals().faint_bg_color })
            .stroke(egui::Stroke::new(1.0, if is_conflict { RED.gamma_multiply(0.5) } else { LINE }))
            .corner_radius(6.0)
            .inner_margin(6.0);
        frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&f.path).monospace().strong());
                        decision_chip(ui, &f.decision);
                        ui.label(RichText::new(format!("+{}", f.added)).color(GREEN).monospace());
                        ui.label(RichText::new(format!("-{}", f.removed)).color(RED).monospace());
                        if f.conflicts > 0 {
                            chip(ui, &format!("{} conflicting region{}", f.conflicts, if f.conflicts == 1 { "" } else { "s" }), RED);
                        }
                    });
                    if !f.note.is_empty() {
                        ui.label(&f.note);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if f.choices.is_empty() {
                            ui.label(RichText::new("Nothing to choose: this file is left as it is.").weak());
                            return;
                        }

                        let cur = p.choices.entry(f.path.clone()).or_insert_with(|| f.default.clone());
                        for c in &f.choices {
                            let chosen = *cur == *c;
                            let ink = if chosen { ui.visuals().strong_text_color() } else { GREY };
                            let r = ui.radio(chosen, RichText::new(choice_words(c)).color(ink));
                            let lab = format!("{}: {}", c.as_str(), f.path);

                            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, lab.clone()));
                            if r.clicked() {
                                *cur = c.clone();
                            }
                        }
                        if f.default == Choice::Apply {
                            ui.label(RichText::new("Default: apply").weak().small());
                        }
                    });
                    if matches!(f.decision, Decision::Merged | Decision::Conflict) || f.choices.contains(&Choice::Edited) {
                        ui.horizontal(|ui| {
                            if btn(ui, "Three-way view", &format!("Three-way view {}", f.path))
                                .on_hover_text("Before, after, current and the proposed result. Opening it changes nothing.")
                                .clicked()
                            {
                                out.push(Msg::OpenDetail(f.path.clone()));
                            }
                        });
                    }
                    if p.choices.get(&f.path) == Some(&Choice::Edited) {
                        match p.edited.get(&f.path) {
                            Some(t) => {
                                ui.label(
                                    RichText::new(format!(
                                        "Your text ({} lines) is written to this file when you apply.",
                                        t.lines().count()
                                    ))
                                    .color(AMBER),
                                );
                                egui::CollapsingHeader::new("Show your text in full").id_salt(("edited", &f.path)).show(ui, |ui| {
                                    egui::ScrollArea::vertical().max_height(160.0).id_salt(("edtext", &f.path)).show(ui, |ui| {
                                        ui.monospace(t);
                                    });
                                });
                            }
                            None => {
                                ui.label(
                                    RichText::new(
                                        "No edited text yet: write and confirm it in the three-way view. Until then the file is kept.",
                                    )
                                    .color(ORANGE),
                                );
                            }
                        }
                    }
                    if !f.hunks.is_empty() {
                        egui::CollapsingHeader::new(format!("Hunks of this restore ({})", f.hunks.len()))
                            .id_salt(("hunks", &f.path))
                            .default_open(true)
                            .show(ui, |ui| {
                                ui.label(RichText::new("The changes from the file now to this revision, as Amber numbered them. Tick the ones to restore, then preview again.").weak().small());
                                for (i, h) in f.hunks.iter().enumerate() {
                                    let n = i as u64;
                                    let mut on = p.hunk_pick.contains(&n);
                                    let r = ui.checkbox(&mut on, format!("Hunk {n}: line {}", h.before_start));
                                    let lab = format!("Hunk {n} of {}", f.path);
                                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, lab.clone()));
                                    if r.changed() {
                                        if on {
                                            p.hunk_pick.insert(n);
                                        } else {
                                            p.hunk_pick.remove(&n);
                                        }
                                    }
                                    for l in &h.lines {
                                        ui.label(RichText::new(format!("{} {}", l.kind, l.text)).monospace().small());
                                    }
                                }
                                let pick: Vec<u64> = p.hunk_pick.iter().copied().collect();
                                let label = if pick.is_empty() { "Preview whole file".to_string() } else { format!("Preview selected hunks ({})", pick.len()) };
                                if btn_enabled(ui, pick.as_slice() != req.hunks.as_deref().unwrap_or_default(), label, "Preview selected hunks").clicked() {
                                    out.push(Msg::PreviewHunks(pick));
                                }
                            });
                    }
                });
        ui.add_space(3.0);
    }

    ui.collapsing("Amber's full preview text", |ui| {
        egui::ScrollArea::vertical().max_height(160.0).id_salt("preview-text").show(ui, |ui| {
            ui.monospace(&pv.text);
        });
    });
}

pub fn result_screen(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(v) = &st.applied else { return };
    let a = &v.applied;
    title(ui, &format!("{} {}  /  {}", kind_words(&v.request.kind), v.request.reference, v.request.workspace));
    egui::ScrollArea::vertical().id_salt("result").max_height((ui.available_height() - 56.).max(100.)).show(ui, |ui| {
        card(ui, |ui| {
            let head = match &a.restoration {
                Some(r) => format!("Restoration {r} changed {} of {} files.", a.applied, a.total),
                None => "Nothing was selected, so nothing changed.".to_string(),
            };
            ui.label(RichText::new(head).size(16.0).strong());
            match &a.checkpoint {
                Some(c) => ui.label(format!("Before changing anything, Amber took checkpoint {c} of these files.")),
                None => ui.label("Amber reported no pre-restore checkpoint."),
            };
            lines_box(ui, &a.lines);
        });
        let restored: Vec<_> = a.files.iter().filter(|f| f.outcome == Outcome::Restored).collect();
        let left: Vec<_> = a.files.iter().filter(|f| f.outcome != Outcome::Restored).collect();

        subtitle(ui, &format!("Restored ({})", restored.len()));
        for f in &restored {
            ui.horizontal(|ui| {
                chip(ui, "restored", GREEN);
                ui.monospace(&f.path);
            });
        }
        subtitle(ui, &format!("Left as they were ({})", left.len()));
        if left.is_empty() {
            ui.label(RichText::new("None.").weak());
        }
        for f in &left {
            ui.horizontal_wrapped(|ui| {
                chip(ui, f.outcome.as_str(), GREY);
                ui.monospace(&f.path);
                if let Some(r) = &f.reason {
                    ui.label(r);
                }
            });
        }
    });
    ui.horizontal(|ui| {
        if let Some(rr) = &a.restoration
            && primary(ui, true, "Take this back", "Take this back")
                .on_hover_text("Previews undoing this restoration: it reverses exactly what it applied.")
                .clicked()
        {
            out.push(Msg::OpenPreview(PreviewRequest {
                workspace: v.request.workspace.clone(),
                kind: RestoreKind::Undo,
                reference: rr.clone(),
                paths: None,
                hunks: None,
                base_token: None,
            }));
        }
        if btn(ui, "Close", "Close result").clicked() {
            out.push(Msg::CloseResult);
        }
    });
}

pub fn recovery_screen(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    title(ui, "Recovery");
    ui.label(
        RichText::new(
            "Every restoration Amber applied. Taking one back previews undoing exactly what it applied; \
             taking back a take-back redoes it.",
        )
        .weak(),
    );
    if let Some(s) = &st.status
        && !s.proposals.is_empty()
    {
        subtitle(ui, "Proposals waiting for you");
        for p in &s.proposals {
            ui.horizontal_wrapped(|ui| {
                chip(ui, "proposal", AMBER);
                ui.label(format!("{} proposes restoring {}", p.by, p.reference));
                if let Some(n) = &p.note {
                    ui.label(format!("\"{n}\""));
                }
                if btn(ui, "Preview", &format!("Preview proposal {}", p.id)).clicked() {
                    out.push(Msg::OpenPreview(PreviewRequest {
                        workspace: ws.clone(),
                        kind: proposal_kind(&p.reference),
                        reference: p.reference.clone(),
                        paths: None,
                        hunks: None,
                        base_token: None,
                    }));
                }
            });
        }
    }
    subtitle(ui, "Restorations");
    if let Some(e) = &st.restorations_error {
        error_box(ui, e);
    }
    let Some(list) = &st.restorations else {
        if st.restorations_error.is_none() {
            loading(ui, "restorations");
        }
        return;
    };
    if list.is_empty() {
        empty_state(ui, "No restorations yet", "Undo, restore and import all start with a preview from the timeline.");
        return;
    }
    egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
        egui::Grid::new("restorations").striped(true).num_columns(7).spacing([12.0, 4.0]).show(ui, |ui| {
            for h in ["Ref", "Time", "Kind", "Source", "State", "Applied", ""] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for r in list {
                ui.monospace(&r.reference);
                ui.label(&r.time.text);
                ui.label(&r.kind);
                ui.monospace(&r.source);
                ui.label(&r.state);
                ui.label(format!(
                    "{} of {} steps{}",
                    r.applied,
                    r.steps,
                    r.checkpoint.as_ref().map_or(String::new(), |c| format!("; checkpoint {c}"))
                ));
                if btn(ui, "Take back", &format!("Take back {}", r.reference)).clicked() {
                    out.push(Msg::OpenPreview(PreviewRequest {
                        workspace: ws.clone(),
                        kind: RestoreKind::Undo,
                        reference: r.reference.clone(),
                        paths: None,
                        hunks: None,
                        base_token: None,
                    }));
                }
                ui.end_row();
            }
        });
    });
}

fn side_column(ui: &mut Ui, title: &str, side: Option<&Side>, width: f32, id: &str) {
    ui.vertical(|ui| {
        ui.set_width(width);
        ui.label(RichText::new(title).strong());
        match side {
            None => {
                ui.label(RichText::new("none: Amber proposes no result for a conflict").weak());
            }
            Some(s) => {
                ui.label(RichText::new(super::diff::side_text(s)).weak().small());
                if let Some(t) = &s.text {
                    egui::ScrollArea::both().max_width(width).max_height(130.0).id_salt(("side", id)).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(t).monospace()).extend());
                    });
                }
            }
        }
    });
}

/// The merge with each overlap highlighted, as Amber marked it.
fn marked_view(ui: &mut Ui, marked: &str) {
    let mut inside = false;
    egui::ScrollArea::both().max_height(220.0).id_salt("marked").show(ui, |ui| {
        for line in marked.lines() {
            let marker = line.starts_with("<<<<<<<") || line.starts_with("=======") || line.starts_with(">>>>>>>");
            if line.starts_with("<<<<<<<") {
                inside = true;
            }
            let mut t = RichText::new(line).monospace();
            if marker {
                t = t.strong().color(RED);
            } else if inside {
                t = t.background_color(RED.linear_multiply(0.18));
            }
            ui.label(t);
            if line.starts_with(">>>>>>>") {
                inside = false;
            }
        }
    });
}

/// The three-way view of one file. It only shows, and sets the user's
/// choice for the file; applying is still the preview's own button.
fn detail_view(ui: &mut Ui, p: &mut PreviewState, req: &PreviewRequest, out: &mut Vec<Msg>, height: f32) {
    let Some(dv) = &mut p.detail else { return };
    let path = dv.path.clone();
    ui.horizontal(|ui| {
        if btn(ui, "Back to preview", "Back to the preview").clicked() {
            out.push(Msg::CloseDetail);
        }
        ui.label(RichText::new(format!("Three-way view: {path}")).size(16.0).strong());
    });
    if let Some(e) = &dv.error {
        error_box(ui, &format!("Amber could not describe {path}: {e}"));
        return;
    }
    ui.label(RichText::new("Opening this view changes nothing.").weak());
    let Some(d) = dv.detail.clone() else {
        loading(ui, "the three versions");
        return;
    };
    let file = p.preview.as_ref().and_then(|pv| pv.files.iter().find(|f| f.path == path)).cloned();
    let choices = file.as_ref().map(|f| f.choices.clone()).unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        decision_chip(ui, &d.decision);
        if d.conflicts > 0 {
            chip(ui, &format!("{} overlapping region{}", d.conflicts, if d.conflicts == 1 { "" } else { "s" }), RED);
        }
        ui.label(&d.note);
    });
    let (b, a) = match req.kind {
        RestoreKind::Import => ("Baseline (where the experiment started)", "The experiment's version"),
        _ => ("Before the changes being undone", "What those changes left"),
    };
    if let Some(mut editor) = dv.editor.take() {
        match editor_view(ui, &mut editor, &path, height) {
            EditorEnd::Open => dv.editor = Some(editor),
            EditorEnd::Discard => {}
            EditorEnd::Use => {
                p.edited.insert(path.clone(), editor.text);
                p.choices.insert(path.clone(), Choice::Edited);
            }
        }
        return;
    }
    let w = (ui.available_width() / 2.0 - 8.0).max(120.0);
    ui.horizontal_top(|ui| {
        side_column(ui, b, Some(&d.before), w, "before");
        side_column(ui, a, Some(&d.after), w, "after");
    });
    ui.horizontal_top(|ui| {
        side_column(ui, "Current (the file now)", Some(&d.current), w, "current");
        side_column(ui, "Proposed result", d.proposed.as_ref(), w, "proposed");
    });
    if let Some(m) = &d.marked {
        subtitle(ui, "The merge with overlaps marked (the file now first, the restored side second)");
        marked_view(ui, m);
    }
    let cur = p.choices.get(&path).cloned();
    if let Some(c) = &cur {
        ui.label(RichText::new(format!("Your choice for this file: {}", choice_words(c))).strong());
    }
    ui.horizontal_wrapped(|ui| {
        let mut set = |c: Choice| {
            p.choices.insert(path.clone(), c);
        };
        if btn(ui, "Keep current", &format!("Keep current {path}")).clicked() {
            set(Choice::Keep);
        }
        if choices.contains(&Choice::Earlier) && btn(ui, "Restore earlier", &format!("Restore earlier {path}")).clicked() {
            set(Choice::Earlier);
        }
        if choices.contains(&Choice::Theirs)
            && btn(ui, "Take the experiment's version", &format!("Take theirs {path}")).clicked()
        {
            set(Choice::Theirs);
        }
        if d.proposed.is_some()
            && choices.contains(&Choice::Apply)
            && btn(ui, "Accept the proposed merge", &format!("Accept proposed merge {path}")).clicked()
        {
            set(Choice::Apply);
        }
        if btn(ui, "Skip this file", &format!("Skip {path}")).clicked() {
            set(Choice::Keep);
            out.push(Msg::CloseDetail);
        }
        if btn(ui, "Cancel everything", "Cancel everything").clicked() {
            out.push(Msg::ClosePreview);
        }
    });
    if choices.contains(&Choice::Edited) {
        let proposed = d.proposed.as_ref().and_then(|s| s.text.clone());
        ui.horizontal_wrapped(|ui| {
            if let Some(t) = &proposed
                && btn(ui, "Edit, starting from the proposed result", &format!("Edit from proposed {path}")).clicked()
            {
                dv.editor = Some(Editor { text: t.clone(), ..Default::default() });
            }
            if let Some(m) = &d.marked
                && btn(ui, "Edit, starting from the marked merge", &format!("Edit from marked {path}")).clicked()
            {
                dv.editor = Some(Editor { text: m.clone(), ..Default::default() });
            }
        });
    } else {
        ui.label(RichText::new("Amber doesn't offer your own text for this file.").weak().small());
    }
}

enum EditorEnd {
    Open,
    Discard,
    /// The user saw the full text and confirmed it.
    Use,
}

fn editor_view(ui: &mut Ui, ed: &mut Editor, path: &str, height: f32) -> EditorEnd {
    let markers = marker_lines(&ed.text);
    if ed.reviewing {
        ui.label(RichText::new(format!("This exact text is written to {path} when you apply:")).strong());
        egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(6.0).show(ui, |ui| {
            egui::ScrollArea::both().max_height((height - 420.0).max(160.0)).id_salt("review-edit").show(ui, |ui| {
                for (i, l) in ed.text.lines().enumerate() {
                    ui.label(RichText::new(format!("{:>5}  {l}", i + 1)).monospace());
                }
            });
        });
        ui.label(format!("{} lines, {} bytes.", ed.text.lines().count(), ed.text.len()));
        let ok = markers.is_empty() || ed.allow_markers;
        let mut done = false;
        ui.horizontal(|ui| {
            if primary(ui, ok, "Use this text", &format!("Confirm edited text {path}")).clicked() && ok {
                done = true;
            }
            if btn(ui, "Back to editing", "Back to editing").clicked() {
                ed.reviewing = false;
            }
        });
        return if done { EditorEnd::Use } else { EditorEnd::Open };
    }
    ui.label(RichText::new(format!("Your text for {path}")).strong());
    let l = ui.label(RichText::new("Merged text").weak());
    egui::ScrollArea::vertical().max_height((height - 460.0).max(160.0)).id_salt("editor").show(ui, |ui| {
        ui.add(egui::TextEdit::multiline(&mut ed.text).code_editor().desired_width(f32::INFINITY).desired_rows(14))
            .labelled_by(l.id);
    });
    if !markers.is_empty() {
        let list: Vec<String> = markers.iter().take(12).map(|n| n.to_string()).collect();
        warn_box(
            ui,
            &format!(
                "{} conflict marker lines remain (lines {}). They would be written into the file as they are.",
                markers.len(),
                list.join(", ")
            ),
        );
        ui.checkbox(&mut ed.allow_markers, "Keep the marker lines: I mean to write them into the file");
    }
    let ok = markers.is_empty() || ed.allow_markers;
    let mut cancel = false;
    ui.horizontal(|ui| {
        if primary(ui, ok, "Show the full text to confirm", "Review edited text").clicked() && ok {
            ed.reviewing = true;
        }
        if btn(ui, "Discard the edit", "Discard the edit").clicked() {
            cancel = true;
        }
    });
    if cancel { EditorEnd::Discard } else { EditorEnd::Open }
}
