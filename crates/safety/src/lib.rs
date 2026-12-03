//! Fault state machine, limits, arming and watchdog policy.
//!
//! Everything here is `no_std`, allocation-free and host-testable.
//!
//! * [`State`] / [`Event`]: the safety state machine
//!   (`Boot → Idle → Calibrating → Armed → Running → Fault`), see [`state`].
//! * [`Supervisor`]: ticked from the FFB loop with [`Measurements`]; latches
//!   faults, logs them, and returns the allowed torque scale and whether the
//!   power stage must be disabled ([`Output`]).
//! * [`BrakeController`] / [`brake_duty`]: brake resistor chopper policy, meant
//!   for the fast current-loop ISR.
//! * [`FaultLog`]: fixed-size ring buffer of [`FaultRecord`]s.
//! * [`ThermalModel`]: I²t / first-order winding temperature estimate for
//!   motors without a sensor; feeds [`Measurements::motor_temp`].
//!
//! # Policy summary
//!
//! * Faults latch until [`Supervisor::clear_faults`], which only succeeds when
//!   none of the latched conditions is still present (with hysteresis) and
//!   always returns to `Idle`.
//! * Arming ramps the torque limit 0 → 1 over [`SafetyConfig::arm_ramp_us`],
//!   then the supervisor moves `Armed → Running` by itself.
//! * FET and motor temperature derate torque linearly between `warn` and
//!   `trip`, and latch a fault at `trip`.
//! * Host timeout is **not** a latched fault: if the host stops talking (USB
//!   unplugged, game/driver crashed) torque fades to 0 over
//!   [`SafetyConfig::host_fade_us`] and fades back in when traffic resumes.
//!   Latching would force the user to re-arm after every host hiccup, while
//!   the fade already guarantees a safe, smooth stop.
//! * Undervoltage and velocity runaway only latch while the power stage is
//!   enabled (a USB-powered board with the PSU off, or a wheel spun by hand,
//!   must not trip); while disarmed they just block arming/calibration.
//! * Non-finite sensor readings count as limits exceeded.
#![no_std]
#![deny(missing_docs)]

pub mod brake;
pub mod config;
pub mod fault;
pub mod log;
pub mod state;
pub mod supervisor;
pub mod thermal;

#[cfg(test)]
mod supervisor_tests;

pub use brake::{brake_duty, BrakeConfig, BrakeController, BrakeOutput};
pub use config::{ConfigError, SafetyConfig};
pub use drive_hal::GateFault;
pub use fault::{EncoderError, Fault, FaultSet};
pub use log::{FaultLog, FaultRecord};
pub use state::{Event, State, TransitionError};
pub use supervisor::{derate, Measurements, Output, Supervisor};
pub use thermal::{ThermalConfig, ThermalModel};
