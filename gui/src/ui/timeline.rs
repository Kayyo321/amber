//! The timeline: a workspace's activity, newest first, grouped by day, with
//! the actions each entry lists.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Msg, State, proposal_kind};
use crate::protocol::{Action, Call, CreateSession, Entry, EntryKind, PreviewRequest, RestoreKind};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };

    egui::Panel::bottom("timeline-footer").show(ui, |ui| {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if btn(ui, "New experiment", "New AI experiment").clicked() {
                out.push(Msg::NewExperiment { from: None, note: None });
            }
            let narrow = ui.max_rect().width() < 680.;
            let l = ui.label(if narrow { "Name" } else { "Checkpoint name" });
            let width = if narrow { 130. } else { (ui.max_rect().width() - 460.).clamp(140., 280.) };
            ui.add(egui::TextEdit::singleline(&mut st.checkpoints.new_name).hint_text("Optional").desired_width(width))
                .labelled_by(l.id);
            if primary(ui, true, "Create checkpoint", "Create checkpoint").clicked() {
                let name = st.checkpoints.new_name.trim().to_string();
                out.push(Msg::Call(Call::CheckpointsCreate {
                    workspace: ws.clone(),
                    name: (!name.is_empty()).then_some(name),
                }));
            }
        });
        ui.add_space(4.0);
    });

    ui.horizontal_wrapped(|ui| {
        title(ui, "Activity");
        ui.add_space(8.);
        text_filter(ui, "Search", &mut st.filter.text, "Search loaded entries", 190.);
        let label = if st.filter.open { "Hide filters" } else { "Filters" };
        if btn(ui, label, "Filters").clicked() {
            st.filter.open = !st.filter.open;
        }
    });
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("timeline", &ws)).show(ui, |ui| {
        if let Some(w) = st.current_workspace() {
            protection_line(ui, &w.protection, &w.notes, w.mounted);
            if let Some(p) = &w.experiment_of {
                chip(ui, &format!("experiment of {p}"), BLUE);
            }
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

        filters(st, ui, &status.entries, out);
        range_bar(st, ui, &ws, out);
        if !status.proposals.is_empty() {
            for p in &status.proposals {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        chip(ui, "Proposal", GREY);
                        ui.label(RichText::new(format!("{} proposes restoring {}", p.by, p.reference)).strong());
                        if let Some(n) = &p.note {
                            ui.label(format!("\"{n}\""));
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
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
                                hunks: None,
                                base_token: None,
                            }));
                        }
                        if btn(ui, "Dismiss", &format!("Dismiss proposal {}", p.id)).clicked() {
                            out.push(Msg::Call(Call::ProposalsDismiss { workspace: ws.clone(), id: p.id }));
                        }
                    });
                });
            }
        }

        let needle = st.filter.text.to_lowercase();
        let shown: Vec<&Entry> = status
            .entries
            .iter()
            .filter(|e| {
                needle.is_empty()
                    || e.title.to_lowercase().contains(&needle)
                    || e.summary.to_lowercase().contains(&needle)
                    || e.who.to_lowercase().contains(&needle)
                    || e.lines.iter().any(|l| l.to_lowercase().contains(&needle))
            })
            .collect();

        if status.entries.is_empty() {
            if st.filter.applied.is_empty() {
                empty_state(
                    ui,
                    "Nothing recorded yet",
                    "Changes made through the mount appear here as sessions, groups and checkpoints.",
                );
            } else {
                empty_state(ui, "Amber lists no entries for this filter", "Clear the filters to see everything.");
            }
            return;
        }
        if shown.is_empty() {
            empty_state(ui, "No entries match the search", "Clear the search to see every entry Amber listed.");
            return;
        }

        let mut day = "";
        for e in &shown {
            if e.time.day() != day {
                day = e.time.day();
                ui.add_space(8.0);
                ui.label(RichText::new(day).size(16.0).strong());
                ui.separator();
            }
            entry(st, ui, &ws, e, out);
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

fn combo<T: Clone + PartialEq>(
    ui: &mut Ui,
    label: &str,
    id: &str,
    value: &mut Option<T>,
    options: &[(T, String)],
    enabled: bool,
) {
    let l = ui.label(label);
    let shown = value
        .as_ref()
        .and_then(|v| options.iter().find(|(o, _)| o == v).map(|(_, t)| t.clone()))
        .unwrap_or_else(|| "any".into());
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt(id)
            .selected_text(shown)
            .show_ui(ui, |ui| {
                ui.selectable_value(value, None, "any");
                for (o, t) in options {
                    ui.selectable_value(value, Some(o.clone()), t);
                }
            })
            .response
            .labelled_by(l.id);
    });
}

fn text_filter(ui: &mut Ui, label: &str, value: &mut String, hint: &str, width: f32) {
    let l = ui.label(label);
    ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(width)).labelled_by(l.id);
}

fn filters(st: &mut State, ui: &mut Ui, entries: &[Entry], out: &mut Vec<Msg>) {
    let applied = st.filter.applied.describe();
    if !applied.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for a in &applied {
                chip(ui, a, BLUE);
            }
        });
    }
    if !st.filter.open {
        return;
    }
    ui.add_space(4.0);
    let participants: Vec<(String, String)> = st
        .coverage
        .integrations
        .as_ref()
        .map(|i| i.participants.iter().map(|p| (p.id.clone(), format!("{} ({})", p.label, p.id))).collect())
        .unwrap_or_default();
    let branches: Vec<(String, String)> = st
        .overview
        .overview
        .as_ref()
        .map(|o| o.branches.iter().map(|b| (b.clone(), b.clone())).collect())
        .unwrap_or_default();
    let mut sessions: Vec<(String, String)> = entries
        .iter()
        .filter(|e| e.kind == EntryKind::Session)
        .filter_map(|e| e.reference.clone().map(|r| (r.clone(), format!("{r} {}", e.title))))
        .collect();
    sessions.dedup();
    card(ui, |ui| {
        let f = &mut st.filter;
        ui.horizontal_wrapped(|ui| {
            combo(ui, "Participant", "f-participant", &mut f.participant, &participants, !participants.is_empty());
            text_filter(ui, "Application", &mut f.application, "a participant's label", 120.0);
            let mut s = if f.session.is_empty() { None } else { Some(f.session.clone()) };
            combo(ui, "Session", "f-session", &mut s, &sessions, true);
            f.session = s.unwrap_or_default();
            text_filter(ui, "File or folder", &mut f.path, "src/ or src/main.rs", 160.0);
        });
        ui.horizontal_wrapped(|ui| {
            use crate::protocol::{ChangeKind as K, Confidence as C, Coverage as V};
            let changes: Vec<_> = [K::Created, K::Modified, K::Deleted, K::Renamed]
                .into_iter()
                .map(|k| {
                    let t = k.as_str().to_string();
                    (k, t)
                })
                .collect();
            combo(ui, "Operation", "f-change", &mut f.change, &changes, true);
            let confs: Vec<_> = [C::Confirmed, C::Observed, C::Mixed, C::Unattributed]
                .into_iter()
                .map(|c| {
                    let t = confidence_text(&c);
                    (c, t)
                })
                .collect();
            combo(ui, "Attribution", "f-confidence", &mut f.confidence, &confs, true);
            let covs: Vec<_> = [V::Complete, V::Partial, V::None]
                .into_iter()
                .map(|c| {
                    let t = c.as_str().to_string();
                    (c, t)
                })
                .collect();
            combo(ui, "Capture", "f-coverage", &mut f.coverage, &covs, true);
            let results = vec![("passed".to_string(), "passed".to_string()), ("failed".to_string(), "failed".to_string())];
            combo(ui, "Test result", "f-result", &mut f.result, &results, true);
        });
        ui.horizontal_wrapped(|ui| {
            combo(ui, "Branch", "f-branch", &mut f.branch, &branches, !branches.is_empty());
            text_filter(ui, "From", &mut f.from, "-2h, 14:00, YYYY-MM-DD HH:MM", 140.0);
            text_filter(ui, "To", &mut f.to, "now", 100.0);
            if primary(ui, true, "Apply filters", "Apply filters").clicked() {
                out.push(Msg::ApplyFilter);
            }
            if btn(ui, "Clear", "Clear filters").clicked() {
                out.push(Msg::ClearFilter);
            }
        });
        ui.label(
            RichText::new(
                "Branches are as Amber recorded them: a checkout's own writes are recorded on the branch it left; \
                 a change found outside the mount carries the branch when Amber found it; an entry with none \
                 recorded shows none.",
            )
            .weak()
            .small(),
        );
        if branches.is_empty() {
            let why = match &st.overview.error {
                Some(e) => format!("Amber offered no branches to filter by ({e})."),
                None => "Amber offered no branches to filter by.".to_string(),
            };
            ui.label(RichText::new(why).weak().small());
        }
    });
}

fn range_bar(st: &mut State, ui: &mut Ui, ws: &str, out: &mut Vec<Msg>) {
    let f = &mut st.filter;
    if f.range_from.is_none() && f.range_to.is_none() {
        return;
    }
    card(ui, |ui| {
        ui.label(RichText::new("Make a session from a time range").strong());
        let show = |x: &Option<(String, String)>| x.as_ref().map_or("not chosen".to_string(), |(_, t)| t.clone());
        ui.label(format!("From {} to {}", show(&f.range_from), show(&f.range_to)));
        ui.label(RichText::new("A session made afterwards claims nothing about who made the changes.").weak().small());
        ui.horizontal_wrapped(|ui| {
            let l = ui.label("Range session name");
            ui.add(egui::TextEdit::singleline(&mut f.range_name).desired_width(220.0)).labelled_by(l.id);
            let ok = f.range_from.is_some() && !f.range_name.trim().is_empty();
            if primary(ui, ok, "Create session from this range", "Create session from range").clicked()
                && let Some((from, _)) = &f.range_from
            {
                out.push(Msg::Call(Call::SessionsCreate(CreateSession {
                    workspace: ws.to_string(),
                    from: from.clone(),
                    to: f.range_to.as_ref().map(|(w, _)| w.clone()),
                    name: f.range_name.trim().to_string(),
                    process: None,
                    note: None,
                })));
                f.range_from = None;
                f.range_to = None;
                f.range_name.clear();
            }
            if btn(ui, "Clear range", "Clear range").clicked() {
                f.range_from = None;
                f.range_to = None;
            }
        });
    });
}

/// Sets one end of the range; the earlier of the two is always "from".
fn set_range(st: &mut State, e: &Entry, is_from: bool) {
    let v = (format!("@{}", e.time.unix), e.time.text.clone());
    let f = &mut st.filter;
    if is_from {
        f.range_from = Some(v);
    } else {
        f.range_to = Some(v);
    }
    let unix = |x: &(String, String)| x.0.trim_start_matches('@').parse::<i64>().unwrap_or(0);
    if let (Some(a), Some(b)) = (&f.range_from, &f.range_to)
        && unix(a) > unix(b)
    {
        std::mem::swap(&mut f.range_from, &mut f.range_to);
    }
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

fn entry(st: &mut State, ui: &mut Ui, ws: &str, e: &Entry, out: &mut Vec<Msg>) {
    ui.push_id((ws, &e.reference, &e.time.text), |ui| {
        ui.horizontal_top(|ui| {
            ui.label(RichText::new(e.time.clock()).monospace().size(14.0).weak());
            let (rect, _) = ui.allocate_exact_size(egui::vec2(14., 22.), egui::Sense::hover());
            let color = match e.kind {
                EntryKind::External | EntryKind::Gap => ORANGE,
                _ => GREY,
            };
            ui.painter().circle_stroke(rect.center(), 4., egui::Stroke::new(2., color));
            let wide = ui.available_width() > 740.;
            let width = ui.available_width();
            ui.vertical(|ui| {
                if wide {
                    ui.set_width(width - 309.);
                }
                ui.horizontal_wrapped(|ui| {
                    if !e.title.is_empty() {
                        ui.label(RichText::new(&e.title).strong().size(17.0));
                    }
                    if !e.who.is_empty() {
                        ui.label(RichText::new(&e.who).color(GREY));
                    }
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
                    // Only branches Amber recorded; none is inferred.
                    for b in &e.branches {
                        chip(ui, &format!("on {b}"), GREY).on_hover_text("The branch Amber recorded this on.");
                    }
                });
                for l in &e.lines {
                    ui.label(RichText::new(l).weak());
                }
                if !wide {
                    entry_actions(st, ui, ws, e, out);
                }
            });
            if wide {
                ui.vertical(|ui| {
                    ui.set_width(300.);
                    entry_actions(st, ui, ws, e, out);
                });
            }
        });
        ui.separator();
    });
}

fn entry_actions(st: &mut State, ui: &mut Ui, ws: &str, e: &Entry, out: &mut Vec<Msg>) {
    let id = e.reference.clone().unwrap_or_else(|| e.time.text.clone());
    ui.horizontal_wrapped(|ui| {
        if let Some(r) = &e.reference {
            for a in &e.actions {
                action_button(ui, ws, r, e, a, out);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.weak("Select range");
        if quiet(ui, "Set start", &format!("Range from {id}")).clicked() {
            set_range(st, e, true);
        }
        if quiet(ui, "Set end", &format!("Range to {id}")).clicked() {
            set_range(st, e, false);
        }
    });
}
pub(super) fn action_button(ui: &mut Ui, ws: &str, r: &str, e: &Entry, a: &Action, out: &mut Vec<Msg>) {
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
            if btn(ui, "Preview undo", &format!("{text} {r}")).clicked() {
                out.push(Msg::OpenPreview(PreviewRequest {
                    workspace: ws.into(),
                    kind: RestoreKind::Undo,
                    reference: r.into(),
                    paths: None,
                    hunks: None,
                    base_token: None,
                }));
            }
        }
        Action::Restore => {
            if btn(ui, "Preview restore", &format!("Restore {r}")).clicked() {
                out.push(Msg::OpenPreview(PreviewRequest {
                    workspace: ws.into(),
                    kind: RestoreKind::Restore,
                    reference: r.into(),
                    paths: None,
                    hunks: None,
                    base_token: None,
                }));
            }
        }
        Action::Other(s) => {
            // An action this interface doesn't know: shown, not offered.
            ui.label(RichText::new(format!("({s})")).weak());
        }
    }
}
