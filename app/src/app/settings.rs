//! Wheel settings editor, driven by `ParamId` metadata.

use eframe::egui::{self, Color32, RichText};
use protocol::{ParamId, ParamKind, ParamValue, Settings};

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
        name = name.color(Color32::from_rgb(230, 170, 40));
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

impl App {
    pub(super) fn settings_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Wheel settings");
        if !self.connected() {
            ui.label("Not connected. You can still edit and save profiles offline on the Profiles screen.");
        }
        let device = self.device_settings;
        let diff = device.map(|d| changed(&d, &self.draft)).unwrap_or_default();
        let valid = self.draft.validate();

        ui.horizontal(|ui| {
            let can = self.connected() && valid.is_ok();
            if ui
                .add_enabled(can && !diff.is_empty(), egui::Button::new("Apply"))
                .on_hover_text("Send all settings to the device (RAM only)")
                .clicked()
            {
                self.apply_error = None;
                self.op(Op::SetSettings(self.draft));
            }
            if ui
                .add_enabled(self.connected() && !self.armed(), egui::Button::new("Save to flash"))
                .on_hover_text("Persist the device's current settings (disarm first). Apply edits before saving.")
                .clicked()
            {
                self.op(Op::SaveSettings);
            }
            if ui
                .add_enabled(self.connected(), egui::Button::new("Load defaults"))
                .on_hover_text("Reset the device's settings to firmware defaults (RAM only)")
                .clicked()
            {
                self.draft = device.unwrap_or_default();
                self.op(Op::LoadDefaults);
            }
            if ui
                .add_enabled(self.connected(), egui::Button::new("Reload"))
                .on_hover_text("Discard edits and read settings from the device")
                .clicked()
            {
                if let Some(d) = device {
                    self.draft = d;
                }
                self.op(Op::GetSettings);
            }
            if ui
                .add_enabled(!diff.is_empty(), egui::Button::new("Revert edits"))
                .clicked()
            {
                if let Some(d) = device {
                    self.draft = d;
                }
            }
        });
        if !diff.is_empty() {
            let names: Vec<_> = diff.iter().map(|p| p.name()).collect();
            ui.colored_label(
                Color32::from_rgb(230, 170, 40),
                format!("{} unapplied change(s): {}", diff.len(), names.join(", ")),
            );
        }
        if let Err(e) = valid {
            ui.colored_label(Color32::RED, format!("Invalid: {e}"));
        }
        if let Some(e) = &self.apply_error {
            ui.colored_label(Color32::RED, format!("Device rejected settings: {e}"));
        }
        if self.armed() {
            ui.weak("Note: the device may refuse some changes while armed.");
        }
        ui.add_space(6.0);

        for (group, title) in GROUPS {
            let open = *group != "motor";
            egui::CollapsingHeader::new(RichText::new(*title).strong())
                .default_open(open)
                .show(ui, |ui| {
                    if *group == "motor" {
                        ui.weak(
                            "Motor parameters are normally set by the Motor setup wizard. \
                             Changing encoder offset or direction by hand can make the motor run away.",
                        );
                    }
                    egui::Grid::new(("settings", *group))
                        .num_columns(3)
                        .striped(true)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            for id in params_in(group) {
                                param_editor(ui, &mut self.draft, id, device.as_ref());
                            }
                        });
                });
        }
    }
}
