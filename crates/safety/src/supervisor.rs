//! The periodically-ticked safety supervisor.

use drive_hal::GateFault;

use crate::{
    EncoderError, Event, Fault, FaultLog, FaultRecord, FaultSet, SafetyConfig, State,
    TransitionError,
};

/// Largest time step (µs) the host-fade integrator accepts per tick, so a
/// stalled loop cannot make torque jump back in.
const MAX_DT_US: u64 = 10_000;

/// Inputs sampled once per supervisor tick.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measurements {
    /// Timestamp, µs since boot (monotonic).
    pub now_us: u64,
    /// DC bus voltage, V.
    pub vbus: f32,
    /// FET temperature, °C.
    pub fet_temp: f32,
    /// Motor temperature, °C, if a sensor is fitted.
    pub motor_temp: Option<f32>,
    /// Phase current magnitude `|I|`, A (e.g. `sqrt(Id² + Iq²)` or max |phase|).
    pub phase_current: f32,
    /// Wheel velocity, rad/s (mechanical).
    pub velocity: f32,
    /// Encoder error seen since the last tick, if any.
    pub encoder_error: Option<EncoderError>,
    /// Gate driver fault status (report `GateFault::default()` while the
    /// driver is intentionally disabled).
    pub gate_fault: GateFault,
    /// Gate driver warning (DRV8301 OTW/OC report bits; nOCTW is not wired on
    /// the XDrive Mini, so read it over SPI).
    pub gate_warning: bool,
    /// The control ISR overran its budget since the last tick.
    pub isr_overrun: bool,
    /// Time since the last USB traffic from the host, µs. Count *any*
    /// completed transfer, including the host polling the 1 kHz input report,
    /// so this detects a crashed/unplugged host, not a game sending no effects.
    pub host_idle_us: u64,
}

/// Result of [`Supervisor::tick`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Output {
    /// State after this tick.
    pub state: State,
    /// Multiply the commanded FFB torque by this (`0.0..=1.0`): arming ramp ×
    /// thermal derating × host-timeout fade. Always 0 outside Armed/Running.
    pub torque_scale: f32,
    /// The power stage must be disabled now (`PwmStage::disable()` + gate
    /// driver off). True in Boot, Idle and Fault.
    pub disable_power_stage: bool,
    /// Latched faults.
    pub latched: FaultSet,
    /// Faults latched during this tick.
    pub new_faults: FaultSet,
    /// Non-latched warnings: thermal derating active (FET/motor
    /// overtemperature), host timeout, non-tripping gate warning, undervoltage
    /// while disarmed.
    pub warnings: FaultSet,
}

/// Safety supervisor: state machine + fault detection + torque limiting.
///
/// Tick it from the FFB loop (2–4 kHz). `N` is the fault log capacity.
#[derive(Clone, Debug)]
pub struct Supervisor<const N: usize = 32> {
    cfg: SafetyConfig,
    state: State,
    latched: FaultSet,
    /// Conditions present at the last tick, evaluated with clearing hysteresis.
    still_active: FaultSet,
    warnings: FaultSet,
    calibrated: bool,
    arm_start_us: Option<u64>,
    arm_factor: f32,
    host_fade: f32,
    torque_scale: f32,
    last_tick_us: Option<u64>,
    encoder_err_count: u16,
    log: FaultLog<N>,
}

fn above(x: f32, limit: f32) -> bool {
    // NaN counts as exceeded.
    x.is_nan() || x >= limit
}

fn below(x: f32, limit: f32) -> bool {
    x.is_nan() || x < limit
}

/// Linear derating: 1 at/below `warn`, 0 at/above `trip`, 0 for NaN.
pub fn derate(temp: f32, warn: f32, trip: f32) -> f32 {
    if !temp.is_finite() || temp >= trip {
        0.0
    } else if temp <= warn {
        1.0
    } else {
        ((trip - temp) / (trip - warn)).clamp(0.0, 1.0)
    }
}

impl<const N: usize> Supervisor<N> {
    /// New supervisor in [`State::Boot`]. If `watchdog_reset` (read from the
    /// RCC reset flags) is set, [`Fault::WatchdogReset`] is latched and the
    /// state is [`State::Fault`].
    pub fn new(cfg: SafetyConfig, watchdog_reset: bool, now_us: u64) -> Self {
        let mut s = Supervisor {
            cfg,
            state: State::Boot,
            latched: FaultSet::EMPTY,
            still_active: FaultSet::EMPTY,
            warnings: FaultSet::EMPTY,
            calibrated: false,
            arm_start_us: None,
            arm_factor: 0.0,
            host_fade: 1.0,
            torque_scale: 0.0,
            last_tick_us: None,
            encoder_err_count: 0,
            log: FaultLog::new(),
        };
        if watchdog_reset {
            s.trigger_fault(Fault::WatchdogReset, 1.0, now_us);
        }
        s
    }

    /// Current state.
    pub fn state(&self) -> State {
        self.state
    }

    /// Latched faults.
    pub fn latched(&self) -> FaultSet {
        self.latched
    }

    /// Conditions present at the last tick (with clearing hysteresis). A
    /// latched fault can only be cleared once it is no longer in here.
    pub fn active_conditions(&self) -> FaultSet {
        self.still_active
    }

    /// Warnings from the last tick.
    pub fn warnings(&self) -> FaultSet {
        self.warnings
    }

    /// Torque scale from the last tick.
    pub fn torque_scale(&self) -> f32 {
        self.torque_scale
    }

    /// Configuration.
    pub fn config(&self) -> &SafetyConfig {
        &self.cfg
    }

    /// Replace the configuration (not while the power stage is enabled).
    /// Call [`SafetyConfig::validate`] first.
    pub fn set_config(&mut self, cfg: SafetyConfig) -> Result<(), TransitionError> {
        self.ensure_disabled()?;
        self.cfg = cfg;
        Ok(())
    }

    /// True if a valid encoder calibration is available.
    pub fn is_calibrated(&self) -> bool {
        self.calibrated
    }

    /// Mark calibration valid/invalid, e.g. after loading it from flash (not
    /// while the power stage is enabled).
    pub fn set_calibrated(&mut self, calibrated: bool) -> Result<(), TransitionError> {
        self.ensure_disabled()?;
        self.calibrated = calibrated;
        Ok(())
    }

    /// Fault log.
    pub fn log(&self) -> &FaultLog<N> {
        &self.log
    }

    /// Erase the fault log (e.g. after it was persisted or read by the app).
    pub fn clear_log(&mut self) {
        self.log.clear();
    }

    fn ensure_disabled(&self) -> Result<(), TransitionError> {
        if self.state.power_stage_enabled() {
            Err(TransitionError::PowerStageEnabled)
        } else {
            Ok(())
        }
    }

    fn go(&mut self, event: Event) -> Result<(), TransitionError> {
        let next = self.state.next(event)?;
        if next != self.state {
            self.arm_start_us = None;
            self.arm_factor = 0.0;
        }
        self.state = next;
        Ok(())
    }

    fn ensure_no_conditions(&self) -> Result<(), TransitionError> {
        if self.still_active.is_empty() {
            Ok(())
        } else {
            Err(TransitionError::ConditionsActive(self.still_active))
        }
    }

    /// `Boot → Idle`.
    pub fn boot_complete(&mut self) -> Result<(), TransitionError> {
        self.go(Event::BootComplete)
    }

    /// `Idle → Calibrating`. Refused while any fault condition is present.
    pub fn start_calibration(&mut self) -> Result<(), TransitionError> {
        self.state.next(Event::StartCalibration)?;
        self.ensure_no_conditions()?;
        self.go(Event::StartCalibration)
    }

    /// `Calibrating → Idle`, marking the calibration valid.
    pub fn finish_calibration(&mut self) -> Result<(), TransitionError> {
        self.go(Event::CalibrationDone)?;
        self.calibrated = true;
        Ok(())
    }

    /// `Calibrating → Idle` without changing the calibration status.
    pub fn abort_calibration(&mut self) -> Result<(), TransitionError> {
        self.go(Event::CalibrationAborted)
    }

    /// `Idle → Armed`. Requires a calibration and no fault condition present.
    /// The arming ramp starts at the next tick.
    pub fn arm(&mut self) -> Result<(), TransitionError> {
        self.state.next(Event::Arm)?;
        if !self.calibrated {
            return Err(TransitionError::NotCalibrated);
        }
        self.ensure_no_conditions()?;
        self.go(Event::Arm)
    }

    /// `Armed | Running → Idle`.
    pub fn disarm(&mut self) -> Result<(), TransitionError> {
        self.go(Event::Disarm)
    }

    /// Latch an externally detected fault (any state → Fault) and log it.
    pub fn trigger_fault(&mut self, fault: Fault, value: f32, now_us: u64) {
        if !self.latched.contains(fault) {
            self.latched.insert(fault);
            self.log.push(FaultRecord {
                timestamp_us: now_us,
                fault,
                value,
            });
        }
        // `Fault` is legal from every state.
        let _ = self.go(Event::Fault);
        self.torque_scale = 0.0;
    }

    /// `Fault → Idle`, only if none of the latched faults' conditions is still
    /// present (as measured at the last tick, with hysteresis). Never goes to
    /// Armed/Running directly.
    pub fn clear_faults(&mut self) -> Result<(), TransitionError> {
        self.state.next(Event::ClearFaults)?;
        let remaining = self.latched.intersection(self.still_active);
        if !remaining.is_empty() {
            return Err(TransitionError::ConditionsActive(remaining));
        }
        self.latched = FaultSet::EMPTY;
        self.encoder_err_count = 0;
        self.go(Event::ClearFaults)
    }

    /// Evaluate fault conditions. `margin` applies clearing hysteresis.
    fn conditions(&self, m: &Measurements, margin: bool) -> FaultSet {
        let c = &self.cfg;
        let vh = if margin { c.voltage_hysteresis } else { 0.0 };
        let th = if margin { c.temp_hysteresis } else { 0.0 };
        let mut s = FaultSet::EMPTY;
        s.set(Fault::GateDriverFault, m.gate_fault.any());
        s.set(
            Fault::GateDriverWarning,
            m.gate_warning && c.gate_warning_trips,
        );
        s.set(
            Fault::Overcurrent,
            above(m.phase_current.abs(), c.overcurrent),
        );
        s.set(Fault::Overvoltage, above(m.vbus, c.overvoltage - vh));
        s.set(Fault::Undervoltage, below(m.vbus, c.undervoltage + vh));
        s.set(
            Fault::FetOvertemperature,
            above(m.fet_temp, c.fet_temp_trip - th),
        );
        s.set(
            Fault::MotorOvertemperature,
            m.motor_temp
                .is_some_and(|t| above(t, c.motor_temp_trip - th)),
        );
        let enc = if margin {
            m.encoder_error.is_some()
        } else {
            self.encoder_err_count >= c.encoder_error_limit.max(1)
        };
        s.set(Fault::Encoder, enc);
        s.set(Fault::IsrOverrun, m.isr_overrun);
        s.set(
            Fault::VelocityRunaway,
            above(m.velocity.abs(), c.velocity_limit),
        );
        s
    }

    fn log_value(fault: Fault, m: &Measurements) -> f32 {
        match fault {
            Fault::GateDriverFault if m.gate_fault.raw != 0 => m.gate_fault.raw as f32,
            Fault::Overcurrent => m.phase_current,
            Fault::Overvoltage | Fault::Undervoltage => m.vbus,
            Fault::FetOvertemperature => m.fet_temp,
            Fault::MotorOvertemperature => m.motor_temp.unwrap_or(f32::NAN),
            Fault::Encoder => m.encoder_error.map_or(0.0, |e| e as u8 as f32),
            Fault::VelocityRunaway => m.velocity,
            Fault::HostTimeout => m.host_idle_us as f32 / 1000.0,
            _ => 1.0,
        }
    }

    /// Run one supervision step.
    pub fn tick(&mut self, m: &Measurements) -> Output {
        let now = m.now_us;
        let dt = self
            .last_tick_us
            .map_or(0, |t| now.saturating_sub(t))
            .min(MAX_DT_US);
        self.last_tick_us = Some(now);

        self.encoder_err_count = if m.encoder_error.is_some() {
            self.encoder_err_count.saturating_add(1)
        } else {
            0
        };

        // Fault detection and latching.
        let mut trip = self.conditions(m, false);
        if !self.state.power_stage_enabled() {
            trip.remove(Fault::Undervoltage);
            trip.remove(Fault::VelocityRunaway);
        }
        self.still_active = self.conditions(m, true);
        let new_faults = trip.difference(self.latched);
        for f in new_faults.iter() {
            self.trigger_fault(f, Self::log_value(f, m), now);
        }

        // Warnings (non-latching).
        let fet_d = derate(m.fet_temp, self.cfg.fet_temp_warn, self.cfg.fet_temp_trip);
        let mot_d = m.motor_temp.map_or(1.0, |t| {
            derate(t, self.cfg.motor_temp_warn, self.cfg.motor_temp_trip)
        });
        let host_timed_out = m.host_idle_us > self.cfg.host_timeout_us as u64;
        let mut warnings = FaultSet::EMPTY;
        warnings.set(Fault::FetOvertemperature, fet_d < 1.0);
        warnings.set(Fault::MotorOvertemperature, mot_d < 1.0);
        warnings.set(Fault::HostTimeout, host_timed_out);
        warnings.set(
            Fault::GateDriverWarning,
            m.gate_warning && !self.cfg.gate_warning_trips,
        );
        warnings.set(
            Fault::Undervoltage,
            self.still_active.contains(Fault::Undervoltage) && !trip.contains(Fault::Undervoltage),
        );
        let rising = warnings.difference(self.warnings);
        if rising.contains(Fault::HostTimeout) && self.state.torque_allowed() {
            self.log_event(Fault::HostTimeout, m);
        }
        if rising.contains(Fault::GateDriverWarning) {
            self.log_event(Fault::GateDriverWarning, m);
        }
        self.warnings = warnings;

        // Host-timeout fade: rate-limited towards 0 (timeout) or 1 (traffic).
        let target = if host_timed_out { 0.0 } else { 1.0 };
        let step = if self.cfg.host_fade_us == 0 {
            1.0
        } else {
            dt as f32 / self.cfg.host_fade_us as f32
        };
        self.host_fade = if self.host_fade < target {
            (self.host_fade + step).min(target)
        } else {
            (self.host_fade - step).max(target)
        };

        // Arming ramp.
        match self.state {
            State::Armed => {
                let start = *self.arm_start_us.get_or_insert(now);
                let f = if self.cfg.arm_ramp_us == 0 {
                    1.0
                } else {
                    now.saturating_sub(start) as f32 / self.cfg.arm_ramp_us as f32
                };
                if f >= 1.0 {
                    // Legal: Armed --RampComplete--> Running.
                    let _ = self.go(Event::RampComplete);
                    self.arm_factor = 1.0;
                } else {
                    self.arm_factor = f;
                }
            }
            State::Running => self.arm_factor = 1.0,
            _ => self.arm_factor = 0.0,
        }

        self.torque_scale = if self.state.torque_allowed() {
            (self.arm_factor * fet_d.min(mot_d) * self.host_fade).clamp(0.0, 1.0)
        } else {
            0.0
        };

        Output {
            state: self.state,
            torque_scale: self.torque_scale,
            disable_power_stage: !self.state.power_stage_enabled(),
            latched: self.latched,
            new_faults,
            warnings,
        }
    }

    fn log_event(&mut self, fault: Fault, m: &Measurements) {
        self.log.push(FaultRecord {
            timestamp_us: m.now_us,
            fault,
            value: Self::log_value(fault, m),
        });
    }
}
