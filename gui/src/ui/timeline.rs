//! The timeline: a workspace's activity, newest first, grouped by day, with
//! the actions each entry lists.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Msg, State, proposal_kind};
use crate::protocol::{Action, Call, Entry, EntryKind, PreviewRequest, RestoreKind};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };

    egui::Panel::bottom("timeline-footer").show(ui, |ui| {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if primary(ui, true, "+ New AI experiment", "New AI experiment").clicked() {
                super::dialogs::open_new_experiment(st);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if primary(ui, true, "Create checkpoint", "Create checkpoint").clicked() {
                    let name = st.checkpoints.new_name.trim().to_string();
                    out.push(Msg::Call(Call::CheckpointsCreate {
                        workspace: ws.clone(),
                        name: if name.is_empty() { None } else { Some(name) },
                    }));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let l = ui.label("Checkpoint name");
                    ui.add(
                        egui::TextEdit::singleline(&mut st.checkpoints.new_name)
                            .hint_text("optional")
                            .desired_width(180.0),
                    )
                    .labelled_by(l.id);
                });
            });
        });
        ui.add_space(4.0);
    });

    // Header: workspace, Git branch and the protection line, as the server
    // gives them.
    let header_ws = st.status.as_ref().map(|s| s.workspace.clone()).or_else(|| st.current_workspace().cloned());
    if let Some(w) = &header_ws {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&w.name).size(22.0).strong());
            if let Some(g) = &w.git {
                git_chip(ui, g);
            }
            if let Some(p) = &w.experiment_of {
                chip(ui, &format!("experiment of {p}"), BLUE);
            }
        });
        protection_line(ui, &w.protection, &w.notes, w.mounted);
    }

    if let Some(e) = &st.status_error {
        error_box(ui, &format!("The timeline could not be read: {e}"));
    }
    let Some(status) = st.status.clone() else {
        if st.status_error.is_none() {
            loading(ui, "the timeline");
        }
        return;
    };

    if !status.proposals.is_empty() {
        subtitle(ui, "Proposals");
        ui.label(
            RichText::new(
                "Integrations proposed these restorations. Nothing happens unless you preview one and apply it.",
            )
            .weak(),
        );
        for p in &status.proposals {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    chip(ui, "proposal", AMBER);
                    ui.label(RichText::new(format!("{} proposes restoring {}", p.by, p.reference)).strong());
                    if let Some(n) = &p.note {
                        ui.label(format!("\"{n}\""));
                    }
                });
                ui.horizontal(|ui| {
                    if btn(ui, "Review", &format!("Review proposal {}", p.id)).clicked() {
                        out.push(Msg::OpenReview {
                            workspace: ws.clone(),
                            reference: p.reference.clone(),
                            actions: vec![],
                            compare: false,
                        });
                    }
                    if btn(ui, "Preview", &format!("Preview proposal {}", p.id)).clicked() {
                        out.push(Msg::OpenPreview(PreviewRequest {
                            workspace: ws.clone(),
                            kind: proposal_kind(&p.reference),
                            reference: p.reference.clone(),
                            paths: None,
                        }));
                    }
                    if btn(ui, "Dismiss", &format!("Dismiss proposal {}", p.id)).clicked() {
                        out.push(Msg::Call(Call::ProposalsDismiss { workspace: ws.clone(), id: p.id }));
                    }
                });
            });
        }
    }

    filters(st, ui, &status.entries);

    let f = &st.filter;
    let needle = f.text.to_lowercase();
    let shown: Vec<&Entry> = status
        .entries
        .iter()
        .filter(|e| f.who.as_ref().is_none_or(|w| &e.who == w))
        .filter(|e| f.kind.as_ref().is_none_or(|k| &e.kind == k))
        .filter(|e| f.confidence.as_ref().is_none_or(|c| e.confidence.as_ref() == Some(c)))
        .filter(|e| {
            needle.is_empty()
                || e.title.to_lowercase().contains(&needle)
                || e.summary.to_lowercase().contains(&needle)
                || e.lines.iter().any(|l| l.to_lowercase().contains(&needle))
        })
        .collect();

    if status.entries.is_empty() {
        empty_state(
            ui,
            "Nothing recorded yet",
            "Changes made through the mount appear here as sessions, groups and checkpoints.",
        );
        return;
    }
    if shown.is_empty() {
        empty_state(ui, "No entries match the filters", "Clear the filters to see everything.");
        return;
    }

    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("timeline").show(ui, |ui| {
        let mut day = "";
        for e in &shown {
            if e.time.day() != day {
                day = e.time.day();
                ui.add_space(8.0);
                ui.label(RichText::new(day).size(16.0).strong().color(AMBER));
                ui.separator();
            }
            entry(ui, &ws, e, out);
            ui.add_space(4.0);
        }
        if status.entries.len() as u64 >= st.status_limit {
            ui.add_space(6.0);
            if btn(ui, "Show older entries", "Show older entries").clicked() {
                out.push(Msg::StatusMore);
            }
        }
    });
}

fn filters(st: &mut State, ui: &mut Ui, entries: &[Entry]) {
    let mut whos: Vec<String> = entries.iter().map(|e| e.who.clone()).collect();
    whos.sort();
    whos.dedup();
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        let l = ui.label("Search");
        ui.add(egui::TextEdit::singleline(&mut st.filter.text).hint_text("title, summary").desired_width(160.0))
            .labelled_by(l.id);
        let l = ui.label("Who");
        egui::ComboBox::from_id_salt("who-filter")
            .selected_text(st.filter.who.clone().unwrap_or_else(|| "anyone".into()))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.filter.who, None, "anyone");
                for w in whos {
                    ui.selectable_value(&mut st.filter.who, Some(w.clone()), w);
                }
            })
            .response
            .labelled_by(l.id);
        let l = ui.label("Kind");
        egui::ComboBox::from_id_salt("kind-filter")
            .selected_text(st.filter.kind.as_ref().map_or("any", |k| k.as_str()).to_string())
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.filter.kind, None, "any");
                for k in [
                    EntryKind::Session,
                    EntryKind::Group,
                    EntryKind::Checkpoint,
                    EntryKind::Restoration,
                    EntryKind::External,
                    EntryKind::FirstRecord,
                ] {
                    let t = k.as_str().to_string();
                    ui.selectable_value(&mut st.filter.kind, Some(k), t);
                }
            })
            .response
            .labelled_by(l.id);
        let l = ui.label("Attribution");
        egui::ComboBox::from_id_salt("conf-filter")
            .selected_text(st.filter.confidence.as_ref().map_or("any".to_string(), confidence_text))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.filter.confidence, None, "any");
                use crate::protocol::Confidence::*;
                for c in [Confirmed, Observed, Mixed, Unattributed] {
                    let t = confidence_text(&c);
                    ui.selectable_value(&mut st.filter.confidence, Some(c), t);
                }
            })
            .response
            .labelled_by(l.id);
    });
}

fn kind_label(k: &EntryKind) -> &str {
    match k {
        EntryKind::Session => "session",
        EntryKind::Group => "group",
        EntryKind::Checkpoint => "checkpoint",
        EntryKind::Restoration => "restoration",
        EntryKind::External => "changed outside the mount",
        EntryKind::FirstRecord => "first recorded",
        EntryKind::Result => "result",
        EntryKind::Gap => "gap in the record",
        EntryKind::Revision => "revision",
        EntryKind::Experiment => "experiment",
        EntryKind::Other(s) => s,
    }
}

fn entry(ui: &mut Ui, ws: &str, e: &Entry, out: &mut Vec<Msg>) {
    card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(e.time.clock()).monospace().size(15.0).strong());
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&e.who).strong().color(AMBER));
                    ui.label(RichText::new("-").weak());
                    ui.label(RichText::new(&e.title).strong().size(15.0));
                    let kind_color = if matches!(e.kind, EntryKind::External | EntryKind::Gap) { ORANGE } else { GREY };
                    chip(ui, kind_label(&e.kind), kind_color);
                    if let Some(r) = &e.reference {
                        ui.label(RichText::new(r).monospace().weak());
                    }
                    if e.in_progress {
                        chip(ui, "in progress", BLUE);
                    }
                });
                if !e.summary.is_empty() {
                    ui.label(&e.summary);
                }
                ui.horizontal_wrapped(|ui| {
                    confidence_chip(ui, e.confidence.as_ref());
                    coverage_chip(ui, e.coverage.as_ref());
                });
                for l in &e.lines {
                    ui.label(RichText::new(l).weak());
                }
                if let Some(r) = &e.reference {
                    ui.horizontal_wrapped(|ui| {
                        for a in &e.actions {
                            action_button(ui, ws, r, e, a, out);
                        }
                    });
                }
            });
        });
    });
}

fn action_button(ui: &mut Ui, ws: &str, r: &str, e: &Entry, a: &Action, out: &mut Vec<Msg>) {
    match a {
        Action::Review => {
            if btn(ui, "Review", &format!("Review {r}")).clicked() {
                out.push(Msg::OpenReview {
                    workspace: ws.into(),
                    reference: r.into(),
                    actions: e.actions.clone(),
                    compare: false,
                });
            }
        }
        Action::Diff => {
            if btn(ui, "Compare", &format!("Compare {r}")).clicked() {
                out.push(Msg::OpenReview {
                    workspace: ws.into(),
                    reference: r.into(),
                    actions: e.actions.clone(),
                    compare: true,
                });
            }
        }
        Action::Undo => {
            let text = if e.kind == EntryKind::Restoration { "Take back" } else { "Undo eligible changes" };
            if primary(ui, true, text, &format!("{text} {r}")).clicked() {
                out.push(Msg::OpenPreview(PreviewRequest {
                    workspace: ws.into(),
                    kind: RestoreKind::Undo,
                    reference: r.into(),
                    paths: None,
                }));
            }
        }
        Action::Restore => {
            if primary(ui, true, "Restore", &format!("Restore {r}")).clicked() {
                out.push(Msg::OpenPreview(PreviewRequest {
                    workspace: ws.into(),
                    kind: RestoreKind::Restore,
                    reference: r.into(),
                    paths: None,
                }));
            }
        }
        Action::Other(s) => {
            // An action this interface doesn't know: shown, not offered.
            ui.label(RichText::new(format!("({s})")).weak());
        }
    }
}
