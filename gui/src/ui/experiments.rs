//! Experiments: workspaces of their own for one attempt each. Create, open,
//! review, compare side by side, import into the parent, discard.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Confirm, Msg, State};
use crate::launch::MountState;
use crate::protocol::{Action, Call, PreviewRequest, RestoreKind};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let Some(ws) = st.current.clone() else { return };
    ui.horizontal(|ui| {
        title(ui, "Experiments");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary(ui, true, "+ New AI experiment", "New AI experiment").clicked() {
                super::dialogs::open_new_experiment(st);
            }
        });
    });
    ui.label(
        RichText::new(format!(
            "Each experiment is a copy of {ws} with its own mount and history. Importing merges its \
             changes into {ws} through a preview; {ws}'s own later edits are never overwritten unasked."
        ))
        .weak(),
    );
    if let Some(lines) = st.experiments.discarded.clone() {
        let mut close = false;
        card(ui, |ui| {
            lines_box(ui, &lines);
            close = btn(ui, "OK", "Close discard result").clicked();
        });
        if close {
            st.experiments.discarded = None;
        }
    }
    if let Some(e) = &st.experiments.error {
        error_box(ui, e);
    }
    let Some(list) = st.experiments.list.clone() else {
        if st.experiments.error.is_none() {
            loading(ui, "experiments");
        }
        return;
    };
    if list.is_empty() {
        empty_state(
            ui,
            "No experiments",
            "Start one to let an AI application try a change in a separate copy you can compare and import.",
        );
        return;
    }

    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        for x in &list {
            card(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let mut on = st.experiments.compare_with.contains(&x.name);
                    let r = ui.checkbox(&mut on, "");
                    let lab = format!("Compare {}", x.name);
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, lab.clone()));
                    if r.changed() {
                        if on {
                            st.experiments.compare_with.insert(x.name.clone());
                        } else {
                            st.experiments.compare_with.remove(&x.name);
                        }
                    }
                    ui.label(RichText::new(&x.name).size(17.0).strong());
                    protection_badge(ui, &x.protection);
                    if !x.mounted {
                        chip(ui, "not mounted", GREY);
                    }
                    match x.changed {
                        Some(n) => ui.label(format!("{n} files changed")),
                        None => ui.label(RichText::new("changes not counted").weak()),
                    };
                });
                egui::Grid::new(("exp", &x.name)).num_columns(2).spacing([12.0, 2.0]).show(ui, |ui| {
                    ui.label(RichText::new("Mountpoint").weak());
                    ui.monospace(&x.mountpoint);
                    ui.end_row();
                    ui.label(RichText::new("Folder").weak());
                    ui.monospace(&x.dir);
                    ui.end_row();
                });
                for r in &x.results {
                    result_line(ui, r);
                }
                if let Some(job) = st.mounts.get(&x.name)
                    && !x.mounted
                {
                    match &job.state {
                        MountState::Running => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Mounting...");
                            });
                        }
                        MountState::Ended(s) | MountState::FailedToStart(s) => {
                            error_box(ui, &format!("The mount process ended: {s}\n{}", job.log.trim()));
                        }
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if !x.mounted && btn(ui, "Mount", &format!("Mount {}", x.name)).clicked() {
                        out.push(Msg::Mount(x.name.clone()));
                    }
                    let open = btn_enabled(ui, x.mounted, "Open in application", &format!("Open in application {}", x.name));
                    if open.clicked() {
                        out.push(Msg::OpenFolder(x.mountpoint.clone()));
                    }
                    if btn(ui, "Review changes", &format!("Review experiment {}", x.name)).clicked() {
                        out.push(Msg::OpenReview {
                            workspace: x.name.clone(),
                            reference: "experiment".into(),
                            actions: vec![Action::Diff],
                            compare: false,
                        });
                    }
                    if btn(ui, "Timeline", &format!("Timeline of {}", x.name)).clicked() {
                        out.push(Msg::SelectWorkspace(x.name.clone()));
                    }
                    if primary(ui, true, "Import...", &format!("Import {}", x.name))
                        .on_hover_text("Previews merging this experiment's changes into the workspace.")
                        .clicked()
                    {
                        out.push(Msg::OpenPreview(PreviewRequest {
                            workspace: ws.clone(),
                            kind: RestoreKind::Import,
                            reference: x.name.clone(),
                            paths: None,
                        }));
                    }
                    if btn(ui, "Discard...", &format!("Discard {}", x.name)).clicked() {
                        out.push(Msg::Ask(Confirm {
                            title: format!("Discard experiment {}?", x.name),
                            body: vec![
                                "Amber removes the experiment's registration and its recorded history.".into(),
                                format!("Its folder {} is left in place.", x.dir),
                            ],
                            button: format!("Discard {}", x.name),
                            call: Call::ExperimentsDiscard { workspace: ws.clone(), name: x.name.clone() },
                        }));
                    }
                });
            });
            ui.add_space(6.0);
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let n = st.experiments.compare_with.len();
            let text = if n == 0 { "Compare all".to_string() } else { format!("Compare selected ({n})") };
            if primary(ui, true, &text, "Compare experiments").clicked() {
                out.push(Msg::Call(Call::ExperimentsCompare {
                    workspace: ws.clone(),
                    names: if n == 0 { None } else { Some(st.experiments.compare_with.iter().cloned().collect()) },
                }));
            }
        });
        if let Some(c) = &st.experiments.comparison {
            subtitle(ui, "Side by side");
            ui.label(
                RichText::new("Only results that were recorded are shown; a blank cell means none was recorded.")
                    .weak()
                    .small(),
            );
            egui::ScrollArea::horizontal().id_salt("compare").show(ui, |ui| {
                egui::Grid::new("comparison").striped(true).num_columns(c.columns.len() + 1).spacing([16.0, 4.0]).show(ui, |ui| {
                    ui.label("");
                    for col in &c.columns {
                        ui.label(RichText::new(col).strong());
                    }
                    ui.end_row();
                    for r in &c.rows {
                        ui.label(RichText::new(&r.label).strong());
                        for cell in &r.cells {
                            ui.label(cell);
                        }
                        ui.end_row();
                    }
                    if !c.files.is_empty() {
                        ui.label(RichText::new("Files").strong());
                        ui.end_row();
                        for f in &c.files {
                            ui.monospace(&f.path);
                            for cell in &f.cells {
                                ui.label(cell);
                            }
                            ui.end_row();
                        }
                    }
                });
            });
        }
    });
}
