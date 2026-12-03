//! The full per-ISR `MotorController` against the simulator, including a
//! one-period-old (pipelined) encoder reading like the AS5047P fast path.

use drive_hal::{AngleSensor, CurrentSensor, Phases, PwmStage};
use foc_core::calibration::{EncoderCalConfig, InductanceConfig, ResistanceConfig};
use foc_core::controller::{CalibrationResult, Inputs};
use foc_core::{Command, MotorConfig, MotorController};
use sim::{SimBoard, SimConfig};

struct Rig {
    b: SimBoard,
    c: MotorController,
    prev_angle: f32,
}

impl Rig {
    fn new(cfg: SimConfig) -> Self {
        let b = SimBoard::new(cfg);
        let mc = MotorConfig {
            // Deliberately wrong initial guesses; calibration must fix them.
            resistance: 1.0,
            inductance: 1e-3,
            angle_delay_periods: 1.0,
            ..Default::default()
        };
        Self {
            c: MotorController::new(mc, b.period()),
            b,
            prev_angle: 0.0,
        }
    }

    /// One period; returns a calibration result if one finished.
    fn step(&mut self) -> Option<CalibrationResult> {
        let angle = self.b.angle().unwrap();
        let out = self.c.tick(Inputs {
            currents: self.b.phase_currents(),
            theta_m: Ok(self.prev_angle), // pipelined: previous sample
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

    fn run_until_result(&mut self) -> CalibrationResult {
        for _ in 0..2_000_000 {
            if let Some(r) = self.step() {
                return r;
            }
        }
        panic!("no result")
    }
}

#[test]
fn full_bringup_sequence_then_torque() {
    let cfg = SimConfig {
        current_offset_error: Phases::new(0.1, -0.25, 0.4),
        encoder_inverted: true,
        encoder_offset: 2.5,
        ..Default::default()
    };
    let mut rig = Rig::new(cfg);
    rig.b.step();

    // Torque is refused before the encoder is calibrated.
    rig.c.command(Command::Torque { iq: 2.0 });
    assert!(!rig.c.is_torque_mode());

    rig.c
        .command(Command::CalibrateCurrentOffsets { samples: 100 });
    match rig.run_until_result() {
        CalibrationResult::CurrentOffsets(o) => {
            assert!((o.b + 0.25).abs() < 1e-4 && (o.c - 0.4).abs() < 1e-4)
        }
        r => panic!("{r:?}"),
    }

    rig.c
        .command(Command::MeasureResistance(ResistanceConfig::default()));
    let CalibrationResult::Resistance(Ok(r)) = rig.run_until_result() else {
        panic!()
    };
    assert!((r - cfg.motor.resistance).abs() < 0.01, "R {r}");

    rig.c
        .command(Command::MeasureInductance(InductanceConfig::default()));
    let CalibrationResult::Inductance(Ok(l)) = rig.run_until_result() else {
        panic!()
    };
    assert!(
        (l - cfg.motor.inductance).abs() / cfg.motor.inductance < 0.05,
        "L {l}"
    );

    rig.c.command(Command::CalibrateEncoder(EncoderCalConfig {
        voltage: 1.5,
        ..Default::default()
    }));
    let CalibrationResult::Encoder(Ok(ea)) = rig.run_until_result() else {
        panic!()
    };
    assert_eq!(ea.pole_pairs, cfg.motor.pole_pairs);
    assert!(ea.inverted);

    // Settle, then torque.
    for _ in 0..16_000 {
        rig.step();
    }
    // Short run: at 3 A the wheel accelerates fast and back-EMF would
    // eventually exceed what a 24 V bus can push against.
    rig.c.command(Command::Torque { iq: 3.0 });
    assert!(rig.c.is_torque_mode());
    let (mut sd, mut sq, n) = (0.0, 0.0, 2000);
    for k in 0..2 * n {
        rig.step();
        if k >= n {
            let (id, iq) = rig.b.true_dq_currents();
            sd += id;
            sq += iq;
        }
    }
    let (id, iq) = (sd / n as f32, sq / n as f32);
    assert!((iq - 3.0).abs() < 0.1, "iq {iq}");
    assert!(id.abs() < 0.3, "id {id}");
    assert!(rig.b.true_velocity() > 0.0);
}

#[test]
fn current_limit_is_enforced() {
    let mut rig = Rig::new(SimConfig::default());
    let mut cfg = *rig.c.config();
    cfg.resistance = 0.2;
    cfg.inductance = 400e-6;
    cfg.current_limit = 2.0;
    cfg.electrical = Some(foc_core::ElectricalAngle {
        pole_pairs: 15,
        inverted: false,
        offset: 0.0,
    });
    rig.c.set_config(cfg);
    rig.c.command(Command::Torque { iq: 50.0 });
    for _ in 0..4000 {
        rig.step();
    }
    let (_, iq) = rig.b.true_dq_currents();
    assert!(iq < 2.1, "iq {iq}");
    rig.c.command(Command::Torque { iq: f32::NAN });
    for _ in 0..4000 {
        rig.step();
    }
    assert!(rig.b.true_dq_currents().1.abs() < 0.1);
}

#[test]
fn idle_disables_stage() {
    let mut rig = Rig::new(SimConfig::default());
    rig.c.command(Command::Idle);
    rig.step();
    assert!(!rig.b.is_enabled());
}
