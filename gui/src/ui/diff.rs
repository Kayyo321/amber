//! Shows a `DIFF` as the server computed it, unified or side by side. Line
//! numbers are counted from each hunk's starts; nothing is re-diffed here.

use eframe::egui::{self, Color32, RichText, Ui};

use crate::app::{DiffMode, DiffView};
use crate::protocol::{Diff, Hunk, LineKind, Side, SideState};

use super::widgets::*;

const ROW_H: f32 = 17.0;

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Header(String),
    Line { old: Option<u64>, new: Option<u64>, kind: LineKind, text: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum PairRow {
    Header(String),
    Pair { left: Option<(u64, String, LineKind)>, right: Option<(u64, String, LineKind)> },
}

pub fn unified_rows(hunks: &[Hunk]) -> Vec<Row> {
    let mut rows = Vec::new();
    for h in hunks {
        rows.push(Row::Header(header(h)));
        let (mut o, mut n) = (h.before_start, h.after_start);
        for l in &h.lines {
            match l.kind {
                LineKind::Removed => {
                    rows.push(Row::Line { old: Some(o), new: None, kind: l.kind.clone(), text: l.text.clone() });
                    o += 1;
                }
                LineKind::Added => {
                    rows.push(Row::Line { old: None, new: Some(n), kind: l.kind.clone(), text: l.text.clone() });
                    n += 1;
                }
                _ => {
                    rows.push(Row::Line { old: Some(o), new: Some(n), kind: l.kind.clone(), text: l.text.clone() });
                    o += 1;
                    n += 1;
                }
            }
        }
    }
    rows
}

pub fn paired_rows(hunks: &[Hunk]) -> Vec<PairRow> {
    let mut rows = Vec::new();
    for h in hunks {
        rows.push(PairRow::Header(header(h)));
        let (mut o, mut n) = (h.before_start, h.after_start);
        let mut dels: Vec<(u64, String)> = vec![];
        let mut adds: Vec<(u64, String)> = vec![];
        let flush = |rows: &mut Vec<PairRow>, dels: &mut Vec<(u64, String)>, adds: &mut Vec<(u64, String)>| {
            let k = dels.len().max(adds.len());
            for i in 0..k {
                rows.push(PairRow::Pair {
                    left: dels.get(i).map(|(no, t)| (*no, t.clone(), LineKind::Removed)),
                    right: adds.get(i).map(|(no, t)| (*no, t.clone(), LineKind::Added)),
                });
            }
            dels.clear();
            adds.clear();
        };
        for l in &h.lines {
            match l.kind {
                LineKind::Removed => {
                    if !adds.is_empty() {
                        flush(&mut rows, &mut dels, &mut adds);
                    }
                    dels.push((o, l.text.clone()));
                    o += 1;
                }
                LineKind::Added => {
                    adds.push((n, l.text.clone()));
                    n += 1;
                }
                _ => {
                    flush(&mut rows, &mut dels, &mut adds);
                    rows.push(PairRow::Pair {
                        left: Some((o, l.text.clone(), l.kind.clone())),
                        right: Some((n, l.text.clone(), l.kind.clone())),
                    });
                    o += 1;
                    n += 1;
                }
            }
        }
        flush(&mut rows, &mut dels, &mut adds);
    }
    rows
}

fn header(h: &Hunk) -> String {
    let dels = h.lines.iter().filter(|l| l.kind != LineKind::Added).count();
    let adds = h.lines.iter().filter(|l| l.kind != LineKind::Removed).count();
    format!("@@ -{},{} +{},{} @@", h.before_start, dels, h.after_start, adds)
}

/// How a side is described in words.
pub fn side_text(s: &Side) -> String {
    match s.state {
        SideState::Absent => "absent (the file didn't exist)".into(),
        SideState::Unknown => "unknown: Amber doesn't have this content".into(),
        SideState::Present if s.binary => format!("binary, {}", human_bytes(s.bytes)),
        SideState::Present if s.text.is_none() => {
            format!("{}; text not shown (over 1 MiB or not available)", human_bytes(s.bytes))
        }
        SideState::Present => format!("text, {}", human_bytes(s.bytes)),
        SideState::Other(ref o) => format!("{o} ({})", human_bytes(s.bytes)),
    }
}

fn line_colors(ui: &Ui, kind: &LineKind) -> (Color32, &'static str) {
    let dark = ui.visuals().dark_mode;
    match kind {
        LineKind::Removed => (if dark { Color32::from_rgb(0x4b, 0x1e, 0x22) } else { Color32::from_rgb(0xff, 0xe0, 0xe0) }, "-"),
        LineKind::Added => (if dark { Color32::from_rgb(0x1b, 0x3d, 0x25) } else { Color32::from_rgb(0xdc, 0xf5, 0xe0) }, "+"),
        _ => (Color32::TRANSPARENT, " "),
    }
}

fn num(n: Option<u64>) -> String {
    n.map_or(String::new(), |n| n.to_string())
}

/// Draws one diff view with a toggle between the two modes.
pub fn show(ui: &mut Ui, view: &DiffView, mode: &mut DiffMode, id: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(&view.path).monospace().strong());
        ui.label(RichText::new(format!("({})", view.reference)).weak());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let sbs = ui.selectable_label(*mode == DiffMode::SideBySide, "Side by side");
            if sbs.clicked() {
                *mode = DiffMode::SideBySide;
            }
            let uni = ui.selectable_label(*mode == DiffMode::Unified, "Unified");
            if uni.clicked() {
                *mode = DiffMode::Unified;
            }
        });
    });
    for line in &view.sources {
        ui.label(RichText::new(line).weak().small());
    }
    if view.loading {
        loading(ui, "the diff");
        return;
    }
    if let Some(e) = &view.error {
        error_box(ui, &format!("The diff could not be read: {e}"));
        return;
    }
    let Some(d) = &view.diff else { return };
    sides(ui, d);
    if d.hunks.is_empty() {
        let why = if d.before.binary || d.after.binary {
            "No line diff: binary content is compared by size only."
        } else if d.before.state == SideState::Unknown || d.after.state == SideState::Unknown {
            "No line diff: one side's content is unknown."
        } else if d.before.text.is_none() && d.before.state == SideState::Present
            || d.after.text.is_none() && d.after.state == SideState::Present
        {
            "No line diff: the text isn't available (over 1 MiB)."
        } else {
            "No line changes."
        };
        info_box(ui, why);
        return;
    }
    let mono = egui::TextStyle::Monospace;
    match mode {
        DiffMode::Unified => {
            let rows = unified_rows(&d.hunks);
            egui::ScrollArea::both().id_salt(("diff-u", id)).auto_shrink([false, true]).max_height(ui.available_height().max(200.0)).show_rows(
                ui,
                ROW_H,
                rows.len(),
                |ui, range| {
                    for r in &rows[range] {
                        match r {
                            Row::Header(h) => {
                                ui.label(RichText::new(h).monospace().color(BLUE));
                            }
                            Row::Line { old, new, kind, text } => {
                                let (bg, sign) = line_colors(ui, kind);
                                egui::Frame::new().fill(bg).show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.add_sized([40.0, ROW_H - 2.0], egui::Label::new(RichText::new(num(*old)).text_style(mono.clone()).weak()));
                                        ui.add_sized([40.0, ROW_H - 2.0], egui::Label::new(RichText::new(num(*new)).text_style(mono.clone()).weak()));
                                        ui.label(RichText::new(format!("{sign} {text}")).text_style(mono.clone()));
                                    });
                                });
                            }
                        }
                    }
                },
            );
        }
        DiffMode::SideBySide => {
            let rows = paired_rows(&d.hunks);
            let half = (ui.available_width() / 2.0 - 8.0).max(150.0);
            egui::ScrollArea::vertical().id_salt(("diff-s", id)).auto_shrink([false, true]).max_height(ui.available_height().max(200.0)).show_rows(
                ui,
                ROW_H,
                rows.len(),
                |ui, range| {
                    for r in &rows[range] {
                        match r {
                            PairRow::Header(h) => {
                                ui.label(RichText::new(h).monospace().color(BLUE));
                            }
                            PairRow::Pair { left, right } => {
                                ui.horizontal(|ui| {
                                    half_line(ui, left, half);
                                    half_line(ui, right, half);
                                });
                            }
                        }
                    }
                },
            );
        }
    }
}

fn half_line(ui: &mut Ui, side: &Option<(u64, String, LineKind)>, width: f32) {
    let (bg, sign, no, text) = match side {
        Some((n, t, k)) => {
            let (bg, sign) = line_colors(ui, k);
            (bg, sign, n.to_string(), t.as_str())
        }
        None => (ui.visuals().extreme_bg_color, " ", String::new(), ""),
    };
    egui::Frame::new().fill(bg).show(ui, |ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            ui.add_sized([36.0, ROW_H - 2.0], egui::Label::new(RichText::new(no).monospace().weak()));
            ui.add(egui::Label::new(RichText::new(format!("{sign} {text}")).monospace()).truncate());
        });
    });
}

fn sides(ui: &mut Ui, d: &Diff) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Before:").strong());
        ui.label(side_text(&d.before));
        ui.add_space(12.0);
        ui.label(RichText::new("After:").strong());
        ui.label(side_text(&d.after));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::HunkLine;

    fn l(k: &str, t: &str) -> HunkLine {
        HunkLine { kind: k.into(), text: t.into() }
    }

    #[test]
    fn rows_count_lines_from_hunk_starts() {
        let h = Hunk { before_start: 10, after_start: 12, lines: vec![l(" ", "a"), l("-", "b"), l("+", "c"), l("+", "d"), l(" ", "e")] };
        let u = unified_rows(std::slice::from_ref(&h));
        assert_eq!(u[0], Row::Header("@@ -10,3 +12,4 @@".into()));
        assert_eq!(u[2], Row::Line { old: Some(11), new: None, kind: LineKind::Removed, text: "b".into() });
        assert_eq!(u[4], Row::Line { old: None, new: Some(14), kind: LineKind::Added, text: "d".into() });
        assert_eq!(u[5], Row::Line { old: Some(12), new: Some(15), kind: LineKind::Context, text: "e".into() });

        let p = paired_rows(&[h]);
        // header, context, (b|c), (-|d), context
        assert_eq!(p.len(), 5);
        assert_eq!(
            p[2],
            PairRow::Pair { left: Some((11, "b".into(), LineKind::Removed)), right: Some((13, "c".into(), LineKind::Added)) }
        );
        assert_eq!(p[3], PairRow::Pair { left: None, right: Some((14, "d".into(), LineKind::Added)) });
    }
}
