//! Motor calibration routines (ODrive-style), as tick-driven state machines.
//!
//! Each routine is ticked once per PWM period from the current-loop ISR with
//! fresh measurements and returns the duties to apply. When finished it
//! returns a result; the caller then disables the stage or moves on.
//!
//! ⚠️ All routines drive current through the motor. Run them only with the
//! safety supervisor in the `Calibrating` state and a current-limited supply
//! during bring-up.

use crate::estimator::PositionTracker;
use crate::svpwm::svpwm;
use crate::transforms::{clarke, inverse_park, wrap_tau, AlphaBeta, Dq, SinCos};
use crate::ElectricalAngle;
use core::f32::consts::TAU;
use drive_hal::Phases;

/// Calibration failure.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalError {
    /// Needed more voltage than allowed to reach the test current: open phase
    /// or wrong current-sense scaling.
    OpenCircuit,
    /// Result outside the plausible range.
    OutOfRange,
    /// Encoder did not move while the field rotated.
    NoMotion,
    /// Measured pole-pair ratio is not close to an integer, or differs from
    /// the expected value.
    PolePairMismatch,
    /// Bus voltage too low to run the routine.
    LowVoltage,
    /// The rotor did not follow the position setpoint (blocked, held, or
    /// position-loop gains wrong).
    TrackingError,
    /// Needs a calibrated encoder (run the encoder calibration first).
    NotCalibrated,
}

/// Per-tick output of a calibration routine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CalStep<T> {
    /// Still running: apply these duties.
    Running(Phases<f32>),
    /// Finished. Disable or idle the power stage.
    Done(Result<T, CalError>),
}

fn alpha_duties(v_alpha: f32, v_bus: f32) -> Phases<f32> {
    svpwm(
        AlphaBeta {
            alpha: v_alpha,
            beta: 0.0,
        },
        v_bus,
    )
    .duties
}

// ---------------------------------------------------------------------------
// Resistance
// ---------------------------------------------------------------------------

/// Phase resistance measurement settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResistanceConfig {
    /// Test current along phase A (A).
    pub test_current: f32,
    /// Maximum voltage the routine may apply (V).
    pub max_voltage: f32,
    /// Total duration (s); the last quarter is averaged.
    pub duration: f32,
    /// Integral gain of the voltage controller (V/(A·s)).
    pub ki: f32,
}

impl Default for ResistanceConfig {
    fn default() -> Self {
        Self {
            test_current: 5.0,
            max_voltage: 4.0,
            duration: 1.0,
            ki: 10.0,
        }
    }
}

/// Measures phase resistance by regulating a DC current along the α axis
/// with an integrating voltage controller and dividing V by I.
///
/// The result is the star-equivalent per-phase resistance (current flows in
/// through A and out through B and C in parallel; with amplitude-invariant
/// Clarke this yields R directly).
#[derive(Clone, Copy, Debug)]
pub struct ResistanceCalibration {
    cfg: ResistanceConfig,
    voltage: f32,
    t: f32,
    sum_v: f32,
    sum_i: f32,
}

impl ResistanceCalibration {
    /// Start a measurement.
    pub fn new(cfg: ResistanceConfig) -> Self {
        Self {
            cfg,
            voltage: 0.0,
            t: 0.0,
            sum_v: 0.0,
            sum_i: 0.0,
        }
    }

    /// Advance one period with the latest phase currents.
    pub fn tick(&mut self, currents: Phases<f32>, v_bus: f32, dt: f32) -> CalStep<f32> {
        if v_bus < 2.0 * self.cfg.max_voltage {
            return CalStep::Done(Err(CalError::LowVoltage));
        }
        let i_alpha = clarke(currents).alpha;
        self.voltage += self.cfg.ki * (self.cfg.test_current - i_alpha) * dt;
        if self.voltage.abs() > self.cfg.max_voltage {
            return CalStep::Done(Err(CalError::OpenCircuit));
        }
        self.t += dt;
        if self.t > 0.75 * self.cfg.duration {
            self.sum_v += self.voltage;
            self.sum_i += i_alpha;
        }
        if self.t >= self.cfg.duration {
            if self.sum_i <= 0.0 {
                return CalStep::Done(Err(CalError::OutOfRange));
            }
            let r = self.sum_v / self.sum_i;
            return CalStep::Done(if r > 0.001 && r < 50.0 {
                Ok(r)
            } else {
                Err(CalError::OutOfRange)
            });
        }
        CalStep::Running(alpha_duties(self.voltage, v_bus))
    }
}

// ---------------------------------------------------------------------------
// Inductance
// ---------------------------------------------------------------------------

/// Phase inductance measurement settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InductanceConfig {
    /// Square-wave voltage amplitude along α (V).
    pub test_voltage: f32,
    /// Number of ± voltage cycles to average.
    pub cycles: u32,
}

impl Default for InductanceConfig {
    fn default() -> Self {
        Self {
            test_voltage: 2.0,
            cycles: 5000,
        }
    }
}

/// Measures phase inductance by alternating ±V along α every period and
/// averaging the resulting current steps: `L = V·dt / ΔI`.
///
/// 🔍 Assumes the measured current reflects the voltage applied in the
/// previous period. Check this against the real ADC trigger / PWM update
/// timing on hardware.
#[derive(Clone, Copy, Debug)]
pub struct InductanceCalibration {
    cfg: InductanceConfig,
    k: u32,
    last_positive: bool,
    sum_hi: f32,
    sum_lo: f32,
}

impl InductanceCalibration {
    /// Start a measurement.
    pub fn new(cfg: InductanceConfig) -> Self {
        Self {
            cfg,
            k: 0,
            last_positive: false,
            sum_hi: 0.0,
            sum_lo: 0.0,
        }
    }

    /// Advance one period with the latest phase currents.
    pub fn tick(&mut self, currents: Phases<f32>, v_bus: f32, dt: f32) -> CalStep<f32> {
        if v_bus < 2.0 * self.cfg.test_voltage {
            return CalStep::Done(Err(CalError::LowVoltage));
        }
        let i_alpha = clarke(currents).alpha;
        // Skip the first sample: it doesn't follow one of our voltage steps.
        if self.k > 0 {
            if self.last_positive {
                self.sum_hi += i_alpha;
            } else {
                self.sum_lo += i_alpha;
            }
        }
        if self.k >= 2 * self.cfg.cycles {
            let n = self.cfg.cycles as f32;
            // Between the state after a +V period and the state after a −V
            // period the current differs by one step of V·dt/L (the R·I drop
            // is the same in both and cancels in the difference).
            let di = (self.sum_hi - self.sum_lo) / n;
            if di <= 0.0 {
                return CalStep::Done(Err(CalError::OutOfRange));
            }
            let l = self.cfg.test_voltage * dt / di;
            return CalStep::Done(if l > 1e-6 && l < 0.1 {
                Ok(l)
            } else {
                Err(CalError::OutOfRange)
            });
        }
        self.k += 1;
        let positive = self.k % 2 == 1;
        self.last_positive = positive;
        let v = if positive {
            self.cfg.test_voltage
        } else {
            -self.cfg.test_voltage
        };
        CalStep::Running(alpha_duties(v, v_bus))
    }
}

// ---------------------------------------------------------------------------
// Encoder offset, direction and pole pairs
// ---------------------------------------------------------------------------

/// Encoder calibration settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EncoderCalConfig {
    /// d-axis voltage used to drag the rotor (V). Choose ≈ R · I_cal.
    pub voltage: f32,
    /// Time to lock the rotor onto electrical angle 0 before sweeping (s).
    pub lock_time: f32,
    /// Electrical sweep speed (rad/s).
    pub scan_speed: f32,
    /// Electrical distance of each sweep (rad). ≥ several revolutions.
    pub scan_distance: f32,
    /// Expected pole pairs; `None` to accept any detected integer.
    pub expected_pole_pairs: Option<u8>,
}

impl Default for EncoderCalConfig {
    fn default() -> Self {
        Self {
            voltage: 1.0,
            lock_time: 1.0,
            scan_speed: 2.0 * TAU,
            scan_distance: 8.0 * TAU,
            expected_pole_pairs: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum EncPhase {
    /// Hold at electrical angle 0.
    Lock,
    /// First forward sweep: measure direction and pole pairs.
    Detect,
    /// Backward sweep, accumulating offset samples.
    Backward,
    /// Second forward sweep, accumulating offset samples.
    Forward,
}

/// Sweeps the field forward, back and forward again to find the sensor
/// direction, pole pairs and electrical offset. The offset is the circular
/// mean over one backward and one forward sweep, so the lag of the rotor
/// behind the field (equal and opposite in both directions) cancels.
#[derive(Clone, Copy, Debug)]
pub struct EncoderCalibration {
    cfg: EncoderCalConfig,
    phase: EncPhase,
    t: f32,
    theta_e: f32,
    tracker: PositionTracker,
    start_turns: f32,
    pole_pairs: u8,
    inverted: bool,
    sum_sin: f32,
    sum_cos: f32,
}

impl EncoderCalibration {
    /// Start a calibration.
    pub fn new(cfg: EncoderCalConfig) -> Self {
        Self {
            cfg,
            phase: EncPhase::Lock,
            t: 0.0,
            theta_e: 0.0,
            tracker: PositionTracker::new(),
            start_turns: 0.0,
            pole_pairs: 0,
            inverted: false,
            sum_sin: 0.0,
            sum_cos: 0.0,
        }
    }

    fn drive(&self, v_bus: f32) -> Phases<f32> {
        let v = Dq {
            d: self.cfg.voltage,
            q: 0.0,
        };
        svpwm(inverse_park(v, SinCos::new(wrap_tau(self.theta_e))), v_bus).duties
    }

    fn accumulate_offset(&mut self, theta_m: f32) {
        let ea = ElectricalAngle {
            pole_pairs: self.pole_pairs,
            inverted: self.inverted,
            offset: 0.0,
        };
        let off = self.theta_e - ea.from_mechanical(theta_m);
        self.sum_sin += libm::sinf(off);
        self.sum_cos += libm::cosf(off);
    }

    /// Advance one period with the latest raw sensor angle (rad, `0..TAU`).
    pub fn tick(&mut self, theta_m: f32, v_bus: f32, dt: f32) -> CalStep<ElectricalAngle> {
        if v_bus < 2.0 * self.cfg.voltage {
            return CalStep::Done(Err(CalError::LowVoltage));
        }
        let pos = self.tracker.update(theta_m / TAU).as_f32();
        let step = self.cfg.scan_speed * dt;
        match self.phase {
            EncPhase::Lock => {
                self.t += dt;
                if self.t >= self.cfg.lock_time {
                    self.phase = EncPhase::Detect;
                    self.start_turns = pos;
                }
            }
            EncPhase::Detect => {
                self.theta_e += step;
                if self.theta_e >= self.cfg.scan_distance {
                    match self.detect(pos) {
                        Ok(()) => self.phase = EncPhase::Backward,
                        Err(e) => return CalStep::Done(Err(e)),
                    }
                }
            }
            EncPhase::Backward => {
                self.accumulate_offset(theta_m);
                self.theta_e -= step;
                if self.theta_e <= 0.0 {
                    self.phase = EncPhase::Forward;
                }
            }
            EncPhase::Forward => {
                self.accumulate_offset(theta_m);
                self.theta_e += step;
                if self.theta_e >= self.cfg.scan_distance {
                    let offset = wrap_tau(libm::atan2f(self.sum_sin, self.sum_cos));
                    return CalStep::Done(Ok(ElectricalAngle {
                        pole_pairs: self.pole_pairs,
                        inverted: self.inverted,
                        offset,
                    }));
                }
            }
        }
        CalStep::Running(self.drive(v_bus))
    }

    fn detect(&mut self, pos_turns: f32) -> Result<(), CalError> {
        let mech = (pos_turns - self.start_turns) * TAU;
        // Expect at least 1/255 of the electrical travel; allow a 2x margin.
        if libm::fabsf(mech) < 0.5 * self.cfg.scan_distance / 255.0 {
            return Err(CalError::NoMotion);
        }
        let ratio = self.cfg.scan_distance / libm::fabsf(mech);
        let pp = libm::roundf(ratio);
        if !(1.0..=255.0).contains(&pp) || libm::fabsf(ratio - pp) > 0.2 {
            return Err(CalError::PolePairMismatch);
        }
        let pp = pp as u8;
        if self.cfg.expected_pole_pairs.is_some_and(|e| e != pp) {
            return Err(CalError::PolePairMismatch);
        }
        self.pole_pairs = pp;
        self.inverted = mech < 0.0;
        Ok(())
    }
}
