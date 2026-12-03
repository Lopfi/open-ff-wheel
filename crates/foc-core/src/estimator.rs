//! Multi-turn position tracking and PLL velocity estimation.
//!
//! Positions are kept as an integer turn count plus a fractional turn, so
//! precision does not degrade as the wheel accumulates rotations.

/// Position in turns: integer part + fraction in `0.0..1.0`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turns {
    /// Whole turns.
    pub turns: i32,
    /// Fractional turn, `0.0..1.0`.
    pub frac: f32,
}

impl Turns {
    /// Total position as `f32` turns (loses precision for huge counts).
    pub fn as_f32(&self) -> f32 {
        self.turns as f32 + self.frac
    }

    fn normalise(mut self) -> Self {
        let whole = libm::floorf(self.frac);
        self.turns = self.turns.wrapping_add(whole as i32);
        self.frac -= whole;
        if self.frac >= 1.0 {
            self.frac -= 1.0;
            self.turns = self.turns.wrapping_add(1);
        }
        self
    }

    /// Add a delta in turns.
    pub fn offset(self, delta: f32) -> Self {
        Self {
            turns: self.turns,
            frac: self.frac + delta,
        }
        .normalise()
    }

    /// `self − other` in turns.
    pub fn diff(self, other: Turns) -> f32 {
        (self.turns.wrapping_sub(other.turns)) as f32 + (self.frac - other.frac)
    }
}

/// Shortest signed distance between two single-turn fractions, `-0.5..0.5`.
fn wrap_half(x: f32) -> f32 {
    x - libm::roundf(x)
}

/// Unwraps a single-turn angle into a multi-turn position.
#[derive(Clone, Copy, Debug, Default)]
pub struct PositionTracker {
    pos: Turns,
    initialised: bool,
}

impl PositionTracker {
    /// New tracker; the first update sets the absolute position.
    pub const fn new() -> Self {
        Self {
            pos: Turns {
                turns: 0,
                frac: 0.0,
            },
            initialised: false,
        }
    }

    /// Feed a single-turn angle as a fraction of a turn (`0.0..1.0`).
    /// Assumes less than half a turn of motion between updates.
    pub fn update(&mut self, frac: f32) -> Turns {
        if !self.initialised {
            self.pos = Turns { turns: 0, frac }.normalise();
            self.initialised = true;
        } else {
            let delta = wrap_half(frac - self.pos.frac);
            self.pos = self.pos.offset(delta);
        }
        self.pos
    }

    /// Latest position.
    pub fn position(&self) -> Turns {
        self.pos
    }
}

/// Second-order PLL position/velocity estimator (ODrive-style).
///
/// Tracks a single-turn measurement and produces a smoothed multi-turn
/// position and velocity (turns/s).
#[derive(Clone, Copy, Debug)]
pub struct PllEstimator {
    kp: f32,
    ki: f32,
    pos: Turns,
    vel: f32,
    initialised: bool,
}

impl PllEstimator {
    /// Create an estimator with loop `bandwidth` in rad/s (critically damped).
    pub fn new(bandwidth: f32) -> Self {
        let kp = 2.0 * bandwidth;
        Self {
            kp,
            ki: 0.25 * kp * kp,
            pos: Turns::default(),
            vel: 0.0,
            initialised: false,
        }
    }

    /// Update with a single-turn measurement (fraction of a turn) after `dt` seconds.
    pub fn update(&mut self, measured_frac: f32, dt: f32) {
        if !self.initialised {
            self.pos = Turns {
                turns: 0,
                frac: measured_frac,
            }
            .normalise();
            self.initialised = true;
            return;
        }
        // Predict.
        self.pos = self.pos.offset(self.vel * dt);
        // Correct.
        let err = wrap_half(measured_frac - self.pos.frac);
        self.pos = self.pos.offset(self.kp * dt * err);
        self.vel += self.ki * dt * err;
    }

    /// Estimated multi-turn position.
    pub fn position(&self) -> Turns {
        self.pos
    }

    /// Estimated velocity in turns/s.
    pub fn velocity(&self) -> f32 {
        self.vel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_unwraps_both_directions() {
        let mut t = PositionTracker::new();
        let mut truth = 0.3_f32;
        t.update(truth);
        for _ in 0..1000 {
            truth += 0.013;
            t.update(truth - libm::floorf(truth));
        }
        assert!((t.position().as_f32() - truth).abs() < 1e-3);
        for _ in 0..3000 {
            truth -= 0.011;
            t.update(truth - libm::floorf(truth));
        }
        assert!((t.position().as_f32() - truth).abs() < 1e-3);
        assert!(truth < 0.0);
    }

    #[test]
    fn turns_arithmetic() {
        let a = Turns {
            turns: 2,
            frac: 0.9,
        }
        .offset(0.25);
        assert_eq!(a.turns, 3);
        assert!((a.frac - 0.15).abs() < 1e-6);
        let b = a.offset(-3.5);
        assert_eq!(b.turns, -1);
        assert!((b.frac - 0.65).abs() < 1e-5);
        assert!((a.diff(b) - 3.5).abs() < 1e-5);
    }

    #[test]
    fn pll_converges_to_constant_velocity() {
        let dt = 1.0 / 16_000.0;
        let mut pll = PllEstimator::new(1000.0);
        let v = 2.5; // turns/s
        let mut truth = 0.0_f32;
        for _ in 0..16_000 {
            truth += v * dt;
            pll.update(truth - libm::floorf(truth), dt);
        }
        assert!((pll.velocity() - v).abs() < 0.01, "{}", pll.velocity());
        assert!((pll.position().as_f32() - truth).abs() < 1e-3);
    }
}
