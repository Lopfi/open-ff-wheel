//! `ffwheel-app`: Open-FF-Wheel companion app (egui/eframe).
//!
//! UI-independent parts (device worker, demo device, scope buffer, profiles,
//! DFU process handling, settings editing) live in their own modules and are
//! unit-tested without a device or display.

mod app;
mod backend;
mod demo;
mod dfu;
mod profiles;
mod scope_buf;
mod settings_edit;
mod worker;

use std::time::Duration;

use clap::Parser;

/// Open-FF-Wheel companion app: setup, tuning, profiles, live scope and
/// firmware updates for an Open-FF-Wheel device.
#[derive(Debug, Parser)]
#[command(name = "ffwheel-app", version)]
pub struct Args {
    /// Run against a simulated in-process device (no hardware needed).
    #[arg(long)]
    pub demo: bool,

    /// Auto-connect to the device with this USB serial number.
    #[arg(long, conflicts_with = "demo")]
    pub serial: Option<String>,

    /// Connect to the first device found at startup.
    #[arg(long, conflicts_with = "demo")]
    pub connect: bool,

    /// Request timeout in milliseconds.
    #[arg(long, default_value_t = 2000)]
    pub timeout_ms: u64,

    /// Directory for settings profiles (default: platform config dir).
    #[arg(long)]
    pub profile_dir: Option<std::path::PathBuf>,
}

fn main() -> eframe::Result {
    let args = Args::parse();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Open-FF-Wheel")
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Open-FF-Wheel",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let worker = worker::spawn(Duration::from_millis(args.timeout_ms), move || {
                ctx.request_repaint()
            });
            Ok(Box::new(app::App::new(args, worker)))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_is_consistent() {
        use clap::CommandFactory;
        Args::command().debug_assert();
        let a = Args::try_parse_from(["ffwheel-app", "--demo"]).unwrap();
        assert!(a.demo);
        assert!(Args::try_parse_from(["ffwheel-app", "--demo", "--serial", "x"]).is_err());
    }
}
