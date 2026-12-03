//! Hardware abstraction traits for Open-FF-Wheel motor controller boards.
//!
//! Every board crate implements these traits; `foc-core`, `ffb-core` and
//! `safety` are written only against them. Real hardware and the host-side
//! simulator (`sim`) are interchangeable.
//!
//! Units: volts, amps, radians, seconds, °C. Duties are `0.0..=1.0`.
#![no_std]
#![deny(missing_docs)]

/// Three-phase quantities in a fixed order (A, B, C).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Phases<T> {
    /// Phase A.
    pub a: T,
    /// Phase B.
    pub b: T,
    /// Phase C.
    pub c: T,
}

impl<T> Phases<T> {
    /// Construct from the three phase values.
    pub const fn new(a: T, b: T, c: T) -> Self {
        Self { a, b, c }
    }
}

/// Three-phase PWM power stage (inverter).
pub trait PwmStage {
    /// Set the high-side duty of each phase (`0.0..=1.0`, clamped to [`Self::max_duty`]).
    /// Takes effect at the next PWM update event.
    fn set_duties(&mut self, duties: Phases<f32>);
    /// Enable the outputs.
    fn enable(&mut self);
    /// Disable the outputs: all switches off (phases high-Z). Must be safe to
    /// call from any context, any number of times.
    fn disable(&mut self);
    /// Whether the outputs are currently enabled.
    fn is_enabled(&self) -> bool;
    /// Largest usable duty (bootstrap / current-sampling window limit).
    fn max_duty(&self) -> f32;
    /// PWM period in seconds.
    fn period(&self) -> f32;
}

/// Phase current measurement.
pub trait CurrentSensor {
    /// Latest phase currents in amps (positive = into the motor).
    /// Boards that measure only two phases reconstruct the third.
    fn phase_currents(&mut self) -> Phases<f32>;
    /// Record the current reading as the zero offset. Call only while the
    /// power stage is disabled.
    fn calibrate_offsets(&mut self);
}

/// Error reported by an [`AngleSensor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AngleError {
    /// Communication failed (parity, frame or bus error).
    Communication,
    /// Magnetic field too weak or too strong.
    MagnetField,
    /// Sensor-specific error flag set.
    Sensor,
}

/// Absolute single-turn rotor angle sensor.
pub trait AngleSensor {
    /// Mechanical angle in radians, `0.0..TAU`, increasing in the sensor's
    /// positive direction.
    fn angle(&mut self) -> Result<f32, AngleError>;
    /// Native resolution in counts per revolution (e.g. 16384 for AS5047P).
    fn counts_per_rev(&self) -> u32;
}

/// Gate driver fault summary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GateFault {
    /// Over-current on any FET.
    pub overcurrent: bool,
    /// Over-temperature (warning or shutdown).
    pub overtemperature: bool,
    /// Supply under-voltage.
    pub undervoltage: bool,
    /// Gate-drive / charge-pump fault.
    pub gate_drive: bool,
    /// Raw device-specific status bits for logging.
    pub raw: u32,
}

impl GateFault {
    /// True if any fault flag is set.
    pub fn any(&self) -> bool {
        self.overcurrent || self.overtemperature || self.undervoltage || self.gate_drive
    }
}

/// Smart gate driver (e.g. DRV8301).
pub trait GateDriver {
    /// Driver-specific error.
    type Error;
    /// Configure the driver (gain, OC thresholds) and verify the configuration.
    fn init(&mut self) -> Result<(), Self::Error>;
    /// Enable or disable the gate driver.
    fn set_enabled(&mut self, enabled: bool);
    /// Read the current fault status.
    fn fault_status(&mut self) -> Result<GateFault, Self::Error>;
}

/// DC bus and temperature monitoring.
pub trait BusMonitor {
    /// DC bus voltage in volts.
    fn bus_voltage(&mut self) -> f32;
    /// Power stage (FET) temperature in °C.
    fn fet_temperature(&mut self) -> f32;
    /// Motor temperature in °C, if a sensor is fitted.
    fn motor_temperature(&mut self) -> Option<f32> {
        None
    }
}

/// Brake resistor chopper.
pub trait BrakeChopper {
    /// Set the brake resistor duty (`0.0..=1.0`). `0.0` = off.
    fn set_duty(&mut self, duty: f32);
}

/// Persistent storage for a single settings blob.
pub trait ConfigStore {
    /// Storage error.
    type Error;
    /// Load the latest stored blob into `buf`; returns the number of bytes, or
    /// `Ok(None)` if nothing is stored.
    fn load(&mut self, buf: &mut [u8]) -> Result<Option<usize>, Self::Error>;
    /// Store a blob.
    fn save(&mut self, data: &[u8]) -> Result<(), Self::Error>;
}

/// Monotonic time source.
pub trait Clock {
    /// Microseconds since boot (wraps after ~584 000 years).
    fn now_us(&self) -> u64;
}
