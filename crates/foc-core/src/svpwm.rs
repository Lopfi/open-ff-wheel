//! Space-vector PWM via min/max zero-sequence injection.
//!
//! Equivalent to classic sector-based SVPWM, but branch-free and simpler.
//! Linear range: |V_αβ| ≤ V_bus / √3.

use crate::transforms::{inverse_clarke, AlphaBeta, SQRT3};
use drive_hal::Phases;

/// Result of [`svpwm`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SvpwmOutput {
    /// Phase duties, `0.0..=1.0`.
    pub duties: Phases<f32>,
    /// True if the requested voltage exceeded the linear range and was scaled down.
    pub saturated: bool,
}

/// Largest voltage vector magnitude reachable in the linear SVPWM range.
pub fn max_linear_voltage(v_bus: f32) -> f32 {
    v_bus / SQRT3
}

/// Convert a stationary-frame voltage request into phase duties.
///
/// Requests beyond the linear range are scaled down (direction preserved)
/// and flagged as saturated. `v_bus` must be positive.
pub fn svpwm(v: AlphaBeta, v_bus: f32) -> SvpwmOutput {
    let vmax = max_linear_voltage(v_bus);
    let mag = libm::sqrtf(v.alpha * v.alpha + v.beta * v.beta);
    let (v, saturated) = if mag > vmax {
        let k = vmax / mag;
        (
            AlphaBeta {
                alpha: v.alpha * k,
                beta: v.beta * k,
            },
            true,
        )
    } else {
        (v, false)
    };

    let p = inverse_clarke(v);
    let max = p.a.max(p.b).max(p.c);
    let min = p.a.min(p.b).min(p.c);
    let offset = -0.5 * (max + min);
    let inv = 1.0 / v_bus;
    let duty = |x: f32| (0.5 + (x + offset) * inv).clamp(0.0, 1.0);
    SvpwmOutput {
        duties: Phases::new(duty(p.a), duty(p.b), duty(p.c)),
        saturated,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transforms::clarke;

    #[test]
    fn zero_voltage_is_half_duty() {
        let o = svpwm(AlphaBeta::default(), 24.0);
        assert_eq!(o.duties, Phases::new(0.5, 0.5, 0.5));
        assert!(!o.saturated);
    }

    #[test]
    fn line_voltages_reproduce_request() {
        let vbus = 24.0;
        for i in 0..100 {
            let th = i as f32 * 0.0628;
            let req = AlphaBeta {
                alpha: 10.0 * libm::cosf(th),
                beta: 10.0 * libm::sinf(th),
            };
            let o = svpwm(req, vbus);
            assert!(!o.saturated);
            let d = o.duties;
            for x in [d.a, d.b, d.c] {
                assert!((0.0..=1.0).contains(&x));
            }
            // Phase voltages relative to the star point (mean removed).
            let mean = (d.a + d.b + d.c) / 3.0;
            let got = clarke(Phases::new(
                (d.a - mean) * vbus,
                (d.b - mean) * vbus,
                (d.c - mean) * vbus,
            ));
            assert!((got.alpha - req.alpha).abs() < 1e-3, "{got:?} vs {req:?}");
            assert!((got.beta - req.beta).abs() < 1e-3);
        }
    }

    #[test]
    fn full_linear_range_touches_rails() {
        // The linear-range circle touches the hexagon edges at 30°.
        let vbus = 12.0;
        let th = core::f32::consts::FRAC_PI_6;
        let v = max_linear_voltage(vbus);
        let o = svpwm(
            AlphaBeta {
                alpha: v * libm::cosf(th),
                beta: v * libm::sinf(th),
            },
            vbus,
        );
        let d = o.duties;
        let max = d.a.max(d.b).max(d.c);
        let min = d.a.min(d.b).min(d.c);
        assert!((max - 1.0).abs() < 1e-5 && min.abs() < 1e-5);
    }

    #[test]
    fn over_range_saturates() {
        let o = svpwm(
            AlphaBeta {
                alpha: 0.0,
                beta: 100.0,
            },
            24.0,
        );
        assert!(o.saturated);
        let d = o.duties;
        assert!(d.a.max(d.b).max(d.c) <= 1.0 && d.a.min(d.b).min(d.c) >= 0.0);
    }
}
