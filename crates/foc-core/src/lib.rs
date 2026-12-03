//! Hardware-independent field-oriented control for PMSM/BLDC motors.
//!
//! Everything here is `no_std`, allocation-free and host-testable. Boards feed
//! measurements in and apply the duties that come out; see `drive-hal`.
#![no_std]
#![deny(missing_docs)]

pub mod anticogging;
pub mod calibration;
pub mod controller;
pub mod current_loop;
pub mod estimator;
pub mod open_loop;
pub mod pi;
pub mod step_response;
pub mod svpwm;
pub mod transforms;

pub use anticogging::{AnticoggingConfig, AnticoggingTable, ANTICOGGING_BINS};
pub use controller::{Command, MotorConfig, MotorController};
pub use step_response::{StepAxis, StepResponseConfig, StepResponseRecord};
pub use current_loop::{CurrentLoop, CurrentLoopInput, CurrentLoopOutput};
pub use estimator::{PllEstimator, PositionTracker, Turns};
pub use open_loop::OpenLoop;
pub use pi::Pi;
pub use transforms::{AlphaBeta, Dq, SinCos};

/// Converts a mechanical angle to an electrical angle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElectricalAngle {
    /// Motor pole pairs.
    pub pole_pairs: u8,
    /// `true` if the sensor counts opposite to the positive electrical direction.
    pub inverted: bool,
    /// Electrical angle (rad) at sensor angle 0, found by encoder calibration.
    pub offset: f32,
}

impl ElectricalAngle {
    /// Electrical angle (rad, `0..TAU`) for mechanical angle `theta_m` (rad).
    pub fn from_mechanical(&self, theta_m: f32) -> f32 {
        let m = if self.inverted { -theta_m } else { theta_m };
        transforms::wrap_tau(m * self.pole_pairs as f32 + self.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::f32::consts::TAU;

    #[test]
    fn electrical_angle() {
        let ea = ElectricalAngle {
            pole_pairs: 7,
            inverted: false,
            offset: 0.5,
        };
        assert!((ea.from_mechanical(0.0) - 0.5).abs() < 1e-6);
        // One mechanical turn = 7 electrical turns → same electrical angle.
        assert!((ea.from_mechanical(TAU) - 0.5).abs() < 1e-4);
        let inv = ElectricalAngle {
            inverted: true,
            ..ea
        };
        assert!((inv.from_mechanical(0.1) - transforms::wrap_tau(-0.7 + 0.5)).abs() < 1e-5);
    }
}
