//! A small folder picker inside the window (no toolkit file dialog). It
//! only lists directories.

use std::path::{Path, PathBuf};

use eframe::egui::{self, RichText, Ui};

use super::widgets::*;
use crate::launch::unescape_path;

/// Paths selected locally must round-trip through the client protocol, including
/// literal backslashes and bytes that cannot be displayed in a text field.
pub fn protocol_path(p: &Path) -> String {
    use std::fmt::Write;
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for chunk in p.as_os_str().as_bytes().utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                c if c.is_control()
                    || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}') =>
                {
                    for byte in c.encode_utf8(&mut [0; 4]).as_bytes() {
                        write!(out, "\\x{byte:02x}").unwrap();
                    }
                }
                c => out.push(c),
            }
        }
        for byte in chunk.invalid() {
            write!(out, "\\x{byte:02x}").unwrap();
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Picker {
    pub dir: PathBuf,
    pub typed: String,
    pub entries: Vec<String>,
    pub error: Option<String>,
    pub show_hidden: bool,
}

impl Picker {
    pub fn new(start: Option<&Path>) -> Picker {
        let dir = start
            .filter(|p| p.is_dir())
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut p = Picker { typed: protocol_path(&dir), dir, entries: vec![], error: None, show_hidden: false };
        p.read();
        p
    }

    pub fn go(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.typed = protocol_path(&self.dir);
        self.read();
    }

    fn read(&mut self) {
        self.entries.clear();
        self.error = None;
        match std::fs::read_dir(&self.dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                    let name = protocol_path(Path::new(&e.file_name()));
                    if is_dir && (self.show_hidden || !name.starts_with('.')) {
                        self.entries.push(name);
                    }
                }
                self.entries.sort_by_key(|a| a.to_lowercase());
            }
            Err(e) => self.error = Some(format!("Can't list {}: {e}", self.dir.display())),
        }
    }

    /// Draws the picker. Returns a folder when the user chooses one.
    pub fn show(&mut self, ui: &mut Ui) -> Option<PathBuf> {
        let mut chosen = None;
        let mut go: Option<PathBuf> = None;
        ui.horizontal(|ui| {
            if btn_enabled(ui, self.dir.parent().is_some(), "Up", "Parent folder").clicked() {
                go = self.dir.parent().map(Path::to_path_buf);
            }
            if btn(ui, "Home", "Home folder").clicked() {
                go = std::env::var_os("HOME").map(PathBuf::from);
            }
            let l = ui.label("Folder");
            let r = ui.add(egui::TextEdit::singleline(&mut self.typed).desired_width(300.0)).labelled_by(l.id);
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                go = Some(PathBuf::from(unescape_path(&self.typed)));
            }
            if btn(ui, "Go", "Go to typed folder").clicked() {
                go = Some(PathBuf::from(unescape_path(&self.typed)));
            }
        });
        if ui.checkbox(&mut self.show_hidden, "Show hidden folders").changed() {
            self.read();
        }
        if let Some(e) = &self.error {
            error_box(ui, e);
        }
        egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(6.0).inner_margin(4.0).show(ui, |ui| {
            egui::ScrollArea::vertical().max_height(200.0).id_salt("picker").auto_shrink([false, true]).show(ui, |ui| {
                if self.entries.is_empty() && self.error.is_none() {
                    ui.label(RichText::new("No folders here").weak());
                }
                for name in &self.entries {
                    let r = ui.selectable_label(false, format!("{name}/"));
                    if r.clicked() {
                        go = Some(self.dir.join(unescape_path(name)));
                    }
                }
            });
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(protocol_path(&self.dir)).monospace());
            if primary(ui, true, "Use this folder", "Use this folder").clicked() {
                chosen = Some(self.dir.clone());
            }
        });
        if let Some(d) = go {
            self.go(d);
        }
        chosen
    }
}
