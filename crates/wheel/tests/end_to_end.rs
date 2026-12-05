//! Whole firmware stack on the host: `wheel::App` (2 kHz) driving
//! `foc_core::MotorController` (16 kHz) driving the simulated motor + wheel,
//! from power-on through calibration, arming and HID PID force feedback.

use drive_hal::{AngleSensor, CurrentSensor, PwmStage};
use foc_core::controller::Inputs;
use foc_core::{MotorConfig, MotorController};
use hid_pid::{report_id, BlockLoadStatus};
use protocol::{CalibrationKind, CommandError, DeviceState, Settings};
use safety::State;
use sim::{MotorParams, SimBoard, SimConfig, WheelParams};
use wheel::{App, Feedback, Request};

const FOC_PER_APP: u32 = 8; // 16 kHz / 2 kHz

struct Rig {
    board: SimBoard,
    ctrl: MotorController,
    app: App,
    prev_angle: f32,
    allowed: bool,
    host_idle_us: u64,
    vbus_override: Option<f32>,
}

impl Rig {
    fn new() -> Self {
        let cfg = SimConfig {
            motor: MotorParams::hoverboard(),
            wheel: WheelParams {
                inertia: 0.02,
                ..Default::default()
            },
            encoder_inverted: true,
            encoder_offset: 0.7,
            current_offset_error: drive_hal::Phases::new(0.0, 0.2, -0.1),
            ..Default::default()
        };
        let mut s = Settings::default();
        s.motor.calibrated = false;
        s.motor.kt_nm_per_a = cfg.motor.torque_constant();
        s.wheel.max_torque_nm = 2.0;
        let board = SimBoard::new(cfg);
        let ctrl = MotorController::new(wheel::config::motor_config(&s), board.period());
        Self {
            app: App::new(s, false, false, 2000.0, 0),
            board,
            ctrl,
            prev_angle: 0.0,
            allowed: false,
            host_idle_us: 0,
            vbus_override: None,
        }
    }

    fn now_us(&self) -> u64 {
        (self.board.time() * 1e6) as u64
    }

    /// Run `ms` milliseconds of simulated time.
    fn run_ms(&mut self, ms: u32) {
        let mut cal = None;
        let mut overrun = false;
        for _ in 0..ms * 2 {
            let mut last = None;
            for _ in 0..FOC_PER_APP {
                let angle = self.board.angle().unwrap();
                let vbus = self.vbus_override.unwrap_or(24.0);
                let out = self.ctrl.tick(Inputs {
                    currents: self.board.phase_currents(),
                    theta_m: Ok(self.prev_angle),
                    v_bus: vbus,
                });
                self.prev_angle = angle;
                if let Some(r) = out.result {
                    cal = Some(r);
                }
                match out.duties {
                    Some(d) if self.allowed => {
                        if !self.board.is_enabled() {
                            self.board.enable();
                        }
                        self.board.set_duties(d);
                    }
                    _ => self.board.disable(),
                }
                self.board.step();
                last = Some(out);
            }
            let out = last.unwrap();
            let fb = Feedback {
                now_us: self.now_us(),
                position: out.position,
                velocity: out.velocity,
                id: out.i_dq.d,
                iq: out.i_dq.q,
                vbus: self.vbus_override.unwrap_or(24.0),
                fet_temp: 30.0,
                calibration: cal.take(),
                host_idle_us: self.host_idle_us,
                overrun: std::mem::take(&mut overrun),
                ..Default::default()
            };
            let act = self.app.tick(&fb);
            if let Some(c) = act.command {
                self.ctrl.command(c);
            }
            if let Some(mc) = act.motor_config {
                let keep: MotorConfig = mc;
                self.ctrl.set_config(keep);
            }
            self.allowed = act.output_allowed;
            if !self.allowed {
                self.board.disable();
            }
        }
    }

    fn wait_for(&mut self, max_ms: u32, mut f: impl FnMut(&App) -> bool) {
        for _ in 0..max_ms / 10 {
            if f(&self.app) {
                return;
            }
            self.run_ms(10);
        }
        panic!("timeout; state {:?}", self.app.state());
    }

    fn send(&mut self, report: &[u8]) {
        let now = self.now_us();
        assert!(
            self.app.hid_output(report, now),
            "report {report:02x?} rejected"
        );
    }

    /// Create + start a constant force effect with the given magnitude.
    fn constant_force(&mut self, magnitude: i16) -> u8 {
        let bl = self
            .app
            .hid_create_effect(&[report_id::CREATE_NEW_EFFECT, 1, 0, 0]);
        assert_eq!(bl.status, BlockLoadStatus::Success);
        let idx = bl.block_index;
        let mut set = [0u8; 18];
        set[0] = report_id::SET_EFFECT;
        set[1] = idx;
        set[2] = 1; // constant force
        set[3..5].copy_from_slice(&0xFFFFu16.to_le_bytes()); // infinite
        set[11] = 255; // gain
        set[13] = 0x03; // X axis + direction enable
        set[14..16].copy_from_slice(&9000u16.to_le_bytes()); // polar 90°
        self.send(&set);
        let m = magnitude.to_le_bytes();
        self.send(&[report_id::SET_CONSTANT_FORCE, idx, m[0], m[1]]);
        self.send(&[report_id::EFFECT_OPERATION, idx, 1, 1]);
        idx
    }
}

#[test]
fn power_on_to_force_feedback() {
    let mut r = Rig::new();

    // Boot: current offsets are measured, then Idle.
    r.wait_for(2000, |a| a.state() == State::Idle);
    // Not calibrated → arming refused.
    assert_eq!(
        r.app.request(Request::Arm),
        Err(CommandError::NotCalibrated)
    );

    // Full calibration.
    r.app
        .request(Request::Calibrate(CalibrationKind::All))
        .unwrap();
    assert!(matches!(r.app.status().state, DeviceState::Calibrating(_)));
    r.wait_for(30_000, |a| a.state() == State::Idle);
    let m = r.app.settings().motor;
    assert!(
        m.calibrated,
        "calibration failed: {:?}",
        r.app.status().faults.names().collect::<Vec<_>>()
    );
    assert_eq!(m.pole_pairs, 15);
    assert!(m.direction_inverted);
    assert!(
        (m.resistance_ohm - 0.2).abs() < 0.01,
        "R {}",
        m.resistance_ohm
    );

    // Let the rotor settle and recenter here.
    r.run_ms(500);
    r.app.request(Request::Recenter).unwrap();
    r.run_ms(10);
    assert!(r.app.wheel_state().position_deg.abs() < 1.0);

    // Arm: ramps to Running.
    r.app.request(Request::Arm).unwrap();
    r.wait_for(2000, |a| a.state() == State::Running);

    // A game sends a constant force; DirectInput "comes from" convention:
    // positive magnitude at polar 90° pushes towards negative positions.
    let start = r.app.wheel_state().position_deg;
    r.constant_force(8000);
    r.run_ms(150);
    let pos = r.app.wheel_state().position_deg;
    assert!(
        pos < start - 5.0,
        "wheel should turn negative: {start} → {pos}"
    );
    assert!(r.app.status().torque_nm < -0.1);

    // Keep pushing until the software endstop (±450° at 900°) holds it.
    r.run_ms(4000);
    let ws = *r.app.wheel_state();
    let pos = ws.position_deg;
    assert!(
        pos < -445.0 && pos > -470.0,
        "endstop should hold near −450°: {pos}"
    );
    assert!(
        ws.velocity_dps.abs() < 20.0,
        "should have come to rest: {}",
        ws.velocity_dps
    );

    // Host disappears → torque fades out (no latch).
    r.host_idle_us = 1_000_000;
    r.run_ms(500);
    assert!(r.app.status().torque_nm.abs() < 0.01);
    assert_eq!(r.app.state(), State::Running);
    r.host_idle_us = 0;

    // Overvoltage → fault, power stage off, cannot clear while present.
    r.vbus_override = Some(60.0);
    r.run_ms(5);
    assert_eq!(r.app.state(), State::Fault);
    assert!(!r.board.is_enabled());
    assert_eq!(
        r.app.request(Request::ClearFaults),
        Err(CommandError::Faulted)
    );
    r.vbus_override = None;
    r.run_ms(5);
    r.app.request(Request::ClearFaults).unwrap();
    assert_eq!(r.app.state(), State::Idle);
    let log = r.app.fault_log_page(0);
    assert!(log.total >= 1);
    assert!(log.entries[0]
        .faults
        .contains(protocol::FaultFlags::OVERVOLTAGE));
}

#[test]
fn settings_changes_refused_while_armed() {
    let mut r = Rig::new();
    r.wait_for(2000, |a| a.state() == State::Idle);
    let mut s = *r.app.settings();
    s.motor.calibrated = true;
    s.motor.pole_pairs = 15;
    s.motor.direction_inverted = true;
    s.motor.encoder_offset_rad = (15.0 * 0.7f32).rem_euclid(core::f32::consts::TAU);
    r.app.set_settings(s).unwrap();
    r.run_ms(10);
    r.app.request(Request::Arm).unwrap();
    r.run_ms(10);
    assert_eq!(r.app.set_settings(s), Err(CommandError::NotWhileArmed));
    assert_eq!(
        r.app.request(Request::Calibrate(CalibrationKind::Encoder)),
        Err(CommandError::NotWhileArmed)
    );
    r.app.request(Request::Disarm).unwrap();
    r.run_ms(10);
    assert!(r.app.set_settings(s).is_ok());
}

#[test]
fn gamepad_axis_tracks_wheel() {
    let mut r = Rig::new();
    r.wait_for(2000, |a| a.state() == State::Idle);
    // Turn the wheel by hand (external torque) with the stage off.
    r.board.external_torque = 0.5;
    r.run_ms(300);
    r.board.external_torque = 0.0;
    let ws = *r.app.wheel_state();
    let axis = r.app.gamepad_report().axes[0];
    assert!(ws.position_deg.abs() > 1.0);
    let expect = (ws.position * 32767.0) as i32;
    assert!((axis as i32 - expect).abs() < 50, "axis {axis} vs {expect}");
}

/// Settings as if the encoder calibration had run on this rig.
fn calibrated(r: &mut Rig) {
    let mut s = *r.app.settings();
    s.motor.calibrated = true;
    s.motor.pole_pairs = 15;
    s.motor.direction_inverted = true;
    s.motor.encoder_offset_rad = (15.0 * 0.7f32).rem_euclid(core::f32::consts::TAU);
    s.motor.resistance_ohm = 0.2;
    s.motor.inductance_h = 400e-6;
    r.app.set_settings(s).unwrap();
    r.run_ms(10);
}

#[test]
fn anticogging_calibration_via_request() {
    let mut r = Rig::new();
    r.wait_for(2000, |a| a.state() == State::Idle);
    assert_eq!(
        r.app
            .request(Request::Calibrate(CalibrationKind::Anticogging)),
        Err(CommandError::NotCalibrated)
    );
    calibrated(&mut r);
    r.app
        .request(Request::Calibrate(CalibrationKind::Anticogging))
        .unwrap();
    assert_eq!(
        r.app.status().state,
        DeviceState::Calibrating(CalibrationKind::Anticogging)
    );
    r.wait_for(300_000, |a| a.state() == State::Idle);
    assert!(
        !r.app
            .status()
            .faults
            .contains(protocol::FaultFlags::CALIBRATION_FAILED),
        "{:?}",
        r.app.status().faults.names().collect::<Vec<_>>()
    );
    let table = r.ctrl.anticogging().expect("table installed and enabled");
    // Sim cogging: 0.05 N·m / Kt 0.675 → 0.074 A peak.
    let peak = table.peak();
    assert!((peak - 0.074).abs() < 0.02, "peak {peak}");
    // Every bin matches the model: −cog(θ)/Kt at sensor angle s = 0.7 − θ.
    for i in 0..foc_core::ANTICOGGING_BINS {
        let s = (i as f32 + 0.5) / foc_core::ANTICOGGING_BINS as f32 * core::f32::consts::TAU;
        let expected = -0.05 * (90.0 * (0.7 - s)).sin() / 0.675;
        let got = table.bin(i);
        assert!(
            (got - expected).abs() < 0.02,
            "bin {i}: {got} vs {expected}"
        );
    }
    // Still calibrated, and arming works with the table in place.
    assert!(r.app.settings().motor.calibrated);
    r.app.request(Request::Arm).unwrap();
    r.wait_for(2000, |a| a.state() == State::Running);
    assert!(r.ctrl.anticogging().is_some());
}

#[test]
fn thermal_model_derates_sustained_torque() {
    let mut r = Rig::new();
    r.wait_for(2000, |a| a.state() == State::Idle);
    calibrated(&mut r);
    // Fast, poorly cooled motor so the test runs in seconds:
    // full force ≈ 2.96 A → 2.6 W → 79 K steady-state rise without derating.
    r.app.set_thermal_config(safety::ThermalConfig {
        resistance: 0.2,
        resistance_tempco: 0.0,
        thermal_resistance: 30.0,
        time_constant: 2.0,
        ambient: 30.0,
    });
    r.run_ms(10);
    r.app.request(Request::Arm).unwrap();
    r.wait_for(2000, |a| a.state() == State::Running);
    r.constant_force(32_000);

    // A hand holds the wheel where it is (stiff spring + damper).
    let hold = r.board.true_position();
    let mut first = None;
    let mut min_torque = f32::MAX;
    for ms in 0..12_000 {
        let b = &mut r.board;
        b.external_torque = -40.0 * (b.true_position() - hold) - 2.0 * b.true_velocity();
        r.run_ms(1);
        let t = r.app.status().torque_nm.abs();
        if ms == 300 {
            first = Some(t);
        }
        if ms > 300 {
            min_torque = min_torque.min(t);
        }
    }
    let first = first.unwrap();
    let st = r.app.status();
    let temp = st.motor_temp_c.unwrap();
    let last = st.torque_nm.abs();
    println!("thermal: torque {first:.3} → {last:.3} N·m, motor {temp:.1} °C");
    // Equilibrium between warn (80 °C) and trip (100 °C): the derated current
    // heats exactly as much as the derating allows (≈ 83.5 °C, ≈ 82 %).
    assert!(temp > 80.0 && temp < 90.0, "temp {temp}");
    assert!(last < 0.9 * first && last > 0.7 * first, "{first} → {last}");
    assert_eq!(r.app.state(), State::Running, "derating, not a trip");
    assert!(min_torque > 0.5 * first);
}
