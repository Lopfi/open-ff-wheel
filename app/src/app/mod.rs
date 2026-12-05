//! The egui application: shared state, event handling and layout. Each
//! screen lives in its own submodule.

mod connection;
mod dashboard;
mod docs;
mod effects;
mod faults;
mod firmware;
mod profiles;
mod scope;
#[cfg(all(test, feature = "screenshots"))]
mod screenshots;
mod settings;
mod theme;
mod widgets;
mod wizard;

use std::collections::VecDeque;
use std::time::Instant;

use eframe::egui::{self, Color32, CornerRadius, Key, Margin, RichText, Stroke};
use egui_phosphor::regular as icon;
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
    Docs,
}

impl Tab {
    #[cfg(test)]
    const ALL: [Tab; 10] = [
        Tab::Connection,
        Tab::Dashboard,
        Tab::Settings,
        Tab::Wizard,
        Tab::Scope,
        Tab::Effects,
        Tab::Faults,
        Tab::Profiles,
        Tab::Firmware,
        Tab::Docs,
    ];

    /// Navigation groups: (heading, tabs).
    const GROUPS: [(&'static str, &'static [Tab]); 5] = [
        ("Device", &[Tab::Connection, Tab::Dashboard]),
        ("Setup", &[Tab::Wizard, Tab::Settings, Tab::Profiles]),
        ("Diagnostics", &[Tab::Scope, Tab::Effects, Tab::Faults]),
        ("Maintenance", &[Tab::Firmware]),
        ("Help", &[Tab::Docs]),
    ];

    fn icon(self) -> &'static str {
        match self {
            Tab::Connection => icon::PLUGS,
            Tab::Dashboard => icon::GAUGE,
            Tab::Settings => icon::SLIDERS_HORIZONTAL,
            Tab::Wizard => icon::MAGIC_WAND,
            Tab::Scope => icon::WAVEFORM,
            Tab::Effects => icon::FADERS,
            Tab::Faults => icon::WARNING,
            Tab::Profiles => icon::FOLDERS,
            Tab::Firmware => icon::CPU,
            Tab::Docs => icon::BOOK_OPEN,
        }
    }

    fn tooltip(self) -> &'static str {
        match self {
            Tab::Connection => "Find and connect a wheel, or start the demo device",
            Tab::Dashboard => "Live status, arming and faults",
            Tab::Settings => "Edit, apply and save the wheel's settings",
            Tab::Wizard => "Step-by-step motor calibration",
            Tab::Scope => "Stream and plot internal signals",
            Tab::Effects => "Per-effect force feedback contributions",
            Tab::Faults => "Faults recorded by the device",
            Tab::Profiles => "Per-game settings profiles, import/export",
            Tab::Firmware => "Reboot to DFU and flash new firmware",
            Tab::Docs => "Guides and reference documentation",
        }
    }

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
            Tab::Docs => "Help & docs",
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
    docs: docs::DocsUi,
    /// Fonts and styles installed into the egui context.
    style_installed: bool,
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
            docs: docs::DocsUi::default(),
            style_installed: false,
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
        let p = theme::pal(ui);
        ui.horizontal(|ui| {
            ui.set_min_height(48.0);
            // Brand.
            ui.label(
                RichText::new(icon::STEERING_WHEEL)
                    .size(26.0)
                    .color(p.accent),
            );
            ui.label(
                widgets::semibold("Open-FF-Wheel")
                    .size(16.0)
                    .color(p.text_strong),
            );
            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            // Connection + device.
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.horizontal(|ui| match &self.link {
                    Link::Disconnected => {
                        ui.label(RichText::new("●").color(p.text_weak));
                        ui.label(widgets::semibold("Not connected").color(p.text));
                    }
                    Link::Connecting => {
                        ui.spinner();
                        ui.label("Connecting…");
                    }
                    Link::Connected { info, compat, demo } => {
                        let dot = if compat.is_ok() { p.ok } else { p.danger };
                        ui.label(RichText::new("●").color(dot))
                            .on_hover_text(if compat.is_ok() {
                                "Connected"
                            } else {
                                "Incompatible"
                            });
                        ui.label(widgets::semibold(info.board.as_str()).color(p.text_strong))
                            .on_hover_text(format!(
                                "Serial {}\nFirmware {}.{}.{}",
                                info.serial,
                                info.firmware.major,
                                info.firmware.minor,
                                info.firmware.patch
                            ));
                        ui.label(
                            RichText::new(info.serial.as_str())
                                .color(p.text_weak)
                                .small(),
                        );
                        if *demo {
                            widgets::pill(ui, "DEMO", p.accent)
                                .on_hover_text("Simulated in-process device");
                        }
                        if let Err(e) = compat {
                            widgets::status_text(ui, widgets::Notice::Error, e.as_str());
                        }
                    }
                });
                if let Some(s) = self.status {
                    ui.horizontal(|ui| {
                        widgets::state_badge(ui, &s).on_hover_text("Device state");
                        let chip = |ui: &mut egui::Ui, ic: &str, text: String, tip: &str| {
                            ui.label(RichText::new(ic).color(p.text_weak));
                            ui.label(RichText::new(text).color(p.text))
                                .on_hover_text(tip);
                            ui.add_space(4.0);
                        };
                        chip(
                            ui,
                            icon::LIGHTNING,
                            format!("{:.1} V", s.vbus_v),
                            "Bus voltage",
                        );
                        chip(
                            ui,
                            icon::THERMOMETER,
                            format!("{:.0} °C", s.fet_temp_c),
                            "FET temperature",
                        );
                        chip(
                            ui,
                            icon::ARROWS_LEFT_RIGHT,
                            format!("{:+.1}°", s.position_deg),
                            "Wheel position",
                        );
                        chip(
                            ui,
                            icon::GAUGE,
                            format!("{:+.2} N·m", s.torque_nm),
                            "Torque command",
                        );
                        if self
                            .status_at
                            .is_some_and(|t| t.elapsed().as_secs_f32() > 1.0)
                        {
                            widgets::status_text(ui, widgets::Notice::Warn, "status stale");
                        }
                    });
                }
            });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let estop = egui::Button::new(
                    RichText::new(format!("{}  E-STOP", icon::HAND_PALM))
                        .size(22.0)
                        .family(egui::FontFamily::Name(theme::SEMIBOLD.into()))
                        .color(Color32::WHITE),
                )
                .fill(Color32::from_rgb(208, 36, 36))
                .stroke(Stroke::new(1.0, Color32::from_rgb(150, 20, 20)))
                .corner_radius(CornerRadius::same(8))
                .min_size(egui::vec2(170.0, 48.0));
                if ui
                    .add_enabled(self.any_connection(), estop)
                    .on_hover_text("Disarm immediately (Esc / Space)")
                    .clicked()
                {
                    self.estop();
                }
                ui.add_space(12.0);
                self.theme_switch(ui);
            });
        });
    }

    /// Dark / light / follow-system toggle.
    fn theme_switch(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let cur = ctx.options(|o| o.theme_preference);
        // Right-to-left layout: add in reverse order.
        for (pref, ic, tip) in [
            (egui::ThemePreference::Light, icon::SUN, "Light theme"),
            (egui::ThemePreference::Dark, icon::MOON, "Dark theme"),
            (
                egui::ThemePreference::System,
                icon::CIRCLE_HALF,
                "Follow the system theme",
            ),
        ] {
            if ui
                .add(
                    egui::Button::selectable(cur == pref, RichText::new(ic).size(16.0))
                        .min_size(egui::vec2(30.0, 28.0)),
                )
                .on_hover_text(tip)
                .clicked()
            {
                ctx.set_theme(pref);
            }
        }
    }

    fn nav(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        ui.add_space(6.0);
        for (group, tabs) in Tab::GROUPS {
            ui.add_space(6.0);
            ui.label(
                widgets::semibold(group.to_uppercase())
                    .size(11.0)
                    .extra_letter_spacing(0.8)
                    .color(p.text_weak),
            );
            ui.add_space(1.0);
            for &tab in tabs {
                let sel = self.tab == tab;
                let (fill, fg) = if sel {
                    (p.accent.gamma_multiply(0.16), p.accent)
                } else {
                    (Color32::TRANSPARENT, p.text)
                };
                let text = RichText::new(format!("{}   {}", tab.icon(), tab.title())).color(fg);
                let text = if sel {
                    text.family(egui::FontFamily::Name(theme::SEMIBOLD.into()))
                } else {
                    text
                };
                let b = egui::Button::new(text)
                    .fill(fill)
                    .frame_when_inactive(sel)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(egui::vec2(ui.available_width(), 32.0));
                if ui.add(b).on_hover_text(tab.tooltip()).clicked() {
                    self.tab = tab;
                }
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("ffwheel-app {}", env!("CARGO_PKG_VERSION")))
                    .small()
                    .color(p.text_weak),
            );
        });
    }

    fn log_panel(&mut self, ui: &mut egui::Ui) {
        let p = theme::pal(ui);
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::LIST_BULLETS).color(p.text_weak));
            ui.label(widgets::semibold("Activity").size(12.5).color(p.text_weak));
        });
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for (level, msg) in &self.log {
                    let (ic, color) = match level {
                        Level::Info => (icon::INFO, p.text_weak),
                        Level::Ok => (icon::CHECK_CIRCLE, p.ok),
                        Level::Error => (icon::WARNING_OCTAGON, p.danger),
                    };
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(ic).color(color));
                        let text = RichText::new(msg).monospace().size(12.5);
                        ui.label(if *level == Level::Info {
                            text.color(p.text)
                        } else {
                            text.color(color)
                        });
                    });
                }
            });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if !self.style_installed {
            theme::install(&ctx);
            self.style_installed = true;
        }
        self.handle_events();
        self.estop_keys(&ctx);
        self.firmware.poll(&mut self.log);

        let p = theme::pal(ui);
        let chrome = |m: Margin| {
            egui::Frame::new()
                .fill(p.chrome)
                .inner_margin(m)
                .stroke(Stroke::new(1.0, p.border))
        };
        egui::Panel::top("top")
            .frame(chrome(Margin::symmetric(14, 8)))
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(200.0)
            .frame(chrome(Margin::symmetric(10, 6)))
            .show(ui, |ui| self.nav(ui));
        egui::Panel::bottom("log")
            .resizable(true)
            .default_size(110.0)
            .frame(chrome(Margin::symmetric(14, 6)))
            .show(ui, |ui| self.log_panel(ui));
        egui::CentralPanel::no_frame()
            .frame(
                egui::Frame::new()
                    .fill(p.bg)
                    .inner_margin(Margin::symmetric(22, 16)),
            )
            .show(ui, |ui| {
                if self.tab == Tab::Docs {
                    // Has its own scroll areas.
                    self.docs_tab(ui);
                    return;
                }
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
                        Tab::Docs => {}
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
