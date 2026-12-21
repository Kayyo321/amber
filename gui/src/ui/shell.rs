//! The application shell. Keep the workspace selector visible while reviewing a change.
use super::widgets::*;
use crate::app::{Conn, Msg, Screen, State};
use eframe::egui::{self, Align, Color32, Frame, Id, Layout, Margin, RichText, Stroke, Ui, pos2, vec2};

const RAIL: Color32 = Color32::from_rgb(24, 25, 27);
const CANVAS: Color32 = Color32::from_rgb(32, 33, 36);
const TEXT: Color32 = Color32::from_rgb(229, 230, 232);
const MUTED: Color32 = Color32::from_rgb(170, 173, 180);
const SELECTED: Color32 = Color32::from_rgb(53, 54, 58);
const HOVER: Color32 = Color32::from_rgb(47, 49, 53);

pub fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../../../artwork/TransparentLogoNoText.png"))
        .expect("bundled Amber logo")
}

pub fn setup_style(ctx: &egui::Context) {
    use egui::{FontId, TextStyle};
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(9., 7.);
        s.spacing.button_padding = vec2(11., 6.);
        s.spacing.interact_size.y = 28.;
        s.spacing.window_margin = Margin::same(18);
        s.text_styles.insert(TextStyle::Body, FontId::proportional(14.));
        s.text_styles.insert(TextStyle::Button, FontId::proportional(14.));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(12.5));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(13.));
        let v = &mut s.visuals;
        v.panel_fill = CANVAS;
        v.window_fill = CANVAS;
        v.window_stroke = Stroke::new(1., LINE);
        v.faint_bg_color = SURFACE;
        v.extreme_bg_color = RAIL;
        v.weak_text_color = Some(MUTED);
        v.selection.bg_fill = Color32::from_rgb(69, 73, 81);
        v.selection.stroke = Stroke::new(1., AMBER);
        v.hyperlink_color = BLUE;
        let w = &mut v.widgets;
        w.noninteractive.fg_stroke.color = TEXT;
        w.noninteractive.bg_stroke = Stroke::new(1., LINE);
        for state in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            state.fg_stroke.color = TEXT;
            state.bg_fill = HOVER;
            state.weak_bg_fill = HOVER;
            state.bg_stroke = Stroke::new(1., Color32::from_rgb(70, 72, 77));
            state.corner_radius = 5.into();
            state.expansion = 0.;
        }
        w.hovered.weak_bg_fill = Color32::from_rgb(63, 65, 71);
        w.hovered.bg_stroke.color = MUTED;
        w.active.bg_stroke.color = AMBER;
        w.active.fg_stroke.color = Color32::WHITE;
    });
}

fn brand(ui: &mut Ui) {
    let logo = ui.ctx().data_mut(|d| d.get_temp::<egui::TextureHandle>(Id::unique("logo"))).unwrap_or_else(|| {
        let icon = icon();
        let pixels = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
        let tex = ui.ctx().load_texture("Amber", pixels, egui::TextureOptions::LINEAR);
        ui.ctx().data_mut(|d| d.insert_temp(Id::unique("logo"), tex.clone()));
        tex
    });
    ui.horizontal(|ui| {
        ui.image((logo.id(), vec2(36., 36.)));
        ui.label(RichText::new("Amber").strong().size(23.));
    });
}

// Navigation marks share an 18-point grid, drawn at the display's scale.
fn mark(ui: &Ui, s: Screen, origin: egui::Pos2, color: Color32) {
    let painter = ui.painter();
    let pen = Stroke::new(1.5, color);
    let p = |x: i32, y: i32| origin + vec2(x as f32, y as f32);
    let line = |points: &[(i32, i32)]| {
        painter.add(egui::Shape::line(points.iter().map(|&(x, y)| p(x, y)).collect(), pen));
    };
    let ring = |x, y, r| {
        painter.circle_stroke(p(x, y), r, pen);
    };
    match s {
        Screen::Workspaces => line(&[(1, 15), (1, 3), (7, 3), (9, 6), (17, 6), (17, 15), (1, 15)]),
        Screen::Overview => {
            for x in [2, 10] {
                for y in [2, 10] {
                    painter.rect_stroke(egui::Rect::from_min_size(p(x, y), vec2(6., 6.)), 1., pen, egui::StrokeKind::Middle);
                }
            }
        }
        Screen::Activity => line(&[(0, 10), (4, 10), (7, 3), (11, 15), (14, 8), (18, 8)]),
        Screen::Sessions => line(&[(2, 2), (16, 2), (16, 12), (8, 12), (3, 16), (3, 12), (2, 12), (2, 2)]),
        Screen::FileHistory => {
            ring(9, 9, 7.);
            line(&[(9, 5), (9, 9), (12, 11)]);
        }
        Screen::Checkpoints => line(&[(4, 2), (14, 2), (14, 16), (9, 12), (4, 16), (4, 2)]),
        Screen::Experiments => {
            ring(4, 4, 2.);
            ring(14, 4, 2.);
            ring(4, 14, 2.);
            line(&[(4, 6), (4, 12)]);
            line(&[(14, 6), (14, 9), (4, 9)]);
        }
        Screen::Recovery => {
            line(&[(6, 2), (1, 7), (6, 12)]);
            line(&[(1, 7), (13, 7), (16, 10), (16, 13), (13, 16), (9, 16)]);
        }
        Screen::Coverage => line(&[(9, 1), (16, 4), (15, 11), (9, 17), (3, 11), (2, 4), (9, 1)]),
        Screen::Settings => {
            for (x, y) in [(6, 5), (12, 13)] {
                line(&[(1, y), (x - 2, y)]);
                ring(x, y, 2.);
                line(&[(x + 2, y), (17, y)]);
            }
        }
    }
}

pub fn navigation(st: &State, ui: &mut Ui, out: &mut Vec<Msg>) {
    let narrow = ui.available_width() < 950.;
    let width = if narrow { 178. } else { 208. };
    egui::Panel::left("nav")
        .exact_size(width)
        .resizable(false)
        .frame(Frame::new().fill(RAIL).inner_margin(Margin::symmetric(10, 14)))
        .show(ui, |ui| {
            brand(ui);
            ui.add_space(12.);
            let compact = ui.available_height() < 490.;
            egui::ScrollArea::vertical().id_salt("navigation").show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 3.;
                for (i, &s) in Screen::ALL.iter().enumerate() {
                    if matches!(s, Screen::Overview | Screen::Experiments | Screen::Settings) {
                        ui.add_space(if compact { 2. } else { 9. });
                        ui.separator();
                        ui.add_space(if compact { 2. } else { 9. });
                    }
                    let selected = st.screen == s;
                    let size = vec2(ui.available_width(), if compact { 30. } else { 37. });
                    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
                    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, s.title()));
                    let ink = if selected { Color32::WHITE } else { TEXT };
                    let active = r.hovered() || r.has_focus();
                    if r.has_focus() {
                        ui.painter().rect_stroke(rect.expand(1.), 6., Stroke::new(1., MUTED), egui::StrokeKind::Outside);
                    }
                    if active || selected {
                        ui.painter().rect_filled(rect, 6., if active { HOVER } else { SELECTED });
                    }
                    mark(ui, s, pos2(rect.left() + 9., rect.center().y - 9.), if selected { Color32::WHITE } else { MUTED });
                    ui.painter().text(
                        rect.left_center() + vec2(36., 0.),
                        egui::Align2::LEFT_CENTER,
                        s.title(),
                        egui::FontId::proportional(if narrow { 13. } else { 14.5 }),
                        ink,
                    );
                    if r.clicked() {
                        out.push(Msg::Go(s));
                    }
                    r.on_hover_text(format!("Ctrl+{}", (i + 1) % 10));
                }
                if let Conn::Ready { amber } = &st.conn {
                    ui.add_space(18.);
                    ui.label(RichText::new(format!("  Amber {amber}")).small().weak());
                }
            });
        });
}

pub fn toolbar(st: &State, ui: &mut Ui, out: &mut Vec<Msg>) {
    egui::Panel::top("top").frame(Frame::new().fill(CANVAS).inner_margin(Margin::symmetric(20, 13))).show(ui, |ui| {
        ui.horizontal(|ui| {
            let width = ui.available_width();
            let label = ui.label(RichText::new("Workspace").weak());
            let current = st.current.as_deref().unwrap_or("Select workspace");
            egui::ComboBox::from_id_salt("workspace-select")
                .selected_text(current)
                .width((width * 0.26).clamp(120., 230.))
                .truncate()
                .show_ui(ui, |ui| {
                    for w in st.workspaces.iter().flatten() {
                        if ui.selectable_label(st.current.as_ref() == Some(&w.name), &w.name).clicked() {
                            out.push(Msg::SelectWorkspace(w.name.clone()));
                        }
                    }
                })
                .response
                .labelled_by(label.id)
                .on_hover_text(current);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if btn(ui, "Refresh", "Refresh").on_hover_text("F5").clicked() {
                    out.push(Msg::Refresh);
                }
                if st.busy > 0 {
                    ui.spinner();
                }
                if let Some(w) = st.current_workspace() {
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        if st.review.is_some()
                            || st.applied.is_some()
                            || !matches!(st.screen, Screen::Overview | Screen::Activity | Screen::Workspaces)
                        {
                            protection_badge(ui, &w.protection);
                        }
                        if let Some(g) = &w.git
                            && ui.available_width() > 96.
                        {
                            let branch = git_label(g);
                            ui.separator();
                            ui.add(egui::Label::new(RichText::new(&branch).weak()).truncate()).on_hover_text(branch);
                        }
                    });
                }
            });
        });
    });
}
