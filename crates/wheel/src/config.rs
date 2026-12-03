//! Mapping between the persisted [`Settings`] and the runtime configuration
//! structs of `foc-core` and `safety`.

use core::f32::consts::TAU;
use ffb_core::{EffectGains, FfbConfig, FilterConfig};
use foc_core::controller::CalibrationResult;
use foc_core::anticogging::AnticoggingConfig;
use foc_core::{ElectricalAngle, MotorConfig};
use protocol::Settings;
use safety::{BrakeConfig, SafetyConfig, ThermalConfig};

/// Rotor + wheel inertia assumed for the anticogging position loop (kg·m²).
/// Not in the settings yet; a hub motor with a 30 cm wheel is ≈ 0.03–0.08.
pub const ASSUMED_INERTIA: f32 = 0.05;

/// Winding-to-ambient thermal resistance (K/W) of the motor thermal model.
/// Not in the settings yet; rough guess for a hoverboard hub motor.
pub const MOTOR_THERMAL_RESISTANCE: f32 = 1.5;
/// Motor thermal time constant (s).
pub const MOTOR_THERMAL_TIME_CONSTANT: f32 = 600.0;
/// Ambient temperature assumed by the motor thermal model (°C).
pub const MOTOR_AMBIENT: f32 = 30.0;

/// Motor controller configuration from settings.
pub fn motor_config(s: &Settings) -> MotorConfig {
    let m = &s.motor;
    MotorConfig {
        resistance: m.resistance_ohm,
        inductance: m.inductance_h,
        electrical: m.calibrated.then_some(ElectricalAngle {
            pole_pairs: m.pole_pairs,
            inverted: m.direction_inverted,
            offset: m.encoder_offset_rad,
        }),
        current_bandwidth: m.current_bandwidth_rad_s,
        current_limit: m.current_limit_a,
        pll_bandwidth: 1000.0,
        angle_delay_periods: 1.0,
    }
}

/// Motor thermal model (used when no motor temperature sensor is fitted).
pub fn thermal_config(s: &Settings) -> ThermalConfig {
    ThermalConfig {
        resistance: s.motor.resistance_ohm,
        resistance_tempco: 0.0039,
        thermal_resistance: MOTOR_THERMAL_RESISTANCE,
        time_constant: MOTOR_THERMAL_TIME_CONSTANT,
        ambient: MOTOR_AMBIENT,
    }
}

/// Anticogging calibration settings: a 10 Hz position loop tuned for the
/// configured torque constant and [`ASSUMED_INERTIA`] (works from ≈ 0.4× to
/// > 3× that inertia in simulation).
pub fn anticogging_config(s: &Settings) -> AnticoggingConfig {
    let jk = ASSUMED_INERTIA / s.motor.kt_nm_per_a.max(0.01);
    AnticoggingConfig {
        max_current: (s.motor.current_limit_a * 0.5).clamp(0.5, 10.0),
        ..AnticoggingConfig::tuned(jk, TAU * 10.0)
    }
}

/// Brake chopper configuration from settings.
pub fn brake_config(s: &Settings) -> BrakeConfig {
    BrakeConfig {
        start_voltage: s.brake.start_v,
        full_voltage: s.brake.full_v,
        hard_overvoltage: s.safety.vbus_max_v,
        ..BrakeConfig::default()
    }
}

/// Safety supervisor configuration from settings. Fields the settings don't
/// expose keep the `safety` defaults.
pub fn safety_config(s: &Settings) -> SafetyConfig {
    let d = SafetyConfig::default();
    let sf = &s.safety;
    SafetyConfig {
        overvoltage: sf.vbus_max_v,
        undervoltage: sf.vbus_min_v,
        // Software overcurrent somewhat above the commanded limit.
        overcurrent: (s.motor.current_limit_a * 1.5).max(d.overcurrent.min(5.0)),
        fet_temp_warn: sf.fet_temp_derate_c,
        fet_temp_trip: sf.fet_temp_max_c,
        motor_temp_warn: sf.motor_temp_max_c - 20.0,
        motor_temp_trip: sf.motor_temp_max_c,
        // 0 disables the host timeout.
        host_timeout_us: if sf.host_timeout_ms == 0 {
            u32::MAX
        } else {
            sf.host_timeout_ms.saturating_mul(1000)
        },
        brake: brake_config(s),
        ..d
    }
}

/// FFB engine configuration from settings, for a loop running at `rate_hz`.
///
/// Settings in N·m are normalised by `wheel.max_torque_nm` (FFB force 1.0 =
/// max torque). The idle/user effect strengths (`0..=1`) map to:
/// - idle spring: 1.0 → full force at 100° from center, limited to 30 %
/// - damper: 1.0 → full force at 2000 °/s
/// - friction: 1.0 → 10 % constant drag
/// - inertia: 1.0 → full force at 100 000 °/s²
pub fn ffb_config(s: &Settings, rate_hz: f32) -> FfbConfig {
    let f = &s.ffb;
    let max_nm = s.wheel.max_torque_nm.max(0.01);
    let opt = |hz: f32, q: f32| (hz > 0.0).then_some(FilterConfig { freq_hz: hz, q });
    FfbConfig {
        update_rate_hz: rate_hz,
        global_gain: s.wheel.overall_gain,
        effect_gains: EffectGains {
            constant: f.gain_constant,
            ramp: f.gain_ramp,
            periodic: f.gain_periodic,
            spring: f.gain_spring,
            damper: f.gain_damper,
            inertia: f.gain_inertia,
            friction: f.gain_friction,
        },
        endstop_stiffness_per_deg: f.endstop_stiffness_nm_per_deg / max_nm,
        endstop_damping_per_dps: f.endstop_damping_nm_s_per_deg / max_nm,
        idle_spring_per_deg: f.idle_spring * 0.01,
        idle_spring_max: 0.3,
        user_damper_per_dps: f.idle_damper / 2000.0,
        user_friction: f.idle_friction * 0.1,
        user_inertia_per_dps2: f.idle_inertia / 100_000.0,
        lowpass: opt(f.lowpass_hz, core::f32::consts::FRAC_1_SQRT_2),
        notch: opt(f.notch_hz, f.notch_q.max(0.1)),
        slew_rate_per_s: f.slew_rate_nm_per_s / max_nm,
        ..FfbConfig::default()
    }
}

/// Write a successful calibration result into the settings. Returns `false`
/// for failed results (settings unchanged).
pub fn apply_calibration(s: &mut Settings, r: &CalibrationResult) -> bool {
    match *r {
        CalibrationResult::Resistance(Ok(v)) => s.motor.resistance_ohm = v,
        CalibrationResult::Inductance(Ok(v)) => s.motor.inductance_h = v,
        CalibrationResult::Encoder(Ok(ea)) => {
            s.motor.pole_pairs = ea.pole_pairs;
            s.motor.direction_inverted = ea.inverted;
            s.motor.encoder_offset_rad = ea.offset % TAU;
            s.motor.calibrated = true;
        }
        // The table stays in the motor controller (persisting it is open).
        CalibrationResult::Anticogging(Ok(_)) => {}
        CalibrationResult::StepResponse(Ok(_)) => {}
        CalibrationResult::CurrentOffsets(_) => {}
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_map_and_validate() {
        let s = Settings::default();
        assert!(safety_config(&s).validate().is_ok());
        let m = motor_config(&s);
        assert_eq!(m.electrical.is_some(), s.motor.calibrated);
        assert_eq!(m.current_limit, s.motor.current_limit_a);
        let f = ffb_config(&s, 2000.0);
        assert!(f.endstop_stiffness_per_deg > 0.0 && f.max_output == 1.0);
    }

    #[test]
    fn encoder_result_marks_calibrated() {
        let mut s = Settings::default();
        s.motor.calibrated = false;
        let ok = apply_calibration(
            &mut s,
            &CalibrationResult::Encoder(Ok(ElectricalAngle {
                pole_pairs: 14,
                inverted: true,
                offset: 1.0,
            })),
        );
        assert!(ok && s.motor.calibrated && s.motor.pole_pairs == 14);
        assert!(motor_config(&s).electrical.is_some());
        assert!(!apply_calibration(
            &mut s,
            &CalibrationResult::Resistance(Err(foc_core::calibration::CalError::OpenCircuit))
        ));
    }
}
