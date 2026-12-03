//! Motor setup wizard: safety checklist → pole pairs → R/L → encoder →
//! results → recenter → save.

use eframe::egui::{self, Color32, RichText};
use protocol::{CalibrationKind, DeviceState, ParamId};

use super::settings::param_editor;
use super::widgets::row;
use super::App;
use crate::worker::Op;

const STEPS: [&str; 7] = [
    "Safety checklist",
    "Motor basics",
    "Resistance & inductance",
    "Encoder calibration",
    "Results",
    "Recenter",
    "Save",
];

const CHECKLIST: [&str; 4] = [
    "The brake resistor that came with the board is connected.",
    "The supply is current-limited (bench supply at 2–3 A) or I accept the risk.",
    "The wheel/motor is free to turn and nothing (cables, hands, tools) is in the way.",
    "I can reach the E-STOP button (or press Esc / Space) at any time.",
];

/// Wizard state.
#[derive(Default)]
pub(super) struct Wizard {
    step: usize,
    checks: [bool; CHECKLIST.len()],
    encoder_ack: bool,
}

impl App {
    fn calibrating(&self) -> Option<CalibrationKind> {
        match self.status.map(|s| s.state) {
            Some(DeviceState::Calibrating(k)) => Some(k),
            _ => None,
        }
    }

    fn calibration_controls(
        &mut self,
        ui: &mut egui::Ui,
        kind: CalibrationKind,
        label: &str,
        enabled: bool,
    ) {
        let busy = self.calibration.is_some() || self.calibrating().is_some();
        ui.horizontal(|ui| {
            let ok = enabled && self.connected() && !self.armed() && !busy;
            if ui.add_enabled(ok, egui::Button::new(label)).clicked() {
                self.op(Op::Calibrate(kind));
            }
            if let Some(k) = self.calibrating() {
                ui.spinner();
                ui.label(format!("Running {k:?} calibration…"));
            } else if self.calibration.is_some() {
                ui.spinner();
                ui.label("Starting…");
            }
        });
        if self.armed() {
            ui.colored_label(Color32::YELLOW, "Disarm the motor first.");
        }
        if let Some(s) = self.status {
            if s.faults.contains(protocol::FaultFlags::CALIBRATION_FAILED) {
                ui.colored_label(
                    Color32::RED,
                    "Calibration failed. Check wiring, supply and encoder, clear faults and retry.",
                );
            } else if !s.faults.is_empty() {
                ui.colored_label(
                    Color32::RED,
                    "Active faults: clear them on the Dashboard first.",
                );
            }
        }
    }

    pub(super) fn wizard_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Motor setup wizard");
        if !self.connected() {
            ui.label("Connect a device first.");
            return;
        }
        let step = self.wizard.step;
        ui.horizontal_wrapped(|ui| {
            for (i, name) in STEPS.iter().enumerate() {
                let t = RichText::new(format!("{}. {name}", i + 1));
                let t = if i == step {
                    t.strong().underline()
                } else if i < step {
                    t.color(Color32::from_rgb(80, 180, 80))
                } else {
                    t.weak()
                };
                if ui
                    .add(egui::Label::new(t).sense(egui::Sense::click()))
                    .clicked()
                    && i <= step
                {
                    self.wizard.step = i;
                }
                if i + 1 < STEPS.len() {
                    ui.label("›");
                }
            }
        });
        ui.separator();
        let device = self.device_settings;
        let m = device.map(|d| d.motor).unwrap_or_default();
        let mut can_next = true;

        match step {
            0 => {
                ui.label("Before the motor is powered, confirm:");
                for (c, text) in self.wizard.checks.iter_mut().zip(CHECKLIST) {
                    ui.checkbox(c, text);
                }
                ui.add_space(6.0);
                ui.weak(
                    "Without a brake resistor, energy fed back by the motor (e.g. a fast spin) \
                     raises the bus voltage and can destroy the board.",
                );
                can_next = self.wizard.checks.iter().all(|&c| c);
            }
            1 => {
                ui.label(
                    "Enter the motor's pole pairs (count the magnets and divide by 2; most \
                     hoverboard hub motors have 15) and a safe current limit. The encoder \
                     calibration verifies the pole pair count.",
                );
                egui::Grid::new("wiz_basics").num_columns(3).show(ui, |ui| {
                    for id in [ParamId::MotorPolePairs, ParamId::MotorCurrentLimit] {
                        param_editor(ui, &mut self.draft, id, device.as_ref());
                    }
                });
                let dirty = device.is_some_and(|d| {
                    d.motor.pole_pairs != self.draft.motor.pole_pairs
                        || d.motor.current_limit_a != self.draft.motor.current_limit_a
                });
                if ui.add_enabled(dirty, egui::Button::new("Apply")).clicked() {
                    if let Some(mut s) = device {
                        s.motor.pole_pairs = self.draft.motor.pole_pairs;
                        s.motor.current_limit_a = self.draft.motor.current_limit_a;
                        self.op(Op::SetSettings(s));
                    }
                }
                can_next = !dirty;
                if dirty {
                    ui.weak("Apply the values to continue.");
                }
            }
            2 => {
                ui.label(
                    "Measures phase resistance and inductance by injecting small currents. \
                     The motor should not turn noticeably, but it may hum or click.",
                );
                self.calibration_controls(
                    ui,
                    CalibrationKind::Resistance,
                    "Measure resistance",
                    true,
                );
                self.calibration_controls(
                    ui,
                    CalibrationKind::Inductance,
                    "Measure inductance",
                    true,
                );
                egui::Grid::new("wiz_rl").num_columns(2).show(ui, |ui| {
                    row(ui, "Resistance", format!("{:.4} Ω", m.resistance_ohm));
                    row(ui, "Inductance", format!("{:.1} µH", m.inductance_h * 1e6));
                });
                can_next = self.calibration.is_none() && self.calibrating().is_none();
            }
            3 => {
                ui.colored_label(
                    Color32::from_rgb(255, 140, 0),
                    RichText::new("⚠ The motor WILL TURN during encoder calibration.")
                        .strong()
                        .size(16.0),
                );
                ui.label(
                    "It slowly rotates through at least one electrical revolution in both \
                     directions to find the encoder offset, counting direction and pole pairs. \
                     Remove anything attached that cannot spin freely and keep hands off.",
                );
                ui.checkbox(
                    &mut self.wizard.encoder_ack,
                    "The wheel is free to turn and clear of people.",
                );
                let ack = self.wizard.encoder_ack;
                self.calibration_controls(ui, CalibrationKind::Encoder, "Calibrate encoder", ack);
                can_next =
                    m.calibrated && self.calibration.is_none() && self.calibrating().is_none();
                if !m.calibrated {
                    ui.weak("Continue once the calibration succeeded.");
                }
            }
            4 => {
                ui.label("Calibration results (from the device):");
                egui::Grid::new("wiz_res")
                    .num_columns(2)
                    .striped(true)
                    .show(ui, |ui| {
                        row(ui, "Pole pairs", m.pole_pairs.to_string());
                        row(ui, "Resistance", format!("{:.4} Ω", m.resistance_ohm));
                        row(ui, "Inductance", format!("{:.1} µH", m.inductance_h * 1e6));
                        row(
                            ui,
                            "Encoder offset",
                            format!("{:.4} rad", m.encoder_offset_rad),
                        );
                        row(
                            ui,
                            "Direction",
                            if m.direction_inverted {
                                "inverted"
                            } else {
                                "normal"
                            },
                        );
                        row(ui, "Calibrated", if m.calibrated { "yes" } else { "NO" });
                    });
                if !(0.01..=2.0).contains(&m.resistance_ohm) {
                    ui.colored_label(
                        Color32::YELLOW,
                        "Resistance looks unusual for a hub motor (expected 0.01–2 Ω). Check the phase wiring.",
                    );
                }
                if m.pole_pairs != self.draft.motor.pole_pairs {
                    ui.colored_label(Color32::YELLOW, "Pole pairs differ from what you entered.");
                }
                if ui.button("Re-read").clicked() {
                    self.op(Op::GetSettings);
                }
                can_next = m.calibrated;
            }
            5 => {
                ui.label("Turn the wheel to its straight-ahead position, then click Recenter.");
                if let Some(s) = self.status {
                    ui.label(format!("Current position: {:+.2}°", s.position_deg));
                }
                if ui
                    .add_enabled(self.connected(), egui::Button::new("Recenter"))
                    .clicked()
                {
                    self.op(Op::Recenter);
                }
            }
            _ => {
                ui.label(
                    "Save the calibration and settings to flash so they survive a power cycle. \
                     The motor must be disarmed.",
                );
                if ui
                    .add_enabled(!self.armed(), egui::Button::new("Save to flash"))
                    .clicked()
                {
                    self.op(Op::SaveSettings);
                }
                ui.add_space(6.0);
                ui.label(
                    "Then arm the wheel on the Dashboard and tune it on the Wheel settings screen.",
                );
                can_next = false;
            }
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(step > 0, egui::Button::new("◀ Back"))
                .clicked()
            {
                self.wizard.step -= 1;
            }
            if step + 1 < STEPS.len()
                && ui
                    .add_enabled(can_next, egui::Button::new("Next ▶"))
                    .clicked()
            {
                self.wizard.step += 1;
            }
            if step == STEPS.len() - 1 && ui.button("Restart").clicked() {
                self.wizard = Wizard::default();
            }
        });
    }
}
