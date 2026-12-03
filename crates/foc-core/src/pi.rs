//! PI controller with integrator anti-windup.

/// Proportional-integral controller.
///
/// The output limit is applied externally (e.g. voltage-circle limiting in
/// the current loop) and reported back through `saturated`, so the
/// integrator stops winding up when the actuator is at its limit.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pi {
    /// Proportional gain.
    pub kp: f32,
    /// Integral gain (per second).
    pub ki: f32,
    integrator: f32,
}

impl Pi {
    /// New controller with zero integrator.
    pub const fn new(kp: f32, ki: f32) -> Self {
        Self {
            kp,
            ki,
            integrator: 0.0,
        }
    }

    /// Unclamped output `kp·e + ∫ki·e`. Does not advance the integrator.
    pub fn output(&self, error: f32) -> f32 {
        self.kp * error + self.integrator
    }

    /// Advance the integrator by `dt`. When `saturated`, the integrator
    /// decays slightly instead of integrating (ODrive-style anti-windup).
    pub fn integrate(&mut self, error: f32, dt: f32, saturated: bool) {
        if saturated {
            self.integrator *= 0.99;
        } else {
            self.integrator += self.ki * error * dt;
        }
    }

    /// Current integrator state.
    pub fn integrator(&self) -> f32 {
        self.integrator
    }

    /// Reset the integrator to zero.
    pub fn reset(&mut self) {
        self.integrator = 0.0;
    }
}

/// Current-loop PI gains from motor parameters and desired bandwidth
/// (pole-zero cancellation, as used by ODrive).
///
/// `resistance` in Ω, `inductance` in H, `bandwidth` in rad/s.
/// Returns `(kp, ki)`.
pub fn current_loop_gains(resistance: f32, inductance: f32, bandwidth: f32) -> (f32, f32) {
    (inductance * bandwidth, resistance * bandwidth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrates_and_freezes_when_saturated() {
        let mut pi = Pi::new(1.0, 10.0);
        pi.integrate(1.0, 0.1, false);
        assert!((pi.integrator() - 1.0).abs() < 1e-6);
        assert!((pi.output(1.0) - 2.0).abs() < 1e-6);
        pi.integrate(1.0, 0.1, true);
        assert!(pi.integrator() < 1.0);
        pi.reset();
        assert_eq!(pi.integrator(), 0.0);
    }

    #[test]
    fn gains_cancel_motor_pole() {
        let (kp, ki) = current_loop_gains(0.2, 300e-6, 2000.0);
        // Controller zero at ki/kp must equal the motor pole R/L.
        assert!((ki / kp - 0.2 / 300e-6).abs() < 1e-2);
    }
}
