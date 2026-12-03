//! Effect inspector. The protocol has no endpoint listing the game's PID
//! effects yet, so this shows the per-effect torque contributions from the
//! scope channels instead.

use eframe::egui::{self, Color32, RichText};
use protocol::{ScopeChannel, ScopeConfig};

use super::widgets::signed_bar;
use super::App;

/// The eight per-effect contribution channels (fits `MAX_SCOPE_CHANNELS`).
pub(super) const EFFECT_CHANNELS: [ScopeChannel; 8] = [
    ScopeChannel::FfbConstant,
    ScopeChannel::FfbRamp,
    ScopeChannel::FfbPeriodic,
    ScopeChannel::FfbSpring,
    ScopeChannel::FfbDamper,
    ScopeChannel::FfbInertia,
    ScopeChannel::FfbFriction,
    ScopeChannel::FfbEndstop,
];

/// Decimation used for the effect capture (bars only need a low rate).
const EFFECT_DECIMATION: u16 = 10;

impl App {
    pub(super) fn effects_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Effect inspector");
        ui.colored_label(
            Color32::from_rgb(230, 170, 40),
            "The device protocol does not yet report the list of PID effects a game has created \
             (type, parameters, playing state). That needs a future endpoint. Until then this \
             screen shows each effect type's live torque contribution from the scope stream.",
        );
        ui.add_space(6.0);

        let capturing = self
            .scope
            .active
            .as_ref()
            .is_some_and(|c| EFFECT_CHANNELS.iter().any(|ch| c.channels.contains(ch)));
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    self.connected(),
                    egui::Button::new("Capture effect channels"),
                )
                .on_hover_text("Reconfigures the scope (replaces the Live scope selection)")
                .clicked()
            {
                let cfg = ScopeConfig {
                    channels: EFFECT_CHANNELS.iter().copied().collect(),
                    decimation: EFFECT_DECIMATION,
                };
                let op = self.scope.request(cfg);
                self.op(op);
            }
            if !capturing {
                ui.weak("Not capturing effect channels.");
            }
        });
        ui.add_space(8.0);

        let full = self
            .device_settings
            .map_or(5.0, |s| s.wheel.max_torque_nm)
            .max(0.01);
        // ~50 ms average to keep the bars readable.
        let n = ((self.scope.buf.sample_rate_hz * 0.05) as usize).max(1);
        let w = ui.available_width().min(520.0);
        let mut sum = 0.0;
        egui::Grid::new("effects")
            .num_columns(3)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for ch in EFFECT_CHANNELS {
                    let name = ch.name().trim_start_matches("ffb_");
                    ui.label(RichText::new(name).strong());
                    match self.scope.buf.recent_mean(ch, n) {
                        Some(v) => {
                            sum += v;
                            signed_bar(ui, v, full, w, &format!("{v:+.3} N·m"));
                            ui.label(format!("{:5.1} %", 100.0 * v / full));
                        }
                        None => {
                            ui.weak("—");
                            ui.label("");
                        }
                    }
                    ui.end_row();
                }
                ui.label(RichText::new("sum").strong());
                signed_bar(ui, sum, full, w, &format!("{sum:+.3} N·m"));
                ui.label(format!("{:5.1} %", 100.0 * sum / full));
                ui.end_row();
            });
        ui.weak(format!(
            "Full scale = wheel.max_torque_nm ({full:.2} N·m). Sum is before overall gain, limits and filters."
        ));
    }
}
