//! Fault log viewer.

use eframe::egui::{self, Color32, RichText};
use protocol::{FaultLogPage, FAULT_LOG_PAGE_LEN};

use super::App;
use crate::worker::Op;

#[derive(Default)]
pub(super) struct FaultLogUi {
    pub page: Option<FaultLogPage>,
    start: u16,
    requested: bool,
}

impl App {
    pub(super) fn faults_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Fault log");
        if !self.connected() {
            ui.label("Connect a device first.");
            self.faults.requested = false;
            return;
        }
        if !self.faults.requested {
            self.faults.requested = true;
            self.op(Op::ReadFaultLog(self.faults.start));
        }
        let page_len = FAULT_LOG_PAGE_LEN as u16;
        let total = self.faults.page.as_ref().map_or(0, |p| p.total);
        let mut go: Option<u16> = None;
        ui.horizontal(|ui| {
            if ui.button("⟳ Refresh").clicked() {
                go = Some(self.faults.start);
            }
            if ui
                .add_enabled(self.faults.start > 0, egui::Button::new("◀ Newer"))
                .clicked()
            {
                go = Some(self.faults.start.saturating_sub(page_len));
            }
            if ui
                .add_enabled(
                    self.faults.start + page_len < total,
                    egui::Button::new("Older ▶"),
                )
                .clicked()
            {
                go = Some(self.faults.start + page_len);
            }
            if total > 0 {
                let end = (self.faults.start + page_len).min(total);
                ui.label(format!(
                    "entries {}–{} of {total} (newest first)",
                    self.faults.start + 1,
                    end
                ));
            }
        });
        if let Some(s) = go {
            self.faults.start = s;
            self.op(Op::ReadFaultLog(s));
        }
        ui.separator();
        let Some(page) = &self.faults.page else {
            ui.spinner();
            return;
        };
        if page.entries.is_empty() {
            ui.label("No entries.");
            return;
        }
        egui::Grid::new("faultlog")
            .num_columns(6)
            .striped(true)
            .spacing([16.0, 4.0])
            .show(ui, |ui| {
                for h in ["#", "Boot", "Uptime", "Vbus", "FET", "Faults"] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for (i, r) in page.entries.iter().enumerate() {
                    ui.label(format!("{}", page.start as usize + i + 1));
                    ui.label(r.boot.to_string());
                    ui.label(format!("{:.3} s", r.uptime_ms as f64 / 1000.0));
                    ui.label(format!("{:.1} V", r.vbus_v));
                    ui.label(format!("{:.1} °C", r.fet_temp_c));
                    let names: Vec<_> = r.faults.names().collect();
                    ui.colored_label(Color32::from_rgb(230, 80, 80), names.join(", "));
                    ui.end_row();
                }
            });
    }
}
