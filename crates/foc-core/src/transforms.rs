//! Clarke and Park transforms (amplitude-invariant).

use core::f32::consts::{PI, TAU};
use drive_hal::Phases;

pub(crate) const SQRT3: f32 = 1.732_050_8;
const SQRT3_2: f32 = SQRT3 / 2.0;
const INV_SQRT3: f32 = 1.0 / SQRT3;

/// Stationary two-axis frame (α, β).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AlphaBeta {
    /// α component (aligned with phase A).
    pub alpha: f32,
    /// β component.
    pub beta: f32,
}

/// Rotating rotor frame (d, q).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Dq {
    /// Direct axis (flux).
    pub d: f32,
    /// Quadrature axis (torque).
    pub q: f32,
}

impl Dq {
    /// Vector magnitude.
    pub fn magnitude(&self) -> f32 {
        libm::sqrtf(self.d * self.d + self.q * self.q)
    }
}

/// Sine and cosine of an angle, computed once and reused.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SinCos {
    /// sin(θ)
    pub sin: f32,
    /// cos(θ)
    pub cos: f32,
}

impl SinCos {
    /// Compute for angle `theta` in radians.
    pub fn new(theta: f32) -> Self {
        Self {
            sin: libm::sinf(theta),
            cos: libm::cosf(theta),
        }
    }
}

/// Clarke transform from three phase quantities (no zero-sequence assumption).
pub fn clarke(p: Phases<f32>) -> AlphaBeta {
    AlphaBeta {
        alpha: (2.0 * p.a - p.b - p.c) / 3.0,
        beta: (p.b - p.c) * INV_SQRT3,
    }
}

/// Inverse Clarke transform.
pub fn inverse_clarke(v: AlphaBeta) -> Phases<f32> {
    Phases {
        a: v.alpha,
        b: -0.5 * v.alpha + SQRT3_2 * v.beta,
        c: -0.5 * v.alpha - SQRT3_2 * v.beta,
    }
}

/// Park transform into the rotor frame at electrical angle `sc`.
pub fn park(v: AlphaBeta, sc: SinCos) -> Dq {
    Dq {
        d: v.alpha * sc.cos + v.beta * sc.sin,
        q: -v.alpha * sc.sin + v.beta * sc.cos,
    }
}

/// Inverse Park transform back to the stationary frame.
pub fn inverse_park(v: Dq, sc: SinCos) -> AlphaBeta {
    AlphaBeta {
        alpha: v.d * sc.cos - v.q * sc.sin,
        beta: v.d * sc.sin + v.q * sc.cos,
    }
}

/// Wrap an angle to `0..TAU`.
pub fn wrap_tau(x: f32) -> f32 {
    let r = x - TAU * libm::floorf(x / TAU);
    // Guard against r == TAU due to rounding.
    if r >= TAU {
        0.0
    } else {
        r
    }
}

/// Wrap an angle to `-PI..PI`.
pub fn wrap_pi(x: f32) -> f32 {
    wrap_tau(x + PI) - PI
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn clarke_roundtrip() {
        for i in 0..64 {
            let th = i as f32 * 0.1;
            let ab = AlphaBeta {
                alpha: libm::cosf(th) * 3.0,
                beta: libm::sinf(th) * 3.0,
            };
            let back = clarke(inverse_clarke(ab));
            assert!(close(ab.alpha, back.alpha) && close(ab.beta, back.beta));
        }
    }

    #[test]
    fn balanced_phases_give_amplitude() {
        // Amplitude-invariant: a balanced set of amplitude 2 maps to |αβ| = 2.
        let th = 0.7_f32;
        let p = Phases::new(
            2.0 * libm::cosf(th),
            2.0 * libm::cosf(th - TAU / 3.0),
            2.0 * libm::cosf(th + TAU / 3.0),
        );
        let ab = clarke(p);
        assert!(close(
            libm::sqrtf(ab.alpha * ab.alpha + ab.beta * ab.beta),
            2.0
        ));
        // And Park at the same angle puts it all on d.
        let dq = park(ab, SinCos::new(th));
        assert!(close(dq.d, 2.0) && close(dq.q, 0.0));
    }

    #[test]
    fn park_roundtrip() {
        let v = Dq { d: 0.3, q: -1.2 };
        for i in 0..64 {
            let sc = SinCos::new(i as f32 * 0.37);
            let back = park(inverse_park(v, sc), sc);
            assert!(close(v.d, back.d) && close(v.q, back.q));
        }
    }

    #[test]
    fn wrapping() {
        assert!(close(wrap_tau(-0.1), TAU - 0.1));
        assert!(close(wrap_tau(TAU + 0.2), 0.2));
        assert!(close(wrap_pi(PI + 0.1), -PI + 0.1));
        assert!(close(wrap_pi(-0.5), -0.5));
    }
}
