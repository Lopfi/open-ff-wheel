//! Current-loop step response capture.
//!
//! Applies a current step on the d or q axis and records the measured d/q
//! currents every `decimation` periods into a fixed buffer the board can
//! stream to the app. A d-axis step produces no torque, so the rotor stays
//! put ("locked") without clamping it; a q-axis step turns the rotor (keep
//! it short or hold the wheel).

use crate::transforms::Dq;

/// Samples captured per step response.
pub const STEP_RESPONSE_SAMPLES: usize = 256;

/// Axis to step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepAxis {
    /// d axis: no torque, rotor stays at rest.
    D,
    /// q axis: produces torque.
    Q,
}

/// Step response settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepResponseConfig {
    /// Axis to step.
    pub axis: StepAxis,
    /// Step amplitude (A), clamped to the configured current limit.
    pub amplitude: f32,
    /// Samples with zero setpoint recorded before the step.
    pub pre_samples: u16,
    /// Record every n-th period (≥ 1). Capture length is
    /// `STEP_RESPONSE_SAMPLES × decimation` periods.
    pub decimation: u16,
}

impl Default for StepResponseConfig {
    fn default() -> Self {
        Self {
            axis: StepAxis::D,
            amplitude: 2.0,
            pre_samples: 16,
            decimation: 1,
        }
    }
}

/// Recorded step response.
#[derive(Clone, Debug, PartialEq)]
pub struct StepResponseRecord {
    /// Settings used.
    pub cfg: StepResponseConfig,
    /// Time between samples (s).
    pub sample_period: f32,
    /// Number of valid samples.
    pub len: usize,
    /// Measured d/q current (A) per sample.
    pub samples: [Dq; STEP_RESPONSE_SAMPLES],
}

impl Default for StepResponseRecord {
    fn default() -> Self {
        Self {
            cfg: StepResponseConfig::default(),
            sample_period: 0.0,
            len: 0,
            samples: [Dq { d: 0.0, q: 0.0 }; STEP_RESPONSE_SAMPLES],
        }
    }
}

/// Characteristics of a captured step response.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepSummary {
    /// Time from the step to 63 % of the final value (s); ≈ `1/bandwidth`
    /// for a well-tuned loop (plus the ≈ 1.5-period PWM/sampling delay).
    pub time_constant: f32,
    /// 10 %–90 % rise time (s); ≈ `2.2/bandwidth`.
    pub rise_time: f32,
    /// Overshoot above the final value, as a fraction of the step.
    pub overshoot: f32,
    /// Final value (mean of the last quarter of the capture) (A).
    pub final_value: f32,
}

impl StepResponseRecord {
    /// Value on the stepped axis for sample `i`.
    pub fn axis_value(&self, i: usize) -> f32 {
        match self.cfg.axis {
            StepAxis::D => self.samples[i].d,
            StepAxis::Q => self.samples[i].q,
        }
    }

    /// Setpoint on the stepped axis for sample `i`.
    pub fn setpoint(&self, i: usize) -> f32 {
        if i < self.cfg.pre_samples as usize {
            0.0
        } else {
            self.cfg.amplitude
        }
    }

    /// Analyse the capture. `None` if it is too short or did not respond.
    pub fn summary(&self) -> Option<StepSummary> {
        let pre = self.cfg.pre_samples as usize;
        let n = self.len;
        if n < pre + 8 {
            return None;
        }
        let base = if pre > 0 {
            (0..pre).map(|i| self.axis_value(i)).sum::<f32>() / pre as f32
        } else {
            0.0
        };
        let tail = (n - pre) / 4;
        let fin = (n - tail..n).map(|i| self.axis_value(i)).sum::<f32>() / tail as f32;
        let span = fin - base;
        if libm::fabsf(span) < 0.1 * libm::fabsf(self.cfg.amplitude) || span == 0.0 {
            return None;
        }
        // First crossing of `level` (fraction of span), linearly
        // interpolated, in samples after the step.
        let crossing = |level: f32| -> Option<f32> {
            let mut prev = 0.0;
            for i in pre..n {
                let y = (self.axis_value(i) - base) / span;
                if y >= level {
                    let k = (i - pre) as f32;
                    let f = if i > pre && y > prev {
                        (level - prev) / (y - prev)
                    } else {
                        1.0
                    };
                    return Some(k - 1.0 + f);
                }
                prev = y;
            }
            None
        };
        // Sample `pre` is measured in the period the step is applied (it
        // still reflects the old setpoint): time zero.
        let ts = self.sample_period;
        let t63 = crossing(0.632)? * ts;
        let t10 = crossing(0.1)?;
        let t90 = crossing(0.9)?;
        let peak = (pre..n)
            .map(|i| (self.axis_value(i) - base) / span)
            .fold(f32::MIN, f32::max);
        Some(StepSummary {
            time_constant: t63,
            rise_time: (t90 - t10) * ts,
            overshoot: (peak - 1.0).max(0.0),
            final_value: fin,
        })
    }
}

/// Drives a step response capture; ticked by [`crate::MotorController`].
#[derive(Clone, Copy, Debug)]
pub struct StepResponse {
    cfg: StepResponseConfig,
    tick: u32,
}

impl StepResponse {
    /// Start a capture.
    pub fn new(cfg: StepResponseConfig) -> Self {
        let cfg = StepResponseConfig {
            decimation: cfg.decimation.max(1),
            pre_samples: cfg.pre_samples.min(STEP_RESPONSE_SAMPLES as u16 / 2),
            ..cfg
        };
        Self { cfg, tick: 0 }
    }

    /// Effective settings.
    pub fn config(&self) -> StepResponseConfig {
        self.cfg
    }

    /// Current setpoint for this period.
    pub fn reference(&self) -> Dq {
        let dec = self.cfg.decimation as u32;
        let a = if self.tick / dec >= self.cfg.pre_samples as u32 {
            self.cfg.amplitude
        } else {
            0.0
        };
        match self.cfg.axis {
            StepAxis::D => Dq { d: a, q: 0.0 },
            StepAxis::Q => Dq { d: 0.0, q: a },
        }
    }

    /// Record the measurement taken this period (in response to the
    /// previous period's setpoint). Returns `true` when the buffer is full.
    pub fn record(&mut self, i_meas: Dq, rec: &mut StepResponseRecord) -> bool {
        let dec = self.cfg.decimation as u32;
        if self.tick == 0 {
            rec.len = 0;
            rec.cfg = self.cfg;
        }
        if self.tick % dec == 0 {
            // The measurement in period k reflects the setpoint of period
            // k−1, so sample `pre_samples` (taken in the period the step is
            // applied) is still the old value: time zero.
            if rec.len < STEP_RESPONSE_SAMPLES {
                rec.samples[rec.len] = i_meas;
                rec.len += 1;
            }
        }
        self.tick += 1;
        rec.len >= STEP_RESPONSE_SAMPLES
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_of_first_order_response() {
        let mut rec = StepResponseRecord {
            cfg: StepResponseConfig {
                axis: StepAxis::Q,
                amplitude: 2.0,
                pre_samples: 10,
                decimation: 1,
            },
            sample_period: 1e-4,
            len: STEP_RESPONSE_SAMPLES,
            ..Default::default()
        };
        let tau = 1e-3;
        for i in 0..STEP_RESPONSE_SAMPLES {
            let q = if i < 10 {
                0.0
            } else {
                // Sample 10 = the period the step is applied.
                let t = (i - 10) as f32 * 1e-4;
                2.0 * (1.0 - libm::expf(-t / tau))
            };
            rec.samples[i] = Dq { d: 0.0, q };
        }
        let s = rec.summary().unwrap();
        assert!((s.time_constant - tau).abs() < 0.05 * tau, "{s:?}");
        assert!((s.rise_time - 2.197 * tau).abs() < 0.05 * tau, "{s:?}");
        assert!(s.overshoot < 1e-3);
        assert!((s.final_value - 2.0).abs() < 0.01);
    }
}
