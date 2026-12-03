//! Parameter access by ID.
//!
//! Every [`Settings`] field has a [`ParamId`]. Values travel as
//! [`ParamValue`] and are range-checked on write.
//!
//! ⚠️ Wire stability: postcard encodes [`ParamId`] by variant index, so new
//! parameters must be **appended** to the table, never inserted or reordered.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

use crate::settings::Settings;

/// A parameter value.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub enum ParamValue {
    /// Floating-point value.
    F32(f32),
    /// Unsigned integer value.
    U32(u32),
    /// Boolean flag.
    Bool(bool),
}

/// The value type a parameter expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum ParamKind {
    /// [`ParamValue::F32`].
    F32,
    /// [`ParamValue::U32`].
    U32,
    /// [`ParamValue::Bool`].
    Bool,
}

/// Why a parameter read/write was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum ParamError {
    /// The value's type does not match [`ParamInfo::kind`].
    WrongType(ParamId),
    /// The value is outside [`ParamInfo::min`]..=[`ParamInfo::max`] (or NaN).
    OutOfRange(ParamId),
    /// The value is in range but conflicts with another setting
    /// (see [`Settings::validate`]).
    Inconsistent(ParamId),
    /// The device refuses to change this parameter while armed.
    NotWhileArmed(ParamId),
}

impl core::fmt::Display for ParamError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongType(id) => write!(f, "{}: wrong value type", id.name()),
            Self::OutOfRange(id) => {
                let i = id.info();
                write!(f, "{}: out of range [{}, {}]", i.name, i.min, i.max)
            }
            Self::Inconsistent(id) => {
                write!(f, "{}: conflicts with another setting", id.name())
            }
            Self::NotWhileArmed(id) => write!(f, "{}: cannot change while armed", id.name()),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for ParamError {}

/// Static metadata for a parameter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamInfo {
    /// Dotted name matching the [`Settings`] field path, e.g. `wheel.rotation_range_deg`.
    pub name: &'static str,
    /// Expected value type.
    pub kind: ParamKind,
    /// Inclusive lower bound (ignored for bools).
    pub min: f32,
    /// Inclusive upper bound (ignored for bools).
    pub max: f32,
    /// One-line description.
    pub description: &'static str,
}

/// Conversion between a settings field type and [`ParamValue`].
trait Field: Sized {
    const KIND: ParamKind;
    fn to_value(self) -> ParamValue;
    fn from_value(v: ParamValue) -> Option<Self>;
}

impl Field for f32 {
    const KIND: ParamKind = ParamKind::F32;
    fn to_value(self) -> ParamValue {
        ParamValue::F32(self)
    }
    fn from_value(v: ParamValue) -> Option<Self> {
        match v {
            ParamValue::F32(x) => Some(x),
            _ => None,
        }
    }
}

impl Field for u32 {
    const KIND: ParamKind = ParamKind::U32;
    fn to_value(self) -> ParamValue {
        ParamValue::U32(self)
    }
    fn from_value(v: ParamValue) -> Option<Self> {
        match v {
            ParamValue::U32(x) => Some(x),
            _ => None,
        }
    }
}

impl Field for u8 {
    const KIND: ParamKind = ParamKind::U32;
    fn to_value(self) -> ParamValue {
        ParamValue::U32(self as u32)
    }
    fn from_value(v: ParamValue) -> Option<Self> {
        u32::from_value(v).and_then(|x| u8::try_from(x).ok())
    }
}

impl Field for bool {
    const KIND: ParamKind = ParamKind::Bool;
    fn to_value(self) -> ParamValue {
        ParamValue::Bool(self)
    }
    fn from_value(v: ParamValue) -> Option<Self> {
        match v {
            ParamValue::Bool(x) => Some(x),
            _ => None,
        }
    }
}

macro_rules! params {
    ($( $id:ident = $name:literal, $ty:ident [$min:expr, $max:expr], $doc:literal => $($field:ident).+ ; )*) => {
        /// Identifies one [`Settings`] field. Append-only (see module docs).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Schema)]
        pub enum ParamId {
            $( #[doc = $doc] $id, )*
        }

        impl ParamId {
            /// Every parameter, in wire order.
            pub const ALL: &'static [ParamId] = &[$(ParamId::$id),*];

            /// Static metadata (name, type, range, description).
            pub const fn info(self) -> ParamInfo {
                match self {
                    $(ParamId::$id => ParamInfo {
                        name: $name,
                        kind: <$ty as Field>::KIND,
                        min: $min as f32,
                        max: $max as f32,
                        description: $doc,
                    },)*
                }
            }
        }

        impl Settings {
            /// Read one parameter.
            pub fn get(&self, id: ParamId) -> ParamValue {
                match id {
                    $(ParamId::$id => Field::to_value(self.$($field).+),)*
                }
            }

            /// Write one parameter without any range checks.
            fn set_unchecked(&mut self, id: ParamId, v: ParamValue) -> Result<(), ParamError> {
                match id {
                    $(ParamId::$id => {
                        self.$($field).+ = Field::from_value(v).ok_or(ParamError::WrongType(id))?
                    })*
                }
                Ok(())
            }
        }
    };
}

params! {
    MotorPolePairs = "motor.pole_pairs", u8 [1, 64], "Motor pole pairs." => motor.pole_pairs;
    MotorResistance = "motor.resistance_ohm", f32 [0.001, 10.0], "Phase resistance (Ω)." => motor.resistance_ohm;
    MotorInductance = "motor.inductance_h", f32 [0.000_001, 0.1], "Phase inductance (H)." => motor.inductance_h;
    MotorKt = "motor.kt_nm_per_a", f32 [0.001, 10.0], "Torque constant (N·m/A)." => motor.kt_nm_per_a;
    MotorEncoderOffset = "motor.encoder_offset_rad", f32 [-core::f32::consts::TAU, core::f32::consts::TAU], "Electrical angle at encoder zero (rad)." => motor.encoder_offset_rad;
    MotorDirectionInverted = "motor.direction_inverted", bool [0, 1], "Encoder direction inverted." => motor.direction_inverted;
    MotorCalibrated = "motor.calibrated", bool [0, 1], "Motor calibration valid." => motor.calibrated;
    MotorCurrentLimit = "motor.current_limit_a", f32 [0.1, 60.0], "Phase current limit (A)." => motor.current_limit_a;
    MotorCurrentBandwidth = "motor.current_bandwidth_rad_s", f32 [100.0, 20_000.0], "Current-loop bandwidth (rad/s)." => motor.current_bandwidth_rad_s;
    RotationRange = "wheel.rotation_range_deg", f32 [90.0, 3600.0], "Lock-to-lock rotation (°)." => wheel.rotation_range_deg;
    CenterOffset = "wheel.center_offset_deg", f32 [-1800.0, 1800.0], "Center offset (°)." => wheel.center_offset_deg;
    MaxTorque = "wheel.max_torque_nm", f32 [0.0, 40.0], "Torque at 100 % FFB (N·m)." => wheel.max_torque_nm;
    OverallGain = "wheel.overall_gain", f32 [0.0, 1.0], "Overall FFB gain (0–1)." => wheel.overall_gain;
    GainConstant = "ffb.gain_constant", f32 [0.0, 2.0], "Constant-force gain." => ffb.gain_constant;
    GainRamp = "ffb.gain_ramp", f32 [0.0, 2.0], "Ramp gain." => ffb.gain_ramp;
    GainPeriodic = "ffb.gain_periodic", f32 [0.0, 2.0], "Periodic gain." => ffb.gain_periodic;
    GainSpring = "ffb.gain_spring", f32 [0.0, 2.0], "Spring gain." => ffb.gain_spring;
    GainDamper = "ffb.gain_damper", f32 [0.0, 2.0], "Damper gain." => ffb.gain_damper;
    GainInertia = "ffb.gain_inertia", f32 [0.0, 2.0], "Inertia gain." => ffb.gain_inertia;
    GainFriction = "ffb.gain_friction", f32 [0.0, 2.0], "Friction gain." => ffb.gain_friction;
    EndstopStiffness = "ffb.endstop_stiffness_nm_per_deg", f32 [0.0, 10.0], "Endstop stiffness (N·m/°)." => ffb.endstop_stiffness_nm_per_deg;
    EndstopDamping = "ffb.endstop_damping_nm_s_per_deg", f32 [0.0, 1.0], "Endstop damping (N·m·s/°)." => ffb.endstop_damping_nm_s_per_deg;
    IdleSpring = "ffb.idle_spring", f32 [0.0, 1.0], "Idle spring strength (0–1)." => ffb.idle_spring;
    IdleDamper = "ffb.idle_damper", f32 [0.0, 1.0], "Idle damper strength (0–1)." => ffb.idle_damper;
    IdleFriction = "ffb.idle_friction", f32 [0.0, 1.0], "Idle friction strength (0–1)." => ffb.idle_friction;
    IdleInertia = "ffb.idle_inertia", f32 [0.0, 1.0], "Idle inertia strength (0–1)." => ffb.idle_inertia;
    LowpassHz = "ffb.lowpass_hz", f32 [0.0, 2000.0], "Output low-pass cutoff (Hz, 0 = off)." => ffb.lowpass_hz;
    NotchHz = "ffb.notch_hz", f32 [0.0, 1000.0], "Output notch frequency (Hz, 0 = off)." => ffb.notch_hz;
    NotchQ = "ffb.notch_q", f32 [0.1, 20.0], "Output notch Q." => ffb.notch_q;
    SlewRate = "ffb.slew_rate_nm_per_s", f32 [0.0, 10_000.0], "Torque slew limit (N·m/s, 0 = off)." => ffb.slew_rate_nm_per_s;
    VbusMinV = "safety.vbus_min_v", f32 [6.0, 60.0], "Undervoltage trip (V)." => safety.vbus_min_v;
    VbusMaxV = "safety.vbus_max_v", f32 [10.0, 62.0], "Overvoltage trip (V)." => safety.vbus_max_v;
    FetTempDerateC = "safety.fet_temp_derate_c", f32 [20.0, 125.0], "FET derating start (°C)." => safety.fet_temp_derate_c;
    FetTempMaxC = "safety.fet_temp_max_c", f32 [20.0, 125.0], "FET overtemperature trip (°C)." => safety.fet_temp_max_c;
    MotorTempMaxC = "safety.motor_temp_max_c", f32 [20.0, 150.0], "Motor overtemperature trip (°C)." => safety.motor_temp_max_c;
    HostTimeoutMs = "safety.host_timeout_ms", u32 [0, 60_000], "Host timeout (ms, 0 = off)." => safety.host_timeout_ms;
    BrakeStartV = "brake.start_v", f32 [6.0, 62.0], "Brake chopper start voltage (V)." => brake.start_v;
    BrakeFullV = "brake.full_v", f32 [6.0, 62.0], "Brake chopper full-on voltage (V)." => brake.full_v;
}

impl ParamId {
    /// Dotted parameter name, e.g. `wheel.rotation_range_deg`.
    pub const fn name(self) -> &'static str {
        self.info().name
    }

    /// Look a parameter up by its dotted name.
    pub fn from_name(name: &str) -> Option<ParamId> {
        Self::ALL.iter().copied().find(|id| id.name() == name)
    }

    /// Check type and range of `v` for this parameter (no cross-field checks).
    pub fn validate(self, v: ParamValue) -> Result<(), ParamError> {
        let info = self.info();
        let x = match (info.kind, v) {
            (ParamKind::F32, ParamValue::F32(x)) => x,
            (ParamKind::U32, ParamValue::U32(x)) => x as f32,
            (ParamKind::Bool, ParamValue::Bool(_)) => return Ok(()),
            _ => return Err(ParamError::WrongType(self)),
        };
        // Written so that NaN fails.
        if x >= info.min && x <= info.max {
            Ok(())
        } else {
            Err(ParamError::OutOfRange(self))
        }
    }
}

impl Settings {
    /// Write one parameter after type, range and cross-field validation.
    /// On error `self` is unchanged.
    pub fn set(&mut self, id: ParamId, v: ParamValue) -> Result<(), ParamError> {
        id.validate(v)?;
        let mut next = *self;
        next.set_unchecked(id, v)?;
        next.validate().map_err(|e| match e {
            ParamError::OutOfRange(_) | ParamError::WrongType(_) => e,
            _ => ParamError::Inconsistent(id),
        })?;
        *self = next;
        Ok(())
    }
}

impl ParamValue {
    /// The kind of this value.
    pub fn kind(self) -> ParamKind {
        match self {
            Self::F32(_) => ParamKind::F32,
            Self::U32(_) => ParamKind::U32,
            Self::Bool(_) => ParamKind::Bool,
        }
    }

    /// Parse text as a value of `kind`. Bools accept
    /// `true/false/1/0/on/off/yes/no`.
    pub fn parse(kind: ParamKind, s: &str) -> Option<ParamValue> {
        let s = s.trim();
        match kind {
            ParamKind::F32 => s.parse().ok().map(ParamValue::F32),
            ParamKind::U32 => s.parse().ok().map(ParamValue::U32),
            ParamKind::Bool => match s {
                "true" | "1" | "on" | "yes" => Some(ParamValue::Bool(true)),
                "false" | "0" | "off" | "no" => Some(ParamValue::Bool(false)),
                _ => None,
            },
        }
    }
}

impl core::fmt::Display for ParamValue {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::F32(x) => write!(f, "{x}"),
            Self::U32(x) => write!(f, "{x}"),
            Self::Bool(x) => write!(f, "{x}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_unique_and_round_trip() {
        for (i, &a) in ParamId::ALL.iter().enumerate() {
            assert_eq!(ParamId::from_name(a.name()), Some(a));
            for &b in &ParamId::ALL[i + 1..] {
                assert_ne!(a.name(), b.name());
            }
        }
        assert_eq!(ParamId::from_name("nope"), None);
    }

    #[test]
    fn defaults_in_range_and_kinds_match() {
        let s = Settings::default();
        for &id in ParamId::ALL {
            let v = s.get(id);
            assert_eq!(v.kind(), id.info().kind, "{}", id.name());
            assert_eq!(id.validate(v), Ok(()), "{}", id.name());
        }
    }

    #[test]
    fn get_set_every_param() {
        // Setting every parameter to its current value is accepted and a no-op;
        // setting to a different in-range value is reflected by get().
        let mut s = Settings::default();
        for &id in ParamId::ALL {
            let v = s.get(id);
            s.set(id, v).unwrap();
            assert_eq!(s, Settings::default());
        }
        s.set(ParamId::RotationRange, ParamValue::F32(540.0))
            .unwrap();
        assert_eq!(s.wheel.rotation_range_deg, 540.0);
        s.set(ParamId::MotorPolePairs, ParamValue::U32(7)).unwrap();
        assert_eq!(s.motor.pole_pairs, 7);
        s.set(ParamId::MotorDirectionInverted, ParamValue::Bool(true))
            .unwrap();
        assert!(s.motor.direction_inverted);
        s.set(ParamId::HostTimeoutMs, ParamValue::U32(0)).unwrap();
        assert_eq!(s.get(ParamId::HostTimeoutMs), ParamValue::U32(0));
    }

    #[test]
    fn validation() {
        let mut s = Settings::default();
        let before = s;
        let id = ParamId::RotationRange;
        assert_eq!(
            s.set(id, ParamValue::F32(89.0)),
            Err(ParamError::OutOfRange(id))
        );
        assert_eq!(
            s.set(id, ParamValue::F32(3601.0)),
            Err(ParamError::OutOfRange(id))
        );
        assert_eq!(
            s.set(id, ParamValue::F32(f32::NAN)),
            Err(ParamError::OutOfRange(id))
        );
        assert_eq!(
            s.set(id, ParamValue::U32(900)),
            Err(ParamError::WrongType(id))
        );
        assert!(s.set(id, ParamValue::F32(90.0)).is_ok());
        assert!(s.set(id, ParamValue::F32(3600.0)).is_ok());
        s = before;
        assert_eq!(
            s.set(ParamId::MotorPolePairs, ParamValue::U32(300)),
            Err(ParamError::OutOfRange(ParamId::MotorPolePairs))
        );
        // Cross-field: brake start above full-on.
        assert_eq!(
            s.set(ParamId::BrakeStartV, ParamValue::F32(55.0)),
            Err(ParamError::Inconsistent(ParamId::BrakeStartV))
        );
        assert_eq!(s, before);
    }

    #[test]
    fn parse_values() {
        assert_eq!(
            ParamValue::parse(ParamKind::F32, " 1.5 "),
            Some(ParamValue::F32(1.5))
        );
        assert_eq!(
            ParamValue::parse(ParamKind::U32, "15"),
            Some(ParamValue::U32(15))
        );
        assert_eq!(ParamValue::parse(ParamKind::U32, "-1"), None);
        assert_eq!(
            ParamValue::parse(ParamKind::Bool, "on"),
            Some(ParamValue::Bool(true))
        );
        assert_eq!(ParamValue::parse(ParamKind::Bool, "maybe"), None);
    }
}
