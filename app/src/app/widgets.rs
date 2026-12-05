//! Small shared widgets: cards, tiles, badges, notices, bars.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, RichText, Stroke};
use egui_phosphor::regular as icon;
use protocol::{DeviceState, Status};

use super::theme::{pal, Palette, CARD_RADIUS, SEMIBOLD};

/// Semibold text.
pub fn semibold(text: impl Into<String>) -> RichText {
    RichText::new(text).family(FontFamily::Name(SEMIBOLD.into()))
}

/// Rounded card for a group of related values/controls.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> egui::InnerResponse<R> {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::same(14))
        .show(ui, add)
}

/// Card with an icon + title line.
pub fn card_titled<R>(
    ui: &mut egui::Ui,
    icon: &str,
    title: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    card(ui, |ui| {
        card_title(ui, icon, title);
        add(ui)
    })
}

/// Title line inside a card.
pub fn card_title(ui: &mut egui::Ui, icon: &str, title: &str) {
    let p = pal(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).size(16.0).color(p.accent));
        ui.label(semibold(title).size(14.5).color(p.text_strong));
    });
    ui.add_space(4.0);
}

/// Screen title with icon, optional subtitle and an optional "?" help
/// button. Returns `true` if help was clicked.
pub fn page_header(
    ui: &mut egui::Ui,
    icon: &str,
    title: &str,
    subtitle: &str,
    help: Option<&str>,
) -> bool {
    let p = pal(ui);
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon).size(24.0).color(p.accent));
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(semibold(title).size(21.0).color(p.text_strong));
            if !subtitle.is_empty() {
                ui.label(RichText::new(subtitle).color(p.text_weak));
            }
        });
        if let Some(tip) = help {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                clicked = help_button(ui, tip).clicked();
            });
        }
    });
    ui.add_space(8.0);
    clicked
}

/// Round "?" button that opens the relevant documentation.
pub fn help_button(ui: &mut egui::Ui, tip: &str) -> egui::Response {
    let p = pal(ui);
    ui.add(
        egui::Button::new(RichText::new(icon::QUESTION).size(15.0).color(p.accent))
            .fill(p.accent.gamma_multiply(0.12))
            .corner_radius(CornerRadius::same(13))
            .min_size(egui::vec2(26.0, 26.0)),
    )
    .on_hover_text(format!("{} {tip}", icon::BOOK_OPEN))
}

/// Small rounded label with a tinted background.
pub fn pill(ui: &mut egui::Ui, text: impl Into<String>, color: Color32) -> egui::Response {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(9, 2))
        .show(ui, |ui| {
            ui.label(semibold(text).size(12.5).color(color));
        })
        .response
}

/// Colored device state pill.
pub fn state_badge(ui: &mut egui::Ui, s: &Status) -> egui::Response {
    let (text, color) = state_text(s, &pal(ui));
    pill(ui, format!("{} {text}", state_icon(s.state)), color)
}

/// State name and color.
pub fn state_text(s: &Status, p: &Palette) -> (String, Color32) {
    match s.state {
        DeviceState::Boot => ("BOOT".into(), p.text_weak),
        DeviceState::Idle => ("IDLE".into(), p.accent),
        DeviceState::Calibrating(k) => (format!("CALIBRATING ({k:?})"), p.warn),
        DeviceState::Armed => ("ARMED".into(), p.armed),
        DeviceState::Fault => ("FAULT".into(), p.danger),
    }
}

/// Icon for a device state.
pub fn state_icon(s: DeviceState) -> &'static str {
    match s {
        DeviceState::Boot => icon::CIRCLE_DASHED,
        DeviceState::Idle => icon::PAUSE,
        DeviceState::Calibrating(_) => icon::CROSSHAIR,
        DeviceState::Armed => icon::LIGHTNING,
        DeviceState::Fault => icon::WARNING_OCTAGON,
    }
}

/// Kind of a [`notice`].
#[derive(Clone, Copy)]
pub enum Notice {
    Info,
    Ok,
    Warn,
    Error,
}

/// Tinted callout with an icon, for warnings and status messages.
pub fn notice(ui: &mut egui::Ui, kind: Notice, text: impl Into<String>) {
    let p = pal(ui);
    let (ic, color) = match kind {
        Notice::Info => (icon::INFO, p.accent),
        Notice::Ok => (icon::CHECK_CIRCLE, p.ok),
        Notice::Warn => (icon::WARNING, p.warn),
        Notice::Error => (icon::WARNING_OCTAGON, p.danger),
    };
    egui::Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(ic).size(16.0).color(color));
                ui.add(egui::Label::new(RichText::new(text).color(p.text)).wrap());
            });
        });
}

/// Inline colored text with an icon (shorter than a [`notice`]).
pub fn status_text(ui: &mut egui::Ui, kind: Notice, text: impl Into<String>) -> egui::Response {
    let p = pal(ui);
    let (ic, color) = match kind {
        Notice::Info => (icon::INFO, p.accent),
        Notice::Ok => (icon::CHECK_CIRCLE, p.ok),
        Notice::Warn => (icon::WARNING, p.warn),
        Notice::Error => (icon::WARNING_OCTAGON, p.danger),
    };
    ui.colored_label(color, format!("{ic} {}", text.into()))
}

/// Dashboard tile: small label, big value, unit.
pub fn stat_tile(
    ui: &mut egui::Ui,
    width: f32,
    ic: &str,
    label: &str,
    value: &str,
    unit: &str,
    tip: &str,
) {
    let p = pal(ui);
    let r = egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(width - 30.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(ic).size(13.0).color(p.text_weak));
                    ui.label(RichText::new(label).size(12.5).color(p.text_weak));
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(semibold(value).size(28.0).color(p.text_strong));
                    ui.label(RichText::new(unit).size(14.0).color(p.text_weak));
                });
            });
        });
    r.response.on_hover_text(tip);
}

/// Horizontal bar for a signed value in `[-full, full]`, centered at 0.
pub fn signed_bar(ui: &mut egui::Ui, value: f32, full: f32, width: f32, label: &str) {
    let p = pal(ui);
    let h = 20.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 5.0, p.well);
    painter.rect_stroke(
        rect,
        5.0,
        Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
    let frac = if full > 0.0 {
        (value / full).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    let cx = rect.center().x;
    let x = cx + frac * rect.width() / 2.0;
    let bar = egui::Rect::from_x_y_ranges(cx.min(x)..=cx.max(x), rect.shrink(3.0).y_range());
    let color = if frac.abs() >= 0.999 {
        p.danger
    } else {
        p.accent
    };
    painter.rect_filled(bar, 3.0, color.gamma_multiply(0.85));
    painter.line_segment(
        [
            egui::pos2(cx, rect.top() + 2.0),
            egui::pos2(cx, rect.bottom() - 2.0),
        ],
        (1.0, p.text_weak.gamma_multiply(0.7)),
    );
    painter.text(
        rect.left_center() + egui::vec2(8.0, 0.0),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(12.0),
        p.text,
    );
    resp.on_hover_text(format!("{value:.3} (full scale ±{full:.2})"));
}

/// Two-column grid row.
pub fn row(ui: &mut egui::Ui, name: &str, value: impl Into<egui::WidgetText>) {
    ui.label(RichText::new(name).color(pal(ui).text_weak));
    ui.label(value);
    ui.end_row();
}
