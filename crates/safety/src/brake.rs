//! Brake resistor chopper policy.
//!
//! Meant to run in the fast current-loop ISR (it is a few comparisons), so it
//! reacts to regenerative bus pumping long before the supervisor's slower
//! overvoltage fault latches.
//!
//! ```text
//! duty
//!  1 ┤            ┌──────────── (≥ hard_overvoltage: duty 1 + disable gates)
//!    │          ╱
//!  0 ┼────────╱
//!    └────────┬───┬───────┬──── Vbus
//!          start  full   hard
//! ```
//!
//! The duty is purely proportional (continuous, so it does not chatter and
//! needs no hysteresis). The hard-overvoltage gate disable uses hysteresis:
//! gates stay disabled until Vbus drops below `hard_overvoltage - hysteresis`.
//! The brake keeps conducting at full duty while gates are off, because a
//! back-driven motor still pumps energy through the FET body diodes.
//!
//! A non-finite Vbus reading (broken ADC) disables gates and turns the brake
//! **off**: running the resistor at full duty from a nominal bus would
//! overheat it.

/// Brake chopper thresholds (volts).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrakeConfig {
    /// Brake starts conducting above this bus voltage.
    pub start_voltage: f32,
    /// Brake duty reaches 1.0 at this bus voltage.
    pub full_voltage: f32,
    /// At or above this, gates must be disabled immediately.
    pub hard_overvoltage: f32,
    /// Gates are re-allowed below `hard_overvoltage - hysteresis`.
    pub hysteresis: f32,
}

impl Default for BrakeConfig {
    /// For a 24–48 V supply on a board rated 56 V: start 50 V, full 54 V,
    /// hard overvoltage 56 V, 1 V hysteresis. With a 24 V supply, lower
    /// `start_voltage` to ≈ supply + 3 V so the PSU is not back-fed.
    fn default() -> Self {
        BrakeConfig {
            start_voltage: 50.0,
            full_voltage: 54.0,
            hard_overvoltage: 56.0,
            hysteresis: 1.0,
        }
    }
}

/// Brake duty `0..=1` for bus voltage `vbus` (stateless; no gate hysteresis).
pub fn brake_duty(vbus: f32, cfg: &BrakeConfig) -> f32 {
    if !vbus.is_finite() {
        return 0.0;
    }
    if vbus >= cfg.hard_overvoltage {
        return 1.0;
    }
    if vbus <= cfg.start_voltage {
        return 0.0;
    }
    if vbus >= cfg.full_voltage {
        return 1.0;
    }
    let span = cfg.full_voltage - cfg.start_voltage;
    ((vbus - cfg.start_voltage) / span).clamp(0.0, 1.0)
}

/// Output of [`BrakeController::update`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrakeOutput {
    /// Brake resistor duty, `0.0..=1.0` (feed to `drive_hal::BrakeChopper::set_duty`).
    pub duty: f32,
    /// Gates must be disabled now (hard overvoltage or invalid reading).
    pub disable_gates: bool,
}

/// Brake chopper with hysteresis on the hard-overvoltage gate disable.
#[derive(Clone, Debug)]
pub struct BrakeController {
    cfg: BrakeConfig,
    gates_disabled: bool,
}

impl BrakeController {
    /// New controller, gates initially allowed.
    pub const fn new(cfg: BrakeConfig) -> Self {
        BrakeController {
            cfg,
            gates_disabled: false,
        }
    }

    /// Configuration.
    pub const fn config(&self) -> &BrakeConfig {
        &self.cfg
    }

    /// True while the hard-overvoltage gate disable is active.
    pub const fn gates_disabled(&self) -> bool {
        self.gates_disabled
    }

    /// Evaluate one bus voltage sample.
    pub fn update(&mut self, vbus: f32) -> BrakeOutput {
        if !vbus.is_finite() || vbus >= self.cfg.hard_overvoltage {
            self.gates_disabled = true;
        } else if vbus < self.cfg.hard_overvoltage - self.cfg.hysteresis {
            self.gates_disabled = false;
        }
        BrakeOutput {
            duty: brake_duty(vbus, &self.cfg),
            disable_gates: self.gates_disabled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn duty_curve() {
        let c = BrakeConfig::default();
        assert_eq!(brake_duty(0.0, &c), 0.0);
        assert_eq!(brake_duty(48.0, &c), 0.0);
        assert_eq!(brake_duty(50.0, &c), 0.0);
        assert!(close(brake_duty(51.0, &c), 0.25));
        assert!(close(brake_duty(52.0, &c), 0.5));
        assert!(close(brake_duty(53.0, &c), 0.75));
        assert_eq!(brake_duty(54.0, &c), 1.0);
        assert_eq!(brake_duty(55.0, &c), 1.0);
        assert_eq!(brake_duty(70.0, &c), 1.0);
        assert_eq!(brake_duty(f32::NAN, &c), 0.0);
        // Monotonic.
        let mut prev = 0.0;
        for i in 0..700 {
            let d = brake_duty(i as f32 * 0.1, &c);
            assert!(d >= prev && (0.0..=1.0).contains(&d));
            prev = d;
        }
    }

    #[test]
    fn degenerate_span_is_full_on() {
        let c = BrakeConfig {
            start_voltage: 50.0,
            full_voltage: 50.0,
            ..BrakeConfig::default()
        };
        assert_eq!(brake_duty(50.0, &c), 0.0);
        assert_eq!(brake_duty(50.01, &c), 1.0);
    }

    #[test]
    fn hard_overvoltage_with_hysteresis() {
        let mut b = BrakeController::new(BrakeConfig::default());
        let o = b.update(52.0);
        assert!(!o.disable_gates && close(o.duty, 0.5));
        let o = b.update(56.0);
        assert!(o.disable_gates);
        assert_eq!(o.duty, 1.0);
        // Inside the hysteresis band: still disabled, brake still on.
        let o = b.update(55.5);
        assert!(o.disable_gates && o.duty == 1.0);
        assert!(b.gates_disabled());
        let o = b.update(54.9);
        assert!(!o.disable_gates);
        assert_eq!(o.duty, 1.0);
        let o = b.update(24.0);
        assert_eq!(
            o,
            BrakeOutput {
                duty: 0.0,
                disable_gates: false
            }
        );
    }

    #[test]
    fn invalid_reading_disables_gates_brake_off() {
        let mut b = BrakeController::new(BrakeConfig::default());
        let o = b.update(f32::NAN);
        assert!(o.disable_gates);
        assert_eq!(o.duty, 0.0);
        assert!(!b.update(24.0).disable_gates);
        assert_eq!(b.config().hard_overvoltage, 56.0);
    }
}
