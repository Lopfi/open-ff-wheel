//! Connection screen: discovery, connect/disconnect, device info.

use eframe::egui::{self, Color32, RichText};
use protocol::{usb, PROTOCOL_VERSION};

use super::widgets::row;
use super::{App, Link};
use crate::worker::Request;

impl App {
    pub(super) fn connection_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Connection");
        ui.label(format!(
            "Looks for USB devices with VID {:04x} PID {:04x} (vendor interface, postcard-rpc). \
             This app speaks protocol {}.{}.",
            usb::VID,
            usb::PID,
            PROTOCOL_VERSION.major,
            PROTOCOL_VERSION.minor
        ));
        ui.add_space(8.0);

        let busy = matches!(self.link, Link::Connecting);
        ui.horizontal(|ui| {
            if ui.button("🔄 Scan").clicked() {
                self.worker.send(Request::Scan);
            }
            let sel = self
                .selected_device
                .and_then(|i| self.devices.get(i))
                .cloned();
            let label = if sel.is_some() {
                "Connect selected"
            } else {
                "Connect first found"
            };
            if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                self.link = Link::Connecting;
                self.worker.send(Request::Connect {
                    serial: sel.and_then(|d| d.serial),
                });
            }
            if ui
                .add_enabled(!busy, egui::Button::new("Demo device"))
                .on_hover_text("Connect to a simulated wheel (same as --demo)")
                .clicked()
            {
                self.link = Link::Connecting;
                self.worker.send(Request::ConnectDemo);
            }
            if ui
                .add_enabled(self.any_connection(), egui::Button::new("Disconnect"))
                .clicked()
            {
                if self.armed() {
                    self.op(crate::worker::Op::Disarm);
                }
                self.worker.send(Request::Disconnect);
            }
        });
        ui.add_space(6.0);

        if let Some(e) = &self.scan_error {
            ui.colored_label(Color32::RED, format!("Scan failed: {e}"));
        }
        if self.devices.is_empty() {
            ui.label("No devices found.");
            if cfg!(target_os = "linux") {
                ui.weak(
                    "On Linux, install packaging/linux/99-ffwheel.rules into /etc/udev/rules.d/ \
                     so the device is accessible without root.",
                );
            }
        } else {
            ui.label("Devices:");
            for (i, d) in self.devices.iter().enumerate() {
                let sel = self.selected_device == Some(i);
                if ui.selectable_label(sel, d.to_string()).clicked() {
                    self.selected_device = if sel { None } else { Some(i) };
                }
            }
        }

        ui.separator();
        match &self.link {
            Link::Disconnected => {
                ui.label("Not connected.");
            }
            Link::Connecting => {
                ui.spinner();
            }
            Link::Connected { info, compat, demo } => {
                ui.heading("Device");
                egui::Grid::new("devinfo")
                    .num_columns(2)
                    .striped(true)
                    .show(ui, |ui| {
                        row(ui, "Board", info.board.as_str());
                        row(ui, "Serial", info.serial.as_str());
                        let f = info.firmware;
                        row(
                            ui,
                            "Firmware",
                            format!("{}.{}.{}", f.major, f.minor, f.patch),
                        );
                        row(
                            ui,
                            "Protocol",
                            format!("{}.{}", info.protocol.major, info.protocol.minor),
                        );
                        row(ui, "Settings layout", format!("v{}", info.settings_version));
                        row(ui, "Simulated", if *demo { "yes" } else { "no" });
                        let c = match compat {
                            Ok(()) => {
                                RichText::new("compatible").color(Color32::from_rgb(80, 180, 80))
                            }
                            Err(e) => RichText::new(e).color(Color32::RED),
                        };
                        row(ui, "Compatibility", c);
                    });
                if compat.is_err() {
                    ui.label(
                        "Only the firmware update screen is available for this device. \
                         Update the firmware (or the app) so the protocol versions match.",
                    );
                }
            }
        }
    }
}
