//! Anticogging calibration and feed-forward against the simulated hoverboard
//! motor (cogging `0.05 N·m × sin(90 θ)`).

use core::f32::consts::TAU;
use drive_hal::{AngleSensor, CurrentSensor, PwmStage};
use foc_core::anticogging::{AnticoggingConfig, ANTICOGGING_BINS};
use foc_core::controller::{CalibrationResult, Inputs};
use foc_core::{Command, ElectricalAngle, MotorConfig, MotorController};
use sim::{SimBoard, SimConfig};

const ENC_OFFSET: f32 = 0.3;

struct Rig {
    b: SimBoard,
    c: MotorController,
    prev_angle: f32,
}

impl Rig {
    fn new() -> Self {
        let cfg = SimConfig {
            encoder_inverted: true,
            encoder_offset: ENC_OFFSET,
            ..Default::default()
        };
        let b = SimBoard::new(cfg);
        let p = cfg.motor.pole_pairs;
        let mc = MotorConfig {
            resistance: cfg.motor.resistance,
            inductance: cfg.motor.inductance,
            electrical: Some(ElectricalAngle {
                pole_pairs: p,
                inverted: true,
                offset: (ENC_OFFSET * p as f32).rem_euclid(TAU),
            }),
            angle_delay_periods: 1.0,
            ..Default::default()
        };
        Self {
            c: MotorController::new(mc, b.period()),
            b,
            prev_angle: 0.0,
        }
    }

    fn step(&mut self) -> Option<CalibrationResult> {
        let angle = self.b.angle().unwrap();
        let out = self.c.tick(Inputs {
            currents: self.b.phase_currents(),
            theta_m: Ok(self.prev_angle),
            v_bus: 24.0,
        });
        self.prev_angle = angle;
        match out.duties {
            Some(d) => {
                if !self.b.is_enabled() {
                    self.b.enable();
                }
                self.b.set_duties(d);
            }
            None => self.b.disable(),
        }
        self.b.step();
        out.result
    }

    fn cogging(&self) -> f32 {
        let m = self.b.cfg.motor;
        m.cogging_amplitude * (m.cogging_periods as f32 * self.b.true_position()).sin()
    }

    /// Coast at ≈ 1 rad/s with zero commanded torque (the external torque
    /// cancels friction) and return the standard deviations of the net
    /// motor torque (electromagnetic + cogging, N·m) and of the wheel
    /// acceleration (rad/s²).
    fn ripple(&mut self) -> (f32, f32) {
        let w = self.b.cfg.wheel;
        let speed = 1.0;
        self.b.external_torque = w.coulomb + w.viscous * speed;
        let pos = self.b.true_position();
        self.b.set_rotor(pos, speed);
        self.c.command(Command::Torque { iq: 0.0 });
        for _ in 0..8000 {
            self.step();
        }
        let (mut s, mut s2, mut a, mut a2) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        let n = 16_000;
        let dt = self.b.period();
        for _ in 0..n {
            let v0 = self.b.true_velocity();
            self.step();
            let acc = ((self.b.true_velocity() - v0) / dt) as f64;
            let t = (self.b.em_torque() + self.cogging()) as f64;
            s += t;
            s2 += t * t;
            a += acc;
            a2 += acc * acc;
        }
        assert!(self.b.true_velocity() > 0.3, "wheel stalled");
        self.c.command(Command::Idle);
        self.b.external_torque = 0.0;
        let n = n as f64;
        let sd = |s: f64, s2: f64| ((s2 / n - (s / n).powi(2)).max(0.0)).sqrt() as f32;
        (sd(s, s2), sd(a, a2))
    }
}

#[test]
fn anticogging_cancels_cogging_ripple() {
    let mut rig = Rig::new();
    rig.b.step();

    let (t_before, a_before) = rig.ripple();

    // Let the wheel come to rest.
    rig.c.command(Command::Idle);
    for _ in 0..32_000 {
        rig.step();
    }

    let t0 = rig.b.time();
    let acfg = AnticoggingConfig::default();
    rig.c.command(Command::CalibrateAnticogging(acfg));
    let mut result = None;
    for _ in 0..4_000_000 {
        if let Some(r) = rig.step() {
            result = Some(r);
            break;
        }
    }
    let duration = rig.b.time() - t0;
    let Some(CalibrationResult::Anticogging(Ok(summary))) = result else {
        panic!("{result:?}")
    };
    assert!(rig.c.anticogging().is_some(), "table enabled on success");

    // Compare the table with the model: iq_ff(s) = −cog(θ)/Kt with sensor
    // angle s = −θ + offset.
    let m = rig.b.cfg.motor;
    let kt = m.torque_constant();
    let table = rig.c.anticogging_table();
    let (mut sxy, mut sxx, mut syy) = (0.0f64, 0.0f64, 0.0f64);
    for i in 0..ANTICOGGING_BINS {
        let s = (i as f32 + 0.5) / ANTICOGGING_BINS as f32 * TAU;
        let theta = ENC_OFFSET - s;
        let expected = -m.cogging_amplitude * (m.cogging_periods as f32 * theta).sin() / kt;
        let got = table.bin(i);
        sxy += (expected * got) as f64;
        sxx += (expected * expected) as f64;
        syy += (got * got) as f64;
    }
    let corr = sxy / (sxx * syy).sqrt();
    let gain = sxy / sxx; // least-squares amplitude ratio

    let (t_after, a_after) = rig.ripple();
    // Ripple with the compensation switched off again (same conditions).
    rig.c.set_anticogging_enabled(false);
    let (t_off, _) = rig.ripple();

    println!(
        "anticogging: cal {duration:.1} s, {summary:?}\n  table vs model: corr {corr:.4}, gain {gain:.3}\n  \
         torque ripple sd {t_before:.5} → {t_after:.5} N·m ({:.1}×), off again {t_off:.5}\n  \
         accel sd {a_before:.4} → {a_after:.4} rad/s² ({:.1}×)",
        t_before / t_after,
        a_before / a_after
    );
    assert!(corr > 0.99, "corr {corr}");
    assert!((gain - 1.0).abs() < 0.1, "gain {gain}");
    let expected_peak = m.cogging_amplitude / kt;
    assert!((summary.peak - expected_peak).abs() < 0.3 * expected_peak);
    // Coulomb friction (0.02 N·m) shows up as the forward/backward offset.
    let fr = rig.b.cfg.wheel.coulomb / kt;
    assert!((summary.friction - fr).abs() < 0.3 * fr, "{summary:?}");
    assert!(t_before / t_after > 5.0);
    assert!(a_before / a_after > 5.0);
    assert!(t_off / t_after > 5.0);
}

#[test]
fn anticogging_requires_encoder_calibration() {
    let mut rig = Rig::new();
    let mut cfg = *rig.c.config();
    cfg.electrical = None;
    rig.c.set_config(cfg);
    rig.c
        .command(Command::CalibrateAnticogging(AnticoggingConfig::default()));
    let r = rig.step();
    assert_eq!(
        r,
        Some(CalibrationResult::Anticogging(Err(
            foc_core::calibration::CalError::NotCalibrated
        )))
    );
    assert!(!rig.b.is_enabled());
}

#[test]
fn anticogging_aborts_when_blocked() {
    let mut rig = Rig::new();
    // A hand holding the wheel: large opposing torque.
    rig.b.external_torque = -3.0;
    rig.c
        .command(Command::CalibrateAnticogging(AnticoggingConfig {
            max_current: 2.0,
            ..Default::default()
        }));
    let mut result = None;
    for _ in 0..200_000 {
        if let Some(r) = rig.step() {
            result = Some(r);
            break;
        }
    }
    assert_eq!(
        result,
        Some(CalibrationResult::Anticogging(Err(
            foc_core::calibration::CalError::TrackingError
        )))
    );
    assert!(rig.c.anticogging().is_none());
}
