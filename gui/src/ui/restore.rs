//! Restoration: the preview dialog with per-file choices, the result screen
//! with "Take this back", and the Recovery screen listing restorations.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Msg, State, proposal_kind};
use crate::protocol::{Choice, Decision, Outcome, PreviewRequest, RestoreKind};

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
        Choice::Other(s) => s.clone(),
    }
}

pub fn preview_dialog(st: &mut State, ctx: &egui::Context, out: &mut Vec<Msg>) {
    let Some(p) = &mut st.preview else { return };
    let screen = ctx.content_rect();
    super::widgets::modal("preview").show(ctx, |ui| {
        ui.set_width((screen.width() - 80.0).clamp(400.0, 1100.0));
        let req = p.request.clone();
        ui.label(
            RichText::new(format!("{} {} - preview", kind_words(&req.kind), req.reference))
                .size(20.0)
                .strong(),
        );
        if let Some(paths) = &req.paths {
            ui.label(RichText::new(format!("Only the {} selected files", paths.len())).weak());
        }
        ui.label(RichText::new("A preview changes nothing. Only the button below applies it.").weak());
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
        let Some(pv) = p.preview.clone() else {
            if p.error.is_none() {
                loading(ui, "the preview");
            }
            if btn(ui, "Cancel", "Cancel preview").clicked() {
                out.push(Msg::ClosePreview);
            }
            return;
        };
        ui.label(RichText::new(&pv.title).size(16.0).strong());
        for f in &pv.facts {
            ui.label(format!("- {f}"));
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
                    decision_chip(ui, &d);
                    ui.label(format!("{n}"));
                }
            }
        });
        if conflicts > 0 {
            egui::Frame::new()
                .fill(RED.linear_multiply(0.14))
                .stroke(egui::Stroke::new(1.0, RED))
                .corner_radius(6.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{conflicts} {} with later changes. {} kept unless you choose \
                             otherwise; choosing the earlier state discards the later changes to that file.",
                            if conflicts == 1 { "file conflicts" } else { "files conflict" },
                            if conflicts == 1 { "It is" } else { "They are" }
                        ))
                        .color(ui.visuals().strong_text_color()),
                    );
                });
        }

        ui.add_space(4.0);
        let max_h = (screen.height() - 380.0).max(160.0);
        egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).id_salt("preview-files").show(ui, |ui| {
            for f in &pv.files {
                let is_conflict = f.decision == Decision::Conflict;
                let frame = egui::Frame::new()
                    .fill(if is_conflict { RED.linear_multiply(0.08) } else { ui.visuals().faint_bg_color })
                    .stroke(egui::Stroke::new(1.0, if is_conflict { RED } else { ui.visuals().widgets.noninteractive.bg_stroke.color }))
                    .corner_radius(6.0)
                    .inner_margin(6.0);
                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        decision_chip(ui, &f.decision);
                        ui.label(RichText::new(&f.path).monospace().strong());
                        ui.label(RichText::new(format!("+{}", f.added)).color(GREEN).monospace());
                        ui.label(RichText::new(format!("-{}", f.removed)).color(RED).monospace());
                        if f.conflicts > 0 {
                            chip(ui, &format!("{} conflicting regions", f.conflicts), RED);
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
                        ui.label(RichText::new("Choice:").weak());
                        let cur = p.choices.entry(f.path.clone()).or_insert_with(|| f.default.clone());
                        for c in &f.choices {
                            let r = ui.radio(*cur == *c, choice_words(c));
                            let lab = format!("{}: {}", c.as_str(), f.path);
                            let sel = *cur == *c;
                            r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, sel, lab.clone()));
                            if r.clicked() {
                                *cur = c.clone();
                            }
                        }
                        if f.default == Choice::Apply {
                            ui.label(RichText::new("(applied unless you keep it)").weak().small());
                        }
                    });
                });
                ui.add_space(3.0);
            }
        });

        ui.collapsing("Amber's full preview text", |ui| {
            egui::ScrollArea::vertical().max_height(160.0).id_salt("preview-text").show(ui, |ui| {
                ui.monospace(&pv.text);
            });
        });

        ui.add_space(6.0);
        let n = p.changing();
        ui.horizontal(|ui| {
            let text = format!(
                "Apply: change {n} file{}",
                if n == 1 { "" } else { "s" }
            );
            let ok = pv.mounted && n > 0 && !p.applying;
            let r = primary(ui, ok, &text, &text);
            if r.clicked() {
                out.push(Msg::Apply);
            }
            if p.applying {
                ui.spinner();
                ui.label("Applying...");
            }
            if btn(ui, "Cancel", "Cancel preview").clicked() {
                out.push(Msg::ClosePreview);
            }
        });
        ui.label(
            RichText::new(
                "Amber takes a checkpoint of these files first, and never touches the Git index, HEAD or branches.",
            )
            .weak()
            .small(),
        );
    });
}

pub fn result_screen(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(v) = &st.applied else { return };
    let a = &v.applied;
    title(ui, &format!("{} {}: done", kind_words(&v.request.kind), v.request.reference));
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
    egui::ScrollArea::vertical().max_height(ui.available_height() - 60.0).auto_shrink([false, true]).show(ui, |ui| {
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
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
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
                    }));
                }
                ui.end_row();
            }
        });
    });
}
