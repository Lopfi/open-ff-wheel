//! First-order thermal model of the motor winding, for motors without a
//! temperature sensor.
//!
//! Copper loss `P = 1.5 · R(T) · (Id² + Iq²)` (amplitude-invariant dq
//! currents, three phases, star-equivalent phase resistance `R`) heats a
//! single thermal mass with thermal resistance `Rth` to ambient and time
//! constant `τ = Rth · C`:
//!
//! ```text
//! dΔT/dt = (P · Rth − ΔT) / τ        T = T_ambient + ΔT
//! ```
//!
//! The steady-state rise is `P · Rth`. Feed the estimate to
//! [`crate::Measurements::motor_temp`], where the supervisor's linear
//! derating and over-temperature trip act on it exactly as on a sensor
//! reading. This is an I²t protection: it limits sustained high torque but
//! knows nothing about cooling changes or a hot start (it starts at ambient
//! after every reset), so keep the parameters conservative.

/// Thermal model parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThermalConfig {
    /// Phase resistance at `ambient` (Ω, star-equivalent).
    pub resistance: f32,
    /// Copper temperature coefficient of resistance (1/K); 0.0039 for copper,
    /// 0 to ignore.
    pub resistance_tempco: f32,
    /// Winding-to-ambient thermal resistance (K/W).
    pub thermal_resistance: f32,
    /// Thermal time constant (s).
    pub time_constant: f32,
    /// Ambient temperature (°C).
    pub ambient: f32,
}

impl Default for ThermalConfig {
    /// Rough guess for a hoverboard hub motor in a wheel base: 1.5 K/W,
    /// 10 min. At 10 A (≈ 30 W with 0.2 Ω) that is 45 K above ambient.
    fn default() -> Self {
        Self {
            resistance: 0.2,
            resistance_tempco: 0.0039,
            thermal_resistance: 1.5,
            time_constant: 600.0,
            ambient: 30.0,
        }
    }
}

/// Winding temperature estimator.
#[derive(Clone, Copy, Debug)]
pub struct ThermalModel {
    cfg: ThermalConfig,
    rise: f32,
    /// ∫ i² dt and ∫ dt since the last model step.
    acc_i2: f32,
    acc_t: f32,
}

/// The model steps at most every `time_constant / STEPS_PER_TAU` seconds,
/// using the mean-square current since the last step. With a 600 s time
/// constant and a 2 kHz caller the per-tick update `ΔT·dt/τ` would be below
/// `f32` resolution and the estimate would stall kelvins short.
const STEPS_PER_TAU: f32 = 1000.0;

impl ThermalModel {
    /// New model at ambient temperature.
    pub fn new(cfg: ThermalConfig) -> Self {
        Self {
            cfg,
            rise: 0.0,
            acc_i2: 0.0,
            acc_t: 0.0,
        }
    }

    /// Parameters.
    pub fn config(&self) -> &ThermalConfig {
        &self.cfg
    }

    /// Change the parameters, keeping the current temperature rise.
    pub fn set_config(&mut self, cfg: ThermalConfig) {
        self.cfg = cfg;
    }

    /// Copper loss (W) at current magnitude `i` (A, `sqrt(Id² + Iq²)`) and
    /// the current temperature estimate.
    pub fn power(&self, i: f32) -> f32 {
        let c = &self.cfg;
        let r = c.resistance * (1.0 + c.resistance_tempco * self.rise).max(0.0);
        1.5 * r * i * i
    }

    /// Advance by `dt` seconds with current magnitude `i` (A). Returns the
    /// estimated winding temperature (°C). Non-finite currents are treated as
    /// a large current (fail hot rather than cold).
    pub fn update(&mut self, i: f32, dt: f32) -> f32 {
        let i = if i.is_finite() { i } else { 1e3 };
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.acc_i2 += i * i * dt;
        self.acc_t += dt;
        let c = &self.cfg;
        if self.acc_t < c.time_constant / STEPS_PER_TAU {
            return self.temperature();
        }
        let dt = self.acc_t;
        let i_rms = sqrt(self.acc_i2 / dt);
        self.acc_i2 = 0.0;
        self.acc_t = 0.0;
        let target = self.power(i_rms) * c.thermal_resistance;
        // Exact discretisation of the first-order lag.
        let k = if c.time_constant > 0.0 {
            1.0 - exp_neg(dt / c.time_constant)
        } else {
            1.0
        };
        self.rise += (target - self.rise) * k;
        if !self.rise.is_finite() {
            self.rise = f32::MAX;
        }
        self.temperature()
    }

    /// Estimated winding temperature (°C).
    pub fn temperature(&self) -> f32 {
        self.cfg.ambient + self.rise
    }

    /// Estimated rise above ambient (K).
    pub fn rise(&self) -> f32 {
        self.rise
    }

    /// Steady-state temperature (°C) for a constant current `i` (A),
    /// including the resistance increase with temperature.
    pub fn steady_state(&self, i: f32) -> f32 {
        let c = &self.cfg;
        // ΔT = 1.5·R0·(1 + α·ΔT)·I²·Rth  →  ΔT = a / (1 − α·a)
        let a = 1.5 * c.resistance * i * i * c.thermal_resistance;
        let den = 1.0 - c.resistance_tempco * a;
        c.ambient + if den > 0.0 { a / den } else { f32::INFINITY }
    }

    /// Largest current (A) that keeps the steady-state temperature at or
    /// below `max_temp` (°C).
    pub fn continuous_current(&self, max_temp: f32) -> f32 {
        let c = &self.cfg;
        let rise = (max_temp - c.ambient).max(0.0);
        let r = c.resistance * (1.0 + c.resistance_tempco * rise);
        sqrt(rise / (1.5 * r * c.thermal_resistance))
    }
}

/// `e^(−x)` for `x ≥ 0` (no `libm` dependency in this crate): Taylor series
/// on `x / 2ⁿ`, then squared `n` times. Relative error < 1e-6.
fn exp_neg(x: f32) -> f32 {
    if x.is_nan() || x <= 0.0 {
        return 1.0;
    }
    if x > 80.0 {
        return 0.0;
    }
    let mut y = x;
    let mut n = 0;
    while y > 0.0625 {
        y *= 0.5;
        n += 1;
    }
    let mut e = 1.0 - y * (1.0 - y * (0.5 - y * (1.0 / 6.0 - y / 24.0)));
    for _ in 0..n {
        e *= e;
    }
    e
}

/// Square root by Newton iteration (`x ≥ 0`).
fn sqrt(x: f32) -> f32 {
    if x.is_nan() || x <= 0.0 {
        return 0.0;
    }
    if x.is_infinite() {
        return x;
    }
    let mut r = if x > 1.0 { x } else { 1.0 };
    for _ in 0..128 {
        let next = 0.5 * (r + x / r);
        if next >= r {
            break;
        }
        r = next;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::derate;

    fn cfg() -> ThermalConfig {
        ThermalConfig {
            resistance: 0.2,
            resistance_tempco: 0.0,
            thermal_resistance: 2.0,
            time_constant: 100.0,
            ambient: 25.0,
        }
    }

    #[test]
    fn steady_state_rise_is_p_times_rth() {
        let mut m = ThermalModel::new(ThermalConfig {
            time_constant: 600.0,
            ..cfg()
        });
        let i = 8.0;
        // 1.5 · 0.2 · 64 = 19.2 W → 38.4 K. Called at 2 kHz like the app.
        for _ in 0..(20 * 600 * 2000) {
            m.update(i, 0.0005);
        }
        let expected = 1.5 * 0.2 * i * i * 2.0;
        assert!((m.rise() - expected).abs() < 0.01, "{}", m.rise());
        assert!((m.temperature() - m.steady_state(i)).abs() < 0.01);
    }

    #[test]
    fn time_constant() {
        let mut m = ThermalModel::new(cfg());
        let final_rise = 1.5 * 0.2 * 100.0 * 2.0;
        // After τ: 63.2 %; after 3τ: 95 %.
        for _ in 0..10_000 {
            m.update(10.0, 0.01);
        }
        assert!((m.rise() / final_rise - 0.632).abs() < 0.002);
        for _ in 0..20_000 {
            m.update(10.0, 0.01);
        }
        assert!((m.rise() / final_rise - 0.950).abs() < 0.002);
        // Cools with the same time constant.
        let r0 = m.rise();
        for _ in 0..10_000 {
            m.update(0.0, 0.01);
        }
        assert!((m.rise() / r0 - 0.368).abs() < 0.002);
    }

    #[test]
    fn tempco_raises_steady_state() {
        let mut m = ThermalModel::new(ThermalConfig {
            resistance_tempco: 0.0039,
            ..cfg()
        });
        for _ in 0..200_000 {
            m.update(8.0, 0.01);
        }
        let ss = m.steady_state(8.0);
        assert!(ss > 25.0 + 38.4 + 5.0);
        assert!(
            (m.temperature() - ss).abs() < 0.05,
            "{} {ss}",
            m.temperature()
        );
        let ic = m.continuous_current(ss);
        assert!((ic - 8.0).abs() < 0.01);
    }

    #[test]
    fn sustained_current_derates() {
        let mut m = ThermalModel::new(cfg());
        // Steady state at 12 A: 25 + 86.4 = 111 °C > trip at 100 °C.
        let (warn, trip) = (80.0, 100.0);
        let mut t_warn = None;
        let mut t_trip = None;
        for k in 0..100_000 {
            let temp = m.update(12.0, 0.01);
            let d = derate(temp, warn, trip);
            if t_warn.is_none() && d < 1.0 {
                t_warn = Some(k as f32 * 0.01);
            }
            if d == 0.0 {
                t_trip = Some(k as f32 * 0.01);
                break;
            }
        }
        // ΔT(t) = 86.4·(1 − e^(−t/τ)): 55 K at 101.2 s, 75 K at 202.6 s.
        let tw = t_warn.unwrap();
        let tt = t_trip.unwrap();
        assert!((tw - 101.2).abs() < 0.5, "{tw}");
        assert!((tt - 202.6).abs() < 0.5, "{tt}");
        // A current below the continuous rating never derates.
        let mut m = ThermalModel::new(cfg());
        let ic = m.continuous_current(warn);
        for _ in 0..200_000 {
            assert_eq!(derate(m.update(0.98 * ic, 0.01), warn, trip), 1.0);
        }
    }

    #[test]
    fn math_helpers() {
        for x in [0.0f32, 1e-6, 0.01, 0.5, 1.0, 3.0, 10.0] {
            let e = exp_neg(x);
            let r = core::f32::consts::E;
            // e^(−x) via powf-free check: e^(−x)·e^x = 1 for integer x.
            if x == 1.0 || x == 3.0 || x == 10.0 {
                let mut p = 1.0;
                for _ in 0..x as u32 {
                    p *= r;
                }
                assert!((e * p - 1.0).abs() < 1e-5, "{x}");
            }
            assert!(e > 0.0 && e <= 1.0);
        }
        assert!((exp_neg(0.01) - 0.990_049_8).abs() < 1e-6);
        for x in [0.0f32, 1e-4, 0.25, 2.0, 144.0, 1e6] {
            let s = sqrt(x);
            assert!((s * s - x).abs() <= 1e-5 * x.max(1e-3), "{x} {s}");
        }
    }

    #[test]
    fn non_finite_current_fails_hot() {
        let mut m = ThermalModel::new(cfg());
        m.update(f32::NAN, 1.0);
        assert!(m.temperature() > 100.0);
    }
}
