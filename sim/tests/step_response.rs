//! Current-loop step response capture against the simulator: the measured
//! time constant must match the configured loop bandwidth.

use core::f32::consts::TAU;
use drive_hal::{AngleSensor, CurrentSensor, PwmStage};
use foc_core::controller::{CalibrationResult, Inputs};
use foc_core::step_response::{StepAxis, StepResponseConfig, StepSummary};
use foc_core::{Command, ElectricalAngle, MotorConfig, MotorController};
use sim::{SimBoard, SimConfig};

fn capture(bandwidth: f32, axis: StepAxis) -> (StepSummary, MotorController, SimBoard) {
    let cfg = SimConfig {
        encoder_offset: 1.0,
        ..Default::default()
    };
    let mut b = SimBoard::new(cfg);
    let p = cfg.motor.pole_pairs;
    let mut c = MotorController::new(
        MotorConfig {
            resistance: cfg.motor.resistance,
            inductance: cfg.motor.inductance,
            electrical: Some(ElectricalAngle {
                pole_pairs: p,
                inverted: false,
                offset: (-1.0 * p as f32).rem_euclid(TAU),
            }),
            current_bandwidth: bandwidth,
            angle_delay_periods: 1.0,
            ..Default::default()
        },
        b.period(),
    );
    c.command(Command::StepResponse(StepResponseConfig {
        axis,
        amplitude: 3.0,
        pre_samples: 16,
        decimation: 1,
    }));
    let mut prev = b.angle().unwrap();
    for _ in 0..10_000 {
        let angle = b.angle().unwrap();
        let out = c.tick(Inputs {
            currents: b.phase_currents(),
            theta_m: Ok(prev),
            v_bus: 24.0,
        });
        prev = angle;
        if let Some(r) = out.result {
            let CalibrationResult::StepResponse(Ok(s)) = r else {
                panic!("{r:?}")
            };
            return (s, c, b);
        }
        match out.duties {
            Some(d) => {
                if !b.is_enabled() {
                    b.enable();
                }
                b.set_duties(d);
            }
            None => b.disable(),
        }
        b.step();
    }
    panic!("no result");
}

#[test]
fn step_time_constant_matches_bandwidth() {
    for (bw, axis) in [
        (2000.0, StepAxis::D),
        (2000.0, StepAxis::Q),
        (1000.0, StepAxis::D),
        (4000.0, StepAxis::D),
    ] {
        let (s, c, b) = capture(bw, axis);
        let rec = c.step_response();
        println!(
            "bw {bw} rad/s {axis:?}: τ63 {:.3} ms (1/bw {:.3} ms), rise 10-90 {:.3} ms \
             (2.2/bw {:.3} ms), overshoot {:.1} %, final {:.3} A",
            s.time_constant * 1e3,
            1e3 / bw,
            s.rise_time * 1e3,
            2.2e3 / bw,
            s.overshoot * 100.0,
            s.final_value
        );
        // The loop has ≈ 1–1.5 periods of sampling/PWM delay on top of τ.
        let delay = 1.5 * b.period();
        let tau = 1.0 / bw;
        assert!(
            (s.time_constant - tau).abs() < 0.2 * tau + delay,
            "τ {}",
            s.time_constant
        );
        assert!((s.final_value - 3.0).abs() < 0.1);
        assert!(s.overshoot < 0.15);
        assert_eq!(rec.len, foc_core::step_response::STEP_RESPONSE_SAMPLES);
        assert!(rec.setpoint(0) == 0.0 && rec.setpoint(rec.len - 1) == 3.0);
        assert!((rec.sample_period - b.period()).abs() < 1e-9);
        // Controller goes idle after the capture.
        assert!(!c.is_calibrating());
        if axis == StepAxis::D {
            // d current produces no torque: the rotor stays put.
            assert!(b.true_velocity().abs() < 0.01, "{}", b.true_velocity());
        }
    }
}

#[test]
fn decimated_capture_is_longer() {
    let cfg = SimConfig::default();
    let b = SimBoard::new(cfg);
    let mut c = MotorController::new(
        MotorConfig {
            electrical: Some(ElectricalAngle {
                pole_pairs: 15,
                inverted: false,
                offset: 0.0,
            }),
            ..Default::default()
        },
        b.period(),
    );
    c.command(Command::StepResponse(StepResponseConfig {
        decimation: 4,
        amplitude: 100.0,
        ..Default::default()
    }));
    let rec = c.step_response();
    assert!((rec.sample_period - 4.0 * b.period()).abs() < 1e-9);
    // Amplitude clamped to the current limit.
    assert_eq!(rec.cfg.amplitude, c.config().current_limit);
}
