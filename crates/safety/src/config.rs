//! Safety thresholds.

use crate::BrakeConfig;

/// All safety thresholds. Units: V, A, °C, rad/s (mechanical), µs.
///
/// Defaults target a 24–48 V supply with a hoverboard hub motor on the MKS
/// XDrive Mini (board rating 56 V, 0.5 mΩ shunts).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SafetyConfig {
    /// Overvoltage trip (latched). Default 56 V = board maximum, equal to the
    /// brake's hard overvoltage: the brake disables gates instantly in the
    /// ISR, the supervisor then latches the fault. Use a supply ≤ 48 V.
    pub overvoltage: f32,
    /// Undervoltage trip. Default 10 V (DRV8301 PVDD UVLO is ~6 V).
    /// Latches only while the power stage is enabled; in Boot/Idle it merely
    /// blocks arming and calibration.
    pub undervoltage: f32,
    /// Bus voltage hysteresis for clearing/arming. Default 1 V.
    pub voltage_hysteresis: f32,
    /// Software overcurrent trip on phase current magnitude. Default 35 A
    /// (the shunt amplifier at gain 80 reads ±41 A).
    pub overcurrent: f32,
    /// FET temperature where linear derating starts. Default 80 °C.
    pub fet_temp_warn: f32,
    /// FET temperature trip (derating reaches 0 here). Default 100 °C.
    pub fet_temp_trip: f32,
    /// Motor temperature where derating starts. Default 80 °C.
    pub motor_temp_warn: f32,
    /// Motor temperature trip. Default 100 °C.
    pub motor_temp_trip: f32,
    /// Temperature hysteresis below the trip for clearing/arming. Default 5 °C.
    pub temp_hysteresis: f32,
    /// Velocity runaway limit, |rad/s| mechanical. Default 30 rad/s
    /// (~4.8 rev/s, ~1700 °/s, well beyond hand speed). Checked only while the
    /// power stage is enabled, so spinning the wheel by hand never trips it.
    pub velocity_limit: f32,
    /// Consecutive ticks with an encoder error before tripping (filters single
    /// bit errors). `0`/`1` = trip immediately. Default 3.
    pub encoder_error_limit: u16,
    /// If true a gate driver warning latches a fault; otherwise it is only
    /// logged and reported as a warning. Default `true` (conservative).
    pub gate_warning_trips: bool,
    /// Arming soft-start: torque limit ramps 0 → 1 over this time. Default 0.5 s.
    pub arm_ramp_us: u32,
    /// No USB traffic for this long → host timeout. Default 100 ms.
    pub host_timeout_us: u32,
    /// Torque fades 1 → 0 over this time after a host timeout (and back up at
    /// the same rate when traffic resumes). Default 250 ms.
    pub host_fade_us: u32,
    /// Brake chopper thresholds.
    pub brake: BrakeConfig,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        SafetyConfig {
            overvoltage: 56.0,
            undervoltage: 10.0,
            voltage_hysteresis: 1.0,
            overcurrent: 35.0,
            fet_temp_warn: 80.0,
            fet_temp_trip: 100.0,
            motor_temp_warn: 80.0,
            motor_temp_trip: 100.0,
            temp_hysteresis: 5.0,
            velocity_limit: 30.0,
            encoder_error_limit: 3,
            gate_warning_trips: true,
            arm_ramp_us: 500_000,
            host_timeout_us: 100_000,
            host_fade_us: 250_000,
            brake: BrakeConfig::default(),
        }
    }
}

/// Inconsistent configuration detected by [`SafetyConfig::validate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// Need `undervoltage < brake.start_voltage <= brake.full_voltage <=
    /// brake.hard_overvoltage <= overvoltage`.
    VoltageOrder,
    /// Need `warn < trip` for FET and motor temperature.
    TemperatureOrder,
    /// A threshold, hysteresis or limit is negative or not finite.
    InvalidValue,
}

impl SafetyConfig {
    /// Check that the thresholds are consistent.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let vals = [
            self.overvoltage,
            self.undervoltage,
            self.voltage_hysteresis,
            self.overcurrent,
            self.fet_temp_warn,
            self.fet_temp_trip,
            self.motor_temp_warn,
            self.motor_temp_trip,
            self.temp_hysteresis,
            self.velocity_limit,
            self.brake.start_voltage,
            self.brake.full_voltage,
            self.brake.hard_overvoltage,
            self.brake.hysteresis,
        ];
        if vals.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err(ConfigError::InvalidValue);
        }
        let b = &self.brake;
        if !(self.undervoltage < b.start_voltage
            && b.start_voltage <= b.full_voltage
            && b.full_voltage <= b.hard_overvoltage
            && b.hard_overvoltage <= self.overvoltage)
        {
            return Err(ConfigError::VoltageOrder);
        }
        if !(self.fet_temp_warn < self.fet_temp_trip && self.motor_temp_warn < self.motor_temp_trip)
        {
            return Err(ConfigError::TemperatureOrder);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        assert_eq!(SafetyConfig::default().validate(), Ok(()));
    }

    #[test]
    fn detects_bad_configs() {
        let d = SafetyConfig::default();
        let c = SafetyConfig {
            overvoltage: 40.0,
            ..d
        };
        assert_eq!(c.validate(), Err(ConfigError::VoltageOrder));
        let c = SafetyConfig {
            undervoltage: 50.0,
            ..d
        };
        assert_eq!(c.validate(), Err(ConfigError::VoltageOrder));
        let c = SafetyConfig {
            fet_temp_warn: 100.0,
            ..d
        };
        assert_eq!(c.validate(), Err(ConfigError::TemperatureOrder));
        let c = SafetyConfig {
            overcurrent: f32::NAN,
            ..d
        };
        assert_eq!(c.validate(), Err(ConfigError::InvalidValue));
        let c = SafetyConfig {
            temp_hysteresis: -1.0,
            ..d
        };
        assert_eq!(c.validate(), Err(ConfigError::InvalidValue));
    }
}
