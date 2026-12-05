//! Live scope: channel selection, rolling plot, pause/zoom, CSV export.

use std::path::PathBuf;

use eframe::egui::{self, Color32, RichText};
use egui_phosphor::regular as icon;
use egui_plot::{Legend, Line, Plot, PlotPoints};
use protocol::scope::MAX_SCOPE_CHANNELS;
use protocol::{ScopeBatch, ScopeChannel, ScopeConfig};

use super::theme::pal;
use super::widgets::{card, page_header, pill, semibold};
use super::{App, Level};
use crate::scope_buf::ScopeBuffer;
use crate::worker::Op;

/// Scope screen state; the buffer is shared with the effect inspector.
pub(super) struct ScopeUi {
    pub buf: ScopeBuffer,
    selected: Vec<ScopeChannel>,
    decimation: u16,
    /// Configuration active on the device (`None` = stopped).
    pub active: Option<ScopeConfig>,
    /// Config requested but not confirmed yet.
    pending: Option<ScopeConfig>,
    paused: bool,
    follow: bool,
    window_s: f64,
    history_frames: usize,
    stacked: bool,
    csv_path: String,
}

impl Default for ScopeUi {
    fn default() -> Self {
        Self {
            buf: ScopeBuffer::new(20_000),
            selected: vec![ScopeChannel::Iq, ScopeChannel::IqRef],
            decimation: 4,
            active: None,
            pending: None,
            paused: false,
            follow: true,
            window_s: 2.0,
            history_frames: 20_000,
            stacked: false,
            csv_path: String::new(),
        }
    }
}

impl ScopeUi {
    pub fn on_connect(&mut self) {
        self.active = None;
        self.pending = None;
    }

    pub fn on_disconnect(&mut self) {
        self.active = None;
        self.pending = None;
    }

    pub fn on_batch(&mut self, b: &ScopeBatch) {
        if !self.paused {
            self.buf.push(b);
        }
    }

    pub fn on_config(&mut self, c: ScopeConfig) {
        self.pending = None;
        if c.channels.is_empty() {
            self.active = None;
        } else {
            if self.buf.channels() != c.channels.as_slice() {
                self.buf.reset(&c.channels);
            }
            self.paused = false;
            self.active = Some(c);
        }
    }

    pub fn on_config_error(&mut self) {
        self.pending = None;
    }

    /// Request `cfg` from the device.
    pub fn request(&mut self, cfg: ScopeConfig) -> Op {
        self.pending = Some(cfg.clone());
        Op::SetScope(cfg)
    }
}

impl App {
    pub(super) fn scope_tab(&mut self, ui: &mut egui::Ui) {
        if page_header(
            ui,
            icon::WAVEFORM,
            "Live scope",
            "Stream internal signals from the control loop",
            Some("Using the scope for tuning"),
        ) {
            self.open_help("ffb-tuning.md", &["scope", "measur", "plot"]);
        }
        let connected = self.connected();
        let p = pal(ui);
        let sc = &mut self.scope;
        let mut send: Option<ScopeConfig> = None;
        let mut export: Option<PathBuf> = None;

        card(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(semibold("Channels").color(p.text_strong));
                ui.weak(format!("(up to {MAX_SCOPE_CHANNELS})"));
            });
            ui.horizontal_wrapped(|ui| {
                for &ch in ScopeChannel::ALL {
                    let mut on = sc.selected.contains(&ch);
                    let full = sc.selected.len() >= MAX_SCOPE_CHANNELS;
                    let r = ui
                        .add_enabled(on || !full, egui::Checkbox::new(&mut on, ch.name()))
                        .on_hover_text(format!("[{}]", ch.unit()));
                    if r.changed() {
                        if on {
                            sc.selected.push(ch);
                        } else {
                            sc.selected.retain(|&c| c != ch);
                        }
                    }
                }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label("Decimation");
                ui.add(egui::DragValue::new(&mut sc.decimation).range(1..=1000))
                    .on_hover_text("Keep every Nth control-loop sample");
                let cfg = ScopeConfig {
                    channels: sc.selected.iter().copied().collect(),
                    decimation: sc.decimation,
                };
                let start_label = if sc.active.is_some() {
                    "Restart"
                } else {
                    "Start"
                };
                let can_start = connected && !sc.selected.is_empty();
                let start = egui::Button::new(
                    RichText::new(format!("{} {start_label}", icon::PLAY)).color(if can_start {
                        Color32::WHITE
                    } else {
                        p.text_weak
                    }),
                )
                .fill(if can_start { p.accent } else { p.card });
                if ui
                    .add_enabled(can_start, start)
                    .on_hover_text("Send the channel selection to the device and start streaming")
                    .clicked()
                {
                    send = Some(cfg);
                }
                if ui
                    .add_enabled(
                        connected && sc.active.is_some(),
                        egui::Button::new(format!("{} Stop", icon::STOP)),
                    )
                    .clicked()
                {
                    send = Some(ScopeConfig::default());
                }
                let pause = if sc.paused {
                    format!("{} Resume", icon::PLAY)
                } else {
                    format!("{} Pause", icon::PAUSE)
                };
                if ui
                    .add_enabled(!sc.buf.is_empty(), egui::Button::new(pause))
                    .on_hover_text("Freeze the display (the device keeps streaming)")
                    .clicked()
                {
                    sc.paused = !sc.paused;
                }
                if ui
                    .button(format!("{} Clear", icon::TRASH))
                    .on_hover_text("Empty the capture buffer")
                    .clicked()
                {
                    let ch = sc.buf.channels().to_vec();
                    sc.buf.reset(&ch);
                }
                if sc.pending.is_some() {
                    ui.spinner();
                }
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut sc.follow, "Follow").on_hover_text(
                    "Scroll with the newest data. Turn off (or pause) to zoom/pan freely.",
                );
                ui.label("Window");
                ui.add(
                    egui::DragValue::new(&mut sc.window_s)
                        .range(0.05..=60.0)
                        .suffix(" s")
                        .speed(0.05),
                );
                ui.label("History");
                if ui
                    .add(
                        egui::DragValue::new(&mut sc.history_frames)
                            .range(1_000..=1_000_000)
                            .speed(100),
                    )
                    .changed()
                {
                    sc.buf.set_capacity(sc.history_frames);
                }
                ui.weak("frames");
                ui.checkbox(&mut sc.stacked, "One plot per channel");
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                match &sc.active {
                    Some(c) => {
                        if sc.paused {
                            pill(ui, format!("{} PAUSED", icon::PAUSE), p.warn);
                        } else {
                            pill(ui, format!("{} LIVE", icon::RECORD), p.ok);
                        }
                        ui.label(format!(
                            "{} channel(s) at {:.0} Hz · {} frames held · {} dropped",
                            c.channels.len(),
                            sc.buf.sample_rate_hz,
                            sc.buf.len(),
                            sc.buf.dropped_frames,
                        ));
                    }
                    None => {
                        pill(ui, format!("{} STOPPED", icon::STOP), p.text_weak);
                    }
                };
            });

            // CSV export.
            ui.horizontal_wrapped(|ui| {
                ui.label(format!("{} CSV", icon::FILE_CSV));
                ui.add(
                    egui::TextEdit::singleline(&mut sc.csv_path)
                        .hint_text("path/to/capture.csv")
                        .desired_width(320.0),
                );
                if ui
                    .button(format!("{} Browse…", icon::FOLDER_OPEN))
                    .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .set_file_name("scope.csv")
                        .save_file()
                    {
                        sc.csv_path = p.display().to_string();
                    }
                }
                if ui
                    .add_enabled(
                        !sc.buf.is_empty() && !sc.csv_path.trim().is_empty(),
                        egui::Button::new(format!("{} Export", icon::EXPORT)),
                    )
                    .on_hover_text("Write all buffered frames")
                    .clicked()
                {
                    export = Some(PathBuf::from(sc.csv_path.trim()));
                }
            });
        });
        ui.add_space(8.0);

        let buf = &sc.buf;
        let height = (ui.available_height() - 40.0).max(260.0);
        let last = buf.last_time().unwrap_or(0.0);
        let x_range = (last - sc.window_s).max(0.0)..=last.max(sc.window_s);
        let follow = sc.follow && !sc.paused;
        let channels = buf.channels().to_vec();
        let colors = p.series;
        if sc.stacked && !channels.is_empty() {
            let each = (height / channels.len() as f32).max(100.0);
            let link = ui.scope_id().with("scope_link");
            for (i, ch) in channels.iter().enumerate() {
                Plot::new(("scope_stack", i))
                    .height(each)
                    .link_axis(link, [true, false])
                    .link_cursor(link, [true, false])
                    .legend(Legend::default())
                    .show(ui, |p| {
                        if follow {
                            p.set_plot_bounds_x(x_range.clone());
                            p.set_auto_bounds([false, true]);
                        }
                        p.line(
                            Line::new(
                                format!("{} [{}]", ch.name(), ch.unit()),
                                PlotPoints::from(buf.points(i)),
                            )
                            .color(colors[i % colors.len()])
                            .width(1.5),
                        );
                    });
            }
        } else {
            Plot::new("scope")
                .height(height)
                .legend(Legend::default())
                .x_axis_label("time (s)")
                .show(ui, |p| {
                    if follow {
                        p.set_plot_bounds_x(x_range);
                        p.set_auto_bounds([false, true]);
                    }
                    for (i, ch) in channels.iter().enumerate() {
                        p.line(
                            Line::new(
                                format!("{} [{}]", ch.name(), ch.unit()),
                                PlotPoints::from(buf.points(i)),
                            )
                            .color(colors[i % colors.len()])
                            .width(1.5),
                        );
                    }
                });
        }

        if let Some(cfg) = send {
            let op = self.scope.request(cfg);
            self.op(op);
        }
        if let Some(path) = export {
            let r = std::fs::File::create(&path)
                .map(std::io::BufWriter::new)
                .and_then(|w| self.scope.buf.write_csv(w));
            match r {
                Ok(()) => self.push_log(
                    Level::Ok,
                    format!(
                        "exported {} frames to {}",
                        self.scope.buf.len(),
                        path.display()
                    ),
                ),
                Err(e) => self.push_log(Level::Error, format!("CSV export failed: {e}")),
            }
        }
    }
}
