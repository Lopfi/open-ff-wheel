//! HID PID force-feedback effect engine and local (firmware-side) effects.
//!
//! [`Ffb`] is the whole pipeline: HID PID reports go into [`Ffb::apply`] /
//! [`EffectEngine::create_effect`], and [`Ffb::compute`] turns the current
//! wheel state into a normalised force each FFB tick. [`force_to_iq`]
//! converts that to a current setpoint.
//!
//! # Conventions
//!
//! * **Force** is normalised: `1.0` = configured maximum torque. Output is
//!   always within `±max_output` (≤ 1).
//! * **Sign:** positive force pushes the wheel towards **positive position**
//!   (the same direction in which the steering axis increases). A spring
//!   therefore produces negative force at positive position (pulls to
//!   center), and a damper produces force opposite to velocity.
//! * Game effects follow DirectInput semantics (as OpenFFBoard): a force
//!   "comes from" its direction, so a positive constant force with polar
//!   direction 90° pushes towards **negative** position.
//! * **Position** in [`WheelState`] is normalised to `±1` over the rotation
//!   range (beyond ±1 = past the lock, where endstops act); velocity and
//!   acceleration are in deg/s and deg/s².
//! * **Time** is a monotonic µs timestamp supplied by the caller.
//!
//! `no_std`, allocation-free, host-tested.
#![no_std]
#![deny(missing_docs)]

pub mod config;
pub mod effect;
pub mod engine;
pub mod filter;
pub mod local;
pub mod torque;

pub use config::{ConditionScaling, EffectGains, FfbConfig, FilterConfig};
pub use engine::{ApplyError, EffectEngine, GameForces};
pub use filter::{Biquad, SlewLimiter};
pub use torque::force_to_iq;

use hid_pid::OutputReport;

/// Wheel state fed into [`Ffb::compute`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelState {
    /// Position normalised to the rotation range: `±1` at the locks, not
    /// clamped (see [`hid_pid::normalized_position`]).
    pub position: f32,
    /// Position in degrees from center.
    pub position_deg: f32,
    /// Angular velocity, deg/s.
    pub velocity_dps: f32,
    /// Angular acceleration, deg/s².
    pub acceleration_dps2: f32,
}

/// Per-source force contributions (normalised, after all gains, before
/// output filters), for telemetry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Contributions {
    /// Game constant force.
    pub constant: f32,
    /// Game ramp.
    pub ramp: f32,
    /// Game periodic effects.
    pub periodic: f32,
    /// Game spring.
    pub spring: f32,
    /// Game damper.
    pub damper: f32,
    /// Game inertia.
    pub inertia: f32,
    /// Game friction.
    pub friction: f32,
    /// Local endstop (not affected by gains or filters).
    pub endstop: f32,
    /// Local idle spring.
    pub idle_spring: f32,
    /// Local user damper.
    pub user_damper: f32,
    /// Local user friction.
    pub user_friction: f32,
    /// Local user inertia.
    pub user_inertia: f32,
}

impl Contributions {
    /// Sum of game effect contributions.
    pub fn game(&self) -> f32 {
        self.constant
            + self.ramp
            + self.periodic
            + self.spring
            + self.damper
            + self.inertia
            + self.friction
    }

    /// Sum of local effects except the endstop.
    pub fn local(&self) -> f32 {
        self.idle_spring + self.user_damper + self.user_friction + self.user_inertia
    }
}

/// Result of [`Ffb::compute`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Output {
    /// Total force, normalised, within `±max_output`.
    pub force: f32,
    /// Breakdown per source.
    pub contributions: Contributions,
    /// Number of game effects producing force.
    pub active_effects: u8,
}

/// Complete FFB pipeline: game effects + local effects + filters.
#[derive(Clone, Debug)]
pub struct Ffb<const N: usize = 40> {
    /// The HID PID effect engine (pool, device state).
    pub engine: EffectEngine<N>,
    config: FfbConfig,
    lowpass: Biquad,
    notch: Biquad,
    slew: SlewLimiter,
    last_us: Option<u64>,
}

impl<const N: usize> Ffb<N> {
    /// New pipeline with `config`.
    pub fn new(config: FfbConfig) -> Self {
        let mut s = Self {
            engine: EffectEngine::new(),
            config,
            lowpass: Biquad::passthrough(),
            notch: Biquad::passthrough(),
            slew: SlewLimiter::new(0.0),
            last_us: None,
        };
        s.set_config(config);
        s
    }

    /// Current configuration.
    pub fn config(&self) -> &FfbConfig {
        &self.config
    }

    /// Replace the configuration; filters are redesigned and reset.
    pub fn set_config(&mut self, config: FfbConfig) {
        let fs = config.update_rate_hz;
        self.lowpass = config.lowpass.map_or(Biquad::passthrough(), |f| {
            Biquad::lowpass(f.freq_hz, f.q, fs)
        });
        self.notch = config
            .notch
            .map_or(Biquad::passthrough(), |f| Biquad::notch(f.freq_hz, f.q, fs));
        self.slew.rate_per_s = config.slew_rate_per_s;
        self.config = config;
    }

    /// Apply a PID output report (see [`EffectEngine::apply`]).
    pub fn apply(&mut self, report: &OutputReport, now_us: u64) -> Result<(), ApplyError> {
        self.engine.apply(report, now_us)
    }

    /// Compute the output force for time `now_us` and wheel state `s`.
    ///
    /// Pipeline: game effects (effect gain, device gain, per-type gain) +
    /// user effects (+ idle spring when no game effect plays) → global gain
    /// → low-pass → notch → **+ endstop** → slew limit → clamp. Endstops are
    /// always active, regardless of actuator enable, pause or gains. Any
    /// non-finite intermediate resets the filters and yields endstop-only
    /// output.
    pub fn compute(&mut self, now_us: u64, s: &WheelState) -> Output {
        let cfg = self.config;
        let dt = match self.last_us {
            Some(l) if now_us > l && now_us - l < 100_000 => (now_us - l) as f32 * 1e-6,
            _ => 1.0 / cfg.update_rate_hz.max(1.0),
        };
        self.last_us = Some(now_us);

        let g = self.engine.compute(now_us, s, &cfg.condition_scaling);
        let eg = &cfg.effect_gains;
        let gg = cfg.global_gain.clamp(0.0, 1.0);
        let idle = g.active_effects == 0 || !self.engine.output_enabled();
        let mut c = Contributions {
            constant: g.constant * eg.constant * gg,
            ramp: g.ramp * eg.ramp * gg,
            periodic: g.periodic * eg.periodic * gg,
            spring: g.spring * eg.spring * gg,
            damper: g.damper * eg.damper * gg,
            inertia: g.inertia * eg.inertia * gg,
            friction: g.friction * eg.friction * gg,
            endstop: local::endstop(s, &cfg),
            idle_spring: if idle {
                local::idle_spring(s, &cfg) * gg
            } else {
                0.0
            },
            user_damper: local::user_damper(s, &cfg) * gg,
            user_friction: local::user_friction(s, &cfg) * gg,
            user_inertia: local::user_inertia(s, &cfg) * gg,
        };

        let mut effects = c.game() + c.local();
        if !effects.is_finite() {
            effects = 0.0;
            c = Contributions {
                endstop: c.endstop,
                ..Default::default()
            };
            self.lowpass.reset();
            self.notch.reset();
        }
        let mut filtered = self.notch.process(self.lowpass.process(effects));
        if !filtered.is_finite() {
            self.lowpass.reset();
            self.notch.reset();
            filtered = 0.0;
        }
        let max = if cfg.max_output.is_finite() {
            cfg.max_output.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let total = (filtered + c.endstop).clamp(-max, max);
        let mut force = self.slew.process(total, dt);
        if !force.is_finite() {
            self.slew.reset(0.0);
            force = 0.0;
        }
        Output {
            force: force.clamp(-max, max),
            contributions: c,
            active_effects: g.active_effects,
        }
    }
}

impl<const N: usize> Default for Ffb<N> {
    fn default() -> Self {
        Self::new(FfbConfig::default())
    }
}

#[cfg(test)]
mod tests;
