//! Settings: the server, the application that opens folders, and the
//! output of what this window started.

use eframe::egui::{self, RichText, Ui};

use crate::app::{Conn, Msg, State};

use super::widgets::*;

pub fn show(st: &mut State, ui: &mut Ui, out: &mut Vec<Msg>) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        title(ui, "Settings");

        subtitle(ui, "Opening folders");
        ui.horizontal(|ui| {
            let l = ui.label("Open folders with");
            ui.add(egui::TextEdit::singleline(&mut st.open_with).hint_text("xdg-open").desired_width(320.0))
                .labelled_by(l.id);
        });
        ui.label(
            RichText::new(
                "A command such as `code --new-window`. The folder is added as one more argument; no shell \
                 is involved. Empty means xdg-open.",
            )
            .weak(),
        );

        subtitle(ui, "Server");
        egui::Grid::new("server").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
            ui.label(RichText::new("Amber binary").weak());
            ui.monospace(st.amber_bin.display().to_string());
            ui.end_row();
            ui.label(RichText::new("Running").weak());
            ui.monospace(&st.server_command);
            ui.end_row();
            ui.label(RichText::new("Version").weak());
            ui.label(match &st.conn {
                Conn::Ready { amber } => format!("amber {amber}, client protocol 1"),
                _ => "not connected".into(),
            });
            ui.end_row();
        });
        if btn(ui, "Restart server", "Restart server").clicked() {
            out.push(Msg::Restart);
        }
        ui.label(RichText::new("Its error output").strong());
        egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(6.0).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(140.0).id_salt("stderr").stick_to_bottom(true).show(ui, |ui| {
                if st.server_stderr.trim().is_empty() {
                    ui.label(RichText::new("(nothing)").weak());
                } else {
                    ui.monospace(st.server_stderr.trim_end());
                }
            });
        });

        subtitle(ui, "Processes this window started");
        egui::Frame::new().fill(ui.visuals().extreme_bg_color).inner_margin(6.0).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(140.0).id_salt("launchlog").stick_to_bottom(true).show(ui, |ui| {
                if st.launch_log.is_empty() {
                    ui.label(RichText::new("(none)").weak());
                }
                for l in &st.launch_log {
                    ui.monospace(l);
                }
            });
        });

        subtitle(ui, "What this window may do");
        info_box(
            ui,
            "This window talks only to `amber client`. It shows what Amber decides about protection, \
             attribution, coverage and restoration, and never works those out itself. It never reads \
             Amber's state folder and never writes your files: every restoration is applied by Amber, \
             after you confirm its preview. It starts processes Amber can't: the mount, the login \
             service commands, and the application that opens a folder.",
        );
    });
}
