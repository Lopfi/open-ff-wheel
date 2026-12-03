//! Dashboard: live status, faults, arm/disarm.

use eframe::egui::{self, Color32, RichText};
use egui_plot::{Legend, Line, Plot, PlotPoints};
use protocol::FaultFlags;

use super::widgets::{row, signed_bar, state_text};
use super::App;
use crate::worker::Op;

impl App {
    pub(super) fn dashboard_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Dashboard");
        if !self.connected() {
            ui.label("Connect a device (or start the demo) on the Connection screen.");
            return;
        }
        let Some(s) = self.status else {
            ui.spinner();
            ui.label("Waiting for status…");
            return;
        };

        let (state, color) = state_text(&s);
        ui.horizontal(|ui| {
            ui.label(RichText::new(state).size(28.0).strong().color(color));
            ui.add_space(20.0);
            let armed = RichText::new(if s.armed {
                "MOTOR ARMED"
            } else {
                "motor disarmed"
            })
            .size(18.0);
            ui.label(if s.armed {
                armed.color(Color32::from_rgb(255, 140, 0)).strong()
            } else {
                armed.weak()
            });
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let can_arm = !s.armed && s.faults.is_empty();
            if ui
                .add_enabled(can_arm, egui::Button::new(RichText::new("Arm").size(18.0)))
                .on_hover_text("Enable motor output. Keep hands clear of the wheel.")
                .clicked()
            {
                self.op(Op::Arm);
            }
            if ui
                .add(egui::Button::new(RichText::new("Disarm").size(18.0)))
                .clicked()
            {
                self.op(Op::Disarm);
            }
            if ui
                .add_enabled(
                    !s.faults.is_empty(),
                    egui::Button::new(RichText::new("Clear faults").size(18.0)),
                )
                .clicked()
            {
                self.op(Op::ClearFaults);
            }
        });
        ui.add_space(10.0);

        let settings = self.device_settings.unwrap_or_default();
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            egui::Grid::new("status")
                .num_columns(2)
                .striped(true)
                .show(ui, |ui| {
                    row(ui, "Bus voltage", format!("{:.2} V", s.vbus_v));
                    row(ui, "FET temperature", format!("{:.1} °C", s.fet_temp_c));
                    row(
                        ui,
                        "Motor temperature",
                        s.motor_temp_c.map_or("—".into(), |t| format!("{t:.1} °C")),
                    );
                    row(ui, "Position", format!("{:+.2}°", s.position_deg));
                    row(ui, "Velocity", format!("{:+.1} °/s", s.velocity_deg_s));
                    row(ui, "Torque command", format!("{:+.3} N·m", s.torque_nm));
                    row(ui, "iq", format!("{:+.2} A", s.iq_a));
                    row(
                        ui,
                        "Uptime",
                        format!("{:.1} s", s.uptime_ms as f64 / 1000.0),
                    );
                });

            let ui = &mut cols[1];
            ui.label(RichText::new("Faults").strong());
            if s.faults.is_empty() {
                ui.colored_label(Color32::from_rgb(80, 180, 80), "none");
            } else {
                for name in s.faults.names() {
                    ui.colored_label(Color32::RED, format!("● {name}"));
                }
            }
            if s.faults.contains(FaultFlags::NOT_CALIBRATED) || !settings.motor.calibrated {
                ui.add_space(4.0);
                ui.colored_label(
                    Color32::YELLOW,
                    "Motor not calibrated: run the Motor setup wizard before arming.",
                );
            }
            ui.add_space(8.0);
            let w = ui.available_width().min(360.0);
            let half = settings.wheel.rotation_range_deg / 2.0;
            signed_bar(
                ui,
                s.position_deg,
                half,
                w,
                &format!("position {:+.0}°", s.position_deg),
            );
            ui.add_space(2.0);
            signed_bar(
                ui,
                s.torque_nm,
                settings.wheel.max_torque_nm,
                w,
                &format!("torque {:+.2} N·m", s.torque_nm),
            );
            ui.add_space(2.0);
            let tmax = settings.safety.fet_temp_max_c;
            signed_bar(
                ui,
                s.fet_temp_c,
                tmax,
                w,
                &format!("FET {:.0} / {tmax:.0} °C", s.fet_temp_c),
            );
        });

        ui.add_space(10.0);
        ui.label(RichText::new("Last 20 s").strong());
        let pos: PlotPoints = self
            .status_hist
            .iter()
            .map(|(t, s)| [*t, s.position_deg as f64])
            .collect();
        let torque: PlotPoints = self
            .status_hist
            .iter()
            .map(|(t, s)| [*t, s.torque_nm as f64 * 10.0])
            .collect();
        Plot::new("dash_hist")
            .height(200.0)
            .legend(Legend::default())
            .allow_scroll(false)
            .allow_drag(false)
            .allow_zoom(false)
            .show(ui, |p| {
                p.line(Line::new("position (°)", pos));
                p.line(Line::new("torque ×10 (N·m)", torque));
            });
    }
}
