//! Wheel settings editor, driven by `ParamId` metadata.

use eframe::egui::{self, Color32, RichText};
use egui_phosphor::regular as icon;
use protocol::{ParamId, ParamKind, ParamValue, Settings};

use super::theme::pal;
use super::widgets::{card, help_button, notice, page_header, semibold, Notice};
use super::App;
use crate::settings_edit::{changed, params_in, set_unchecked, short_name, GROUPS};
use crate::worker::Op;

/// Draw an editor for one parameter. Returns `true` if the value changed.
pub(super) fn param_editor(
    ui: &mut egui::Ui,
    s: &mut Settings,
    id: ParamId,
    device: Option<&Settings>,
) -> bool {
    let info = id.info();
    let modified = device.is_some_and(|d| d.get(id) != s.get(id));
    let mut name = RichText::new(short_name(id));
    if modified {
        name = name.color(pal(ui).warn).strong();
    }
    let tip = match info.kind {
        ParamKind::Bool => format!("{}\n{}", info.name, info.description),
        _ => format!(
            "{}\n{}\nRange: {} … {}{}",
            info.name,
            info.description,
            info.min,
            info.max,
            device.map_or(String::new(), |d| format!("\nDevice: {}", d.get(id)))
        ),
    };
    ui.label(name).on_hover_text(&tip);
    let old = s.get(id);
    let new = match old {
        ParamValue::Bool(mut b) => {
            ui.checkbox(&mut b, "").on_hover_text(&tip);
            ParamValue::Bool(b)
        }
        ParamValue::U32(mut x) => {
            let w = egui::DragValue::new(&mut x)
                .range(info.min as u32..=info.max as u32)
                .speed(((info.max - info.min) / 300.0).max(0.2));
            ui.add(w).on_hover_text(&tip);
            ParamValue::U32(x)
        }
        ParamValue::F32(mut x) => {
            let span = info.max - info.min;
            let r = if span <= 2.0 {
                ui.add(egui::Slider::new(&mut x, info.min..=info.max).max_decimals(3))
            } else {
                let decimals = if info.max <= 0.1 {
                    7
                } else if span <= 20.0 {
                    3
                } else {
                    1
                };
                ui.add(
                    egui::DragValue::new(&mut x)
                        .range(info.min..=info.max)
                        .speed(span as f64 / 1000.0)
                        .max_decimals(decimals),
                )
            };
            r.on_hover_text(&tip);
            ParamValue::F32(x)
        }
    };
    ui.weak(info.description);
    ui.end_row();
    if new != old && set_unchecked(s, id, new).is_ok() {
        return true;
    }
    false
}

/// Help sections per settings group (keywords for `docs::find_section`).
fn group_help(group: &str) -> &'static [&'static str] {
    match group {
        "wheel" => &["wheel"],
        "ffb" => &["force feedback", "ffb"],
        "safety" => &["safety"],
        "brake" => &["brake"],
        "motor" => &["motor"],
        _ => &[],
    }
}

fn group_icon(group: &str) -> &'static str {
    match group {
        "wheel" => icon::STEERING_WHEEL,
        "ffb" => icon::WAVE_SINE,
        "safety" => icon::SHIELD_CHECK,
        "brake" => icon::LIGHTNING,
        "motor" => icon::ENGINE,
        _ => icon::SLIDERS_HORIZONTAL,
    }
}

impl App {
    pub(super) fn settings_tab(&mut self, ui: &mut egui::Ui) {
        if page_header(
            ui,
            icon::SLIDERS_HORIZONTAL,
            "Wheel settings",
            "Edit locally, Apply to send to the device, Save to keep them after a power cycle",
            Some("Settings reference"),
        ) {
            self.open_help("settings-reference.md", &[]);
        }
        if !self.connected() {
            notice(
                ui,
                Notice::Info,
                "Not connected. You can still edit and save profiles offline on the Profiles screen.",
            );
            ui.add_space(6.0);
        }
        let device = self.device_settings;
        let diff = device.map(|d| changed(&d, &self.draft)).unwrap_or_default();
        let valid = self.draft.validate();
        let p = pal(ui);

        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let can = self.connected() && valid.is_ok();
                let apply_txt = RichText::new(format!("{} Apply", icon::UPLOAD_SIMPLE));
                let apply = if can && !diff.is_empty() {
                    egui::Button::new(apply_txt.color(Color32::WHITE)).fill(p.accent)
                } else {
                    egui::Button::new(apply_txt)
                };
                if ui
                    .add_enabled(can && !diff.is_empty(), apply)
                    .on_hover_text("Send all settings to the device (RAM only)")
                    .clicked()
                {
                    self.apply_error = None;
                    self.op(Op::SetSettings(self.draft));
                }
                if ui
                    .add_enabled(
                        self.connected() && !self.armed(),
                        egui::Button::new(format!("{} Save to flash", icon::FLOPPY_DISK)),
                    )
                    .on_hover_text("Persist the device's current settings (disarm first). Apply edits before saving.")
                    .clicked()
                {
                    self.op(Op::SaveSettings);
                }
                ui.separator();
                if ui
                    .add_enabled(
                        self.connected(),
                        egui::Button::new(format!("{} Load defaults", icon::ARROW_COUNTER_CLOCKWISE)),
                    )
                    .on_hover_text("Reset the device's settings to firmware defaults (RAM only)")
                    .clicked()
                {
                    self.draft = device.unwrap_or_default();
                    self.op(Op::LoadDefaults);
                }
                if ui
                    .add_enabled(
                        self.connected(),
                        egui::Button::new(format!("{} Reload", icon::ARROWS_CLOCKWISE)),
                    )
                    .on_hover_text("Discard edits and read settings from the device")
                    .clicked()
                {
                    if let Some(d) = device {
                        self.draft = d;
                    }
                    self.op(Op::GetSettings);
                }
                if ui
                    .add_enabled(
                        !diff.is_empty(),
                        egui::Button::new(format!("{} Revert edits", icon::ARROW_U_UP_LEFT)),
                    )
                    .on_hover_text("Throw away unapplied edits")
                    .clicked()
                {
                    if let Some(d) = device {
                        self.draft = d;
                    }
                }
            });
            if !diff.is_empty() {
                let names: Vec<_> = diff.iter().map(|p| p.name()).collect();
                notice(
                    ui,
                    Notice::Warn,
                    format!("{} unapplied change(s): {}", diff.len(), names.join(", ")),
                );
            }
            if let Err(e) = valid {
                notice(ui, Notice::Error, format!("Invalid: {e}"));
            }
            if let Some(e) = &self.apply_error {
                notice(ui, Notice::Error, format!("Device rejected settings: {e}"));
            }
            if self.armed() {
                notice(
                    ui,
                    Notice::Info,
                    "Note: the device may refuse some changes while armed.",
                );
            }
        });
        ui.add_space(8.0);

        let mut help: Option<&'static str> = None;
        for (group, title) in GROUPS {
            let open = *group != "motor";
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                let id = ui.make_persistent_id(("settings_group", *group));
                egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    id,
                    open,
                )
                .show_header(ui, |ui| {
                    ui.label(RichText::new(group_icon(group)).size(16.0).color(p.accent));
                    ui.label(semibold(*title).size(14.5).color(p.text_strong));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if help_button(ui, &format!("{title} settings in the reference"))
                            .clicked()
                        {
                            help = Some(group);
                        }
                    });
                })
                .body(|ui| {
                    if *group == "motor" {
                        notice(
                            ui,
                            Notice::Warn,
                            "Motor parameters are normally set by the Motor setup wizard. \
                             Changing encoder offset or direction by hand can make the motor run away.",
                        );
                    }
                    egui::Grid::new(("settings", *group))
                        .num_columns(3)
                        .striped(true)
                        .spacing([14.0, 6.0])
                        .show(ui, |ui| {
                            for id in params_in(group) {
                                param_editor(ui, &mut self.draft, id, device.as_ref());
                            }
                        });
                });
            });
            ui.add_space(8.0);
        }
        if let Some(g) = help {
            self.open_help("settings-reference.md", group_help(g));
        }
    }
}
