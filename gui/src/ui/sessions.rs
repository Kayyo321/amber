//! Sessions: the timeline's sessions, details of one, and making one after
//! the fact from a time window.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Confirm, Msg, State};
use crate::protocol::{Call, CreateSession, EntryKind, SessionEnd, UpdateSession};

use super::widgets::*;

fn opt(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    title(ui, "AI Sessions");
    ui.label(
        RichText::new(
            "A session ties changes to a task. Integrations open them; you can also make one over a \
             time window afterwards. A session made afterwards claims nothing about who made the changes.",
        )
        .weak(),
    );

    egui::Panel::left("session-list").resizable(true).default_size(340.0).show(ui, |ui| {
        subtitle(ui, "Sessions");
        let sessions: Vec<_> = st
            .status
            .as_ref()
            .map(|s| s.entries.iter().filter(|e| e.kind == EntryKind::Session).cloned().collect())
            .unwrap_or_default();
        if st.status.is_none() {
            loading(ui, "sessions");
        } else if sessions.is_empty() {
            ui.label(RichText::new("No sessions in the timeline.").weak());
        }
        egui::ScrollArea::vertical().id_salt("sessions").auto_shrink([false, false]).max_height(ui.available_height() * 0.45).show(ui, |ui| {
            for e in &sessions {
                let Some(r) = &e.reference else { continue };
                let sel = st.sessions.selected.as_deref() == Some(r);
                let text = format!("{}  {} - {}{}", e.time.text, e.who, e.title, if e.in_progress { " (in progress)" } else { "" });
                let resp = ui.add(egui::Button::selectable(sel, text));
                let lab = format!("Session {r}");
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, lab.clone()));
                if resp.clicked() {
                    out.push(Msg::LoadSessionSubject(r.clone()));
                }
            }
        });
        ui.separator();
        subtitle(ui, "Make a session from a time window");
        let s = &mut st.sessions;
        field(ui, "From", &mut s.new_from, "-1h, 14:00, 2026-12-21 14:00");
        field(ui, "To", &mut s.new_to, "optional; default now");
        field(ui, "Session name", &mut s.new_name, "what was being done");
        field(ui, "Process", &mut s.new_process, "optional: only this process name");
        field(ui, "Session note", &mut s.new_note, "optional");
        ui.label(RichText::new("Times: now, -15m, -2h, @SECONDS, HH:MM, YYYY-MM-DD HH:MM").weak().small());
        let ok = !s.new_from.trim().is_empty() && !s.new_name.trim().is_empty();
        if primary(ui, ok, "Create session", "Create session").clicked() {
            out.push(Msg::Call(Call::SessionsCreate(CreateSession {
                workspace: ws.clone(),
                from: s.new_from.trim().into(),
                to: opt(&s.new_to),
                name: s.new_name.trim().into(),
                process: opt(&s.new_process),
                note: opt(&s.new_note),
            })));
        }
    });

    egui::CentralPanel::default().show(ui, |ui| {
        let s = &mut st.sessions;
        let Some(r) = s.selected.clone() else {
            empty_state(ui, "Choose a session", "Its details and actions appear here.");
            return;
        };
        if let Some(e) = &s.error {
            error_box(ui, e);
            return;
        }
        let Some(subj) = s.subject.clone() else {
            loading(ui, &r);
            return;
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&r).monospace().strong());
            ui.label(RichText::new(&subj.who).color(AMBER).strong());
            ui.label(RichText::new(&subj.title).size(17.0).strong());
            if subj.pinned == Some(true) {
                chip(ui, "pinned", AMBER);
            }
        });
        ui.label(format!(
            "{} to {}",
            subj.from.text,
            subj.to.as_ref().map_or("not ended", |t| t.text.as_str())
        ));
        ui.horizontal_wrapped(|ui| {
            confidence_chip(ui, subj.confidence.as_ref());
            coverage_chip(ui, subj.coverage.as_ref());
            ui.label(format!("{} files", subj.files.len()));
        });
        notes_box(ui, &subj.notes, ORANGE);
        let actions = st
            .status
            .as_ref()
            .and_then(|st| st.entries.iter().find(|e| e.reference.as_deref() == Some(&r)))
            .map(|e| e.actions.clone())
            .unwrap_or_default();
        if btn(ui, "Review", &format!("Review {r}")).clicked() {
            out.push(Msg::OpenReview { workspace: ws.clone(), reference: r.clone(), actions, compare: false });
        }
        ui.separator();
        let upd = |u: UpdateSession| Msg::Call(Call::SessionsUpdate(u));
        let base = UpdateSession { workspace: ws.clone(), reference: r.clone(), ..Default::default() };
        ui.horizontal(|ui| {
            let l = ui.label("Name");
            ui.add(egui::TextEdit::singleline(&mut s.rename).desired_width(260.0)).labelled_by(l.id);
            if btn_enabled(ui, !s.rename.trim().is_empty(), "Rename", "Rename session").clicked() {
                out.push(upd(UpdateSession { name: Some(s.rename.trim().into()), ..base.clone() }));
            }
        });
        ui.horizontal(|ui| {
            let l = ui.label("Note");
            ui.add(egui::TextEdit::singleline(&mut s.note).desired_width(260.0)).labelled_by(l.id);
            if btn_enabled(ui, !s.note.trim().is_empty(), "Save note", "Save note").clicked() {
                out.push(upd(UpdateSession { note: Some(s.note.trim().into()), ..base.clone() }));
            }
        });
        ui.horizontal_wrapped(|ui| {
            match subj.pinned {
                Some(true) => {
                    if btn(ui, "Unpin", "Unpin session").clicked() {
                        out.push(upd(UpdateSession { pinned: Some(false), ..base.clone() }));
                    }
                }
                Some(false)
                    if btn(ui, "Pin", "Pin session")
                        .on_hover_text("Retention keeps a pinned session's revisions.")
                        .clicked() =>
                {
                    out.push(upd(UpdateSession { pinned: Some(true), ..base.clone() }));
                }
                _ => {}
            }
            if subj.to.is_none() {
                if btn(ui, "End as completed", "End as completed").clicked() {
                    out.push(upd(UpdateSession { end: Some(SessionEnd::Completed), ..base.clone() }));
                }
                if btn(ui, "End as failed", "End as failed").clicked() {
                    out.push(upd(UpdateSession { end: Some(SessionEnd::Failed), ..base.clone() }));
                }
            }
            if btn(ui, "Delete...", &format!("Delete session {r}")).clicked() {
                out.push(Msg::Ask(Confirm {
                    title: format!("Delete session {r}?"),
                    body: vec![
                        "The session's record is removed. Its revisions stay in the history.".into(),
                    ],
                    button: format!("Delete {r}"),
                    call: Call::SessionsDelete { workspace: ws.clone(), reference: r.clone() },
                }));
            }
        });
    });
}
