//! The egui application: shared state, event handling and layout. Each
//! screen lives in its own submodule.

mod connection;
mod dashboard;
mod effects;
mod faults;
mod firmware;
mod profiles;
mod scope;
mod settings;
mod widgets;
mod wizard;

use std::collections::VecDeque;
use std::time::Instant;

use eframe::egui::{self, Color32, Key, RichText};
use ffwheel_tools::device::FoundDevice;
use protocol::{DeviceInfo, DeviceState, Settings, Status};

use crate::worker::{Event, Op, OpKind, Request, WorkerHandle};
use crate::Args;

/// Screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Connection,
    Dashboard,
    Settings,
    Wizard,
    Scope,
    Effects,
    Faults,
    Profiles,
    Firmware,
}

impl Tab {
    const ALL: [Tab; 9] = [
        Tab::Connection,
        Tab::Dashboard,
        Tab::Settings,
        Tab::Wizard,
        Tab::Scope,
        Tab::Effects,
        Tab::Faults,
        Tab::Profiles,
        Tab::Firmware,
    ];

    fn title(self) -> &'static str {
        match self {
            Tab::Connection => "Connection",
            Tab::Dashboard => "Dashboard",
            Tab::Settings => "Wheel settings",
            Tab::Wizard => "Motor setup",
            Tab::Scope => "Live scope",
            Tab::Effects => "Effect inspector",
            Tab::Faults => "Fault log",
            Tab::Profiles => "Profiles",
            Tab::Firmware => "Firmware update",
        }
    }
}

/// Connection state as seen by the UI.
enum Link {
    Disconnected,
    Connecting,
    Connected {
        info: DeviceInfo,
        compat: Result<(), String>,
        demo: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Info,
    Ok,
    Error,
}

/// The application.
pub struct App {
    worker: WorkerHandle,
    tab: Tab,
    link: Link,
    devices: Vec<FoundDevice>,
    scan_error: Option<String>,
    selected_device: Option<usize>,
    status: Option<Status>,
    status_at: Option<Instant>,
    status_hist: VecDeque<(f64, Status)>,
    /// Settings as last read from the device.
    device_settings: Option<Settings>,
    /// Editor copy.
    draft: Settings,
    /// Last Apply error (shown in the settings tab).
    apply_error: Option<String>,
    log: VecDeque<(Level, String)>,
    started: Instant,
    scope: scope::ScopeUi,
    wizard: wizard::Wizard,
    faults: faults::FaultLogUi,
    profiles: profiles::ProfilesUi,
    firmware: firmware::FirmwareUi,
    /// Calibration in flight: (kind, saw `Calibrating` state yet, started).
    calibration: Option<(protocol::CalibrationKind, bool, Instant)>,
}

impl App {
    /// Create the app; honours `--demo`, `--connect` and `--serial`.
    pub fn new(args: Args, worker: WorkerHandle) -> Self {
        let mut app = Self {
            worker,
            tab: Tab::Connection,
            link: Link::Disconnected,
            devices: Vec::new(),
            scan_error: None,
            selected_device: None,
            status: None,
            status_at: None,
            status_hist: VecDeque::new(),
            device_settings: None,
            draft: Settings::default(),
            apply_error: None,
            log: VecDeque::new(),
            started: Instant::now(),
            scope: scope::ScopeUi::default(),
            wizard: wizard::Wizard::default(),
            faults: faults::FaultLogUi::default(),
            profiles: profiles::ProfilesUi::new(args.profile_dir.clone()),
            firmware: firmware::FirmwareUi::default(),
            calibration: None,
        };
        if args.demo {
            app.link = Link::Connecting;
            app.worker.send(Request::ConnectDemo);
        } else if args.connect || args.serial.is_some() {
            app.link = Link::Connecting;
            app.worker.send(Request::Connect {
                serial: args.serial,
            });
        }
        app.worker.send(Request::Scan);
        app
    }

    fn connected(&self) -> bool {
        matches!(self.link, Link::Connected { compat: Ok(()), .. })
    }

    fn any_connection(&self) -> bool {
        matches!(self.link, Link::Connected { .. })
    }

    fn armed(&self) -> bool {
        self.status.is_some_and(|s| s.armed)
    }

    fn op(&mut self, op: Op) {
        self.worker.op(op);
    }

    fn info(&mut self, msg: impl Into<String>) {
        self.push_log(Level::Info, msg.into());
    }

    fn push_log(&mut self, level: Level, msg: String) {
        self.log.push_back((level, msg));
        while self.log.len() > 200 {
            self.log.pop_front();
        }
    }

    fn estop(&mut self) {
        self.op(Op::Disarm);
        self.push_log(Level::Error, "E-STOP: disarm sent".into());
    }

    fn handle_events(&mut self) {
        while let Some(ev) = self.worker.try_recv() {
            self.handle_event(ev);
        }
    }

    fn handle_event(&mut self, ev: Event) {
        match ev {
            Event::Devices(Ok(d)) => {
                self.scan_error = None;
                if self.selected_device.is_some_and(|i| i >= d.len()) {
                    self.selected_device = None;
                }
                self.devices = d;
            }
            Event::Devices(Err(e)) => self.scan_error = Some(e),
            Event::Connected { info, compat, demo } => {
                match &compat {
                    Ok(()) => self.push_log(
                        Level::Ok,
                        format!("connected to {} ({})", info.board, info.serial),
                    ),
                    Err(e) => self.push_log(Level::Error, format!("incompatible device: {e}")),
                }
                self.link = Link::Connected { info, compat, demo };
                if self.tab == Tab::Connection && self.connected() {
                    self.tab = Tab::Dashboard;
                }
                self.scope.on_connect();
            }
            Event::ConnectFailed(e) => {
                self.link = Link::Disconnected;
                self.push_log(Level::Error, format!("connect failed: {e}"));
            }
            Event::Disconnected(reason) => {
                self.link = Link::Disconnected;
                self.status = None;
                self.device_settings = None;
                self.calibration = None;
                self.scope.on_disconnect();
                match reason {
                    Some(r) => self.push_log(Level::Error, format!("disconnected: {r}")),
                    None => self.info("disconnected"),
                }
            }
            Event::Status(s) => self.on_status(s),
            Event::Scope(b) => self.scope.on_batch(&b),
            Event::Settings(s) => {
                // Keep unapplied edits unless the editor matched the old
                // device state.
                if self.device_settings.is_none_or(|d| d == self.draft) {
                    self.draft = s;
                } else {
                    // Calibration results / recenter always come through.
                    self.draft.motor = s.motor;
                    self.draft.wheel.center_offset_deg = s.wheel.center_offset_deg;
                }
                self.device_settings = Some(s);
            }
            Event::FaultLog(p) => self.faults.page = Some(p),
            Event::ScopeConfig(c) => self.scope.on_config(c),
            Event::Done { op, result } => self.on_done(op, result),
        }
    }

    fn on_status(&mut self, s: Status) {
        let t = self.started.elapsed().as_secs_f64();
        self.status_hist.push_back((t, s));
        while self
            .status_hist
            .front()
            .is_some_and(|(t0, _)| t - t0 > 20.0)
        {
            self.status_hist.pop_front();
        }
        if let Some((kind, seen, started)) = &mut self.calibration {
            if matches!(s.state, DeviceState::Calibrating(_)) {
                *seen = true;
            } else if *seen || started.elapsed().as_secs_f32() > 3.0 {
                // (A routine faster than one status period is never seen
                // as `Calibrating`; the timeout covers that.)
                let kind = *kind;
                self.calibration = None;
                if s.faults.contains(protocol::FaultFlags::CALIBRATION_FAILED) {
                    self.push_log(Level::Error, format!("{kind:?} calibration failed"));
                } else {
                    self.push_log(Level::Ok, format!("{kind:?} calibration finished"));
                }
                self.op(Op::GetSettings);
            }
        }
        if let Some(prev) = self.status {
            let new = protocol::FaultFlags(s.faults.0 & !prev.faults.0);
            if !new.is_empty() {
                let names: Vec<_> = new.names().collect();
                self.push_log(Level::Error, format!("fault: {}", names.join(", ")));
            }
        }
        self.status = Some(s);
        self.status_at = Some(Instant::now());
    }

    fn on_done(&mut self, op: OpKind, result: Result<(), String>) {
        let what = match op {
            OpKind::Read => "read",
            OpKind::Apply => "apply settings",
            OpKind::Save => "save to flash",
            OpKind::Defaults => "load defaults",
            OpKind::Arm => "arm",
            OpKind::Disarm => "disarm",
            OpKind::ClearFaults => "clear faults",
            OpKind::Calibrate(_) => "start calibration",
            OpKind::Recenter => "recenter",
            OpKind::Dfu => "reboot to DFU",
            OpKind::Scope => "scope config",
        };
        match op {
            OpKind::Apply => self.apply_error = result.as_ref().err().cloned(),
            OpKind::Calibrate(k) if result.is_ok() => {
                self.calibration = Some((k, false, Instant::now()))
            }
            OpKind::Scope if result.is_err() => self.scope.on_config_error(),
            _ => {}
        }
        match result {
            Ok(()) => self.push_log(Level::Ok, format!("{what}: ok")),
            Err(e) => self.push_log(Level::Error, format!("{what}: {e}")),
        }
    }

    /// E-STOP keys are taken out of the input before any widget sees them,
    /// so Space can never also "click" a focused Arm button.
    fn estop_keys(&mut self, ctx: &egui::Context) {
        let typing = ctx.egui_wants_keyboard_input();
        let pressed = ctx.input_mut(|i| {
            let esc = i.consume_key(egui::Modifiers::NONE, Key::Escape);
            let space = !typing && i.consume_key(egui::Modifiers::NONE, Key::Space);
            esc || space
        });
        if pressed && self.any_connection() {
            self.estop();
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let estop = egui::Button::new(
                RichText::new("  E-STOP  ")
                    .size(26.0)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(Color32::from_rgb(200, 20, 20))
            .min_size(egui::vec2(170.0, 48.0));
            if ui
                .add_enabled(self.any_connection(), estop)
                .on_hover_text("Disarm immediately (Esc / Space)")
                .clicked()
            {
                self.estop();
            }
            ui.add_space(12.0);
            ui.vertical(|ui| {
                match &self.link {
                    Link::Disconnected => {
                        ui.label(RichText::new("Not connected").strong());
                    }
                    Link::Connecting => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Connecting…");
                        });
                    }
                    Link::Connected { info, compat, demo } => {
                        let mut t = format!("{} · {}", info.board, info.serial);
                        if *demo {
                            t.push_str(" · DEMO");
                        }
                        ui.label(RichText::new(t).strong());
                        if let Err(e) = compat {
                            ui.colored_label(Color32::RED, e);
                        }
                    }
                }
                if let Some(s) = self.status {
                    ui.horizontal(|ui| {
                        widgets::state_badge(ui, &s);
                        ui.label(format!(
                            "{:.1} V   {:.0} °C   {:+.1}°   {:+.2} N·m",
                            s.vbus_v, s.fet_temp_c, s.position_deg, s.torque_nm
                        ));
                        if self
                            .status_at
                            .is_some_and(|t| t.elapsed().as_secs_f32() > 1.0)
                        {
                            ui.colored_label(Color32::YELLOW, "status stale");
                        }
                    });
                }
            });
        });
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (level, msg) in &self.log {
                    let color = match level {
                        Level::Info => ui.visuals().text_color(),
                        Level::Ok => Color32::from_rgb(80, 180, 80),
                        Level::Error => Color32::from_rgb(230, 80, 80),
                    };
                    ui.colored_label(color, msg);
                }
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_events();
        self.estop_keys(&ctx);
        self.firmware.poll(&mut self.log);

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            self.top_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(170.0)
            .show(ui, |ui| {
                ui.add_space(6.0);
                for tab in Tab::ALL {
                    let sel = self.tab == tab;
                    if ui
                        .add_sized([150.0, 28.0], egui::Button::selectable(sel, tab.title()))
                        .clicked()
                    {
                        self.tab = tab;
                    }
                }
            });
        egui::Panel::bottom("log")
            .resizable(true)
            .default_size(110.0)
            .show(ui, |ui| self.log_panel(ui));
        egui::CentralPanel::default_margins().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| match self.tab {
                    Tab::Connection => self.connection_tab(ui),
                    Tab::Dashboard => self.dashboard_tab(ui),
                    Tab::Settings => self.settings_tab(ui),
                    Tab::Wizard => self.wizard_tab(ui),
                    Tab::Scope => self.scope_tab(ui),
                    Tab::Effects => self.effects_tab(ui),
                    Tab::Faults => self.faults_tab(ui),
                    Tab::Profiles => self.profiles_tab(ui),
                    Tab::Firmware => self.firmware_tab(ui),
                });
        });
        // Live data: keep repainting while connected.
        if self.any_connection() || self.firmware.busy() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.armed() {
            self.worker.op(Op::Disarm);
        }
        self.worker.send(Request::Disconnect);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use eframe::App as _;
    use std::time::Duration;

    /// Render every screen headlessly against the demo device; catches
    /// panics in UI code without needing a display.
    #[test]
    fn render_all_tabs_in_demo_mode() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().display().to_string();
        let args = Args::try_parse_from(["ffwheel-app", "--demo", "--profile-dir", &dir]).unwrap();
        let worker = crate::worker::spawn(Duration::from_secs(1), || {});
        let mut app = App::new(args, worker);
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut render = |app: &mut App| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| app.ui(ui, &mut frame));
            out.textures_delta.clear();
        };
        // Wait for the demo connection and some data.
        for _ in 0..100 {
            render(&mut app);
            if app.connected() && app.device_settings.is_some() && app.status.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(app.connected());
        assert_eq!(app.tab, Tab::Dashboard);
        let op = app.scope.request(protocol::ScopeConfig {
            channels: super::effects::EFFECT_CHANNELS.iter().copied().collect(),
            decimation: 10,
        });
        app.op(op);
        for tab in Tab::ALL {
            app.tab = tab;
            for _ in 0..5 {
                render(&mut app);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(!app.scope.buf.is_empty(), "scope data arrived");
        assert!(app.faults.page.is_some(), "fault log was read");
        assert!(
            app.log.iter().all(|(l, _)| *l != Level::Error),
            "{:?}",
            app.log.iter().map(|(_, m)| m).collect::<Vec<_>>()
        );
        // E-STOP via keyboard.
        app.tab = Tab::Dashboard;
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
        out.textures_delta.clear();
        assert!(app.log.iter().any(|(_, m)| m.contains("E-STOP")));
    }
}
