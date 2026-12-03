//! A single PID effect: parameters, playback timing and force evaluation.
//!
//! Levels from the host (`±32767`) are stored normalised to `±1.0`; times are
//! stored in µs. Forces computed here are in the **DirectInput frame** (before
//! the direction projection and sign flip done by the engine), except for
//! conditions, which directly return the force on the wheel.

use core::f32::consts::PI;
use hid_pid::{EffectType, SetCondition, SetEffect, SetEnvelope, SetPeriodic, DURATION_INFINITE};

const FULL: f32 = 32767.0;

fn norm_i(v: i16) -> f32 {
    (v as f32 / FULL).clamp(-1.0, 1.0)
}
fn norm_u(v: u16) -> f32 {
    (v as f32 / FULL).clamp(0.0, 1.0)
}

/// Condition parameter block, normalised.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Condition {
    /// Center point, `±1`.
    pub cp_offset: f32,
    /// Coefficient above the center, `±1`.
    pub positive_coefficient: f32,
    /// Coefficient below the center, `±1`.
    pub negative_coefficient: f32,
    /// Saturation above the center, `0..=1`.
    pub positive_saturation: f32,
    /// Saturation below the center, `0..=1`.
    pub negative_saturation: f32,
    /// Dead band, `0..=1`.
    pub dead_band: f32,
}

impl Condition {
    /// From a Set Condition report.
    pub fn from_report(r: &SetCondition) -> Self {
        Self {
            cp_offset: norm_i(r.cp_offset),
            positive_coefficient: norm_i(r.positive_coefficient),
            negative_coefficient: norm_i(r.negative_coefficient),
            positive_saturation: norm_u(r.positive_saturation),
            negative_saturation: norm_u(r.negative_saturation),
            dead_band: norm_u(r.dead_band),
        }
    }

    /// PID condition formula for a normalised metric (position, velocity or
    /// acceleration): `coef · (metric − (cp ± deadband))`, saturated to
    /// `[−negative_saturation, +positive_saturation]`.
    ///
    /// The result is the condition "force" in PID terms; the wheel force is
    /// its negation (a spring with positive coefficients pulls to center).
    /// 🔍 As in OpenFFBoard, a saturation of 0 yields no force.
    pub fn metric_force(&self, metric: f32) -> f32 {
        let hi = self.cp_offset + self.dead_band;
        let lo = self.cp_offset - self.dead_band;
        let f = if metric > hi {
            self.positive_coefficient * (metric - hi)
        } else if metric < lo {
            self.negative_coefficient * (metric - lo)
        } else {
            0.0
        };
        f.clamp(-self.negative_saturation, self.positive_saturation)
    }

    /// Friction: constant-magnitude force opposing motion, ramped in over
    /// `rampup` (normalised velocity) with a half-sine, as OpenFFBoard does.
    /// Center and dead band apply to the velocity metric.
    pub fn friction_force(&self, velocity: f32, rampup: f32) -> f32 {
        let v = velocity - self.cp_offset;
        if libm::fabsf(v) <= self.dead_band {
            return 0.0;
        }
        let v = v - self.dead_band * libm::copysignf(1.0, v);
        let ramp = if rampup > 0.0 && libm::fabsf(v) < rampup {
            (1.0 + libm::sinf(PI * (libm::fabsf(v) / rampup - 0.5))) * 0.5
        } else {
            1.0
        };
        let (coef, sign) = if v >= 0.0 {
            (self.positive_coefficient, 1.0)
        } else {
            (self.negative_coefficient, -1.0)
        };
        (coef * ramp * sign).clamp(-self.negative_saturation, self.positive_saturation)
    }
}

/// Envelope, normalised levels and µs times.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Envelope {
    /// Level at t = 0, `0..=1`.
    pub attack_level: f32,
    /// Level at the end of the effect, `0..=1`.
    pub fade_level: f32,
    /// Attack time, µs.
    pub attack_us: u64,
    /// Fade time, µs.
    pub fade_us: u64,
}

impl Envelope {
    /// From a Set Envelope report.
    pub fn from_report(r: &SetEnvelope) -> Self {
        Self {
            attack_level: norm_u(r.attack_level),
            fade_level: norm_u(r.fade_level),
            attack_us: r.attack_time_ms as u64 * 1000,
            fade_us: r.fade_time_ms as u64 * 1000,
        }
    }

    /// Envelope-shaped magnitude at time `t` (µs into the current loop) for
    /// a sustain level `magnitude ≥ 0`. Attack ramps from `attack_level` to
    /// `magnitude`; the fade (finite durations only) ramps to `fade_level`
    /// over the last `fade_us` of the effect.
    ///
    /// 🔍 OpenFFBoard ignores envelopes on infinite effects entirely; we keep
    /// the attack phase (the spec allows it) and only drop the fade.
    pub fn apply(&self, magnitude: f32, t: u64, duration: Option<u64>) -> f32 {
        let mut m = magnitude;
        if self.attack_us > 0 && t < self.attack_us {
            m = self.attack_level + (m - self.attack_level) * (t as f32 / self.attack_us as f32);
        }
        if let Some(d) = duration {
            if self.fade_us > 0 && t + self.fade_us > d {
                let left = d.saturating_sub(t).min(self.fade_us);
                m = self.fade_level + (m - self.fade_level) * (left as f32 / self.fade_us as f32);
            }
        }
        m
    }
}

/// Unit-amplitude waveform at phase fraction `p ∈ [0, 1)`.
///
/// Sine and square start at 0/+1, triangle starts at its minimum (as
/// OpenFFBoard), sawtooth up rises −1→+1, sawtooth down falls +1→−1.
/// 🔍 OpenFFBoard's sawtooth up/down are mirrored relative to this (and
/// its square starts low); we follow the PID spec wording.
pub fn waveform(t: EffectType, p: f32) -> f32 {
    match t {
        EffectType::Sine => libm::sinf(2.0 * PI * p),
        EffectType::Square => {
            if p < 0.5 {
                1.0
            } else {
                -1.0
            }
        }
        EffectType::Triangle => {
            if p < 0.5 {
                -1.0 + 4.0 * p
            } else {
                3.0 - 4.0 * p
            }
        }
        EffectType::SawtoothUp => -1.0 + 2.0 * p,
        EffectType::SawtoothDown => 1.0 - 2.0 * p,
        _ => 0.0,
    }
}

/// One effect slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Effect {
    /// Effect type.
    pub effect_type: EffectType,
    /// Duration in µs; `None` = infinite.
    pub duration_us: Option<u64>,
    /// Start delay in µs.
    pub start_delay_us: u64,
    /// Sample period in µs (0 = every update).
    pub sample_period_us: u64,
    /// Effect gain, `0..=1`.
    pub gain: f32,
    /// Projection of the effect direction onto the X axis, `−1..=1`
    /// (non-condition effects only).
    pub direction: f32,
    /// Envelope, if one was set.
    pub envelope: Option<Envelope>,
    /// Condition block for the X axis.
    pub condition: Condition,
    /// Constant force magnitude (`±1`) or periodic magnitude (`0..=1`).
    pub magnitude: f32,
    /// Periodic offset, `±1`.
    pub offset: f32,
    /// Periodic phase as a fraction of a period, `0..1`.
    pub phase: f32,
    /// Periodic period, µs (≥ 1 ms).
    pub period_us: u64,
    /// Ramp start level, `±1`.
    pub ramp_start: f32,
    /// Ramp end level, `±1`.
    pub ramp_end: f32,

    /// Playback: started and not yet finished / stopped.
    pub playing: bool,
    /// Playback start time (effective µs, includes start delay).
    pub start_us: u64,
    /// Remaining loop count; `None` = loop forever.
    pub loops: Option<u32>,
    last_sample: Option<(u64, f32)>,
}

impl Effect {
    /// Fresh effect of type `t` with spec defaults.
    pub fn new(t: EffectType) -> Self {
        Self {
            effect_type: t,
            duration_us: None,
            start_delay_us: 0,
            sample_period_us: 0,
            gain: 1.0,
            // 🔍 As OpenFFBoard: no force on X until Set Effect provides a
            // direction (spec-compliant hosts always send it before start).
            direction: 0.0,
            envelope: None,
            condition: Condition::default(),
            magnitude: 0.0,
            offset: 0.0,
            phase: 0.0,
            period_us: 1000,
            ramp_start: 0.0,
            ramp_end: 0.0,
            playing: false,
            start_us: 0,
            loops: Some(1),
            last_sample: None,
        }
    }

    /// Apply a Set Effect report.
    pub fn set_effect(&mut self, r: &SetEffect) {
        if r.effect_type != self.effect_type {
            self.effect_type = r.effect_type;
            self.last_sample = None;
        }
        // 🔍 0 is treated as infinite like OpenFFBoard ("games assuming 0 is infinite").
        self.duration_us = match r.duration_ms {
            0 | DURATION_INFINITE => None,
            d => Some(d as u64 * 1000),
        };
        self.start_delay_us = r.start_delay_ms as u64 * 1000;
        self.sample_period_us = r.sample_period_ms as u64 * 1000;
        self.gain = r.gain as f32 / 255.0;
        self.direction = direction_projection(r);
    }

    /// Apply a Set Periodic report.
    pub fn set_periodic(&mut self, r: &SetPeriodic) {
        self.magnitude = norm_u(r.magnitude);
        self.offset = norm_i(r.offset);
        self.phase = (r.phase % 36000) as f32 / 36000.0;
        self.period_us = r.period_ms.clamp(1, 0x7FFF) as u64 * 1000;
    }

    /// Start playback at effective time `now` with `loop_count` from the
    /// Effect Operation report (🔍 0 → once, 255 → forever).
    pub fn start(&mut self, now: u64, loop_count: u8) {
        self.playing = true;
        self.start_us = now + self.start_delay_us;
        self.loops = match loop_count {
            255 => None,
            0 => Some(1),
            n => Some(n as u32),
        };
        self.last_sample = None;
    }

    /// Stop playback.
    pub fn stop(&mut self) {
        self.playing = false;
    }

    /// Advance timing; returns the time into the current loop (µs) if the
    /// effect is producing force at `now`, stopping it once all loops are done.
    pub fn time_in_loop(&mut self, now: u64) -> Option<u64> {
        if !self.playing || now < self.start_us {
            return None;
        }
        let elapsed = now - self.start_us;
        match self.duration_us {
            None => Some(elapsed),
            Some(d) => {
                let iteration = elapsed / d;
                match self.loops {
                    Some(n) if iteration >= n as u64 => {
                        self.playing = false;
                        None
                    }
                    _ => Some(elapsed % d),
                }
            }
        }
    }

    /// Value of a non-condition effect at loop time `t` and effective time
    /// `now` (for sample-and-hold), in the DirectInput frame, including the
    /// effect gain but not the direction.
    pub fn waveform_value(&mut self, t: u64, now: u64) -> f32 {
        if self.sample_period_us > 0 {
            if let Some((ts, v)) = self.last_sample {
                if now >= ts && now - ts < self.sample_period_us {
                    return v;
                }
            }
        }
        let v = self.compute_value(t) * self.gain;
        self.last_sample = Some((now, v));
        v
    }

    fn shaped(&self, magnitude: f32, t: u64) -> f32 {
        match &self.envelope {
            Some(e) => e.apply(magnitude, t, self.duration_us),
            None => magnitude,
        }
    }

    fn compute_value(&self, t: u64) -> f32 {
        match self.effect_type {
            EffectType::Constant => {
                let m = self.shaped(libm::fabsf(self.magnitude), t);
                libm::copysignf(m, self.magnitude)
            }
            EffectType::Ramp => {
                let level = match self.duration_us {
                    Some(d) => {
                        self.ramp_start + (self.ramp_end - self.ramp_start) * (t as f32 / d as f32)
                    }
                    None => self.ramp_start,
                };
                level * self.shaped(1.0, t)
            }
            ty if ty.is_periodic() => {
                let frac = (t % self.period_us) as f32 / self.period_us as f32 + self.phase;
                let p = frac - libm::floorf(frac);
                self.offset + self.shaped(self.magnitude, t) * waveform(ty, p)
            }
            _ => 0.0,
        }
    }
}

/// Projection of a Set Effect direction onto the X axis (OpenFFBoard):
/// with Direction Enable the direction is a polar angle and X gets
/// `sin(angle)` (90° → +1, 270° → −1); otherwise, if the X axis is enabled,
/// the direction value is mapped linearly `0..36000 → −1..+1`; else 0.
pub fn direction_projection(r: &SetEffect) -> f32 {
    if r.direction_enable {
        libm::sinf(2.0 * PI * r.direction as f32 / 36000.0)
    } else if r.axis_x_enable {
        ((r.direction as f32 - 18000.0) / 18000.0).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}
