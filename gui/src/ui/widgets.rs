//! Small shared pieces: buttons with accessible labels, badges and chips
//! that show the server's words, and boxes for notes and errors.

use eframe::egui::{self, Color32, Response, RichText, Ui, WidgetInfo, Role};

use crate::protocol::{Confidence, Coverage, Decision, Git, Protection, RunResult, Sight};

pub const AMBER: Color32 = Color32::from_rgb(0xF2, 0xA9, 0x00);
pub const GREEN: Color32 = Color32::from_rgb(0x3F, 0xB9, 0x50);
pub const ORANGE: Color32 = Color32::from_rgb(0xE3, 0x8B, 0x2C);
pub const RED: Color32 = Color32::from_rgb(0xE5, 0x48, 0x4D);
pub const BLUE: Color32 = Color32::from_rgb(0x4C, 0x9A, 0xFF);
pub const GREY: Color32 = Color32::from_rgb(0x8B, 0x94, 0x9E);

/// A button whose accessible label may say more than its text (for
/// example which entry it acts on).
pub fn btn(ui: &mut Ui, text: impl Into<egui::WidgetText>, label: &str) -> Response {
    btn_enabled(ui, true, text, label)
}

pub fn btn_enabled(ui: &mut Ui, enabled: bool, text: impl Into<egui::WidgetText>, label: &str) -> Response {
    let r = ui.add_enabled(enabled, egui::Button::new(text));
    let enabled = enabled && ui.is_enabled();
    let label = label.to_string();
    r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label.clone()));
    r
}

/// A prominent button for the main action of a view.
pub fn primary(ui: &mut Ui, enabled: bool, text: &str, label: &str) -> Response {
    let fill = if enabled { AMBER } else { ui.visuals().widgets.inactive.bg_fill };
    let r = ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).color(Color32::BLACK).strong()).fill(fill),
    );
    let enabled = enabled && ui.is_enabled();
    let label = label.to_string();
    r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label.clone()));
    r
}

/// A text field labelled for assistive technology.
pub fn field(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> Response {
    ui.horizontal(|ui| {
        let l = ui.label(label);
        ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(320.0))
            .labelled_by(l.id)
    })
    .inner
}

pub fn chip(ui: &mut Ui, text: &str, color: Color32) -> Response {
    egui::Frame::new()
        .fill(color.linear_multiply(0.16))
        .stroke(egui::Stroke::new(1.0, color.linear_multiply(0.8)))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(7, 1))
        .show(ui, |ui| ui.label(RichText::new(text).color(color).small()))
        .inner
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 5.0, color);
}

pub fn protection_color(p: &Protection) -> Color32 {
    match p {
        Protection::Protected => GREEN,
        Protection::Degraded => ORANGE,
        Protection::Inactive => RED,
        Protection::Other(_) => GREY,
    }
}

/// The server's protection word. "protected" appears only when the server
/// says so.
pub fn protection_badge(ui: &mut Ui, p: &Protection) -> Response {
    chip(ui, p.as_str(), protection_color(p))
}

/// The protection line of a workspace, with its notes whenever it isn't
/// protected.
pub fn protection_line(ui: &mut Ui, p: &Protection, notes: &[String], mounted: bool) {
    let color = protection_color(p);
    ui.horizontal(|ui| {
        dot(ui, color);
        let text = match p {
            Protection::Protected => "Working directory protected".to_string(),
            Protection::Degraded => "Degraded: changes may not all be recorded".to_string(),
            Protection::Inactive => "Inactive: changes are not being recorded".to_string(),
            Protection::Other(s) => format!("Protection: {s} (not a state this interface knows)"),
        };
        ui.label(RichText::new(text).color(color).strong().size(15.0));
        if !mounted {
            chip(ui, "not mounted", GREY);
        }
    });
    if *p != Protection::Protected || !notes.is_empty() {
        notes_box(ui, notes, color);
    }
}

pub fn notes_box(ui: &mut Ui, notes: &[String], color: Color32) {
    if notes.is_empty() {
        return;
    }
    egui::Frame::new()
        .fill(color.linear_multiply(0.10))
        .stroke(egui::Stroke::new(1.0, color.linear_multiply(0.6)))
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            for n in notes {
                ui.label(RichText::new(format!("- {n}")).color(ui.visuals().strong_text_color()));
            }
        });
}

pub fn confidence_text(c: &Confidence) -> String {
    match c {
        Confidence::Confirmed => "confirmed".into(),
        Confidence::Observed => "observed, not confirmed".into(),
        Confidence::Mixed => "mixed: more than one writer".into(),
        Confidence::Unattributed => "no writer observed".into(),
        Confidence::Other(s) => s.clone(),
    }
}

pub fn confidence_chip(ui: &mut Ui, c: Option<&Confidence>) {
    if let Some(c) = c {
        let color = match c {
            Confidence::Confirmed => GREEN,
            Confidence::Observed => BLUE,
            Confidence::Mixed => ORANGE,
            Confidence::Unattributed | Confidence::Other(_) => GREY,
        };
        chip(ui, &format!("attribution: {}", confidence_text(c)), color)
            .on_hover_text("How sure Amber is about who made these changes, as Amber reports it.");
    }
}

pub fn coverage_chip(ui: &mut Ui, c: Option<&Coverage>) {
    if let Some(c) = c {
        let color = match c {
            Coverage::Complete => GREEN,
            Coverage::Partial => ORANGE,
            Coverage::None => RED,
            Coverage::Other(_) => GREY,
        };
        chip(ui, &format!("coverage: {c}"), color)
            .on_hover_text("Whether Amber saw every change in this window, as Amber reports it.");
    }
}

pub fn sight_chip(ui: &mut Ui, s: &Sight) {
    let color = match s {
        Sight::Protected => GREEN,
        Sight::PartiallyObserved => ORANGE,
        Sight::Unregistered => GREY,
        Sight::Unobserved => RED,
        Sight::Other(_) => GREY,
    };
    chip(ui, s.as_str(), color);
}

pub fn decision_chip(ui: &mut Ui, d: &Decision) {
    let color = match d {
        Decision::Exact => GREEN,
        Decision::Review => BLUE,
        Decision::Merged => AMBER,
        Decision::Conflict => RED,
        Decision::AlreadyRestored => GREY,
        Decision::MissingHistory => ORANGE,
        Decision::Other(_) => GREY,
    };
    chip(ui, d.as_str(), color);
}

pub fn git_chip(ui: &mut Ui, g: &Git) -> Response {
    let text = match (&g.branch, &g.commit) {
        (Some(b), _) => format!("branch {b}"),
        (None, Some(c)) => format!("detached at {}", short(c)),
        (None, None) => "Git: unknown".into(),
    };
    chip(ui, &text, BLUE)
}

pub fn short(c: &str) -> &str {
    c.get(..10).unwrap_or(c)
}

pub fn result_line(ui: &mut Ui, r: &RunResult) {
    ui.horizontal_wrapped(|ui| {
        let (text, color) = match r.passed {
            Some(true) => ("passed", GREEN),
            Some(false) => ("failed", RED),
            None => ("recorded", GREY),
        };
        chip(ui, &format!("{} {text}", r.kind), color);
        if let Some(n) = &r.name {
            ui.label(RichText::new(n).strong());
        }
        if let Some(v) = &r.value {
            ui.monospace(v);
        }
        if let Some(s) = &r.summary {
            ui.label(s);
        }
        ui.label(RichText::new(&r.time.text).weak());
    });
}

pub fn error_box(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .fill(RED.linear_multiply(0.15))
        .stroke(egui::Stroke::new(1.0, RED))
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(ui.visuals().strong_text_color()));
        });
}

pub fn warn_box(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .fill(ORANGE.linear_multiply(0.15))
        .stroke(egui::Stroke::new(1.0, ORANGE))
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.label(RichText::new(text).color(ui.visuals().strong_text_color()));
        });
}

pub fn info_box(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            ui.label(text);
        });
}

/// Lines the server wrote, shown as given.
pub fn lines_box(ui: &mut Ui, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            for l in lines {
                ui.monospace(l);
            }
        });
}

pub fn empty_state(ui: &mut Ui, title: &str, hint: &str) {
    ui.add_space(30.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(title).size(17.0).strong());
        ui.label(RichText::new(hint).weak());
    });
    ui.add_space(20.0);
}

pub fn loading(ui: &mut Ui, what: &str) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(format!("Loading {what}..."));
    });
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(8.0)
        .inner_margin(10.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(22.0).strong());
}

pub fn subtitle(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).size(16.0).strong());
}

pub fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{n} B") } else { format!("{v:.1} {}", UNITS[u]) }
}

/// A dialog fixed near the top of the window, so that it doesn't move as
/// its content arrives.
pub fn modal(id: &str) -> egui::Modal {
    let id = egui::Id::unique(id);
    egui::Modal::new(id).area(egui::Modal::default_area(id).anchor(egui::Align2::CENTER_TOP, [0.0, 30.0]))
}

/// Shows a dialog, and draws it again while its size is still changing,
/// so that a control is clicked where it is drawn rather than where it
/// was a frame before (a dialog's content settles over a frame or two
/// after it changes).
pub fn show_modal<R>(ctx: &egui::Context, id: &str, add: impl FnOnce(&mut Ui) -> R) -> egui::ModalResponse<R> {
    let r = modal(id).show(ctx, add);
    let key = egui::Id::unique(("modal-rect", id));
    let rect = r.response.rect;
    let last: Option<egui::Rect> = ctx.data(|d| d.get_temp(key));
    if last != Some(rect) {
        ctx.data_mut(|d| d.insert_temp(key, rect));
        ctx.request_repaint();
    }
    r
}
