//! Small shared widgets.

use eframe::egui::{self, Color32, RichText};
use protocol::{DeviceState, Status};

/// Colored device state label.
pub fn state_badge(ui: &mut egui::Ui, s: &Status) {
    let (text, color) = state_text(s);
    ui.label(RichText::new(text).strong().color(color));
}

/// State name and color.
pub fn state_text(s: &Status) -> (String, Color32) {
    match s.state {
        DeviceState::Boot => ("BOOT".into(), Color32::GRAY),
        DeviceState::Idle => ("IDLE".into(), Color32::from_rgb(120, 160, 220)),
        DeviceState::Calibrating(k) => (format!("CALIBRATING ({k:?})"), Color32::YELLOW),
        DeviceState::Armed => ("ARMED".into(), Color32::from_rgb(255, 140, 0)),
        DeviceState::Fault => ("FAULT".into(), Color32::RED),
    }
}

/// Horizontal bar for a signed value in `[-full, full]`, centered at 0.
pub fn signed_bar(ui: &mut egui::Ui, value: f32, full: f32, width: f32, label: &str) {
    let h = 18.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let vis = ui.visuals();
    p.rect_filled(rect, 3.0, vis.extreme_bg_color);
    let frac = if full > 0.0 {
        (value / full).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let cx = rect.center().x;
    let x = cx + frac * rect.width() / 2.0;
    let bar = egui::Rect::from_x_y_ranges(cx.min(x)..=cx.max(x), rect.y_range());
    let color = if frac.abs() >= 0.999 {
        Color32::from_rgb(230, 80, 80)
    } else {
        Color32::from_rgb(70, 140, 220)
    };
    p.rect_filled(bar, 2.0, color);
    p.line_segment(
        [egui::pos2(cx, rect.top()), egui::pos2(cx, rect.bottom())],
        (1.0, vis.weak_text_color()),
    );
    p.text(
        rect.left_center() + egui::vec2(4.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(12.0),
        vis.text_color(),
    );
    resp.on_hover_text(format!("{value:.3} (full scale ±{full:.2})"));
}

/// Two-column grid row.
pub fn row(ui: &mut egui::Ui, name: &str, value: impl Into<egui::WidgetText>) {
    ui.label(name);
    ui.label(value);
    ui.end_row();
}
