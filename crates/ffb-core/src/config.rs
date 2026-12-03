//! User-tunable FFB settings.
//!
//! All forces are fractions of the configured maximum torque (`1.0` = full
//! torque); see the crate docs for the sign convention.

/// Per-effect-type gain sliders for game effects (`1.0` = 100 %).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectGains {
    /// Constant force.
    pub constant: f32,
    /// Ramp.
    pub ramp: f32,
    /// Periodic (sine, square, triangle, sawtooth).
    pub periodic: f32,
    /// Spring condition.
    pub spring: f32,
    /// Damper condition.
    pub damper: f32,
    /// Inertia condition.
    pub inertia: f32,
    /// Friction condition.
    pub friction: f32,
}

impl Default for EffectGains {
    fn default() -> Self {
        Self {
            constant: 1.0,
            ramp: 1.0,
            periodic: 1.0,
            spring: 1.0,
            damper: 1.0,
            inertia: 1.0,
            friction: 1.0,
        }
    }
}

/// How the velocity / acceleration metrics of game condition effects map to
/// the PID's normalised `±32767` metric range.
///
/// 🔍 The PID spec leaves these device-defined. Defaults reproduce
/// OpenFFBoard's internal scalers (damper ×40, friction ×45, inertia ×4 on
/// deg/s and deg/s² against a 0x7FFF full scale).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConditionScaling {
    /// Velocity (deg/s) that corresponds to a full-scale damper metric.
    pub damper_full_scale_dps: f32,
    /// Acceleration (deg/s²) that corresponds to a full-scale inertia metric.
    pub inertia_full_scale_dps2: f32,
    /// Velocity (deg/s) that corresponds to a full-scale friction metric.
    pub friction_full_scale_dps: f32,
    /// Friction ramps up smoothly from 0 to full over this fraction of the
    /// friction full scale (avoids chatter around zero velocity;
    /// OpenFFBoard default 25 %).
    pub friction_rampup: f32,
}

impl Default for ConditionScaling {
    fn default() -> Self {
        Self {
            damper_full_scale_dps: 32767.0 / 40.0,
            inertia_full_scale_dps2: 32767.0 / 4.0,
            friction_full_scale_dps: 32767.0 / 45.0,
            friction_rampup: 0.25,
        }
    }
}

/// A second-order filter setting.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilterConfig {
    /// Center / cutoff frequency in Hz.
    pub freq_hz: f32,
    /// Quality factor.
    pub q: f32,
}

/// All FFB settings. `Default` gives a conservative, usable setup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FfbConfig {
    /// Rate at which [`crate::Ffb::compute`] is called (Hz); used to design
    /// the output filters.
    pub update_rate_hz: f32,
    /// Global gain applied to game + user effects (not to endstops), `0..=1`.
    pub global_gain: f32,
    /// Per-effect-type game gains.
    pub effect_gains: EffectGains,
    /// Condition metric scaling.
    pub condition_scaling: ConditionScaling,

    /// ⚠️ Endstop stiffness: force per degree beyond the rotation range.
    pub endstop_stiffness_per_deg: f32,
    /// ⚠️ Endstop damping: force per deg/s while beyond the rotation range.
    pub endstop_damping_per_dps: f32,
    /// ⚠️ Maximum endstop force, `0..=1`.
    pub endstop_max: f32,

    /// Idle spring stiffness (force per degree from center), active while no
    /// game effect is playing. 0 disables it.
    pub idle_spring_per_deg: f32,
    /// Idle spring force limit.
    pub idle_spring_max: f32,
    /// User damper: force per deg/s (always active).
    pub user_damper_per_dps: f32,
    /// User friction: force magnitude (always active).
    pub user_friction: f32,
    /// Velocity (deg/s) over which user friction ramps from 0 to full.
    pub user_friction_rampup_dps: f32,
    /// User inertia: force per deg/s² (always active).
    pub user_inertia_per_dps2: f32,

    /// Optional low-pass on the effect sum (before endstops are added).
    pub lowpass: Option<FilterConfig>,
    /// Optional notch on the effect sum (e.g. a mechanical resonance).
    pub notch: Option<FilterConfig>,
    /// ⚠️ Slew rate limit on the final output, in full-scale per second
    /// (`0` or non-finite disables it).
    pub slew_rate_per_s: f32,
    /// ⚠️ Final output clamp, `0..=1`.
    pub max_output: f32,
}

impl Default for FfbConfig {
    fn default() -> Self {
        Self {
            update_rate_hz: 2000.0,
            global_gain: 1.0,
            effect_gains: EffectGains::default(),
            condition_scaling: ConditionScaling::default(),
            endstop_stiffness_per_deg: 0.1,
            endstop_damping_per_dps: 0.002,
            endstop_max: 1.0,
            idle_spring_per_deg: 0.004,
            idle_spring_max: 0.2,
            user_damper_per_dps: 0.0001,
            user_friction: 0.0,
            user_friction_rampup_dps: 10.0,
            user_inertia_per_dps2: 0.0,
            lowpass: Some(FilterConfig {
                freq_hz: 400.0,
                q: core::f32::consts::FRAC_1_SQRT_2,
            }),
            notch: None,
            slew_rate_per_s: 200.0,
            max_output: 1.0,
        }
    }
}
