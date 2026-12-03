//! Host tests for [`Supervisor`].

use crate::*;

const DT: u64 = 250; // 4 kHz

fn nominal(now_us: u64) -> Measurements {
    Measurements {
        now_us,
        vbus: 36.0,
        fet_temp: 30.0,
        motor_temp: Some(30.0),
        ..Measurements::default()
    }
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 2e-3
}

/// Test harness: supervisor plus a clock.
struct H {
    s: Supervisor<8>,
    t: u64,
}

impl H {
    fn new() -> Self {
        Self::with(SafetyConfig::default())
    }
    fn with(cfg: SafetyConfig) -> Self {
        H {
            s: Supervisor::new(cfg, false, 0),
            t: 0,
        }
    }
    fn tick_with(&mut self, f: impl Fn(&mut Measurements)) -> Output {
        self.t += DT;
        let mut m = nominal(self.t);
        f(&mut m);
        self.s.tick(&m)
    }
    fn tick(&mut self) -> Output {
        self.tick_with(|_| {})
    }
    /// Run for `us` microseconds, returning the last output.
    fn run(&mut self, us: u64, f: impl Fn(&mut Measurements)) -> Output {
        let mut o = self.tick_with(&f);
        for _ in 1..us / DT {
            o = self.tick_with(&f);
        }
        o
    }
    fn idle() -> Self {
        let mut h = Self::new();
        h.tick();
        h.s.boot_complete().unwrap();
        h.tick();
        h
    }
    fn idle_calibrated() -> Self {
        let mut h = Self::idle();
        h.s.set_calibrated(true).unwrap();
        h
    }
    fn running() -> Self {
        let mut h = Self::idle_calibrated();
        h.s.arm().unwrap();
        let o = h.run(600_000, |_| {});
        assert_eq!(o.state, State::Running);
        h
    }
    fn calibrating() -> Self {
        let mut h = Self::idle();
        h.s.start_calibration().unwrap();
        h.tick();
        h
    }
    fn armed() -> Self {
        let mut h = Self::idle_calibrated();
        h.s.arm().unwrap();
        h.tick();
        h
    }
}

fn illegal(from: State, event: Event) -> Result<(), TransitionError> {
    Err(TransitionError::Illegal { from, event })
}

// ---------------------------------------------------------------- transitions

#[test]
fn boot_to_idle() {
    let mut h = H::new();
    assert_eq!(h.s.state(), State::Boot);
    let o = h.tick();
    assert_eq!(o.state, State::Boot);
    assert!(o.disable_power_stage);
    assert_eq!(o.torque_scale, 0.0);
    h.s.boot_complete().unwrap();
    let o = h.tick();
    assert_eq!(o.state, State::Idle);
    assert!(o.disable_power_stage);
    assert_eq!(o.torque_scale, 0.0);
}

#[test]
fn illegal_from_boot() {
    let mut h = H::new();
    assert_eq!(h.s.arm(), illegal(State::Boot, Event::Arm));
    assert_eq!(
        h.s.start_calibration(),
        illegal(State::Boot, Event::StartCalibration)
    );
    assert_eq!(
        h.s.finish_calibration(),
        illegal(State::Boot, Event::CalibrationDone)
    );
    assert_eq!(
        h.s.abort_calibration(),
        illegal(State::Boot, Event::CalibrationAborted)
    );
    assert_eq!(h.s.disarm(), illegal(State::Boot, Event::Disarm));
    assert_eq!(h.s.clear_faults(), illegal(State::Boot, Event::ClearFaults));
    assert_eq!(h.s.state(), State::Boot);
}

#[test]
fn illegal_from_idle() {
    let mut h = H::idle();
    assert_eq!(
        h.s.boot_complete(),
        illegal(State::Idle, Event::BootComplete)
    );
    assert_eq!(
        h.s.finish_calibration(),
        illegal(State::Idle, Event::CalibrationDone)
    );
    assert_eq!(
        h.s.abort_calibration(),
        illegal(State::Idle, Event::CalibrationAborted)
    );
    assert_eq!(h.s.disarm(), illegal(State::Idle, Event::Disarm));
    assert_eq!(h.s.clear_faults(), illegal(State::Idle, Event::ClearFaults));
    assert_eq!(h.s.state(), State::Idle);
}

#[test]
fn calibration_done_and_aborted() {
    let mut h = H::calibrating();
    assert_eq!(h.s.state(), State::Calibrating);
    let o = h.tick();
    assert!(!o.disable_power_stage, "calibration needs the power stage");
    assert_eq!(o.torque_scale, 0.0, "no FFB torque while calibrating");
    assert_eq!(h.s.arm(), illegal(State::Calibrating, Event::Arm));
    assert_eq!(h.s.disarm(), illegal(State::Calibrating, Event::Disarm));
    assert_eq!(
        h.s.start_calibration(),
        illegal(State::Calibrating, Event::StartCalibration)
    );
    assert_eq!(
        h.s.boot_complete(),
        illegal(State::Calibrating, Event::BootComplete)
    );
    assert_eq!(
        h.s.clear_faults(),
        illegal(State::Calibrating, Event::ClearFaults)
    );
    assert_eq!(
        h.s.set_calibrated(true),
        Err(TransitionError::PowerStageEnabled)
    );
    h.s.abort_calibration().unwrap();
    assert_eq!(h.s.state(), State::Idle);
    assert!(!h.s.is_calibrated());
    h.s.start_calibration().unwrap();
    h.s.finish_calibration().unwrap();
    assert_eq!(h.s.state(), State::Idle);
    assert!(h.s.is_calibrated());
}

#[test]
fn arm_requires_calibration() {
    let mut h = H::idle();
    assert_eq!(h.s.arm(), Err(TransitionError::NotCalibrated));
    assert_eq!(h.s.state(), State::Idle);
    h.s.set_calibrated(true).unwrap();
    h.s.arm().unwrap();
    assert_eq!(h.s.state(), State::Armed);
}

#[test]
fn armed_semantics_and_illegal() {
    let mut h = H::armed();
    let s = State::Armed;
    assert_eq!(h.s.arm(), illegal(s, Event::Arm));
    assert_eq!(h.s.boot_complete(), illegal(s, Event::BootComplete));
    assert_eq!(h.s.start_calibration(), illegal(s, Event::StartCalibration));
    assert_eq!(h.s.finish_calibration(), illegal(s, Event::CalibrationDone));
    assert_eq!(
        h.s.abort_calibration(),
        illegal(s, Event::CalibrationAborted)
    );
    assert_eq!(h.s.clear_faults(), illegal(s, Event::ClearFaults));
    assert_eq!(
        h.s.set_config(SafetyConfig::default()),
        Err(TransitionError::PowerStageEnabled)
    );
    let o = h.tick();
    assert!(!o.disable_power_stage);
    h.s.disarm().unwrap();
    let o = h.tick();
    assert_eq!(o.state, State::Idle);
    assert!(o.disable_power_stage);
    assert_eq!(o.torque_scale, 0.0);
}

#[test]
fn running_semantics_and_illegal() {
    let mut h = H::running();
    let s = State::Running;
    assert_eq!(h.s.arm(), illegal(s, Event::Arm));
    assert_eq!(h.s.boot_complete(), illegal(s, Event::BootComplete));
    assert_eq!(h.s.start_calibration(), illegal(s, Event::StartCalibration));
    assert_eq!(h.s.finish_calibration(), illegal(s, Event::CalibrationDone));
    assert_eq!(
        h.s.abort_calibration(),
        illegal(s, Event::CalibrationAborted)
    );
    assert_eq!(h.s.clear_faults(), illegal(s, Event::ClearFaults));
    let o = h.tick();
    assert_eq!(o.torque_scale, 1.0);
    assert!(!o.disable_power_stage);
    h.s.disarm().unwrap();
    assert_eq!(h.s.state(), State::Idle);
    assert_eq!(h.tick().torque_scale, 0.0);
    // Re-arming ramps again from 0.
    h.s.arm().unwrap();
    let o = h.tick();
    assert_eq!(o.state, State::Armed);
    assert_eq!(o.torque_scale, 0.0);
}

#[test]
fn fault_from_every_state() {
    let mk: [fn() -> H; 5] = [H::new, H::idle, H::calibrating, H::armed, H::running];
    for f in mk {
        let mut h = f();
        let o = h.tick_with(|m| m.isr_overrun = true);
        assert_eq!(o.state, State::Fault);
        assert!(o.disable_power_stage);
        assert_eq!(o.torque_scale, 0.0);
        assert_eq!(o.new_faults, Fault::IsrOverrun.into());
    }
}

#[test]
fn illegal_from_fault() {
    let mut h = H::running();
    h.tick_with(|m| m.isr_overrun = true);
    let s = State::Fault;
    assert_eq!(h.s.arm(), illegal(s, Event::Arm));
    assert_eq!(h.s.boot_complete(), illegal(s, Event::BootComplete));
    assert_eq!(h.s.start_calibration(), illegal(s, Event::StartCalibration));
    assert_eq!(h.s.finish_calibration(), illegal(s, Event::CalibrationDone));
    assert_eq!(
        h.s.abort_calibration(),
        illegal(s, Event::CalibrationAborted)
    );
    assert_eq!(h.s.disarm(), illegal(s, Event::Disarm));
    // Clearing goes to Idle, never back to Running.
    h.tick();
    h.s.clear_faults().unwrap();
    let o = h.tick();
    assert_eq!(o.state, State::Idle);
    assert_eq!(o.torque_scale, 0.0);
    assert!(o.latched.is_empty());
}

// ---------------------------------------------------------------- faults

type Inject = fn(&mut Measurements);

/// (fault, inject condition, expected logged value)
fn fault_cases() -> [(Fault, Inject, f32); 10] {
    [
        (
            Fault::GateDriverFault,
            |m| {
                m.gate_fault = GateFault {
                    overcurrent: true,
                    raw: 0x40,
                    ..GateFault::default()
                }
            },
            64.0,
        ),
        (Fault::GateDriverWarning, |m| m.gate_warning = true, 1.0),
        (Fault::Overcurrent, |m| m.phase_current = -40.0, -40.0),
        (Fault::Overvoltage, |m| m.vbus = 57.0, 57.0),
        (Fault::Undervoltage, |m| m.vbus = 8.0, 8.0),
        (Fault::FetOvertemperature, |m| m.fet_temp = 101.0, 101.0),
        (
            Fault::MotorOvertemperature,
            |m| m.motor_temp = Some(105.0),
            105.0,
        ),
        (
            Fault::Encoder,
            |m| m.encoder_error = Some(EncoderError::Magnet),
            3.0,
        ),
        (Fault::IsrOverrun, |m| m.isr_overrun = true, 1.0),
        (Fault::VelocityRunaway, |m| m.velocity = -31.0, -31.0),
    ]
}

#[test]
fn every_fault_source_triggers_latches_logs_and_clears() {
    for (fault, inject, value) in fault_cases() {
        let mut h = H::running();
        // Encoder is debounced (3 ticks by default).
        let mut o = h.tick_with(inject);
        while o.state != State::Fault {
            assert_eq!(fault, Fault::Encoder, "{fault:?} did not trip immediately");
            o = h.tick_with(inject);
        }
        assert_eq!(o.new_faults, fault.into(), "{fault:?}");
        assert_eq!(o.latched, fault.into());
        assert!(o.disable_power_stage);
        assert_eq!(o.torque_scale, 0.0);
        let rec = h.s.log().latest().unwrap();
        assert_eq!(rec.fault, fault);
        assert_eq!(rec.timestamp_us, h.t);
        assert!(close(rec.value, value), "{fault:?}: {}", rec.value);

        // Still present → cannot clear; persisting does not re-log.
        let n = h.s.log().len();
        let o = h.tick_with(inject);
        assert!(o.new_faults.is_empty());
        assert_eq!(h.s.log().len(), n);
        assert_eq!(
            h.s.clear_faults(),
            Err(TransitionError::ConditionsActive(fault.into())),
            "{fault:?}"
        );
        assert_eq!(h.s.state(), State::Fault);

        // Condition gone → stays latched until explicitly cleared.
        let o = h.tick();
        assert_eq!(o.state, State::Fault);
        assert_eq!(o.latched, fault.into());
        h.s.clear_faults().unwrap();
        let o = h.tick();
        assert_eq!(o.state, State::Idle);
        assert!(o.latched.is_empty());
        h.s.arm().unwrap();
        assert_eq!(h.tick().state, State::Armed);
    }
}

#[test]
fn watchdog_reset_at_boot() {
    let mut s: Supervisor = Supervisor::new(SafetyConfig::default(), true, 123);
    assert_eq!(s.state(), State::Fault);
    assert_eq!(s.latched(), Fault::WatchdogReset.into());
    let r = s.log().latest().unwrap();
    assert_eq!((r.fault, r.timestamp_us), (Fault::WatchdogReset, 123));
    let o = s.tick(&nominal(200));
    assert_eq!(o.state, State::Fault);
    assert!(o.disable_power_stage);
    assert_eq!(
        s.boot_complete(),
        illegal(State::Fault, Event::BootComplete)
    );
    s.clear_faults().unwrap();
    assert_eq!(s.state(), State::Idle);
}

#[test]
fn multiple_faults_latch_together_and_while_faulted() {
    let mut h = H::running();
    let o = h.tick_with(|m| {
        m.vbus = 60.0;
        m.phase_current = 50.0;
    });
    assert_eq!(o.latched.len(), 2);
    assert_eq!(h.s.log().len(), 2);
    let o = h.tick_with(|m| m.isr_overrun = true);
    assert_eq!(o.new_faults, Fault::IsrOverrun.into());
    assert_eq!(o.latched.len(), 3);
    h.tick();
    h.s.clear_faults().unwrap();
}

#[test]
fn external_trigger_fault() {
    let mut h = H::running();
    h.s.trigger_fault(Fault::Encoder, 7.0, 999);
    assert_eq!(h.s.state(), State::Fault);
    assert_eq!(h.s.torque_scale(), 0.0);
    let r = h.s.log().latest().unwrap();
    assert_eq!(
        (r.fault, r.timestamp_us, r.value),
        (Fault::Encoder, 999, 7.0)
    );
    h.tick();
    h.s.clear_faults().unwrap();
}

#[test]
fn nan_readings_trip() {
    let mut h = H::running();
    let o = h.tick_with(|m| m.fet_temp = f32::NAN);
    assert!(o.latched.contains(Fault::FetOvertemperature));
    let mut h = H::running();
    let o = h.tick_with(|m| m.vbus = f32::NAN);
    assert!(o.latched.contains(Fault::Overvoltage));
}

#[test]
fn undervoltage_only_latches_when_enabled() {
    let mut h = H::idle_calibrated();
    let o = h.tick_with(|m| m.vbus = 5.0);
    assert_eq!(o.state, State::Idle);
    assert!(o.latched.is_empty());
    assert!(o.warnings.contains(Fault::Undervoltage));
    assert_eq!(
        h.s.arm(),
        Err(TransitionError::ConditionsActive(
            Fault::Undervoltage.into()
        ))
    );
    assert_eq!(
        h.s.start_calibration(),
        Err(TransitionError::ConditionsActive(
            Fault::Undervoltage.into()
        ))
    );
    // Inside hysteresis (10..11 V): still blocked.
    h.tick_with(|m| m.vbus = 10.5);
    assert!(h.s.arm().is_err());
    h.tick_with(|m| m.vbus = 11.5);
    h.s.arm().unwrap();
    let o = h.tick_with(|m| m.vbus = 9.0);
    assert_eq!(o.state, State::Fault);
    assert_eq!(o.latched, Fault::Undervoltage.into());
}

#[test]
fn velocity_runaway_ignored_when_disarmed() {
    let mut h = H::idle_calibrated();
    let o = h.tick_with(|m| m.velocity = 100.0);
    assert_eq!(o.state, State::Idle);
    assert_eq!(
        h.s.arm(),
        Err(TransitionError::ConditionsActive(
            Fault::VelocityRunaway.into()
        ))
    );
    h.tick();
    h.s.arm().unwrap();
}

#[test]
fn encoder_debounce() {
    let mut h = H::running();
    let err = |m: &mut Measurements| m.encoder_error = Some(EncoderError::Parity);
    // Two errors, one good sample, two errors: never 3 in a row.
    for _ in 0..3 {
        assert_eq!(h.tick_with(err).state, State::Running);
        assert_eq!(h.tick_with(err).state, State::Running);
        assert_eq!(h.tick().state, State::Running);
    }
    h.tick_with(err);
    h.tick_with(err);
    let o = h.tick_with(err);
    assert_eq!(o.latched, Fault::Encoder.into());
    assert_eq!(h.s.log().latest().unwrap().value, 2.0);

    let mut h = H::with(SafetyConfig {
        encoder_error_limit: 0,
        ..SafetyConfig::default()
    });
    h.tick();
    let o = h.tick_with(|m| m.encoder_error = Some(EncoderError::Communication));
    assert_eq!(o.latched, Fault::Encoder.into());
}

#[test]
fn gate_warning_can_be_warn_only() {
    let mut h = H::with(SafetyConfig {
        gate_warning_trips: false,
        ..SafetyConfig::default()
    });
    h.tick();
    h.s.boot_complete().unwrap();
    h.s.set_calibrated(true).unwrap();
    h.s.arm().unwrap();
    h.run(600_000, |_| {});
    for _ in 0..3 {
        let o = h.tick_with(|m| m.gate_warning = true);
        assert_eq!(o.state, State::Running);
        assert!(o.warnings.contains(Fault::GateDriverWarning));
    }
    // Logged once (rising edge).
    assert_eq!(h.s.log().len(), 1);
    assert_eq!(h.s.log().latest().unwrap().fault, Fault::GateDriverWarning);
}

#[test]
fn clearing_hysteresis() {
    // Overvoltage: trips at 56 V, clears below 55 V.
    let mut h = H::running();
    h.tick_with(|m| m.vbus = 56.0);
    h.tick_with(|m| m.vbus = 55.5);
    assert!(h.s.clear_faults().is_err());
    h.tick_with(|m| m.vbus = 54.9);
    h.s.clear_faults().unwrap();

    // FET temperature: trips at 100 °C, clears below 95 °C.
    let mut h = H::running();
    h.tick_with(|m| m.fet_temp = 100.0);
    h.tick_with(|m| m.fet_temp = 97.0);
    assert_eq!(
        h.s.clear_faults(),
        Err(TransitionError::ConditionsActive(
            Fault::FetOvertemperature.into()
        ))
    );
    h.tick_with(|m| m.fet_temp = 94.0);
    h.s.clear_faults().unwrap();
    assert_eq!(h.s.state(), State::Idle);
}

#[test]
fn clear_only_checks_latched_conditions() {
    let mut h = H::running();
    h.tick_with(|m| m.isr_overrun = true);
    // Undervoltage present but not latched (disabled now) → clearing works.
    h.tick_with(|m| m.vbus = 5.0);
    h.s.clear_faults().unwrap();
    assert_eq!(h.s.state(), State::Idle);
}

// ---------------------------------------------------------------- torque scale

#[test]
fn arming_ramp() {
    let mut h = H::idle_calibrated();
    h.s.arm().unwrap();
    let o = h.tick(); // ramp starts here
    assert_eq!(o.state, State::Armed);
    assert_eq!(o.torque_scale, 0.0);
    let o = h.run(250_000, |_| {});
    assert_eq!(o.state, State::Armed);
    assert!(close(o.torque_scale, 0.5), "{}", o.torque_scale);
    let mut prev = o.torque_scale;
    let mut ticks = 0;
    loop {
        let o = h.tick();
        assert!(o.torque_scale >= prev);
        prev = o.torque_scale;
        ticks += 1;
        if o.state == State::Running {
            assert_eq!(o.torque_scale, 1.0);
            break;
        }
    }
    assert!(ticks <= 1001);

    // Zero ramp → Running on the first tick.
    let mut h = H::with(SafetyConfig {
        arm_ramp_us: 0,
        ..SafetyConfig::default()
    });
    h.tick();
    h.s.boot_complete().unwrap();
    h.s.set_calibrated(true).unwrap();
    h.s.arm().unwrap();
    let o = h.tick();
    assert_eq!((o.state, o.torque_scale), (State::Running, 1.0));
}

#[test]
fn arming_ramp_not_skipped_by_idle_stall() {
    let mut h = H::idle_calibrated();
    h.t += 5_000_000; // supervisor not ticked for 5 s
    h.s.arm().unwrap();
    assert_eq!(h.tick().torque_scale, 0.0);
}

#[test]
fn thermal_derating() {
    assert_eq!(derate(50.0, 80.0, 100.0), 1.0);
    assert_eq!(derate(80.0, 80.0, 100.0), 1.0);
    assert!(close(derate(90.0, 80.0, 100.0), 0.5));
    assert_eq!(derate(100.0, 80.0, 100.0), 0.0);
    assert_eq!(derate(f32::NAN, 80.0, 100.0), 0.0);

    let mut h = H::running();
    let o = h.tick_with(|m| m.fet_temp = 90.0);
    assert_eq!(o.state, State::Running);
    assert!(close(o.torque_scale, 0.5));
    assert_eq!(o.warnings, Fault::FetOvertemperature.into());
    assert!(o.latched.is_empty());
    // Motor 95 °C → 0.25; minimum of both applies.
    let o = h.tick_with(|m| {
        m.fet_temp = 90.0;
        m.motor_temp = Some(95.0);
    });
    assert!(close(o.torque_scale, 0.25));
    // No motor sensor → only FET matters.
    let o = h.tick_with(|m| m.motor_temp = None);
    assert_eq!(o.torque_scale, 1.0);
    assert!(o.warnings.is_empty());
    // Derating combines with the arming ramp.
    let mut h = H::idle_calibrated();
    h.s.arm().unwrap();
    h.tick_with(|m| m.fet_temp = 90.0);
    let o = h.run(250_000, |m| m.fet_temp = 90.0);
    assert!(close(o.torque_scale, 0.25), "{}", o.torque_scale);
}

#[test]
fn host_timeout_fades_and_recovers() {
    let mut h = H::running();
    let n = h.s.log().len();
    let timed_out = |m: &mut Measurements| m.host_idle_us = 150_000;
    // Within timeout: full torque.
    let o = h.tick_with(|m| m.host_idle_us = 99_000);
    assert_eq!(o.torque_scale, 1.0);
    // Fade: 250 ms to zero.
    let o = h.run(125_000, timed_out);
    assert_eq!(o.state, State::Running, "not a latched fault");
    assert!(o.latched.is_empty());
    assert!(o.warnings.contains(Fault::HostTimeout));
    assert!(close(o.torque_scale, 0.5), "{}", o.torque_scale);
    let o = h.run(150_000, timed_out);
    assert_eq!(o.torque_scale, 0.0);
    // Logged once as an event.
    assert_eq!(h.s.log().len(), n + 1);
    let r = h.s.log().latest().unwrap();
    assert_eq!(r.fault, Fault::HostTimeout);
    assert!(close(r.value, 150.0));
    // Traffic resumes → fades back in, no step.
    let o = h.tick();
    assert!(o.torque_scale > 0.0 && o.torque_scale < 0.01);
    assert!(o.warnings.is_empty());
    let o = h.run(125_000, |_| {});
    assert!(close(o.torque_scale, 0.5), "{}", o.torque_scale);
    let o = h.run(150_000, |_| {});
    assert_eq!(o.torque_scale, 1.0);
    assert_eq!(o.state, State::Running);
}

#[test]
fn host_fade_ignores_stalls() {
    let mut h = H::running();
    h.run(300_000, |m| m.host_idle_us = 200_000);
    assert_eq!(h.s.torque_scale(), 0.0);
    h.t += 1_000_000; // loop stalled for 1 s
    let o = h.tick();
    assert!(o.torque_scale <= 10_000.0 / 250_000.0 + 1e-6);
}

#[test]
fn host_timeout_not_logged_while_disarmed() {
    let mut h = H::idle();
    h.run(10_000, |m| m.host_idle_us = 10_000_000);
    assert!(h.s.log().is_empty());
}

#[test]
fn log_wraps_in_supervisor_and_clears() {
    let mut h = H::running();
    for i in 0..12 {
        h.s.trigger_fault(Fault::ALL[i % 11], i as f32, i as u64);
        h.tick();
        h.s.clear_faults().unwrap();
    }
    assert_eq!(h.s.log().len(), 8);
    assert_eq!(h.s.log().total_logged(), 12);
    assert_eq!(h.s.log().iter().next().unwrap().timestamp_us, 4);
    h.s.clear_log();
    assert!(h.s.log().is_empty());
}

#[test]
fn set_config_when_disabled() {
    let mut h = H::idle();
    let c = SafetyConfig {
        overcurrent: 10.0,
        ..SafetyConfig::default()
    };
    h.s.set_config(c).unwrap();
    assert_eq!(h.s.config().overcurrent, 10.0);
}
