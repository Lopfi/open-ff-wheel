//! Complete per-PWM-period motor controller: the logic of the board's
//! current-loop interrupt, kept hardware-independent so it can be tested
//! against `sim`.
//!
//! The board ISR only gathers raw measurements, calls [`MotorController::tick`]
//! and applies the result. Commands arrive from lower-priority code (safety
//! supervisor, FFB loop, configuration protocol) via [`MotorController::command`].
//!
//! The controller also owns the anticogging table (≈ 7 KB, see
//! [`crate::anticogging`]) and the step-response buffer (≈ 2 KB), so no
//! allocation or external storage is needed on the MCU.

use crate::anticogging::{
    AnticoggingCalibration, AnticoggingConfig, AnticoggingStep, AnticoggingSummary,
    AnticoggingTable,
};
use crate::calibration::{
    CalError, CalStep, EncoderCalConfig, EncoderCalibration, InductanceCalibration,
    InductanceConfig, ResistanceCalibration, ResistanceConfig,
};
use crate::current_loop::{CurrentLoop, CurrentLoopInput};
use crate::estimator::{PllEstimator, Turns};
use crate::step_response::{StepResponse, StepResponseConfig, StepResponseRecord, StepSummary};
use crate::transforms::Dq;
use crate::ElectricalAngle;
use core::f32::consts::TAU;
use drive_hal::{AngleError, Phases};

/// Motor parameters (from calibration / settings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotorConfig {
    /// Phase resistance (Ω).
    pub resistance: f32,
    /// Phase inductance (H).
    pub inductance: f32,
    /// Encoder → electrical angle mapping; `None` until calibrated.
    pub electrical: Option<ElectricalAngle>,
    /// Current loop bandwidth (rad/s).
    pub current_bandwidth: f32,
    /// Absolute limit on the commanded q current (A). ⚠️
    pub current_limit: f32,
    /// Position/velocity PLL bandwidth (rad/s).
    pub pll_bandwidth: f32,
    /// Age of the angle measurement in PWM periods (1.0 for a pipelined
    /// SPI read that returns the previous sample). Compensated with velocity.
    pub angle_delay_periods: f32,
}

impl Default for MotorConfig {
    fn default() -> Self {
        Self {
            resistance: 0.2,
            inductance: 400e-6,
            electrical: None,
            current_bandwidth: 2000.0,
            current_limit: 10.0,
            pll_bandwidth: 1000.0,
            angle_delay_periods: 0.0,
        }
    }
}

/// What the controller should do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command {
    /// Power stage off.
    Idle,
    /// Measure current-sense offsets with the stage off (≈ `samples` periods).
    CalibrateCurrentOffsets {
        /// Number of samples to average.
        samples: u16,
    },
    /// Measure phase resistance.
    MeasureResistance(ResistanceConfig),
    /// Measure phase inductance.
    MeasureInductance(InductanceConfig),
    /// Find encoder direction, pole pairs and electrical offset.
    CalibrateEncoder(EncoderCalConfig),
    /// Measure the cogging torque over one revolution (wheel must be free;
    /// turns one revolution each way). On success the table is installed
    /// and enabled. Needs a calibrated encoder.
    CalibrateAnticogging(AnticoggingConfig),
    /// Capture a current step response into [`MotorController::step_response`].
    /// Needs a calibrated encoder.
    StepResponse(StepResponseConfig),
    /// Closed-loop torque control with this q-current setpoint (A). The
    /// anticogging feed-forward, if enabled, is added on top.
    Torque {
        /// q-axis current (A), clamped to the configured limit.
        iq: f32,
    },
}

/// Finished calibration result, reported once.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalibrationResult {
    /// Current-sense offsets (A) measured.
    CurrentOffsets(Phases<f32>),
    /// Phase resistance (Ω).
    Resistance(Result<f32, CalError>),
    /// Phase inductance (H).
    Inductance(Result<f32, CalError>),
    /// Encoder mapping.
    Encoder(Result<ElectricalAngle, CalError>),
    /// Anticogging table measured (table is in the controller, see
    /// [`MotorController::anticogging_table`]).
    Anticogging(Result<AnticoggingSummary, CalError>),
    /// Step response captured (samples in [`MotorController::step_response`]).
    /// `Err(OutOfRange)` if the current did not follow the step.
    StepResponse(Result<StepSummary, CalError>),
}

/// Raw inputs for one period.
#[derive(Clone, Copy, Debug)]
pub struct Inputs {
    /// Phase currents (A) as measured, *before* offset correction.
    pub currents: Phases<f32>,
    /// Mechanical angle (rad, `0..TAU`) or sensor error.
    pub theta_m: Result<f32, AngleError>,
    /// DC bus voltage (V).
    pub v_bus: f32,
}

/// Outputs for one period.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Outputs {
    /// Duties to apply; `None` = disable the power stage.
    pub duties: Option<Phases<f32>>,
    /// Offset-corrected phase currents (A).
    pub currents: Phases<f32>,
    /// Measured rotor-frame current (A) (zero when not in torque mode).
    pub i_dq: Dq,
    /// Applied rotor-frame voltage (V).
    pub v_dq: Dq,
    /// True if the voltage hit the modulation limit.
    pub saturated: bool,
    /// Multi-turn position estimate.
    pub position: Turns,
    /// Mechanical velocity (turns/s).
    pub velocity: f32,
    /// Encoder error this period, if any.
    pub angle_error: Option<AngleError>,
    /// Set once when a calibration finishes.
    pub result: Option<CalibrationResult>,
}

// The anticogging variant carries ≈ 1 KB of visit bitmaps; there is no heap
// to box it into, and the controller lives in a static anyway.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug)]
enum Mode {
    Idle,
    Offsets {
        n: u16,
        target: u16,
        sum: Phases<f32>,
    },
    Resistance(ResistanceCalibration),
    Inductance(InductanceCalibration),
    Encoder(EncoderCalibration),
    Anticogging(AnticoggingCalibration),
    Step(StepResponse),
    Torque,
}

/// Per-period motor controller.
#[derive(Clone, Debug)]
pub struct MotorController {
    cfg: MotorConfig,
    dt: f32,
    mode: Mode,
    iq_ref: f32,
    current_loop: CurrentLoop,
    pll: PllEstimator,
    offsets: Phases<f32>,
    last_theta: f32,
    cogging: AnticoggingTable,
    anticogging_enabled: bool,
    step_record: StepResponseRecord,
}

impl MotorController {
    /// New controller running every `dt` seconds, idle.
    pub fn new(cfg: MotorConfig, dt: f32) -> Self {
        Self {
            cfg,
            dt,
            mode: Mode::Idle,
            iq_ref: 0.0,
            current_loop: CurrentLoop::tuned(
                cfg.resistance,
                cfg.inductance,
                cfg.current_bandwidth,
                dt,
            ),
            pll: PllEstimator::new(cfg.pll_bandwidth),
            offsets: Phases::default(),
            last_theta: 0.0,
            cogging: AnticoggingTable::zeroed(),
            anticogging_enabled: false,
            step_record: StepResponseRecord::default(),
        }
    }

    /// Install (copy in) and enable an anticogging table, or disable the
    /// feed-forward with `None` (the stored table is kept).
    pub fn set_anticogging(&mut self, table: Option<&AnticoggingTable>) {
        match table {
            Some(t) => {
                self.cogging.clone_from(t);
                self.anticogging_enabled = true;
            }
            None => self.anticogging_enabled = false,
        }
    }

    /// Enable or disable the feed-forward with the stored table.
    pub fn set_anticogging_enabled(&mut self, enabled: bool) {
        self.anticogging_enabled = enabled;
    }

    /// The active anticogging table, if the feed-forward is enabled.
    pub fn anticogging(&self) -> Option<&AnticoggingTable> {
        self.anticogging_enabled.then_some(&self.cogging)
    }

    /// The stored anticogging table (enabled or not), e.g. to persist it.
    pub fn anticogging_table(&self) -> &AnticoggingTable {
        &self.cogging
    }

    /// Mutable access to the stored table, to load it in place (e.g. from
    /// flash) without a 7 KB stack copy. Enable it afterwards with
    /// [`Self::set_anticogging_enabled`].
    pub fn anticogging_table_mut(&mut self) -> &mut AnticoggingTable {
        &mut self.cogging
    }

    /// Last captured step response.
    pub fn step_response(&self) -> &StepResponseRecord {
        &self.step_record
    }

    /// Current configuration.
    pub fn config(&self) -> &MotorConfig {
        &self.cfg
    }

    /// Replace the configuration (re-tunes the current loop). Only takes
    /// effect safely while idle; the loop integrators are reset.
    pub fn set_config(&mut self, cfg: MotorConfig) {
        if cfg.pll_bandwidth != self.cfg.pll_bandwidth {
            self.pll = PllEstimator::new(cfg.pll_bandwidth);
        }
        self.cfg = cfg;
        self.current_loop = CurrentLoop::tuned(
            cfg.resistance,
            cfg.inductance,
            cfg.current_bandwidth,
            self.dt,
        );
    }

    /// Current-sense offsets in use.
    pub fn current_offsets(&self) -> Phases<f32> {
        self.offsets
    }

    /// Whether the controller is in torque mode.
    pub fn is_torque_mode(&self) -> bool {
        matches!(self.mode, Mode::Torque)
    }

    /// Whether a calibration routine is running.
    pub fn is_calibrating(&self) -> bool {
        matches!(
            self.mode,
            Mode::Offsets { .. }
                | Mode::Resistance(_)
                | Mode::Inductance(_)
                | Mode::Encoder(_)
                | Mode::Anticogging(_)
                | Mode::Step(_)
        )
    }

    /// Apply a command. Changing to a different mode restarts it; repeating
    /// `Torque` just updates the setpoint. Torque mode is refused (→ Idle)
    /// while the encoder is uncalibrated.
    pub fn command(&mut self, cmd: Command) {
        match cmd {
            Command::Torque { iq } => {
                if self.cfg.electrical.is_none() {
                    self.mode = Mode::Idle;
                    return;
                }
                let lim = self.cfg.current_limit;
                self.iq_ref = if iq.is_finite() {
                    iq.clamp(-lim, lim)
                } else {
                    0.0
                };
                if !matches!(self.mode, Mode::Torque) {
                    self.current_loop.reset();
                    self.mode = Mode::Torque;
                }
            }
            Command::Idle => self.mode = Mode::Idle,
            Command::CalibrateCurrentOffsets { samples } => {
                self.mode = Mode::Offsets {
                    n: 0,
                    target: samples.max(1),
                    sum: Phases::default(),
                }
            }
            Command::MeasureResistance(c) => {
                self.mode = Mode::Resistance(ResistanceCalibration::new(c))
            }
            Command::MeasureInductance(c) => {
                self.mode = Mode::Inductance(InductanceCalibration::new(c))
            }
            Command::CalibrateEncoder(c) => self.mode = Mode::Encoder(EncoderCalibration::new(c)),
            Command::CalibrateAnticogging(c) => {
                // The table is overwritten while measuring.
                self.anticogging_enabled = false;
                self.current_loop.reset();
                let inverted = self.cfg.electrical.is_some_and(|e| e.inverted);
                let c = AnticoggingConfig {
                    max_current: c.max_current.clamp(0.01, self.cfg.current_limit),
                    ..c
                };
                self.mode = Mode::Anticogging(AnticoggingCalibration::new(c, inverted));
            }
            Command::StepResponse(c) => {
                self.current_loop.reset();
                let lim = self.cfg.current_limit;
                let c = StepResponseConfig {
                    amplitude: if c.amplitude.is_finite() {
                        c.amplitude.clamp(-lim, lim)
                    } else {
                        0.0
                    },
                    ..c
                };
                let s = StepResponse::new(c);
                self.step_record.len = 0;
                self.step_record.cfg = s.config();
                self.step_record.sample_period = self.dt * s.config().decimation as f32;
                self.mode = Mode::Step(s);
            }
        }
    }

    /// Run one period.
    pub fn tick(&mut self, input: Inputs) -> Outputs {
        let raw = input.currents;
        let o = self.offsets;
        let currents = Phases::new(raw.a - o.a, raw.b - o.b, raw.c - o.c);

        let (theta_m, angle_error) = match input.theta_m {
            Ok(t) => {
                self.last_theta = t;
                (t, None)
            }
            Err(e) => (self.last_theta, Some(e)),
        };
        self.pll.update(theta_m / TAU, self.dt);

        let mut out = Outputs {
            duties: None,
            currents,
            i_dq: Dq::default(),
            v_dq: Dq::default(),
            saturated: false,
            position: self.pll.position(),
            velocity: self.pll.velocity(),
            angle_error,
            result: None,
        };

        let dt = self.dt;
        let vbus = input.v_bus;
        let omega_m = self.pll.velocity() * TAU;
        // Compensate the age of the angle sample.
        let theta_now = theta_m + omega_m * dt * self.cfg.angle_delay_periods;
        // Current setpoint for modes that run the current loop.
        let mut i_ref: Option<Dq> = None;
        match &mut self.mode {
            Mode::Idle => {}
            Mode::Offsets { n, target, sum } => {
                sum.a += raw.a;
                sum.b += raw.b;
                sum.c += raw.c;
                *n += 1;
                if *n >= *target {
                    let k = 1.0 / *n as f32;
                    self.offsets = Phases::new(sum.a * k, sum.b * k, sum.c * k);
                    out.result = Some(CalibrationResult::CurrentOffsets(self.offsets));
                    self.mode = Mode::Idle;
                }
            }
            Mode::Resistance(cal) => match cal.tick(currents, vbus, dt) {
                CalStep::Running(d) => out.duties = Some(d),
                CalStep::Done(r) => {
                    if let Ok(r) = r {
                        self.cfg.resistance = r;
                    }
                    out.result = Some(CalibrationResult::Resistance(r));
                    self.mode = Mode::Idle;
                }
            },
            Mode::Inductance(cal) => match cal.tick(currents, vbus, dt) {
                CalStep::Running(d) => out.duties = Some(d),
                CalStep::Done(l) => {
                    if let Ok(l) = l {
                        self.cfg.inductance = l;
                    }
                    out.result = Some(CalibrationResult::Inductance(l));
                    self.mode = Mode::Idle;
                }
            },
            Mode::Encoder(cal) => {
                if angle_error.is_some() {
                    // Don't calibrate on bad data.
                    self.mode = Mode::Idle;
                    out.result = Some(CalibrationResult::Encoder(Err(CalError::NoMotion)));
                } else {
                    match cal.tick(theta_m, vbus, dt) {
                        CalStep::Running(d) => out.duties = Some(d),
                        CalStep::Done(r) => {
                            if let Ok(ea) = r {
                                self.cfg.electrical = Some(ea);
                            }
                            out.result = Some(CalibrationResult::Encoder(r));
                            self.mode = Mode::Idle;
                        }
                    }
                }
            }
            Mode::Anticogging(cal) => {
                if self.cfg.electrical.is_none() {
                    out.result = Some(CalibrationResult::Anticogging(Err(CalError::NotCalibrated)));
                    self.mode = Mode::Idle;
                } else {
                    let (pos, vel) = (self.pll.position(), self.pll.velocity());
                    match cal.tick(theta_m, pos, vel, dt, &mut self.cogging) {
                        AnticoggingStep::Iq(iq) => i_ref = Some(Dq { d: 0.0, q: iq }),
                        AnticoggingStep::Done(r) => {
                            self.anticogging_enabled = r.is_ok();
                            out.result = Some(CalibrationResult::Anticogging(r));
                            self.mode = Mode::Idle;
                        }
                    }
                }
            }
            Mode::Step(s) => i_ref = Some(s.reference()),
            Mode::Torque => {
                let mut iq = self.iq_ref;
                if self.anticogging_enabled {
                    iq += self.cogging.lookup(theta_now);
                }
                i_ref = Some(Dq { d: 0.0, q: iq });
            }
        }

        if let Some(mut i_ref) = i_ref {
            let Some(ea) = self.cfg.electrical else {
                if matches!(self.mode, Mode::Step(_)) {
                    out.result = Some(CalibrationResult::StepResponse(Err(
                        CalError::NotCalibrated,
                    )));
                }
                self.mode = Mode::Idle;
                return out;
            };
            let lim = self.cfg.current_limit;
            i_ref.d = i_ref.d.clamp(-lim, lim);
            i_ref.q = i_ref.q.clamp(-lim, lim);
            let dir = if ea.inverted { -1.0 } else { 1.0 };
            let omega_e = dir * omega_m * ea.pole_pairs as f32;
            let r = self.current_loop.step(CurrentLoopInput {
                i_ref,
                currents,
                theta_e: ea.from_mechanical(theta_now),
                omega_e,
                v_bus: vbus,
            });
            out.duties = Some(r.duties);
            out.i_dq = r.i_meas;
            out.v_dq = r.v_dq;
            out.saturated = r.saturated;
            if let Mode::Step(s) = &mut self.mode {
                if s.record(r.i_meas, &mut self.step_record) {
                    let summary = self.step_record.summary().ok_or(CalError::OutOfRange);
                    out.result = Some(CalibrationResult::StepResponse(summary));
                    self.mode = Mode::Idle;
                }
            }
        }
        // Recalibrated R/L → retune.
        if matches!(
            out.result,
            Some(CalibrationResult::Resistance(Ok(_)) | CalibrationResult::Inductance(Ok(_)))
        ) {
            let cfg = self.cfg;
            self.set_config(cfg);
        }
        out
    }
}
