//! Motor setup wizard: safety checklist → pole pairs → R/L → encoder →
//! results → recenter → save.

use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_phosphor::regular as icon;
use protocol::{CalibrationKind, DeviceState, ParamId};

use super::settings::param_editor;
use super::theme::pal;
use super::widgets::{card, help_button, notice, page_header, row, semibold, status_text, Notice};
use super::App;
use crate::worker::Op;

const STEPS: [&str; 8] = [
    "Safety checklist",
    "Motor basics",
    "Resistance & inductance",
    "Encoder calibration",
    "Results",
    "Recenter",
    "Save",
    "Anticogging (optional)",
];

/// Section keywords in `calibration.md` for each step.
const STEP_HELP: [&[&str]; 8] = [
    &["safety", "before", "prepar"],
    &["pole", "basic", "current limit"],
    &["resistance", "inductance"],
    &["encoder"],
    &["result", "check"],
    &["recenter", "center"],
    &["save", "flash"],
    &["anticogging", "cogging"],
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
    pub(super) step: usize,
    checks: [bool; CHECKLIST.len()],
    encoder_ack: bool,
    anticogging_ack: bool,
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
            let b = egui::Button::new(format!("{} {label}", icon::PLAY));
            if ui.add_enabled(ok, b).clicked() {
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
            status_text(ui, Notice::Warn, "Disarm the motor first.");
        }
        if let Some(s) = self.status {
            if s.faults.contains(protocol::FaultFlags::CALIBRATION_FAILED) {
                notice(
                    ui,
                    Notice::Error,
                    "Calibration failed. Check wiring, supply and encoder, clear faults and retry.",
                );
            } else if !s.faults.is_empty() {
                notice(
                    ui,
                    Notice::Error,
                    "Active faults: clear them on the Dashboard first.",
                );
            }
        }
    }

    pub(super) fn wizard_tab(&mut self, ui: &mut egui::Ui) {
        if page_header(
            ui,
            icon::MAGIC_WAND,
            "Motor setup wizard",
            "Calibrate a new motor step by step",
            Some("Calibration guide"),
        ) {
            self.open_help("calibration.md", &[]);
        }
        if !self.connected() {
            notice(ui, Notice::Info, "Connect a device first.");
            return;
        }
        let step = self.wizard.step;
        let p = pal(ui);
        // Stepper.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 8.0);
            for (i, name) in STEPS.iter().enumerate() {
                let (fill, fg, mark) = if i == step {
                    (p.accent, Color32::WHITE, format!("{}", i + 1))
                } else if i < step {
                    (p.ok.gamma_multiply(0.18), p.ok, icon::CHECK.to_owned())
                } else {
                    (Color32::TRANSPARENT, p.text_weak, format!("{}", i + 1))
                };
                let r = egui::Frame::new()
                    .fill(fill)
                    .stroke(Stroke::new(1.0, if i > step { p.border } else { fill }))
                    .corner_radius(CornerRadius::same(13))
                    .inner_margin(egui::Margin::symmetric(10, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(semibold(mark).size(12.5).color(fg));
                            ui.label(RichText::new(*name).size(13.0).color(fg));
                        });
                    })
                    .response
                    .interact(egui::Sense::click());
                let r = if i < step {
                    r.on_hover_text("Go back to this step")
                } else {
                    r
                };
                if r.clicked() && i <= step {
                    self.wizard.step = i;
                }
                if i + 1 < STEPS.len() {
                    ui.label(RichText::new(icon::CARET_RIGHT).color(p.text_weak));
                }
            }
        });
        ui.add_space(8.0);
        let device = self.device_settings;
        let m = device.map(|d| d.motor).unwrap_or_default();
        let mut can_next = true;
        let mut help = false;

        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    semibold(format!(
                        "Step {} of {}: {}",
                        step + 1,
                        STEPS.len(),
                        STEPS[step]
                    ))
                    .size(16.0)
                    .color(p.text_strong),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    help = help_button(ui, "Help for this step").clicked();
                });
            });
            ui.add_space(4.0);
            match step {
                0 => {
                    ui.label("Before the motor is powered, confirm:");
                    for (c, text) in self.wizard.checks.iter_mut().zip(CHECKLIST) {
                        ui.checkbox(c, text);
                    }
                    ui.add_space(6.0);
                    notice(
                    ui,
                    Notice::Info,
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
                    notice(
                        ui,
                        Notice::Warn,
                        "The motor WILL TURN during encoder calibration.",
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
                    self.calibration_controls(
                        ui,
                        CalibrationKind::Encoder,
                        "Calibrate encoder",
                        ack,
                    );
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
                        notice(
                        ui,
                        Notice::Warn,
                        "Resistance looks unusual for a hub motor (expected 0.01–2 Ω). Check the phase wiring.",
                    );
                    }
                    if m.pole_pairs != self.draft.motor.pole_pairs {
                        notice(ui, Notice::Warn, "Pole pairs differ from what you entered.");
                    }
                    if ui
                        .button(format!("{} Re-read", icon::ARROWS_CLOCKWISE))
                        .clicked()
                    {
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
                6 => {
                    ui.label(
                    "Save the calibration and settings to flash so they survive a power cycle. \
                     The motor must be disarmed.",
                );
                    if ui
                        .add_enabled(
                            !self.armed(),
                            egui::Button::new(format!("{} Save to flash", icon::FLOPPY_DISK)),
                        )
                        .clicked()
                    {
                        self.op(Op::SaveSettings);
                    }
                    ui.add_space(6.0);
                    ui.label(
                    "Then arm the wheel on the Dashboard and tune it on the Wheel settings screen.",
                );
                    ui.weak("Optionally continue with the anticogging calibration.");
                }
                _ => {
                    ui.label(
                        "Anticogging measures the motor's cogging torque (the notchy feel of a \
                     hub motor) and compensates it, for smoother force feedback. This step is \
                     optional.",
                    );
                    notice(
                        ui,
                        Notice::Warn,
                        "Takes about 3–4 minutes. The wheel slowly turns one full revolution in \
                     each direction: it must be free to turn, and nobody may touch it during \
                     the run. The result is kept in RAM only (not saved to flash yet), so \
                     repeat it after a power cycle.",
                    );
                    ui.checkbox(
                        &mut self.wizard.anticogging_ack,
                        "The wheel is free to turn and nobody will touch it for the next minutes.",
                    );
                    let ack = self.wizard.anticogging_ack && m.calibrated;
                    self.calibration_controls(
                        ui,
                        CalibrationKind::Anticogging,
                        "Run anticogging calibration",
                        ack,
                    );
                    if !m.calibrated {
                        ui.weak("Needs a calibrated encoder (step 4).");
                    }
                    can_next = false;
                }
            }
        });
        if help {
            self.open_help("calibration.md", STEP_HELP[step]);
        }

        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    step > 0,
                    egui::Button::new(format!("{} Back", icon::CARET_LEFT)),
                )
                .clicked()
            {
                self.wizard.step -= 1;
            }
            if step + 1 < STEPS.len()
                && ui
                    .add_enabled(
                        can_next,
                        egui::Button::new(
                            RichText::new(format!("Next {}", icon::CARET_RIGHT)).color(
                                if can_next {
                                    Color32::WHITE
                                } else {
                                    p.text_weak
                                },
                            ),
                        )
                        .fill(if can_next { p.accent } else { p.card }),
                    )
                    .clicked()
            {
                self.wizard.step += 1;
            }
            if step == STEPS.len() - 1
                && ui
                    .button(format!("{} Restart", icon::ARROW_COUNTER_CLOCKWISE))
                    .clicked()
            {
                self.wizard = Wizard::default();
            }
        });
    }
}
