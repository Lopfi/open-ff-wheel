//! Host-side plant model: a PMSM driving a rigid steering wheel.
//!
//! [`SimBoard`] implements the `drive-hal` traits, so control code can be run
//! against it in `cargo test` exactly as it would run on a real board.
//!
//! Model (rotor dq frame, amplitude-invariant):
//! ```text
//! L·did/dt = vd − R·id + ωe·L·iq
//! L·diq/dt = vq − R·iq − ωe·L·id − ωe·λ
//! T_em     = 1.5 · p · λ · iq
//! J·dω/dt  = T_em + T_cog(θ) + T_ext − b·ω − T_c·tanh(ω/ω_s)
//! ```
//!
//! Simplifications: ideal switches with no dead time, no ADC noise unless
//! configured, and when the stage is disabled the phase currents are zero
//! (back-EMF assumed below the bus voltage, so the body diodes don't conduct).

use core::f32::consts::TAU;
use drive_hal::{
    AngleError, AngleSensor, BrakeChopper, BusMonitor, Clock, CurrentSensor, Phases, PwmStage,
};

/// Electrical motor parameters (per phase, star-equivalent).
#[derive(Clone, Copy, Debug)]
pub struct MotorParams {
    /// Phase resistance (Ω).
    pub resistance: f32,
    /// Phase inductance (H), assumed Ld = Lq.
    pub inductance: f32,
    /// Permanent-magnet flux linkage (V·s/rad electrical).
    pub flux_linkage: f32,
    /// Pole pairs.
    pub pole_pairs: u8,
    /// Cogging torque amplitude (N·m).
    pub cogging_amplitude: f32,
    /// Cogging periods per mechanical revolution.
    pub cogging_periods: u16,
}

impl MotorParams {
    /// Torque constant (N·m per A of iq).
    pub fn torque_constant(&self) -> f32 {
        1.5 * self.pole_pairs as f32 * self.flux_linkage
    }

    /// Rough hoverboard hub motor.
    pub fn hoverboard() -> Self {
        Self {
            resistance: 0.2,
            inductance: 400e-6,
            flux_linkage: 0.03,
            pole_pairs: 15,
            cogging_amplitude: 0.05,
            cogging_periods: 90,
        }
    }

    /// Small gimbal motor (bench bring-up).
    pub fn gimbal() -> Self {
        Self {
            resistance: 5.0,
            inductance: 2e-3,
            flux_linkage: 0.005,
            pole_pairs: 7,
            cogging_amplitude: 0.0,
            cogging_periods: 0,
        }
    }
}

/// Mechanical load parameters.
#[derive(Clone, Copy, Debug)]
pub struct WheelParams {
    /// Rotor + wheel inertia (kg·m²).
    pub inertia: f32,
    /// Viscous friction (N·m·s/rad).
    pub viscous: f32,
    /// Coulomb friction (N·m).
    pub coulomb: f32,
}

impl Default for WheelParams {
    fn default() -> Self {
        Self {
            inertia: 0.05,
            viscous: 0.002,
            coulomb: 0.02,
        }
    }
}

/// Complete simulation configuration.
#[derive(Clone, Copy, Debug)]
pub struct SimConfig {
    /// Motor.
    pub motor: MotorParams,
    /// Mechanical load.
    pub wheel: WheelParams,
    /// DC bus voltage (V).
    pub v_bus: f32,
    /// PWM / control period (s).
    pub pwm_period: f32,
    /// Integration sub-steps per PWM period.
    pub substeps: u32,
    /// Angle sensor resolution (counts/rev).
    pub encoder_counts: u32,
    /// Sensor counts in the opposite direction to the motor's electrical angle.
    pub encoder_inverted: bool,
    /// Mechanical angle (rad) the sensor reads when the rotor d axis is aligned with phase A.
    pub encoder_offset: f32,
    /// Constant offset error added to the current measurement (A).
    pub current_offset_error: Phases<f32>,
}

impl Default for SimConfig {
    fn default() -> Self {
        Self {
            motor: MotorParams::hoverboard(),
            wheel: WheelParams::default(),
            v_bus: 24.0,
            pwm_period: 1.0 / 16_000.0,
            substeps: 16,
            encoder_counts: 16_384,
            encoder_inverted: false,
            encoder_offset: 0.0,
            current_offset_error: Phases::default(),
        }
    }
}

/// Simulated board + motor + wheel.
#[derive(Clone, Debug)]
pub struct SimBoard {
    /// Configuration (may be modified between steps).
    pub cfg: SimConfig,
    /// External torque applied by the "driver's hands" (N·m).
    pub external_torque: f32,
    id: f32,
    iq: f32,
    /// Unwrapped mechanical angle. `f64`: at slow speeds the per-substep
    /// increment (≈ 1e-7 rad) is below `f32` resolution at a few radians.
    theta_m: f64,
    omega_m: f32,
    duties: Phases<f32>,
    enabled: bool,
    sampled_currents: Phases<f32>,
    offset_cal: Phases<f32>,
    brake_duty: f32,
    time_s: f64,
}

impl SimBoard {
    /// New simulation at rest, outputs disabled.
    pub fn new(cfg: SimConfig) -> Self {
        Self {
            cfg,
            external_torque: 0.0,
            id: 0.0,
            iq: 0.0,
            theta_m: 0.0,
            omega_m: 0.0,
            duties: Phases::new(0.5, 0.5, 0.5),
            enabled: false,
            sampled_currents: Phases::default(),
            offset_cal: Phases::default(),
            brake_duty: 0.0,
            time_s: 0.0,
        }
    }

    /// True mechanical angle, unwrapped (rad).
    pub fn true_position(&self) -> f32 {
        self.theta_m as f32
    }

    /// True mechanical velocity (rad/s).
    pub fn true_velocity(&self) -> f32 {
        self.omega_m
    }

    /// True rotor-frame currents `(id, iq)` (A).
    pub fn true_dq_currents(&self) -> (f32, f32) {
        (self.id, self.iq)
    }

    /// Electromagnetic torque (N·m).
    pub fn em_torque(&self) -> f32 {
        self.cfg.motor.torque_constant() * self.iq
    }

    /// Last brake chopper duty set.
    pub fn brake_duty(&self) -> f32 {
        self.brake_duty
    }

    /// Set the rotor state directly (test setup).
    pub fn set_rotor(&mut self, theta_m: f32, omega_m: f32) {
        self.theta_m = theta_m as f64;
        self.omega_m = omega_m;
    }

    /// Simulated time (s).
    pub fn time(&self) -> f64 {
        self.time_s
    }

    fn theta_e(&self) -> f32 {
        (self.theta_m * self.cfg.motor.pole_pairs as f64).rem_euclid(core::f64::consts::TAU) as f32
    }

    fn phase_currents_true(&self) -> Phases<f32> {
        let th = self.theta_e();
        let (s, c) = (th.sin(), th.cos());
        let alpha = self.id * c - self.iq * s;
        let beta = self.id * s + self.iq * c;
        let k = 3f32.sqrt() / 2.0;
        Phases::new(alpha, -0.5 * alpha + k * beta, -0.5 * alpha - k * beta)
    }

    /// Advance the simulation by one PWM period, then sample the currents.
    pub fn step(&mut self) {
        let m = self.cfg.motor;
        let w = self.cfg.wheel;
        let h = self.cfg.pwm_period / self.cfg.substeps as f32;
        let p = m.pole_pairs as f32;

        // Average phase voltages over the period, star-point referenced.
        let d = self.duties;
        let mean = (d.a + d.b + d.c) / 3.0;
        let va = (d.a - mean) * self.cfg.v_bus;
        let vb = (d.b - mean) * self.cfg.v_bus;
        let vc = (d.c - mean) * self.cfg.v_bus;
        let v_alpha = (2.0 * va - vb - vc) / 3.0;
        let v_beta = (vb - vc) / 3f32.sqrt();

        for _ in 0..self.cfg.substeps {
            let th = self.theta_e();
            let (s, c) = (th.sin(), th.cos());
            let omega_e = self.omega_m * p;

            if self.enabled {
                let vd = v_alpha * c + v_beta * s;
                let vq = -v_alpha * s + v_beta * c;
                let did =
                    (vd - m.resistance * self.id + omega_e * m.inductance * self.iq) / m.inductance;
                let diq = (vq
                    - m.resistance * self.iq
                    - omega_e * m.inductance * self.id
                    - omega_e * m.flux_linkage)
                    / m.inductance;
                self.id += did * h;
                self.iq += diq * h;
            } else {
                self.id = 0.0;
                self.iq = 0.0;
            }

            let t_em = m.torque_constant() * self.iq;
            let t_cog = m.cogging_amplitude
                * ((m.cogging_periods as f64 * self.theta_m).rem_euclid(core::f64::consts::TAU)
                    as f32)
                    .sin();
            let t_fric = w.viscous * self.omega_m + w.coulomb * (self.omega_m / 0.01).tanh();
            let alpha = (t_em + t_cog + self.external_torque - t_fric) / w.inertia;
            self.omega_m += alpha * h;
            self.theta_m += (self.omega_m * h) as f64;
        }
        self.time_s += self.cfg.pwm_period as f64;

        let i = self.phase_currents_true();
        let e = self.cfg.current_offset_error;
        self.sampled_currents = Phases::new(i.a + e.a, i.b + e.b, i.c + e.c);
    }
}

impl PwmStage for SimBoard {
    fn set_duties(&mut self, duties: Phases<f32>) {
        let max = self.max_duty();
        self.duties = Phases::new(
            duties.a.clamp(0.0, max),
            duties.b.clamp(0.0, max),
            duties.c.clamp(0.0, max),
        );
    }
    fn enable(&mut self) {
        self.enabled = true;
    }
    fn disable(&mut self) {
        self.enabled = false;
    }
    fn is_enabled(&self) -> bool {
        self.enabled
    }
    fn max_duty(&self) -> f32 {
        1.0
    }
    fn period(&self) -> f32 {
        self.cfg.pwm_period
    }
}

impl CurrentSensor for SimBoard {
    fn phase_currents(&mut self) -> Phases<f32> {
        let s = self.sampled_currents;
        let o = self.offset_cal;
        Phases::new(s.a - o.a, s.b - o.b, s.c - o.c)
    }
    fn calibrate_offsets(&mut self) {
        self.offset_cal = self.sampled_currents;
    }
}

impl AngleSensor for SimBoard {
    fn angle(&mut self) -> Result<f32, AngleError> {
        let dir = if self.cfg.encoder_inverted { -1.0 } else { 1.0 };
        let a = (dir * self.theta_m + self.cfg.encoder_offset as f64)
            .rem_euclid(core::f64::consts::TAU) as f32;
        let counts = self.cfg.encoder_counts as f32;
        let q = (a / TAU * counts).floor() % counts;
        Ok(q / counts * TAU)
    }
    fn counts_per_rev(&self) -> u32 {
        self.cfg.encoder_counts
    }
}

impl BusMonitor for SimBoard {
    fn bus_voltage(&mut self) -> f32 {
        self.cfg.v_bus
    }
    fn fet_temperature(&mut self) -> f32 {
        25.0
    }
}

impl BrakeChopper for SimBoard {
    fn set_duty(&mut self, duty: f32) {
        self.brake_duty = duty.clamp(0.0, 1.0);
    }
}

impl Clock for SimBoard {
    fn now_us(&self) -> u64 {
        (self.time_s * 1e6) as u64
    }
}
