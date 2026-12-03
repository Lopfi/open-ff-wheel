//! Field-oriented current (torque) controller.

use crate::pi::{current_loop_gains, Pi};
use crate::svpwm::{max_linear_voltage, svpwm};
use crate::transforms::{clarke, inverse_park, park, Dq, SinCos};
use drive_hal::Phases;

/// Inputs to one current-loop step (one PWM period).
#[derive(Clone, Copy, Debug)]
pub struct CurrentLoopInput {
    /// Current setpoint in the rotor frame (A). Usually `d = 0`.
    pub i_ref: Dq,
    /// Measured phase currents (A).
    pub currents: Phases<f32>,
    /// Electrical angle at which the currents were sampled (rad).
    pub theta_e: f32,
    /// Electrical velocity (rad/s), used to advance the modulation angle to
    /// the instant the new duties take effect.
    pub omega_e: f32,
    /// DC bus voltage (V).
    pub v_bus: f32,
}

/// Outputs of one current-loop step.
#[derive(Clone, Copy, Debug)]
pub struct CurrentLoopOutput {
    /// Phase duties to apply.
    pub duties: Phases<f32>,
    /// Measured current in the rotor frame (A).
    pub i_meas: Dq,
    /// Applied voltage in the rotor frame (V), after limiting.
    pub v_dq: Dq,
    /// True if the voltage request hit the modulation limit.
    pub saturated: bool,
}

/// d/q PI current controller with voltage-circle limiting.
#[derive(Clone, Copy, Debug)]
pub struct CurrentLoop {
    /// d-axis PI.
    pub pi_d: Pi,
    /// q-axis PI.
    pub pi_q: Pi,
    /// Fraction of the linear SVPWM range used (leaves room for current
    /// sampling windows). Typical 0.9–0.95.
    pub modulation_limit: f32,
    /// Control period in seconds.
    pub dt: f32,
    /// Number of periods between current sampling and the new duties taking
    /// effect (typically 1.5 for centre-aligned PWM with update at the next
    /// underflow).
    pub output_delay_periods: f32,
}

impl CurrentLoop {
    /// Build a controller tuned from motor `resistance` (Ω), `inductance` (H)
    /// and closed-loop `bandwidth` (rad/s), running every `dt` seconds.
    pub fn tuned(resistance: f32, inductance: f32, bandwidth: f32, dt: f32) -> Self {
        let (kp, ki) = current_loop_gains(resistance, inductance, bandwidth);
        Self {
            pi_d: Pi::new(kp, ki),
            pi_q: Pi::new(kp, ki),
            modulation_limit: 0.95,
            dt,
            output_delay_periods: 1.5,
        }
    }

    /// Reset both integrators (call when (re-)enabling the power stage).
    pub fn reset(&mut self) {
        self.pi_d.reset();
        self.pi_q.reset();
    }

    /// Run one control step.
    pub fn step(&mut self, input: CurrentLoopInput) -> CurrentLoopOutput {
        let sc = SinCos::new(input.theta_e);
        let i_meas = park(clarke(input.currents), sc);

        let e_d = input.i_ref.d - i_meas.d;
        let e_q = input.i_ref.q - i_meas.q;
        let mut v = Dq {
            d: self.pi_d.output(e_d),
            q: self.pi_q.output(e_q),
        };

        let v_max = max_linear_voltage(input.v_bus) * self.modulation_limit;
        let mag = v.magnitude();
        let saturated = mag > v_max;
        if saturated {
            let k = v_max / mag;
            v.d *= k;
            v.q *= k;
        }
        self.pi_d.integrate(e_d, self.dt, saturated);
        self.pi_q.integrate(e_q, self.dt, saturated);

        let theta_out = input.theta_e + input.omega_e * self.dt * self.output_delay_periods;
        let out = svpwm(inverse_park(v, SinCos::new(theta_out)), input.v_bus);
        CurrentLoopOutput {
            duties: out.duties,
            i_meas,
            v_dq: v,
            saturated: saturated || out.saturated,
        }
    }
}
