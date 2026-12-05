//! Dashboard: live status, faults, arm/disarm.

use eframe::egui::{self, RichText};
use egui_phosphor::regular as icon;
use egui_plot::{Legend, Line, Plot, PlotPoints};
use protocol::FaultFlags;

use super::theme::pal;
use super::widgets::{
    card, card_titled, notice, page_header, semibold, signed_bar, stat_tile, state_icon,
    state_text, Notice,
};
use super::App;
use crate::worker::Op;

impl App {
    pub(super) fn dashboard_tab(&mut self, ui: &mut egui::Ui) {
        page_header(
            ui,
            icon::GAUGE,
            "Dashboard",
            "Live status of the connected wheel",
            None,
        );
        if !self.connected() {
            notice(
                ui,
                Notice::Info,
                "Connect a device (or start the demo) on the Connection screen.",
            );
            return;
        }
        let Some(s) = self.status else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Waiting for status…");
            });
            return;
        };
        let p = pal(ui);

        // State + arming.
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (state, color) = state_text(&s, &p);
                ui.label(RichText::new(state_icon(s.state)).size(30.0).color(color));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(semibold(state).size(26.0).color(color));
                    let armed = if s.armed {
                        RichText::new("MOTOR ARMED · torque output live")
                            .color(p.armed)
                            .strong()
                    } else {
                        RichText::new("motor disarmed").color(p.text_weak)
                    };
                    ui.label(armed);
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let big = |t: String| RichText::new(t).size(16.0);
                    if ui
                        .add_enabled(
                            !s.faults.is_empty(),
                            egui::Button::new(big(format!("{} Clear faults", icon::BROOM)))
                                .min_size(egui::vec2(0.0, 36.0)),
                        )
                        .on_hover_text("Clear latched faults (the cause must be gone)")
                        .clicked()
                    {
                        self.op(Op::ClearFaults);
                    }
                    if ui
                        .add(
                            egui::Button::new(big(format!("{} Disarm", icon::STOP)))
                                .min_size(egui::vec2(0.0, 36.0)),
                        )
                        .on_hover_text("Disable motor output")
                        .clicked()
                    {
                        self.op(Op::Disarm);
                    }
                    let can_arm = !s.armed && s.faults.is_empty();
                    let arm = egui::Button::new(big(format!("{} Arm", icon::LIGHTNING)).color(
                        if can_arm {
                            egui::Color32::WHITE
                        } else {
                            p.text_weak
                        },
                    ))
                    .fill(if can_arm { p.armed } else { p.card })
                    .min_size(egui::vec2(90.0, 36.0));
                    if ui
                        .add_enabled(can_arm, arm)
                        .on_hover_text("Enable motor output. Keep hands clear of the wheel.")
                        .clicked()
                    {
                        self.op(Op::Arm);
                    }
                });
            });
        });
        ui.add_space(10.0);

        // Big numbers.
        let settings = self.device_settings.unwrap_or_default();
        let gap = 10.0;
        let per_row = ((ui.available_width() + gap) / (190.0 + gap))
            .floor()
            .max(1.0);
        let w = ((ui.available_width() + gap) / per_row - gap).floor();
        let tiles: [(&str, &str, String, &str, &str); 8] = [
            (
                icon::LIGHTNING,
                "Bus voltage",
                format!("{:.2}", s.vbus_v),
                "V",
                "DC supply voltage",
            ),
            (
                icon::THERMOMETER,
                "FET temperature",
                format!("{:.1}", s.fet_temp_c),
                "°C",
                "Power stage temperature",
            ),
            (
                icon::THERMOMETER_HOT,
                "Motor temperature",
                s.motor_temp_c.map_or("—".into(), |t| format!("{t:.1}")),
                "°C",
                "Motor winding temperature (if a sensor is fitted)",
            ),
            (
                icon::TIMER,
                "Uptime",
                format!("{:.1}", s.uptime_ms as f64 / 1000.0),
                "s",
                "Time since the device booted",
            ),
            (
                icon::ARROWS_LEFT_RIGHT,
                "Position",
                format!("{:+.2}", s.position_deg),
                "°",
                "Wheel angle relative to center",
            ),
            (
                icon::SPEEDOMETER,
                "Velocity",
                format!("{:+.1}", s.velocity_deg_s),
                "°/s",
                "Wheel angular velocity",
            ),
            (
                icon::GAUGE,
                "Torque command",
                format!("{:+.3}", s.torque_nm),
                "N·m",
                "Torque requested from the motor",
            ),
            (
                icon::WAVE_SINE,
                "iq",
                format!("{:+.2}", s.iq_a),
                "A",
                "Measured torque-producing (q-axis) current",
            ),
        ];
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
            for (ic, label, value, unit, tip) in &tiles {
                stat_tile(ui, w, ic, label, value, unit, tip);
            }
        });
        ui.add_space(10.0);

        ui.columns(2, |cols| {
            card_titled(&mut cols[0], icon::WARNING, "Faults", |ui| {
                ui.set_width(ui.available_width());
                if s.faults.is_empty() {
                    notice(ui, Notice::Ok, "No active faults");
                } else {
                    for name in s.faults.names() {
                        notice(ui, Notice::Error, name);
                    }
                }
                if s.faults.contains(FaultFlags::NOT_CALIBRATED) || !settings.motor.calibrated {
                    ui.add_space(4.0);
                    notice(
                        ui,
                        Notice::Warn,
                        "Motor not calibrated: run the Motor setup wizard before arming.",
                    );
                }
            });

            card_titled(&mut cols[1], icon::CHART_BAR_HORIZONTAL, "Load", |ui| {
                let w = ui.available_width();
                ui.set_width(w);
                let half = settings.wheel.rotation_range_deg / 2.0;
                signed_bar(
                    ui,
                    s.position_deg,
                    half,
                    w,
                    &format!("position {:+.0}°", s.position_deg),
                );
                signed_bar(
                    ui,
                    s.torque_nm,
                    settings.wheel.max_torque_nm,
                    w,
                    &format!("torque {:+.2} N·m", s.torque_nm),
                );
                let tmax = settings.safety.fet_temp_max_c;
                signed_bar(
                    ui,
                    s.fet_temp_c,
                    tmax,
                    w,
                    &format!("FET {:.0} / {tmax:.0} °C", s.fet_temp_c),
                );
            });
        });

        ui.add_space(10.0);
        card_titled(ui, icon::CHART_LINE, "Last 20 s", |ui| {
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
                .height(220.0)
                .legend(Legend::default())
                .allow_scroll(false)
                .allow_drag(false)
                .allow_zoom(false)
                .x_axis_label("time (s)")
                .show(ui, |pl| {
                    pl.line(Line::new("position (°)", pos).color(p.series[0]).width(1.8));
                    pl.line(
                        Line::new("torque ×10 (N·m)", torque)
                            .color(p.series[1])
                            .width(1.8),
                    );
                });
        });
    }
}
