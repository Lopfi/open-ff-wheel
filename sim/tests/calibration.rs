//! Calibration routines from `foc-core` against the simulated motor.

use core::f32::consts::TAU;
use drive_hal::{AngleSensor, BusMonitor, CurrentSensor, PwmStage};
use foc_core::calibration::*;
use foc_core::{CurrentLoop, CurrentLoopInput, Dq, ElectricalAngle, PllEstimator};
use sim::{MotorParams, SimBoard, SimConfig, WheelParams};

fn board(cfg: SimConfig) -> SimBoard {
    let mut b = SimBoard::new(cfg);
    b.step();
    b.calibrate_offsets();
    b.enable();
    b
}

fn run<T>(
    b: &mut SimBoard,
    mut tick: impl FnMut(&mut SimBoard) -> CalStep<T>,
) -> Result<T, CalError> {
    for _ in 0..10_000_000 {
        match tick(b) {
            CalStep::Running(d) => {
                b.set_duties(d);
                b.step();
            }
            CalStep::Done(r) => {
                b.disable();
                return r;
            }
        }
    }
    panic!("calibration never finished");
}

#[test]
fn resistance_matches_model() {
    for motor in [MotorParams::hoverboard(), MotorParams::gimbal()] {
        let cfg = SimConfig {
            motor,
            ..Default::default()
        };
        let mut b = board(cfg);
        let test_current = if motor.resistance > 1.0 { 0.5 } else { 5.0 };
        let mut cal = ResistanceCalibration::new(ResistanceConfig {
            test_current,
            ..Default::default()
        });
        let dt = b.period();
        let r = run(&mut b, |b| {
            let i = b.phase_currents();
            let v = b.bus_voltage();
            cal.tick(i, v, dt)
        })
        .unwrap();
        assert!(
            (r - motor.resistance).abs() / motor.resistance < 0.03,
            "R {r} vs {}",
            motor.resistance
        );
    }
}

#[test]
fn resistance_detects_open_circuit() {
    // A huge resistance behaves like an open phase: the voltage limit is hit.
    let mut motor = MotorParams::hoverboard();
    motor.resistance = 1000.0;
    let mut b = board(SimConfig {
        motor,
        ..Default::default()
    });
    let mut cal = ResistanceCalibration::new(ResistanceConfig::default());
    let dt = b.period();
    let r = run(&mut b, |b| {
        let i = b.phase_currents();
        cal.tick(i, 24.0, dt)
    });
    assert_eq!(r, Err(CalError::OpenCircuit));
}

#[test]
fn inductance_matches_model() {
    for motor in [MotorParams::hoverboard(), MotorParams::gimbal()] {
        let mut b = board(SimConfig {
            motor,
            ..Default::default()
        });
        let mut cal = InductanceCalibration::new(InductanceConfig::default());
        let dt = b.period();
        let l = run(&mut b, |b| {
            let i = b.phase_currents();
            cal.tick(i, 24.0, dt)
        })
        .unwrap();
        assert!(
            (l - motor.inductance).abs() / motor.inductance < 0.05,
            "L {l} vs {}",
            motor.inductance
        );
    }
}

fn true_electrical_angle(cfg: &SimConfig) -> ElectricalAngle {
    let p = cfg.motor.pole_pairs as f32;
    ElectricalAngle {
        pole_pairs: cfg.motor.pole_pairs,
        inverted: cfg.encoder_inverted,
        offset: transforms_wrap(if cfg.encoder_inverted {
            p * cfg.encoder_offset
        } else {
            -p * cfg.encoder_offset
        }),
    }
}

fn transforms_wrap(x: f32) -> f32 {
    foc_core::transforms::wrap_tau(x)
}

fn angle_diff(a: f32, b: f32) -> f32 {
    foc_core::transforms::wrap_pi(a - b).abs()
}

#[test]
fn encoder_calibration_finds_direction_pole_pairs_and_offset() {
    let cases = [
        (MotorParams::hoverboard(), false, 0.0, 1.5),
        (MotorParams::hoverboard(), true, 2.0, 1.5),
        (MotorParams::gimbal(), false, 4.1, 4.0),
        (MotorParams::gimbal(), true, 0.3, 4.0),
    ];
    for (motor, inverted, offset, volts) in cases {
        let cfg = SimConfig {
            motor,
            encoder_inverted: inverted,
            encoder_offset: offset,
            wheel: WheelParams {
                inertia: 0.002,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut b = board(cfg);
        let mut cal = EncoderCalibration::new(EncoderCalConfig {
            voltage: volts,
            ..Default::default()
        });
        let dt = b.period();
        let ea = run(&mut b, |b| {
            let th = b.angle().unwrap();
            cal.tick(th, 24.0, dt)
        })
        .unwrap();
        let truth = true_electrical_angle(&cfg);
        assert_eq!(ea.pole_pairs, truth.pole_pairs);
        assert_eq!(ea.inverted, truth.inverted);
        // Within 5° electrical.
        assert!(
            angle_diff(ea.offset, truth.offset) < 5f32.to_radians(),
            "offset {} vs {} ({motor:?}, inverted {inverted})",
            ea.offset,
            truth.offset
        );
    }
}

#[test]
fn encoder_calibration_rejects_wrong_expected_pole_pairs() {
    let cfg = SimConfig {
        wheel: WheelParams {
            inertia: 0.002,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut b = board(cfg);
    let mut cal = EncoderCalibration::new(EncoderCalConfig {
        voltage: 1.5,
        expected_pole_pairs: Some(14),
        ..Default::default()
    });
    let dt = b.period();
    let r = run(&mut b, |b| {
        let th = b.angle().unwrap();
        cal.tick(th, 24.0, dt)
    });
    assert_eq!(r, Err(CalError::PolePairMismatch));
}

#[test]
fn encoder_calibration_detects_stuck_rotor() {
    let cfg = SimConfig {
        wheel: WheelParams {
            inertia: 0.002,
            coulomb: 100.0, // can't move
            ..Default::default()
        },
        ..Default::default()
    };
    let mut b = board(cfg);
    let mut cal = EncoderCalibration::new(EncoderCalConfig {
        voltage: 1.5,
        ..Default::default()
    });
    let dt = b.period();
    let r = run(&mut b, |b| {
        let th = b.angle().unwrap();
        cal.tick(th, 24.0, dt)
    });
    assert_eq!(r, Err(CalError::NoMotion));
}

/// Full chain: calibrate R, L and the encoder, tune the current loop from
/// the measured values, then check torque control works.
#[test]
fn calibrate_then_control() {
    let cfg = SimConfig {
        encoder_inverted: true,
        encoder_offset: 1.0,
        ..Default::default()
    };
    let mut b = board(cfg);
    let dt = b.period();

    let mut rc = ResistanceCalibration::new(ResistanceConfig::default());
    let r = run(&mut b, |b| {
        let i = b.phase_currents();
        rc.tick(i, 24.0, dt)
    })
    .unwrap();
    b.enable();
    let mut lc = InductanceCalibration::new(InductanceConfig::default());
    let l = run(&mut b, |b| {
        let i = b.phase_currents();
        lc.tick(i, 24.0, dt)
    })
    .unwrap();
    b.enable();
    let mut ec = EncoderCalibration::new(EncoderCalConfig {
        voltage: 1.5,
        ..Default::default()
    });
    let ea = run(&mut b, |b| {
        let th = b.angle().unwrap();
        ec.tick(th, 24.0, dt)
    })
    .unwrap();

    // Let the rotor come to rest.
    for _ in 0..16_000 {
        b.step();
    }

    b.enable();
    let mut cl = CurrentLoop::tuned(r, l, 2000.0, dt);
    let mut pll = PllEstimator::new(1000.0);
    let mut iq_sum = 0.0;
    let mut id_sum = 0.0;
    let n = 8000;
    for k in 0..n {
        let th = b.angle().unwrap();
        pll.update(th / TAU, dt);
        let dir = if ea.inverted { -1.0 } else { 1.0 };
        let out = cl.step(CurrentLoopInput {
            i_ref: Dq { d: 0.0, q: 3.0 },
            currents: b.phase_currents(),
            theta_e: ea.from_mechanical(th),
            omega_e: dir * pll.velocity() * TAU * ea.pole_pairs as f32,
            v_bus: 24.0,
        });
        b.set_duties(out.duties);
        b.step();
        if k > n / 2 {
            let (id, iq) = b.true_dq_currents();
            iq_sum += iq;
            id_sum += id;
        }
    }
    let m = (n / 2 - 1) as f32;
    let (id, iq) = (id_sum / m, iq_sum / m);
    // A few degrees of offset error leak a little current into d.
    assert!((iq - 3.0).abs() < 0.1, "iq {iq}");
    assert!(id.abs() < 0.3, "id {id}");
    assert!(b.true_velocity() > 0.0);
}
