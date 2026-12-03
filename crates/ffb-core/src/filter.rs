//! Output filters: biquads (RBJ cookbook) and a slew-rate limiter.

use core::f32::consts::PI;

/// Second-order IIR filter, transposed direct form II.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    /// Filter that passes the input unchanged.
    pub const fn passthrough() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn design(fc: f32, q: f32, fs: f32) -> Option<(f32, f32)> {
        let valid = fc > 0.0 && q > 0.0 && fs > 0.0 && fc < 0.5 * fs;
        if !(valid && fc.is_finite() && q.is_finite() && fs.is_finite()) {
            return None;
        }
        let w0 = 2.0 * PI * fc / fs;
        Some((libm::cosf(w0), libm::sinf(w0) / (2.0 * q)))
    }

    fn normalized(b: [f32; 3], a: [f32; 3]) -> Self {
        Self {
            b0: b[0] / a[0],
            b1: b[1] / a[0],
            b2: b[2] / a[0],
            a1: a[1] / a[0],
            a2: a[2] / a[0],
            z1: 0.0,
            z2: 0.0,
        }
    }

    /// Low-pass with cutoff `fc` (Hz), quality `q`, sample rate `fs` (Hz).
    /// Invalid parameters (e.g. `fc ≥ fs/2`) give a passthrough.
    pub fn lowpass(fc: f32, q: f32, fs: f32) -> Self {
        let Some((cw, alpha)) = Self::design(fc, q, fs) else {
            return Self::passthrough();
        };
        let b1 = 1.0 - cw;
        Self::normalized(
            [b1 / 2.0, b1, b1 / 2.0],
            [1.0 + alpha, -2.0 * cw, 1.0 - alpha],
        )
    }

    /// Notch at `fc` (Hz) with quality `q`, sample rate `fs` (Hz).
    /// Invalid parameters give a passthrough.
    pub fn notch(fc: f32, q: f32, fs: f32) -> Self {
        let Some((cw, alpha)) = Self::design(fc, q, fs) else {
            return Self::passthrough();
        };
        Self::normalized([1.0, -2.0 * cw, 1.0], [1.0 + alpha, -2.0 * cw, 1.0 - alpha])
    }

    /// Filter one sample.
    pub fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }

    /// Clear the filter state.
    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }
}

/// Limits how fast a signal may change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlewLimiter {
    /// Maximum change per second; `≤ 0` or non-finite disables limiting.
    pub rate_per_s: f32,
    last: f32,
}

impl SlewLimiter {
    /// New limiter starting at 0.
    pub const fn new(rate_per_s: f32) -> Self {
        Self {
            rate_per_s,
            last: 0.0,
        }
    }

    /// Move towards `x` by at most `rate_per_s · dt`.
    pub fn process(&mut self, x: f32, dt: f32) -> f32 {
        self.last = if self.rate_per_s > 0.0 && self.rate_per_s.is_finite() {
            let step = self.rate_per_s * dt.max(0.0);
            x.clamp(self.last - step, self.last + step)
        } else {
            x
        };
        self.last
    }

    /// Last output.
    pub fn value(&self) -> f32 {
        self.last
    }

    /// Reset the output to `v`.
    pub fn reset(&mut self, v: f32) {
        self.last = v;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Steady-state amplitude of a sine at `f` through `filt`.
    fn gain_at(mut filt: Biquad, f: f32, fs: f32) -> f32 {
        let n = (fs * 2.0) as usize;
        let mut peak: f32 = 0.0;
        for i in 0..n {
            let x = libm::sinf(2.0 * PI * f * i as f32 / fs);
            let y = filt.process(x);
            if i > n / 2 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn lowpass_response() {
        let fs = 2000.0;
        let lp = Biquad::lowpass(100.0, core::f32::consts::FRAC_1_SQRT_2, fs);
        assert!((gain_at(lp, 5.0, fs) - 1.0).abs() < 0.01);
        assert!((gain_at(lp, 100.0, fs) - 0.707).abs() < 0.03);
        assert!(gain_at(lp, 800.0, fs) < 0.03);
        // DC gain is exactly 1.
        let mut lp = lp;
        let mut y = 0.0;
        for _ in 0..2000 {
            y = lp.process(0.5);
        }
        assert!((y - 0.5).abs() < 1e-4);
    }

    #[test]
    fn notch_response() {
        let fs = 2000.0;
        let n = Biquad::notch(50.0, 2.0, fs);
        assert!(gain_at(n, 50.0, fs) < 0.02);
        assert!(gain_at(n, 5.0, fs) > 0.97);
        assert!(gain_at(n, 250.0, fs) > 0.97); // 8 samples per period hit the peak
    }

    #[test]
    fn invalid_designs_pass_through() {
        for f in [
            Biquad::lowpass(1500.0, 0.7, 2000.0),
            Biquad::lowpass(0.0, 0.7, 2000.0),
            Biquad::notch(50.0, 0.0, 2000.0),
            Biquad::notch(f32::NAN, 1.0, 2000.0),
        ] {
            assert_eq!(f, Biquad::passthrough());
        }
        let mut p = Biquad::passthrough();
        assert_eq!(p.process(0.3), 0.3);
    }

    #[test]
    fn slew_limiter() {
        let mut s = SlewLimiter::new(100.0);
        assert!((s.process(1.0, 0.001) - 0.1).abs() < 1e-6);
        assert!((s.process(1.0, 0.001) - 0.2).abs() < 1e-6);
        assert!((s.process(-1.0, 0.001) - 0.1).abs() < 1e-6);
        assert!((s.process(0.12, 0.001) - 0.12).abs() < 1e-6);
        let mut off = SlewLimiter::new(0.0);
        assert_eq!(off.process(1.0, 0.001), 1.0);
    }
}
