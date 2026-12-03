//! Firmware update: reboot to DFU, then flash a `.bin` with `dfu-util`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, RichText};

use super::{App, Level};
use crate::dfu::{self, DfuJob};
use crate::worker::Op;

#[derive(Default)]
pub(super) struct FirmwareUi {
    tool: Option<Option<PathBuf>>,
    bin_path: String,
    job: Option<DfuJob>,
    output: Vec<String>,
    result: Option<Result<(), String>>,
}

impl FirmwareUi {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn tool(&mut self) -> Option<PathBuf> {
        self.tool.get_or_insert_with(dfu::find_dfu_util).clone()
    }

    /// Drain process output; called every frame.
    pub(super) fn poll(&mut self, log: &mut VecDeque<(Level, String)>) {
        let Some(job) = &mut self.job else { return };
        while let Ok(l) = job.lines.try_recv() {
            // Collapse progress-bar redraws into one line.
            let progress = |s: &str| s.starts_with("Download") || s.starts_with("Erase");
            if self
                .output
                .last()
                .is_some_and(|p| progress(p) && progress(&l))
            {
                self.output.pop();
            }
            self.output.push(l);
        }
        if let Some(r) = job.try_finish() {
            // Late output after exit is picked up by the reader threads'
            // channel; drain it once more.
            while let Ok(l) = job.lines.try_recv() {
                self.output.push(l);
            }
            let msg = match &r {
                Ok(()) => (
                    Level::Ok,
                    "firmware flashed; the device restarts".to_owned(),
                ),
                Err(e) => (Level::Error, format!("flashing failed: {e}")),
            };
            log.push_back(msg);
            self.result = Some(r);
            self.job = None;
        }
    }
}

impl App {
    pub(super) fn firmware_tab(&mut self, ui: &mut egui::Ui) {
        ui.heading("Firmware update");
        ui.label(
            "1. Reboot the wheel into the STM32 DFU bootloader. 2. Pick the firmware .bin \
             (cargo objcopy --release -- -O binary ffwheel.bin). 3. Flash.",
        );
        ui.weak(
            "Flashing uses the external dfu-util tool. A built-in Rust DFU implementation \
             (no extra tool, also no driver setup on Windows) is future work.",
        );
        ui.add_space(8.0);

        ui.label(RichText::new("Step 1: enter DFU mode").strong());
        ui.horizontal(|ui| {
            let ok = self.any_connection() && !self.armed();
            if ui
                .add_enabled(ok, egui::Button::new("Reboot to DFU"))
                .on_hover_text("The device disconnects and re-enumerates as 0483:df11")
                .clicked()
            {
                self.op(Op::RebootToDfu);
            }
            if !self.any_connection() {
                ui.weak("Not connected — if the device is already in DFU mode (or BOOT0 jumper set), skip to step 2.");
            } else if self.armed() {
                ui.colored_label(Color32::YELLOW, "Disarm first.");
            }
        });
        ui.add_space(8.0);

        ui.label(RichText::new("Step 2: flash").strong());
        let tool = self.firmware.tool();
        ui.horizontal(|ui| {
            match &tool {
                Some(p) => ui.label(format!("dfu-util: {}", p.display())),
                None => ui.colored_label(
                    Color32::RED,
                    "dfu-util not found on PATH. Install it (Linux: package manager; Windows: dfu-util.sourceforge.net, plus the WinUSB driver via Zadig for 0483:df11).",
                ),
            };
            if ui.small_button("⟳").on_hover_text("Search PATH again").clicked() {
                self.firmware.tool = None;
            }
        });
        let fw = &mut self.firmware;
        ui.horizontal(|ui| {
            ui.label("Image");
            ui.add(
                egui::TextEdit::singleline(&mut fw.bin_path)
                    .hint_text("firmware.bin")
                    .desired_width(360.0),
            );
            if ui.button("Browse…").clicked() {
                if let Some(p) = rfd::FileDialog::new()
                    .add_filter("Firmware", &["bin"])
                    .pick_file()
                {
                    fw.bin_path = p.display().to_string();
                }
            }
        });
        let bin = PathBuf::from(fw.bin_path.trim());
        let check = (!fw.bin_path.trim().is_empty()).then(|| dfu::check_image(&bin));
        match &check {
            Some(Ok(n)) => {
                ui.label(format!(
                    "{n} bytes, will be written to 0x{:08X}",
                    dfu::FLASH_BASE
                ));
            }
            Some(Err(e)) => {
                ui.colored_label(Color32::RED, format!("{e:#}"));
            }
            None => {}
        }
        let mut start = false;
        ui.horizontal(|ui| {
            let can = tool.is_some() && matches!(check, Some(Ok(_))) && fw.job.is_none();
            if ui
                .add_enabled(can, egui::Button::new(RichText::new("Flash").strong()))
                .clicked()
            {
                start = true;
            }
            if fw.job.is_some() {
                ui.spinner();
                if ui.button("Cancel").clicked() {
                    if let Some(j) = &mut fw.job {
                        j.kill();
                    }
                }
            }
            match &fw.result {
                Some(Ok(())) => {
                    ui.colored_label(Color32::from_rgb(80, 180, 80), "Done.");
                }
                Some(Err(e)) => {
                    ui.colored_label(Color32::RED, e);
                }
                None => {}
            }
        });
        if let (true, Some(tool)) = (start, tool) {
            self.start_flash(&tool, &bin, ui.ctx().clone());
        }

        ui.add_space(6.0);
        egui::ScrollArea::vertical()
            .id_salt("dfu_out")
            .max_height(300.0)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for l in &self.firmware.output {
                    ui.monospace(l);
                }
            });
    }

    fn start_flash(&mut self, tool: &Path, bin: &Path, ctx: egui::Context) {
        let args = dfu::flash_args(bin);
        let cmdline = format!(
            "$ {} {}",
            tool.display(),
            args.iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" ")
        );
        self.firmware.output = vec![cmdline];
        self.firmware.result = None;
        match DfuJob::spawn(tool, &args, move || ctx.request_repaint()) {
            Ok(j) => {
                self.firmware.job = Some(j);
                self.info("flashing started");
            }
            Err(e) => {
                self.push_log(Level::Error, format!("{e:#}"));
                self.firmware.result = Some(Err(format!("{e:#}")));
            }
        }
    }
}
