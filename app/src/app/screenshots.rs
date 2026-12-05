//! Screenshot generator for the docs (`docs/images/*.png`).
//!
//! Renders the app offscreen with `egui_kittest` + wgpu against the demo
//! device. Run with:
//!
//! ```sh
//! cargo test -p ffwheel-app --features screenshots -- --ignored screenshots
//! ```

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::Parser;
use eframe::egui;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use protocol::{CalibrationKind, DeviceState};

use super::{App, Tab};
use crate::worker::Op;
use crate::Args;

const SIZE: egui::Vec2 = egui::vec2(1280.0, 800.0);

fn out_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../docs/images");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Run frames in real time (the demo device runs on wall-clock time).
fn run_for(h: &mut Harness<'_, App>, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end {
        h.step();
        std::thread::sleep(Duration::from_millis(16));
    }
}

/// Run frames until `cond` holds (panics after `timeout`).
fn run_until(h: &mut Harness<'_, App>, what: &str, timeout: Duration, cond: impl Fn(&App) -> bool) {
    let end = Instant::now() + timeout;
    while !cond(h.state()) {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        h.step();
        std::thread::sleep(Duration::from_millis(16));
    }
}

fn shot(h: &mut Harness<'_, App>, name: &str) {
    // A few frames so layout (and fonts on first use) settle.
    run_for(h, Duration::from_millis(250));
    let img = h.render().expect("render");
    let path = out_dir().join(format!("{name}.png"));
    img.save(&path).unwrap();
    eprintln!("wrote {}", path.display());
}

fn show(h: &mut Harness<'_, App>, tab: Tab, theme: egui::Theme) {
    h.state_mut().tab = tab;
    h.ctx.set_theme(theme);
}

#[test]
#[ignore = "needs a GPU / software rasterizer; writes docs/images"]
fn screenshots() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().display().to_string();
    let args = Args::try_parse_from(["ffwheel-app", "--demo", "--profile-dir", &dir]).unwrap();
    let mut h = Harness::builder()
        .with_size(SIZE)
        .with_theme(egui::Theme::Dark)
        .allow_missing_glyphs()
        .with_accessibility_check(false)
        .with_render_cursor(false)
        .wgpu()
        .build_eframe(|_cc| {
            let worker = crate::worker::spawn(Duration::from_secs(1), || {});
            App::new(args, worker)
        });
    let long = Duration::from_secs(20);

    // Connect, calibrate, arm.
    run_until(&mut h, "connection", long, |a| {
        a.connected() && a.device_settings.is_some() && a.status.is_some()
    });
    h.state_mut().op(Op::Calibrate(CalibrationKind::All));
    run_until(&mut h, "calibration", long, |a| {
        a.calibration.is_none()
            && a.device_settings.is_some_and(|s| s.motor.calibrated)
            && a.status.is_some_and(|s| s.state == DeviceState::Idle)
    });
    h.state_mut().op(Op::Arm);
    run_until(&mut h, "arming", long, |a| a.armed());

    // Scope: start the default channels via the UI.
    show(&mut h, Tab::Scope, egui::Theme::Dark);
    run_for(&mut h, Duration::from_millis(200));
    h.get_by_label("Start").click();
    run_until(&mut h, "scope data", long, |a| a.scope.buf.len() > 2000);
    // Let the dashboard history fill.
    run_for(&mut h, Duration::from_secs(6));

    show(&mut h, Tab::Dashboard, egui::Theme::Dark);
    shot(&mut h, "dashboard");
    shot(&mut h, "dashboard-dark");
    show(&mut h, Tab::Dashboard, egui::Theme::Light);
    shot(&mut h, "dashboard-light");

    show(&mut h, Tab::Scope, egui::Theme::Dark);
    shot(&mut h, "scope");

    show(&mut h, Tab::Settings, egui::Theme::Dark);
    shot(&mut h, "settings");

    h.state_mut().wizard.step = 4;
    show(&mut h, Tab::Wizard, egui::Theme::Dark);
    shot(&mut h, "wizard");

    show(&mut h, Tab::Faults, egui::Theme::Dark);
    run_until(&mut h, "fault log", long, |a| a.faults.page.is_some());
    shot(&mut h, "faults");

    show(&mut h, Tab::Connection, egui::Theme::Dark);
    shot(&mut h, "connection");

    show(&mut h, Tab::Firmware, egui::Theme::Dark);
    shot(&mut h, "firmware");

    h.state_mut().open_help("user-guide.md", &[]);
    show(&mut h, Tab::Docs, egui::Theme::Dark);
    shot(&mut h, "docs");
    show(&mut h, Tab::Docs, egui::Theme::Light);
    shot(&mut h, "docs-light");

    // Effect inspector last: it reconfigures the scope.
    show(&mut h, Tab::Effects, egui::Theme::Dark);
    run_for(&mut h, Duration::from_millis(200));
    h.get_by_label("Capture effect channels").click();
    run_for(&mut h, Duration::from_secs(2));
    shot(&mut h, "effects");

    h.state_mut().op(Op::Disarm);
    run_for(&mut h, Duration::from_millis(200));
}
