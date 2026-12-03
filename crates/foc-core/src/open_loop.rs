//! Open-loop voltage-mode drive (bring-up, pole-pair and direction detection).

use crate::svpwm::svpwm;
use crate::transforms::{inverse_park, wrap_tau, Dq, SinCos};
use drive_hal::Phases;

/// Rotates a fixed voltage vector at a commanded electrical speed.
#[derive(Clone, Copy, Debug)]
pub struct OpenLoop {
    /// Applied voltage magnitude (V) on the d axis of the rotating frame.
    pub voltage: f32,
    /// Electrical speed (rad/s); sign sets the direction.
    pub omega_e: f32,
    theta_e: f32,
}

impl OpenLoop {
    /// New open-loop driver starting at electrical angle 0.
    pub const fn new(voltage: f32, omega_e: f32) -> Self {
        Self {
            voltage,
            omega_e,
            theta_e: 0.0,
        }
    }

    /// Current commanded electrical angle (rad, `0..TAU`).
    pub fn theta_e(&self) -> f32 {
        self.theta_e
    }

    /// Advance by `dt` and return the duties for the new angle.
    ///
    /// The voltage is applied on the d axis, so the rotor aligns with the
    /// commanded angle (rotor d axis follows the field).
    pub fn step(&mut self, dt: f32, v_bus: f32) -> Phases<f32> {
        self.theta_e = wrap_tau(self.theta_e + self.omega_e * dt);
        let v = Dq {
            d: self.voltage,
            q: 0.0,
        };
        svpwm(inverse_park(v, SinCos::new(self.theta_e)), v_bus).duties
    }
}
