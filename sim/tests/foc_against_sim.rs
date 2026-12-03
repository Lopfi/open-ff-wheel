//! Run `foc-core` controllers against the simulated motor via `drive-hal` traits.

use core::f32::consts::TAU;
use drive_hal::{AngleSensor, BusMonitor, CurrentSensor, Phases, PwmStage};
use foc_core::{
    CurrentLoop, CurrentLoopInput, Dq, ElectricalAngle, OpenLoop, PllEstimator, PositionTracker,
};
use sim::{MotorParams, SimBoard, SimConfig};

/// Generic open-loop runner, written only against drive-hal traits.
fn run_open_loop<B: PwmStage + AngleSensor + BusMonitor>(
    board: &mut B,
    ol: &mut OpenLoop,
    steps: usize,
    mut step: impl FnMut(&mut B),
) -> f32 {
    let mut tracker = PositionTracker::new();
    tracker.update(board.angle().unwrap() / TAU);
    let start = tracker.position();
    for _ in 0..steps {
        let vbus = board.bus_voltage();
        let d = ol.step(board.period(), vbus);
        board.set_duties(d);
        step(board);
        tracker.update(board.angle().unwrap() / TAU);
    }
    tracker.position().diff(start) * TAU
}

#[test]
fn disabled_stage_does_nothing() {
    let mut b = SimBoard::new(SimConfig::default());
    for _ in 0..1000 {
        b.set_duties(Phases::new(0.9, 0.1, 0.5));
        b.step();
    }
    assert_eq!(b.true_dq_currents(), (0.0, 0.0));
    assert_eq!(b.true_velocity(), 0.0);
}

#[test]
fn open_loop_spin_reveals_pole_pairs_and_direction() {
    for (motor, volts) in [
        (MotorParams::hoverboard(), 1.5),
        (MotorParams::gimbal(), 4.0),
    ] {
        for dir in [1.0_f32, -1.0] {
            let cfg = SimConfig {
                motor,
                wheel: sim::WheelParams {
                    inertia: 0.001,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut b = SimBoard::new(cfg);
            b.enable();
            // Let the rotor lock onto the field at angle 0 first.
            let mut lock = OpenLoop::new(volts, 0.0);
            run_open_loop(&mut b, &mut lock, 16_000, |b| b.step());

            // Slow enough that back-EMF (ωe·λ) stays well below the applied
            // voltage, long enough (8 electrical revs) that start-up lag is negligible.
            let omega_e = dir * TAU * 2.0;
            let mut ol = OpenLoop::new(volts, omega_e);
            let steps = 64_000; // 4 s
            let mech = run_open_loop(&mut b, &mut ol, steps, |b| b.step());
            let elec = omega_e * steps as f32 * b.period();
            let pp = elec / mech;
            assert_eq!(
                pp.round() as u8,
                motor.pole_pairs,
                "measured {pp} ({} pp, dir {dir})",
                motor.pole_pairs
            );
            assert!(pp > 0.0, "direction must match for a non-inverted sensor");
        }
    }
}

#[test]
fn current_offsets_calibrate_away() {
    let cfg = SimConfig {
        current_offset_error: Phases::new(0.0, 0.3, -0.2),
        ..Default::default()
    };
    let mut b = SimBoard::new(cfg);
    b.step();
    b.calibrate_offsets();
    let i = b.phase_currents();
    assert!(i.a.abs() < 1e-6 && i.b.abs() < 1e-6 && i.c.abs() < 1e-6);
}

fn electrical_angle_for(cfg: &SimConfig) -> ElectricalAngle {
    let p = cfg.motor.pole_pairs as f32;
    ElectricalAngle {
        pole_pairs: cfg.motor.pole_pairs,
        inverted: cfg.encoder_inverted,
        offset: if cfg.encoder_inverted {
            p * cfg.encoder_offset
        } else {
            -p * cfg.encoder_offset
        },
    }
}

/// Closed-loop torque control; returns (mean id, mean iq) over the last
/// 10 % of the run and the final velocity.
fn run_torque(cfg: SimConfig, iq_ref: f32, seconds: f32) -> (f32, f32, f32) {
    let mut b = SimBoard::new(cfg);
    let ea = electrical_angle_for(&cfg);
    let m = cfg.motor;
    let mut cl = CurrentLoop::tuned(m.resistance, m.inductance, 2000.0, cfg.pwm_period);
    let mut pll = PllEstimator::new(1000.0);

    b.step();
    b.calibrate_offsets();
    b.enable();

    let steps = (seconds / cfg.pwm_period) as usize;
    let tail = steps / 10;
    let (mut sd, mut sq) = (0.0, 0.0);
    for k in 0..steps {
        let theta_m = b.angle().unwrap();
        pll.update(theta_m / TAU, cfg.pwm_period);
        let dir = if cfg.encoder_inverted { -1.0 } else { 1.0 };
        let omega_e = dir * pll.velocity() * TAU * m.pole_pairs as f32;
        let out = cl.step(CurrentLoopInput {
            i_ref: Dq { d: 0.0, q: iq_ref },
            currents: b.phase_currents(),
            theta_e: ea.from_mechanical(theta_m),
            omega_e,
            v_bus: b.bus_voltage(),
        });
        b.set_duties(out.duties);
        b.step();
        if k >= steps - tail {
            let (id, iq) = b.true_dq_currents();
            sd += id;
            sq += iq;
        }
    }
    (sd / tail as f32, sq / tail as f32, b.true_velocity())
}

#[test]
fn closed_loop_torque_tracks_reference_both_directions() {
    for iq_ref in [2.0_f32, -2.0] {
        let cfg = SimConfig::default();
        let (id, iq, vel) = run_torque(cfg, iq_ref, 0.5);
        assert!((iq - iq_ref).abs() < 0.05, "iq {iq} vs {iq_ref}");
        assert!(id.abs() < 0.05, "id {id}");
        assert_eq!(
            vel.signum(),
            iq_ref.signum(),
            "wheel accelerates the right way"
        );
        // Kt·I/J·t, minus friction — just check the order of magnitude.
        let expect = cfg.motor.torque_constant() * iq_ref / cfg.wheel.inertia * 0.5;
        assert!(
            (vel - expect).abs() / expect.abs() < 0.2,
            "vel {vel} vs ~{expect}"
        );
    }
}

#[test]
fn closed_loop_works_with_inverted_offset_sensor() {
    let cfg = SimConfig {
        encoder_inverted: true,
        encoder_offset: 1.234,
        motor: MotorParams::gimbal(),
        wheel: sim::WheelParams {
            inertia: 0.0005,
            ..Default::default()
        },
        ..Default::default()
    };
    let (id, iq, vel) = run_torque(cfg, 0.5, 0.3);
    assert!((iq - 0.5).abs() < 0.02, "iq {iq}");
    assert!(id.abs() < 0.02, "id {id}");
    assert!(vel > 0.0);
}

#[test]
fn modulation_limit_does_not_wind_up() {
    // Ask for far more current than the bus can push through the winding.
    let cfg = SimConfig {
        motor: MotorParams::gimbal(),
        v_bus: 12.0,
        ..Default::default()
    };
    let (_, iq, _) = run_torque(cfg, 100.0, 0.05);
    // Max ≈ (12/√3·0.95)/5 Ω ≈ 1.3 A; must be finite and bounded.
    assert!(iq.is_finite() && iq > 1.0 && iq < 1.5, "iq {iq}");
}
