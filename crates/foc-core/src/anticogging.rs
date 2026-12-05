//! Anticogging: measure the cogging torque over one mechanical revolution
//! and cancel it with a q-current feed-forward.
//!
//! # Calibration
//!
//! [`AnticoggingCalibration`] holds the rotor with a PID position loop
//! (output: q current) and drags the position setpoint slowly through one
//! mechanical revolution forward, then one backward. While the rotor moves
//! quasi-statically the commanded current is exactly what cancels cogging
//! plus friction, so the average q current in each angle bin is recorded.
//! Coulomb friction has opposite signs in the two sweeps and cancels in the
//! forward/backward mean; the remaining DC part (e.g. an unbalanced wheel or
//! a spring) is removed by subtracting the mean over the revolution, since
//! cogging torque integrates to zero over a turn.
//!
//! ⚠️ The wheel must be free (no hands, no end stops in range) and turns a
//! full revolution in each direction. The sweep must be slow compared to the
//! position-loop bandwidth: the cogging frequency `cogging_periods × speed /
//! 2π` should stay below about a tenth of the loop bandwidth.
//!
//! # Feed-forward
//!
//! [`AnticoggingTable::lookup`] interpolates the table at a sensor angle;
//! [`crate::MotorController`] adds it to the commanded q current in torque
//! mode once a table is installed.
//!
//! # Memory
//!
//! The table is [`ANTICOGGING_BINS`] `i16` values plus a scale and a bias
//! (≈ 7.2 KB). The calibration state adds two visit bitmaps (≈ 0.9 KB).
//! Nothing is allocated; [`crate::MotorController`] owns both.

use crate::calibration::CalError;
use crate::estimator::Turns;
use core::f32::consts::TAU;

/// Number of table bins per mechanical revolution (0.1° each). Enough for
/// hub motors with a few hundred cogging periods per revolution (≥ 10 bins
/// per period up to 360 periods).
pub const ANTICOGGING_BINS: usize = 3600;

const WORDS: usize = ANTICOGGING_BINS.div_ceil(32);

/// Cogging-compensation lookup table: q current (A) needed to cancel the
/// cogging torque, indexed by raw sensor angle.
#[derive(Clone, Debug, PartialEq)]
pub struct AnticoggingTable {
    /// Bin values; current = `bins[i] as f32 * scale - bias`.
    pub bins: [i16; ANTICOGGING_BINS],
    /// Amperes per LSB.
    pub scale: f32,
    /// Subtracted from every bin (A): the mean over the revolution.
    pub bias: f32,
}

impl Default for AnticoggingTable {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl AnticoggingTable {
    /// All-zero table.
    pub const fn zeroed() -> Self {
        Self {
            bins: [0; ANTICOGGING_BINS],
            scale: 0.0,
            bias: 0.0,
        }
    }

    /// Value of bin `i` (A).
    pub fn bin(&self, i: usize) -> f32 {
        self.bins[i % ANTICOGGING_BINS] as f32 * self.scale - self.bias
    }

    /// Bin index for sensor angle `theta` (rad, any range).
    pub fn bin_index(theta: f32) -> usize {
        let x = libm::floorf(theta / TAU * ANTICOGGING_BINS as f32) as i32;
        x.rem_euclid(ANTICOGGING_BINS as i32) as usize
    }

    /// Linearly interpolated compensation current (A) at sensor angle
    /// `theta` (rad, any range). Bin `i` represents the angle at its centre.
    pub fn lookup(&self, theta: f32) -> f32 {
        let n = ANTICOGGING_BINS as f32;
        let x = theta / TAU * n - 0.5;
        let fl = libm::floorf(x);
        let frac = x - fl;
        let i0 = (fl as i32).rem_euclid(ANTICOGGING_BINS as i32) as usize;
        let a = self.bin(i0);
        let b = self.bin(i0 + 1);
        a + (b - a) * frac
    }

    /// Largest absolute compensation current (A). Scans the whole table:
    /// not for the current-loop ISR.
    pub fn peak(&self) -> f32 {
        (0..ANTICOGGING_BINS)
            .map(|i| libm::fabsf(self.bin(i)))
            .fold(0.0, f32::max)
    }
}

/// Anticogging calibration settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnticoggingConfig {
    /// Position-loop proportional gain (A/rad).
    pub kp: f32,
    /// Position-loop integral gain (A/(rad·s)).
    pub ki: f32,
    /// Position-loop derivative gain (A·s/rad).
    pub kd: f32,
    /// Cutoff of the low-pass filter on the velocity used by the D term (rad/s).
    pub velocity_filter: f32,
    /// Sweep speed of the setpoint (rad/s mechanical).
    pub speed: f32,
    /// Hold time before each sweep, to settle the loop (s).
    pub settle_time: f32,
    /// q-current limit during calibration (A). Also sets the table scale.
    pub max_current: f32,
    /// Abort if the position error exceeds this (rad): the wheel is blocked
    /// or held, or the gains are wrong.
    pub max_error: f32,
}

impl AnticoggingConfig {
    /// Gains for a position-loop bandwidth of `bandwidth` (rad/s), given the
    /// load inertia divided by the torque constant (`J/Kt`, A·s²/rad):
    /// critically damped PD plus an integrator at a tenth of the bandwidth.
    ///
    /// The loop stays well behaved for inertias from ≈ 0.4× to > 3× the
    /// assumed value, so a rough guess is fine. Keep `2 · bandwidth ·
    /// (J_assumed / J_real)` well below `velocity_filter` and the PLL
    /// bandwidth, or the D term runs out of phase margin.
    pub fn tuned(inertia_over_kt: f32, bandwidth: f32) -> Self {
        let jk = inertia_over_kt;
        let kp = jk * bandwidth * bandwidth;
        Self {
            kp,
            ki: kp * bandwidth / 10.0,
            kd: jk * 2.0 * bandwidth,
            ..Self::default()
        }
    }
}

impl Default for AnticoggingConfig {
    /// `tuned(0.05 / 0.675, 2π · 10 Hz)`: a hoverboard hub motor with a wheel
    /// (J ≈ 0.05 kg·m², Kt ≈ 0.675 N·m/A). One revolution takes ≈ 90 s
    /// (≈ 3.5 min in total).
    fn default() -> Self {
        Self {
            kp: 292.4,
            ki: 1837.0,
            kd: 9.31,
            velocity_filter: 2000.0,
            speed: 0.07,
            settle_time: 1.0,
            max_current: 5.0,
            max_error: 0.1,
        }
    }
}

/// Summary of a finished anticogging calibration (the table itself stays in
/// the controller).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnticoggingSummary {
    /// Largest compensation current (A).
    pub peak: f32,
    /// RMS compensation current (A).
    pub rms: f32,
    /// Mean current removed from the table (A): constant load torque such as
    /// an unbalanced wheel.
    pub bias: f32,
    /// Half the mean forward/backward difference (A): Coulomb friction.
    pub friction: f32,
}

/// Per-tick output of [`AnticoggingCalibration::tick`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AnticoggingStep {
    /// Still running: command this q current (A).
    Iq(f32),
    /// Finished; the table passed to `tick` is complete on `Ok`.
    Done(Result<AnticoggingSummary, CalError>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    SettleForward,
    Forward,
    SettleBackward,
    Backward,
}

/// Anticogging calibration state machine. See the module docs.
#[derive(Clone, Copy, Debug)]
pub struct AnticoggingCalibration {
    cfg: AnticoggingConfig,
    dir: f32,
    phase: Phase,
    t: f32,
    start: Option<Turns>,
    /// Setpoint relative to `start` (rad).
    target: f32,
    /// Periods since the current sweep started. The setpoint is computed
    /// from this rather than accumulated: adding `speed·dt` (≈ 4e-6 rad) to
    /// an `f32` of a few rad would quantise the speed by several percent.
    n: u32,
    integral: f32,
    velocity: f32,
    /// Bin being accumulated, if recording.
    cur_bin: Option<usize>,
    /// `cur_bin` was entered mid-bin (first bin of a recording): too few
    /// samples to store; the pass covers it again at its end.
    partial: bool,
    acc: f32,
    acc_n: u32,
    fwd_seen: [u32; WORDS],
    bwd_seen: [u32; WORDS],
    bwd_count: usize,
    sum: f32,
    sum_sq: f32,
    min: f32,
    max: f32,
    friction_sum: f32,
    friction_n: u32,
}

/// Extra travel beyond one revolution at each end of a sweep (rad). The
/// first `OVERLAP` of each sweep is not recorded (start-up transient).
const OVERLAP: f32 = 0.05 * TAU;
/// More skipped bins than this in one period means the rotor jumped.
const MAX_SKIP: usize = 32;

fn get(bits: &[u32; WORDS], i: usize) -> bool {
    bits[i / 32] & (1 << (i % 32)) != 0
}

fn set(bits: &mut [u32; WORDS], i: usize) {
    bits[i / 32] |= 1 << (i % 32);
}

impl AnticoggingCalibration {
    /// Start a calibration. `inverted` is the encoder direction from the
    /// encoder calibration ([`crate::ElectricalAngle::inverted`]).
    pub fn new(cfg: AnticoggingConfig, inverted: bool) -> Self {
        Self {
            cfg,
            dir: if inverted { -1.0 } else { 1.0 },
            phase: Phase::SettleForward,
            t: 0.0,
            start: None,
            target: 0.0,
            n: 0,
            integral: 0.0,
            velocity: 0.0,
            cur_bin: None,
            partial: false,
            acc: 0.0,
            acc_n: 0,
            fwd_seen: [0; WORDS],
            bwd_seen: [0; WORDS],
            bwd_count: 0,
            sum: 0.0,
            sum_sq: 0.0,
            min: f32::MAX,
            max: f32::MIN,
            friction_sum: 0.0,
            friction_n: 0,
        }
    }

    fn quantise(&self, iq: f32) -> i16 {
        let lsb = self.cfg.max_current / i16::MAX as f32;
        libm::roundf((iq / lsb).clamp(-(i16::MAX as f32), i16::MAX as f32)) as i16
    }

    /// Store the average of the current accumulator into `bin`.
    fn store(&mut self, bin: usize, avg: f32, table: &mut AnticoggingTable) {
        match self.phase {
            Phase::Forward => {
                if !get(&self.fwd_seen, bin) {
                    set(&mut self.fwd_seen, bin);
                    table.bins[bin] = self.quantise(avg);
                }
            }
            Phase::Backward => {
                if get(&self.bwd_seen, bin) {
                    return;
                }
                set(&mut self.bwd_seen, bin);
                self.bwd_count += 1;
                let v = if get(&self.fwd_seen, bin) {
                    let fwd = table.bins[bin] as f32 * table.scale;
                    self.friction_sum += 0.5 * (fwd - avg);
                    self.friction_n += 1;
                    0.5 * (fwd + avg)
                } else {
                    avg
                };
                let q = self.quantise(v);
                table.bins[bin] = q;
                let v = q as f32 * table.scale;
                self.sum += v;
                self.sum_sq += v * v;
                self.min = self.min.min(v);
                self.max = self.max.max(v);
            }
            _ => {}
        }
    }

    /// Record `iq` at sensor angle `theta_m`, flushing bins as the rotor
    /// moves on in the sweep direction.
    fn record(
        &mut self,
        theta_m: f32,
        iq: f32,
        forward: bool,
        table: &mut AnticoggingTable,
    ) -> Result<(), CalError> {
        let bin = AnticoggingTable::bin_index(theta_m);
        let Some(cur) = self.cur_bin else {
            self.cur_bin = Some(bin);
            self.partial = true;
            self.acc = iq;
            self.acc_n = 1;
            return Ok(());
        };
        let n = ANTICOGGING_BINS;
        // Bins moved in the sweep direction (wrapping).
        let ahead = if forward {
            (bin + n - cur) % n
        } else {
            (cur + n - bin) % n
        };
        if ahead == 0 || ahead > n / 2 {
            // Same bin, or jitter backwards: keep accumulating.
            self.acc += iq;
            self.acc_n += 1;
            return Ok(());
        }
        if ahead > MAX_SKIP {
            return Err(CalError::TrackingError);
        }
        let avg = self.acc / self.acc_n as f32;
        // Bins skipped in a single period get the same value.
        let first = if self.partial { 1 } else { 0 };
        self.partial = false;
        for k in first..ahead {
            let b = if forward {
                (cur + k) % n
            } else {
                (cur + n - k) % n
            };
            self.store(b, avg, table);
        }
        self.cur_bin = Some(bin);
        self.acc = iq;
        self.acc_n = 1;
        Ok(())
    }

    /// Advance one period. `theta_m` is the raw sensor angle (rad, `0..TAU`),
    /// `position`/`velocity` the PLL estimates (turns, turns/s, sensor
    /// direction). `table` is filled in place (its previous contents are
    /// lost); don't use it for feed-forward while this runs.
    pub fn tick(
        &mut self,
        theta_m: f32,
        position: Turns,
        velocity: f32,
        dt: f32,
        table: &mut AnticoggingTable,
    ) -> AnticoggingStep {
        let c = self.cfg;
        let start = *self.start.get_or_insert_with(|| {
            table.scale = c.max_current / i16::MAX as f32;
            table.bias = 0.0;
            position
        });
        let pos = position.diff(start) * TAU;
        let vel = velocity * TAU;
        let k = (c.velocity_filter * dt).min(1.0);
        self.velocity += k * (vel - self.velocity);

        let travel = TAU + 2.0 * OVERLAP;
        let swept = |n: u32| c.speed * (n as f32 * dt);
        let (v_ref, recording) = match self.phase {
            Phase::SettleForward | Phase::SettleBackward => {
                self.t += dt;
                if self.t >= c.settle_time {
                    self.t = 0.0;
                    self.phase = if self.phase == Phase::SettleForward {
                        Phase::Forward
                    } else {
                        Phase::Backward
                    };
                }
                (0.0, false)
            }
            Phase::Forward => {
                self.n += 1;
                self.target = swept(self.n);
                if self.target >= travel {
                    self.n = 0;
                    self.target = travel;
                    self.phase = Phase::SettleBackward;
                    self.cur_bin = None;
                }
                (
                    c.speed,
                    self.phase == Phase::Forward && self.target > OVERLAP,
                )
            }
            Phase::Backward => {
                self.n += 1;
                self.target = travel - swept(self.n);
                if self.target <= 0.0 {
                    return self.finish(table);
                }
                (-c.speed, self.target < travel - OVERLAP)
            }
        };

        let e = self.target - pos;
        if libm::fabsf(e) > c.max_error || !e.is_finite() {
            return AnticoggingStep::Done(Err(CalError::TrackingError));
        }
        let u_pd = c.kp * e + c.kd * (v_ref - self.velocity);
        let lim = c.max_current;
        let u = (u_pd + self.integral).clamp(-lim, lim);
        // Anti-windup: integrate only while unsaturated.
        if libm::fabsf(u_pd + self.integral) < lim {
            self.integral += c.ki * e * dt;
        }
        let iq = self.dir * u;

        if recording {
            let forward = self.phase == Phase::Forward;
            if let Err(e) = self.record(theta_m, iq, forward, table) {
                return AnticoggingStep::Done(Err(e));
            }
        }
        AnticoggingStep::Iq(iq)
    }

    fn finish(&mut self, table: &mut AnticoggingTable) -> AnticoggingStep {
        if self.bwd_count < ANTICOGGING_BINS {
            return AnticoggingStep::Done(Err(CalError::NoMotion));
        }
        let n = ANTICOGGING_BINS as f32;
        let mean = self.sum / n;
        table.bias = mean;
        let var = (self.sum_sq / n - mean * mean).max(0.0);
        let friction = if self.friction_n > 0 {
            self.dir * self.friction_sum / self.friction_n as f32
        } else {
            0.0
        };
        // O(1): this runs in the current-loop ISR, a scan of the table
        // would overrun the period.
        let peak = (self.max - mean).max(mean - self.min);
        AnticoggingStep::Done(Ok(AnticoggingSummary {
            peak,
            rms: libm::sqrtf(var),
            bias: mean,
            friction: libm::fabsf(friction),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_interpolates_and_wraps() {
        let mut t = AnticoggingTable::zeroed();
        t.scale = 0.001;
        t.bins[0] = 1000;
        t.bins[1] = 2000;
        t.bins[ANTICOGGING_BINS - 1] = -1000;
        let w = TAU / ANTICOGGING_BINS as f32;
        assert!((t.lookup(0.5 * w) - 1.0).abs() < 1e-3);
        assert!((t.lookup(1.0 * w) - 1.5).abs() < 1e-3);
        // Between the last and the first bin.
        assert!(t.lookup(0.0).abs() < 1e-3);
        assert!((t.lookup(TAU + 0.5 * w) - 1.0).abs() < 1e-3);
        assert!((t.lookup(-0.5 * w) + 1.0).abs() < 1e-3);
        t.bias = 0.5;
        assert!((t.lookup(0.5 * w) - 0.5).abs() < 1e-3);
        assert!((t.peak() - 1.5).abs() < 1e-3);
    }

    #[test]
    fn bin_index_wraps() {
        assert_eq!(AnticoggingTable::bin_index(0.0), 0);
        assert_eq!(AnticoggingTable::bin_index(-1e-4), ANTICOGGING_BINS - 1);
        assert_eq!(AnticoggingTable::bin_index(TAU + 1e-4), 0);
    }

    #[test]
    fn tuned_matches_default() {
        let t = AnticoggingConfig::tuned(0.05 / 0.675, TAU * 10.0);
        let d = AnticoggingConfig::default();
        assert!((t.kp / d.kp - 1.0).abs() < 0.01);
        assert!((t.ki / d.ki - 1.0).abs() < 0.01);
        assert!((t.kd / d.kd - 1.0).abs() < 0.01);
    }

    #[test]
    fn table_size() {
        assert!(core::mem::size_of::<AnticoggingTable>() <= 2 * ANTICOGGING_BINS + 8);
        assert!(core::mem::size_of::<AnticoggingCalibration>() < 1100);
    }
}
