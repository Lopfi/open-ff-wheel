//! Persisted device settings.
//!
//! [`Settings`] is the wire and flash format. The board maps it onto the
//! runtime config structs of `foc-core`, `ffb-core` and `safety`; it is
//! intentionally independent of them.
//!
//! Adding a field is a **storage version bump** (see [`crate::storage`]) and
//! a **protocol minor bump** at minimum, because postcard encodes structs
//! positionally.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

use crate::params::{ParamError, ParamId};

/// Version of the [`Settings`] layout, written into the storage header.
pub const SETTINGS_VERSION: u16 = 1;

/// Everything the user can configure. Defaults target a hoverboard hub motor
/// (15 pole pairs) at a 24–48 V bus.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, Schema)]
pub struct Settings {
    /// Motor parameters and calibration results.
    pub motor: MotorSettings,
    /// Wheel geometry and global output scaling.
    pub wheel: WheelSettings,
    /// Force-feedback effect tuning and output filters.
    pub ffb: FfbSettings,
    /// Protection limits.
    pub safety: SafetySettings,
    /// Brake chopper thresholds.
    pub brake: BrakeSettings,
}

/// Motor parameters and calibration results.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct MotorSettings {
    /// Pole pairs.
    pub pole_pairs: u8,
    /// Phase resistance (Ω, per phase).
    pub resistance_ohm: f32,
    /// Phase inductance (H, per phase).
    pub inductance_h: f32,
    /// Torque constant (N·m/A, peak phase current).
    pub kt_nm_per_a: f32,
    /// Electrical angle (rad) at encoder zero.
    pub encoder_offset_rad: f32,
    /// Encoder counts opposite to the positive electrical direction.
    pub direction_inverted: bool,
    /// `true` once pole pairs, offset and direction have been calibrated.
    pub calibrated: bool,
    /// Phase current limit (A).
    pub current_limit_a: f32,
    /// Current-loop bandwidth (rad/s).
    pub current_bandwidth_rad_s: f32,
}

impl Default for MotorSettings {
    fn default() -> Self {
        Self {
            pole_pairs: 15,
            resistance_ohm: 0.1,
            inductance_h: 0.000_3,
            kt_nm_per_a: 0.5,
            encoder_offset_rad: 0.0,
            direction_inverted: false,
            calibrated: false,
            current_limit_a: 10.0,
            current_bandwidth_rad_s: 2000.0,
        }
    }
}

/// Wheel geometry and global output scaling.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct WheelSettings {
    /// Total lock-to-lock rotation (°).
    pub rotation_range_deg: f32,
    /// Offset added to the measured position so the wheel reads 0 at center (°).
    pub center_offset_deg: f32,
    /// Torque at 100 % FFB output (N·m).
    pub max_torque_nm: f32,
    /// Overall FFB gain (0–1).
    pub overall_gain: f32,
}

impl Default for WheelSettings {
    fn default() -> Self {
        Self {
            rotation_range_deg: 900.0,
            center_offset_deg: 0.0,
            max_torque_nm: 5.0,
            overall_gain: 1.0,
        }
    }
}

/// Force-feedback effect tuning and output filters.
///
/// Idle effects are strengths 0–1 relative to the full-scale effect the
/// board defines; they apply whether or not a game is running.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct FfbSettings {
    /// Gain for constant-force effects (0–2).
    pub gain_constant: f32,
    /// Gain for ramp effects (0–2).
    pub gain_ramp: f32,
    /// Gain for periodic effects (sine, square, …) (0–2).
    pub gain_periodic: f32,
    /// Gain for spring effects (0–2).
    pub gain_spring: f32,
    /// Gain for damper effects (0–2).
    pub gain_damper: f32,
    /// Gain for inertia effects (0–2).
    pub gain_inertia: f32,
    /// Gain for friction effects (0–2).
    pub gain_friction: f32,
    /// Endstop spring stiffness beyond the rotation range (N·m/°).
    pub endstop_stiffness_nm_per_deg: f32,
    /// Endstop damping (N·m per °/s).
    pub endstop_damping_nm_s_per_deg: f32,
    /// Always-on centering spring strength (0–1).
    pub idle_spring: f32,
    /// Always-on damper strength (0–1).
    pub idle_damper: f32,
    /// Always-on friction strength (0–1).
    pub idle_friction: f32,
    /// Always-on inertia strength (0–1).
    pub idle_inertia: f32,
    /// Output low-pass cutoff (Hz); 0 disables.
    pub lowpass_hz: f32,
    /// Output notch centre frequency (Hz); 0 disables.
    pub notch_hz: f32,
    /// Output notch quality factor.
    pub notch_q: f32,
    /// Torque slew-rate limit (N·m/s); 0 disables.
    pub slew_rate_nm_per_s: f32,
}

impl Default for FfbSettings {
    fn default() -> Self {
        Self {
            gain_constant: 1.0,
            gain_ramp: 1.0,
            gain_periodic: 1.0,
            gain_spring: 1.0,
            gain_damper: 1.0,
            gain_inertia: 1.0,
            gain_friction: 1.0,
            endstop_stiffness_nm_per_deg: 0.5,
            endstop_damping_nm_s_per_deg: 0.01,
            idle_spring: 0.0,
            idle_damper: 0.05,
            idle_friction: 0.02,
            idle_inertia: 0.0,
            lowpass_hz: 400.0,
            notch_hz: 0.0,
            notch_q: 0.7,
            slew_rate_nm_per_s: 0.0,
        }
    }
}

/// Protection limits.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct SafetySettings {
    /// Bus undervoltage trip (V).
    pub vbus_min_v: f32,
    /// Bus overvoltage trip (V).
    pub vbus_max_v: f32,
    /// FET temperature at which torque derating starts (°C).
    pub fet_temp_derate_c: f32,
    /// FET temperature trip (°C).
    pub fet_temp_max_c: f32,
    /// Motor temperature trip (°C), if a motor sensor is fitted.
    pub motor_temp_max_c: f32,
    /// Fade torque to zero if no USB traffic arrives from the host for this
    /// long (ms); recovers when traffic resumes. 0 disables.
    pub host_timeout_ms: u32,
}

impl Default for SafetySettings {
    fn default() -> Self {
        Self {
            // Matches `safety::SafetyConfig::default()`. 10 V keeps a 12 V
            // bench supply usable during bring-up.
            vbus_min_v: 10.0,
            vbus_max_v: 56.0,
            fet_temp_derate_c: 80.0,
            fet_temp_max_c: 100.0,
            motor_temp_max_c: 100.0,
            host_timeout_ms: 100,
        }
    }
}

/// Brake chopper thresholds. Duty ramps linearly from 0 at `start_v` to
/// 100 % at `full_v`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct BrakeSettings {
    /// Bus voltage where the chopper starts conducting (V).
    pub start_v: f32,
    /// Bus voltage where the chopper is fully on (V).
    pub full_v: f32,
}

impl Default for BrakeSettings {
    fn default() -> Self {
        Self {
            start_v: 50.0,
            full_v: 54.0,
        }
    }
}

impl Settings {
    /// Check every field against its range ([`ParamId::info`], NaN is
    /// always rejected) and then the cross-field constraints:
    ///
    /// - `safety.vbus_min_v < brake.start_v < brake.full_v <= safety.vbus_max_v`
    /// - `safety.fet_temp_derate_c < safety.fet_temp_max_c`
    pub fn validate(&self) -> Result<(), ParamError> {
        for &id in ParamId::ALL {
            id.validate(self.get(id))?;
        }
        let s = &self.safety;
        let b = &self.brake;
        if s.vbus_min_v >= b.start_v {
            return Err(ParamError::Inconsistent(ParamId::BrakeStartV));
        }
        if b.start_v >= b.full_v {
            return Err(ParamError::Inconsistent(ParamId::BrakeFullV));
        }
        if b.full_v > s.vbus_max_v {
            return Err(ParamError::Inconsistent(ParamId::VbusMaxV));
        }
        if s.fet_temp_derate_c >= s.fet_temp_max_c {
            return Err(ParamError::Inconsistent(ParamId::FetTempDerateC));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        assert_eq!(Settings::default().validate(), Ok(()));
    }

    #[test]
    fn cross_field_checks() {
        let mut s = Settings::default();
        s.brake.full_v = s.brake.start_v - 1.0;
        assert_eq!(
            s.validate(),
            Err(ParamError::Inconsistent(ParamId::BrakeFullV))
        );
        let mut s = Settings::default();
        s.safety.vbus_max_v = 53.0;
        assert_eq!(
            s.validate(),
            Err(ParamError::Inconsistent(ParamId::VbusMaxV))
        );
        let mut s = Settings::default();
        s.safety.fet_temp_derate_c = 105.0;
        assert_eq!(
            s.validate(),
            Err(ParamError::Inconsistent(ParamId::FetTempDerateC))
        );
    }

    #[test]
    fn nan_is_rejected() {
        let mut s = Settings::default();
        s.wheel.overall_gain = f32::NAN;
        assert_eq!(
            s.validate(),
            Err(ParamError::OutOfRange(ParamId::OverallGain))
        );
    }
}
