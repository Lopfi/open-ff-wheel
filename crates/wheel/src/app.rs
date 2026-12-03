//! The wheel application: everything between "motor feedback + USB" and
//! "motor command", independent of the board.
//!
//! The board calls [`App::tick`] from its control loop (e.g. 2 kHz) with the
//! latest feedback from the current-loop ISR and forwards the returned
//! [`Actions`] to it. USB requests go through [`App::request`]; HID PID
//! reports through [`App::hid_output`] / [`App::hid_create_effect`].

use core::f32::consts::TAU;

use drive_hal::{AngleError, GateFault};
use ffb_core::{force_to_iq, Ffb, WheelState};
use foc_core::calibration::{EncoderCalConfig, InductanceConfig, ResistanceConfig};
use foc_core::controller::CalibrationResult;
use foc_core::{Command, MotorConfig, Turns};
use heapless::Deque;
use hid_pid::{BlockLoad, GamepadReport, OutputReport, PidPool, PidState};
use protocol::{
    CalibrationKind, CommandError, CommandResult, DeviceState, FaultFlags, FaultLogPage,
    FaultRecord, Settings, Status,
};
use safety::{EncoderError, Fault, FaultSet, State, Supervisor, ThermalModel, TransitionError};

use crate::config;

/// Feedback for one control-loop tick.
#[derive(Clone, Copy, Debug, Default)]
pub struct Feedback {
    /// Monotonic time (µs).
    pub now_us: u64,
    /// Multi-turn sensor position (sensor direction).
    pub position: Turns,
    /// Sensor velocity (turns/s).
    pub velocity: f32,
    /// Measured d current (A).
    pub id: f32,
    /// Measured q current (A).
    pub iq: f32,
    /// Applied d voltage (V).
    pub vd: f32,
    /// Applied q voltage (V).
    pub vq: f32,
    /// Bus voltage (V).
    pub vbus: f32,
    /// FET temperature (°C).
    pub fet_temp: f32,
    /// Motor temperature (°C), if a sensor is fitted. Otherwise the app
    /// estimates it with a thermal model from the phase current.
    pub motor_temp: Option<f32>,
    /// Encoder error since the last tick.
    pub encoder_error: Option<AngleError>,
    /// Current-loop ISR overran since the last tick.
    pub overrun: bool,
    /// Gate driver fault status.
    pub gate_fault: GateFault,
    /// Gate driver warning (OTW / OC report).
    pub gate_warning: bool,
    /// Calibration result reported by the motor controller.
    pub calibration: Option<CalibrationResult>,
    /// Time since the last USB traffic from the host (µs).
    pub host_idle_us: u64,
}

/// What the board must do after a tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Actions {
    /// Command for the motor controller, if it changed / must be refreshed.
    pub command: Option<Command>,
    /// Power stage may switch (otherwise force it off immediately).
    pub output_allowed: bool,
    /// New motor configuration to install (after settings changes).
    pub motor_config: Option<MotorConfig>,
    /// Torque currently commanded (N·m), for telemetry.
    pub torque_nm: f32,
}

/// Requests from the configuration protocol.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Request {
    /// Enable torque output.
    Arm,
    /// Disable torque output.
    Disarm,
    /// Clear latched faults.
    ClearFaults,
    /// Run calibration routines.
    Calibrate(CalibrationKind),
    /// Make the current position the wheel center.
    Recenter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CalStep {
    Resistance,
    Inductance,
    Encoder,
    Anticogging,
}

/// Extra status flags not owned by the safety supervisor.
#[derive(Clone, Copy, Debug, Default)]
struct Flags {
    calibration_failed: bool,
    settings_reset: bool,
}

/// The application.
pub struct App {
    settings: Settings,
    settings_dirty: bool,
    supervisor: Supervisor<32>,
    ffb: Ffb<40>,
    rate_hz: f32,
    offsets_done: bool,
    offsets_requested: bool,
    cal_queue: Deque<CalStep, 4>,
    cal_active: Option<CalStep>,
    cal_kind: CalibrationKind,
    /// Turn correction so the wheel starts within ±½ turn of center.
    turn_correction: Option<i32>,
    last_velocity_dps: f32,
    accel_dps2: f32,
    wheel: WheelState,
    last_fb: Feedback,
    torque_nm: f32,
    iq_ref: f32,
    last_ffb: ffb_core::Output,
    was_output: bool,
    flags: Flags,
    thermal: ThermalModel,
    motor_temp: Option<f32>,
}

impl App {
    /// Create the app. `settings_reset` = stored settings were unreadable;
    /// `watchdog_reset` = the last reset came from the watchdog.
    pub fn new(
        settings: Settings,
        settings_reset: bool,
        watchdog_reset: bool,
        rate_hz: f32,
        now_us: u64,
    ) -> Self {
        let mut supervisor =
            Supervisor::new(config::safety_config(&settings), watchdog_reset, now_us);
        let _ = supervisor.set_calibrated(settings.motor.calibrated);
        Self {
            ffb: Ffb::new(config::ffb_config(&settings, rate_hz)),
            settings,
            settings_dirty: true,
            supervisor,
            rate_hz,
            offsets_done: false,
            offsets_requested: false,
            cal_queue: Deque::new(),
            cal_active: None,
            cal_kind: CalibrationKind::All,
            turn_correction: None,
            last_velocity_dps: 0.0,
            accel_dps2: 0.0,
            wheel: WheelState::default(),
            last_fb: Feedback::default(),
            torque_nm: 0.0,
            iq_ref: 0.0,
            last_ffb: ffb_core::Output::default(),
            was_output: false,
            thermal: ThermalModel::new(config::thermal_config(&settings)),
            motor_temp: None,
            flags: Flags {
                settings_reset,
                ..Default::default()
            },
        }
    }

    /// Current settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Supervisor state.
    pub fn state(&self) -> State {
        self.supervisor.state()
    }

    /// Whether the power stage is guaranteed off (safe to write flash).
    pub fn is_disarmed(&self) -> bool {
        !self.supervisor.state().power_stage_enabled()
    }

    /// Replace the settings (already validated by the caller). Refused while
    /// the power stage may be on.
    pub fn set_settings(&mut self, s: Settings) -> CommandResult {
        if !self.is_disarmed() {
            return Err(CommandError::NotWhileArmed);
        }
        self.supervisor
            .set_config(config::safety_config(&s))
            .map_err(|_| CommandError::NotWhileArmed)?;
        let _ = self.supervisor.set_calibrated(s.motor.calibrated);
        self.ffb.set_config(config::ffb_config(&s, self.rate_hz));
        self.settings = s;
        self.update_thermal_resistance();
        self.settings_dirty = true;
        self.turn_correction = None;
        Ok(())
    }

    /// Handle a protocol request.
    pub fn request(&mut self, req: Request) -> CommandResult {
        let map = |e: TransitionError| match e {
            TransitionError::NotCalibrated => CommandError::NotCalibrated,
            TransitionError::ConditionsActive(_) => CommandError::Faulted,
            TransitionError::PowerStageEnabled => CommandError::NotWhileArmed,
            TransitionError::Illegal { .. } => CommandError::Busy,
        };
        match req {
            Request::Arm => {
                if self.supervisor.state().power_stage_enabled() {
                    return Ok(());
                }
                self.supervisor.arm().map_err(map)
            }
            Request::Disarm => {
                if self.supervisor.state() == State::Calibrating {
                    self.cal_queue.clear();
                    self.cal_active = None;
                    let _ = self.supervisor.abort_calibration();
                    return Ok(());
                }
                match self.supervisor.state() {
                    State::Armed | State::Running => self.supervisor.disarm().map_err(map),
                    _ => Ok(()),
                }
            }
            Request::ClearFaults => {
                self.flags.calibration_failed = false;
                if self.supervisor.state() == State::Fault {
                    self.supervisor.clear_faults().map_err(map)
                } else {
                    Ok(())
                }
            }
            Request::Calibrate(kind) => {
                if !self.is_disarmed() {
                    return Err(CommandError::NotWhileArmed);
                }
                if !self.offsets_done {
                    return Err(CommandError::Busy);
                }
                if kind == CalibrationKind::Anticogging && !self.settings.motor.calibrated {
                    return Err(CommandError::NotCalibrated);
                }
                self.supervisor.start_calibration().map_err(map)?;
                self.cal_queue.clear();
                let steps: &[CalStep] = match kind {
                    CalibrationKind::Resistance => &[CalStep::Resistance],
                    CalibrationKind::Inductance => &[CalStep::Inductance],
                    CalibrationKind::Encoder => &[CalStep::Encoder],
                    CalibrationKind::All => {
                        &[CalStep::Resistance, CalStep::Inductance, CalStep::Encoder]
                    }
                    CalibrationKind::Anticogging => &[CalStep::Anticogging],
                };
                for s in steps {
                    let _ = self.cal_queue.push_back(*s);
                }
                self.cal_kind = kind;
                self.cal_active = None;
                self.flags.calibration_failed = false;
                Ok(())
            }
            Request::Recenter => {
                let dir = self.direction();
                let raw = dir * self.last_fb.position.as_f32();
                let frac = raw - libm::floorf(raw);
                self.settings.wheel.center_offset_deg = frac * 360.0;
                self.turn_correction = None;
                Ok(())
            }
        }
    }

    fn direction(&self) -> f32 {
        if self.settings.motor.direction_inverted {
            -1.0
        } else {
            1.0
        }
    }

    fn cal_command(&self, step: CalStep) -> Command {
        let m = &self.settings.motor;
        let i_test = (m.current_limit_a * 0.5).clamp(0.5, 5.0);
        match step {
            CalStep::Resistance => Command::MeasureResistance(ResistanceConfig {
                test_current: i_test,
                ..Default::default()
            }),
            CalStep::Inductance => Command::MeasureInductance(InductanceConfig::default()),
            CalStep::Encoder => Command::CalibrateEncoder(EncoderCalConfig {
                voltage: (m.resistance_ohm * i_test).clamp(0.3, 4.0),
                ..Default::default()
            }),
            CalStep::Anticogging => {
                Command::CalibrateAnticogging(config::anticogging_config(&self.settings))
            }
        }
    }

    /// Replace the motor thermal model parameters (defaults:
    /// [`config::thermal_config`]). The resistance follows the settings
    /// whenever they change.
    pub fn set_thermal_config(&mut self, cfg: safety::ThermalConfig) {
        self.thermal.set_config(cfg);
    }

    fn update_thermal_resistance(&mut self) {
        let mut c = *self.thermal.config();
        c.resistance = self.settings.motor.resistance_ohm;
        self.thermal.set_config(c);
    }

    /// Motor temperature used by the supervisor (°C): the sensor reading if
    /// fitted, otherwise the thermal-model estimate.
    pub fn motor_temperature(&self) -> Option<f32> {
        self.motor_temp
    }

    /// Wheel position in turns relative to center (positive = positive torque direction).
    fn wheel_turns(&mut self, pos: Turns) -> f32 {
        let dir = self.direction();
        let center = self.settings.wheel.center_offset_deg / 360.0;
        let rel = dir * pos.as_f32() - center;
        let k = *self
            .turn_correction
            .get_or_insert_with(|| -(libm::roundf(rel) as i32));
        rel + k as f32
    }

    /// One control-loop tick.
    pub fn tick(&mut self, fb: &Feedback) -> Actions {
        let dt = 1.0 / self.rate_hz;
        self.last_fb = *fb;
        let mut command = None;

        // --- calibration results -------------------------------------------
        if let Some(r) = fb.calibration {
            match r {
                CalibrationResult::CurrentOffsets(_) => {
                    self.offsets_done = true;
                    let _ = self.supervisor.boot_complete();
                }
                _ => {
                    if config::apply_calibration(&mut self.settings, &r) {
                        self.settings_dirty = true;
                        if matches!(r, CalibrationResult::Encoder(_)) {
                            self.turn_correction = None;
                        }
                        self.cal_active = None;
                    } else {
                        self.flags.calibration_failed = true;
                        self.cal_queue.clear();
                        self.cal_active = None;
                        let _ = self.supervisor.abort_calibration();
                    }
                }
            }
        }
        if !self.offsets_requested {
            self.offsets_requested = true;
            command = Some(Command::CalibrateCurrentOffsets { samples: 2000 });
        }

        // --- safety --------------------------------------------------------
        let encoder_error = fb.encoder_error.map(|e| match e {
            AngleError::Communication => EncoderError::Communication,
            AngleError::MagnetField => EncoderError::Magnet,
            AngleError::Sensor => EncoderError::Parity,
        });
        let phase_current = libm::sqrtf(fb.id * fb.id + fb.iq * fb.iq);
        // I²t model: derates sustained high torque on motors without a sensor.
        let estimate = self.thermal.update(phase_current, dt);
        self.motor_temp = Some(fb.motor_temp.unwrap_or(estimate));
        let m = safety::Measurements {
            now_us: fb.now_us,
            vbus: fb.vbus,
            fet_temp: fb.fet_temp,
            motor_temp: self.motor_temp,
            phase_current,
            velocity: fb.velocity * TAU,
            encoder_error,
            gate_fault: fb.gate_fault,
            gate_warning: fb.gate_warning,
            isr_overrun: fb.overrun,
            host_idle_us: fb.host_idle_us,
        };
        let out = self.supervisor.tick(&m);

        // --- calibration sequencing ----------------------------------------
        if out.state == State::Calibrating && self.cal_active.is_none() {
            match self.cal_queue.pop_front() {
                Some(step) => {
                    self.cal_active = Some(step);
                    command = Some(self.cal_command(step));
                }
                None => {
                    let _ = self.supervisor.finish_calibration();
                    let _ = self
                        .supervisor
                        .set_calibrated(self.settings.motor.calibrated);
                }
            }
        }

        // --- wheel state + FFB ---------------------------------------------
        let turns = self.wheel_turns(fb.position);
        let pos_deg = turns * 360.0;
        let vel_dps = self.direction() * fb.velocity * 360.0;
        let a = (vel_dps - self.last_velocity_dps) / dt;
        self.accel_dps2 += 0.05 * (a - self.accel_dps2);
        self.last_velocity_dps = vel_dps;
        self.wheel = WheelState {
            position: pos_deg / (self.settings.wheel.rotation_range_deg * 0.5),
            position_deg: pos_deg,
            velocity_dps: vel_dps,
            acceleration_dps2: self.accel_dps2,
        };
        self.last_ffb = self.ffb.compute(fb.now_us, &self.wheel);

        // --- torque --------------------------------------------------------
        let output = matches!(out.state, State::Armed | State::Running);
        let w = &self.settings.wheel;
        let m = &self.settings.motor;
        if output {
            let force = self.last_ffb.force * out.torque_scale;
            self.torque_nm = force * w.max_torque_nm;
            // Positive iq turns the rotor in the positive electrical
            // direction, which is the positive wheel direction by definition.
            let iq = force_to_iq(force, w.max_torque_nm, m.kt_nm_per_a, m.current_limit_a);
            self.iq_ref = iq;
            command = Some(Command::Torque { iq });
        } else {
            self.torque_nm = 0.0;
            self.iq_ref = 0.0;
            if self.was_output {
                command = Some(Command::Idle);
            }
        }
        self.was_output = output;

        let motor_config = if self.settings_dirty && self.is_disarmed() && self.cal_active.is_none()
        {
            self.settings_dirty = false;
            // Resistance may have been recalibrated.
            self.update_thermal_resistance();
            Some(config::motor_config(&self.settings))
        } else {
            None
        };

        Actions {
            command,
            output_allowed: !out.disable_power_stage,
            motor_config,
            torque_nm: self.torque_nm,
        }
    }

    // --- HID PID -------------------------------------------------------------

    /// Apply a HID output report (with report ID).
    pub fn hid_output(&mut self, data: &[u8], now_us: u64) -> bool {
        match OutputReport::parse(data) {
            Ok(r) => self.ffb.apply(&r, now_us).is_ok(),
            Err(_) => false,
        }
    }

    /// Handle the Create New Effect feature report (SET_FEATURE).
    pub fn hid_create_effect(&mut self, data: &[u8]) -> BlockLoad {
        self.ffb.engine.handle_create_new_effect(data)
    }

    /// Block Load feature report (GET_FEATURE).
    pub fn hid_block_load(&self) -> BlockLoad {
        self.ffb.engine.block_load()
    }

    /// Pool feature report (GET_FEATURE).
    pub fn hid_pool(&self) -> PidPool {
        self.ffb.engine.pool()
    }

    /// PID state input report.
    pub fn hid_pid_state(&self) -> PidState {
        self.ffb
            .engine
            .pid_state(self.supervisor.state().torque_allowed())
    }

    /// Gamepad input report (steering axis; spare axes/buttons zero for now).
    pub fn gamepad_report(&self) -> GamepadReport {
        let mut r = GamepadReport {
            buttons: 0,
            axes: [0; hid_pid::reports::NUM_AXES],
        };
        r.axes[0] = hid_pid::axis_from_normalized(self.wheel.position);
        r
    }

    /// Wheel state as seen by the FFB engine.
    pub fn wheel_state(&self) -> &WheelState {
        &self.wheel
    }

    /// Last FFB output (per-effect contributions for the scope).
    pub fn ffb_output(&self) -> &ffb_core::Output {
        &self.last_ffb
    }

    /// Value of one scope channel for the latest tick.
    pub fn scope_value(&self, ch: protocol::ScopeChannel) -> f32 {
        use protocol::ScopeChannel as C;
        let fb = &self.last_fb;
        let c = &self.last_ffb.contributions;
        let nm = self.settings.wheel.max_torque_nm;
        match ch {
            C::Id => fb.id,
            C::Iq => fb.iq,
            C::IdRef => 0.0,
            C::IqRef => self.iq_ref,
            C::Vd => fb.vd,
            C::Vq => fb.vq,
            C::Vbus => fb.vbus,
            C::FetTemp => fb.fet_temp,
            C::Position => self.wheel.position_deg,
            C::Velocity => self.wheel.velocity_dps,
            C::FfbTotal => self.torque_nm,
            C::FfbConstant => c.constant * nm,
            C::FfbRamp => c.ramp * nm,
            C::FfbPeriodic => c.periodic * nm,
            C::FfbSpring => (c.spring + c.idle_spring) * nm,
            C::FfbDamper => (c.damper + c.user_damper) * nm,
            C::FfbInertia => (c.inertia + c.user_inertia) * nm,
            C::FfbFriction => (c.friction + c.user_friction) * nm,
            C::FfbEndstop => c.endstop * nm,
        }
    }

    // --- status --------------------------------------------------------------

    fn fault_flags(&self, set: FaultSet) -> FaultFlags {
        let mut f = 0u32;
        for fault in Fault::ALL {
            if set.contains(fault) {
                f |= fault_bit(fault);
            }
        }
        if self.flags.calibration_failed {
            f |= FaultFlags::CALIBRATION_FAILED;
        }
        if self.flags.settings_reset {
            f |= FaultFlags::SETTINGS_RESET;
        }
        if !self.settings.motor.calibrated {
            f |= FaultFlags::NOT_CALIBRATED;
        }
        FaultFlags(f)
    }

    /// Status for the protocol.
    pub fn status(&self) -> Status {
        let st = self.supervisor.state();
        let fb = &self.last_fb;
        Status {
            state: match st {
                State::Boot => DeviceState::Boot,
                State::Idle => DeviceState::Idle,
                State::Calibrating => DeviceState::Calibrating(self.cal_kind),
                State::Armed | State::Running => DeviceState::Armed,
                State::Fault => DeviceState::Fault,
            },
            faults: self.fault_flags(self.supervisor.latched().union(self.supervisor.warnings())),
            armed: st.power_stage_enabled() && st != State::Calibrating,
            vbus_v: fb.vbus,
            fet_temp_c: fb.fet_temp,
            motor_temp_c: self.motor_temp,
            position_deg: self.wheel.position_deg,
            velocity_deg_s: self.wheel.velocity_dps,
            torque_nm: self.torque_nm,
            iq_a: fb.iq,
            uptime_ms: (fb.now_us / 1000) as u32,
        }
    }

    /// One page of the fault log, newest first.
    pub fn fault_log_page(&self, start: u16) -> FaultLogPage {
        let log = self.supervisor.log();
        let total = log.iter().count();
        let mut entries = heapless::Vec::new();
        for rec in log.iter().rev().skip(start as usize) {
            let (vbus, temp) = match rec.fault {
                Fault::Overvoltage | Fault::Undervoltage => (rec.value, f32::NAN),
                Fault::FetOvertemperature | Fault::MotorOvertemperature => (f32::NAN, rec.value),
                _ => (f32::NAN, f32::NAN),
            };
            if entries
                .push(FaultRecord {
                    boot: 0,
                    uptime_ms: (rec.timestamp_us / 1000) as u32,
                    faults: FaultFlags(fault_bit(rec.fault)),
                    vbus_v: vbus,
                    fet_temp_c: temp,
                })
                .is_err()
            {
                break;
            }
        }
        FaultLogPage {
            total: total as u16,
            start,
            entries,
        }
    }
}

fn fault_bit(f: Fault) -> u32 {
    match f {
        Fault::GateDriverFault | Fault::GateDriverWarning => FaultFlags::DRIVER,
        Fault::Overcurrent => FaultFlags::OVERCURRENT,
        Fault::Overvoltage => FaultFlags::OVERVOLTAGE,
        Fault::Undervoltage => FaultFlags::UNDERVOLTAGE,
        Fault::FetOvertemperature => FaultFlags::FET_OVERTEMP,
        Fault::MotorOvertemperature => FaultFlags::MOTOR_OVERTEMP,
        Fault::Encoder => FaultFlags::ENCODER,
        Fault::IsrOverrun => FaultFlags::LOOP_OVERRUN,
        Fault::WatchdogReset => FaultFlags::WATCHDOG,
        Fault::VelocityRunaway => FaultFlags::VELOCITY_RUNAWAY,
        Fault::HostTimeout => FaultFlags::HOST_TIMEOUT,
    }
}
