//! In-process fake device for `--demo`: a small wheel/motor simulation that
//! implements the firmware's [`Handler`] trait, so requests go through the
//! real dispatcher, and produces plausible status and scope data.

use protocol::icd::*;
use protocol::scope::ScopeError;
use protocol::server::Handler;
use protocol::{ParamId, ParamValue, ScopeBatch, ScopeChannel, ScopeConfig, Settings};

/// Simulated control-loop rate before decimation (Hz).
pub const DEMO_LOOP_HZ: f32 = 2000.0;
/// Seconds a calibration step takes in the demo.
const CAL_STEP_S: f32 = 1.5;
/// Seconds the demo anticogging run takes (the real one takes minutes).
const ANTICOGGING_S: f32 = 3.0;

/// Simulated duration of one calibration step.
fn cal_step_s(kind: CalibrationKind) -> f32 {
    match kind {
        CalibrationKind::Anticogging => ANTICOGGING_S,
        _ => CAL_STEP_S,
    }
}
/// Wheel inertia (kg·m²) of the simulated rim + motor.
const INERTIA: f32 = 0.05;

/// Simulated device.
pub struct FakeDevice {
    settings: Settings,
    saved: Settings,
    state: DeviceState,
    faults: FaultFlags,
    armed: bool,
    /// Raw (uncentered) wheel angle and velocity.
    raw_pos_deg: f32,
    vel_deg_s: f32,
    torque_nm: f32,
    iq_a: f32,
    fet_temp_c: f32,
    time_s: f64,
    /// Remaining calibration steps and time in the current one.
    cal_queue: Vec<CalibrationKind>,
    cal_left_s: f32,
    scope: ScopeConfig,
    scope_frame: u32,
    scope_phase: u32,
    scope_pending: Option<ScopeBatch>,
    fault_log: Vec<FaultRecord>,
    boot: u32,
    rng: u32,
    /// Set by `RebootToDfu`; the worker drops the "connection".
    pub rebooted: bool,
    /// Latest per-effect contributions (N·m).
    contrib: Contributions,
}

#[derive(Clone, Copy, Default)]
struct Contributions {
    constant: f32,
    ramp: f32,
    periodic: f32,
    spring: f32,
    damper: f32,
    inertia: f32,
    friction: f32,
    endstop: f32,
}

impl Contributions {
    fn total(&self) -> f32 {
        self.constant
            + self.ramp
            + self.periodic
            + self.spring
            + self.damper
            + self.inertia
            + self.friction
            + self.endstop
    }
}

impl Default for FakeDevice {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeDevice {
    /// Fresh device: default settings, motor not calibrated, a few historic
    /// fault log entries.
    pub fn new() -> Self {
        let mut fault_log = Vec::new();
        let kinds = [
            FaultFlags::HOST_TIMEOUT,
            FaultFlags::UNDERVOLTAGE,
            FaultFlags::FET_OVERTEMP,
            FaultFlags::ENCODER | FaultFlags::DRIVER,
            FaultFlags::OVERCURRENT,
        ];
        // Newest first.
        for i in 0..13u32 {
            fault_log.push(FaultRecord {
                boot: 42 - i / 3,
                uptime_ms: 600_000 - i * 37_000,
                faults: FaultFlags(kinds[i as usize % kinds.len()]),
                vbus_v: 24.0 - (i % 4) as f32 * 0.7,
                fet_temp_c: 35.0 + (i * 5 % 40) as f32,
            });
        }
        Self {
            settings: Settings::default(),
            saved: Settings::default(),
            state: DeviceState::Idle,
            faults: FaultFlags::NONE,
            armed: false,
            raw_pos_deg: 37.0,
            vel_deg_s: 0.0,
            torque_nm: 0.0,
            iq_a: 0.0,
            fet_temp_c: 28.0,
            time_s: 0.0,
            cal_queue: Vec::new(),
            cal_left_s: 0.0,
            scope: ScopeConfig::default(),
            scope_frame: 0,
            scope_phase: 0,
            scope_pending: None,
            fault_log,
            boot: 43,
            rng: 0x1234_5678,
            rebooted: false,
            contrib: Contributions::default(),
        }
    }

    fn noise(&mut self) -> f32 {
        // xorshift32 → [-1, 1)
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    fn position_deg(&self) -> f32 {
        self.raw_pos_deg + self.settings.wheel.center_offset_deg
    }

    fn raise(&mut self, bits: u32) {
        if self.faults.0 & bits == bits {
            return;
        }
        self.faults.0 |= bits;
        self.armed = false;
        self.state = DeviceState::Fault;
        self.fault_log.insert(
            0,
            FaultRecord {
                boot: self.boot,
                uptime_ms: (self.time_s * 1000.0) as u32,
                faults: FaultFlags(bits),
                vbus_v: self.vbus(),
                fet_temp_c: self.fet_temp_c,
            },
        );
        self.fault_log.truncate(64);
    }

    fn vbus(&self) -> f32 {
        24.0 - 0.02 * self.iq_a.abs()
    }

    /// Advance the simulation by `dt` seconds. Returns any scope batches that
    /// filled up.
    pub fn tick(&mut self, dt: f32) -> Vec<ScopeBatch> {
        let steps = ((dt * DEMO_LOOP_HZ).round() as u32).max(1);
        let h = dt / steps as f32;
        let mut out = Vec::new();
        for _ in 0..steps {
            self.step(h);
            self.sample_scope(&mut out);
        }
        self.step_calibration(dt);
        out
    }

    fn step(&mut self, h: f32) {
        self.time_s += h as f64;
        let t = self.time_s as f32;
        let ffb = self.settings.ffb;
        let wheel = self.settings.wheel;
        let pos = self.position_deg();
        let vel = self.vel_deg_s;
        let half = wheel.rotation_range_deg / 2.0;
        let full = wheel.max_torque_nm;
        // A "game" plays a slow constant force, a road-rumble periodic and a
        // centering spring.
        let c = Contributions {
            constant: ffb.gain_constant * 0.15 * full * (0.3 * t).sin(),
            ramp: 0.0,
            periodic: ffb.gain_periodic
                * 0.04
                * full
                * (2.0 * std::f32::consts::PI * 18.0 * t).sin(),
            spring: -(ffb.gain_spring * 0.3 + ffb.idle_spring)
                * full
                * (pos / half).clamp(-1.0, 1.0),
            damper: -(ffb.gain_damper * 0.1 + ffb.idle_damper)
                * full
                * (vel / 360.0).clamp(-1.0, 1.0),
            inertia: 0.0,
            friction: -(ffb.idle_friction + ffb.gain_friction * 0.02)
                * full
                * (vel / 5.0).clamp(-1.0, 1.0),
            endstop: if pos.abs() > half {
                -(pos - half * pos.signum()) * ffb.endstop_stiffness_nm_per_deg
                    - vel * ffb.endstop_damping_nm_s_per_deg
            } else {
                0.0
            },
        };
        let cmd = if self.armed {
            (c.total() * wheel.overall_gain).clamp(-full, full)
        } else {
            0.0
        };
        let k = self.settings.motor.kt_nm_per_a.max(1e-3);
        self.contrib = if self.armed {
            c
        } else {
            Contributions::default()
        };
        self.torque_nm = cmd;
        self.iq_a = cmd / k + 0.05 * self.noise();
        // A "driver's hand" steers along a slow target path (N·m from °).
        let target = 120.0 * (0.35 * t).sin() + 20.0 * (1.3 * t).sin();
        let hand = 0.05 * (target - pos) - 0.01 * vel;
        let accel_rad = (cmd + hand) / INERTIA;
        self.vel_deg_s += accel_rad.to_degrees() * h;
        self.raw_pos_deg += self.vel_deg_s * h;
        // Thermal: I²R heating, exponential cooling to ambient.
        let r = self.settings.motor.resistance_ohm;
        self.fet_temp_c += (self.iq_a * self.iq_a * r * 0.5 - (self.fet_temp_c - 28.0) * 0.02) * h;
        if self.fet_temp_c > self.settings.safety.fet_temp_max_c {
            self.raise(FaultFlags::FET_OVERTEMP);
        }
    }

    fn step_calibration(&mut self, dt: f32) {
        let DeviceState::Calibrating(_) = self.state else {
            return;
        };
        self.cal_left_s -= dt;
        if self.cal_left_s > 0.0 {
            return;
        }
        let done = self.cal_queue.remove(0);
        let n = self.noise();
        let m = &mut self.settings.motor;
        match done {
            CalibrationKind::Resistance => m.resistance_ohm = 0.112 + 0.004 * n,
            CalibrationKind::Inductance => m.inductance_h = 0.000_31 + 0.000_01 * n,
            CalibrationKind::Encoder => {
                m.pole_pairs = 15;
                m.encoder_offset_rad = 1.234 + 0.01 * n;
                m.direction_inverted = true;
                m.calibrated = true;
            }
            // The demo has no cogging to measure; the run just succeeds.
            CalibrationKind::Anticogging => {}
            CalibrationKind::All => unreachable!("expanded on start"),
        }
        match self.cal_queue.first() {
            Some(&next) => {
                self.state = DeviceState::Calibrating(next);
                self.cal_left_s = cal_step_s(next);
            }
            None => self.state = DeviceState::Idle,
        }
    }

    fn channel_value(&mut self, ch: ScopeChannel) -> f32 {
        let c = self.contrib;
        let n = self.noise();
        match ch {
            ScopeChannel::Id => 0.03 * n,
            ScopeChannel::Iq => self.iq_a,
            ScopeChannel::IdRef => 0.0,
            ScopeChannel::IqRef => self.torque_nm / self.settings.motor.kt_nm_per_a.max(1e-3),
            ScopeChannel::Vd => -0.2 * self.iq_a * self.settings.motor.inductance_h * 1000.0,
            ScopeChannel::Vq => {
                self.iq_a * self.settings.motor.resistance_ohm + self.vel_deg_s * 0.002
            }
            ScopeChannel::Vbus => self.vbus() + 0.05 * n,
            ScopeChannel::FetTemp => self.fet_temp_c,
            ScopeChannel::Position => self.position_deg(),
            ScopeChannel::Velocity => self.vel_deg_s,
            ScopeChannel::FfbTotal => self.torque_nm,
            ScopeChannel::FfbConstant => c.constant,
            ScopeChannel::FfbRamp => c.ramp,
            ScopeChannel::FfbPeriodic => c.periodic,
            ScopeChannel::FfbSpring => c.spring,
            ScopeChannel::FfbDamper => c.damper,
            ScopeChannel::FfbInertia => c.inertia,
            ScopeChannel::FfbFriction => c.friction,
            ScopeChannel::FfbEndstop => c.endstop,
        }
    }

    fn sample_scope(&mut self, out: &mut Vec<ScopeBatch>) {
        if self.scope.channels.is_empty() {
            return;
        }
        self.scope_phase += 1;
        if self.scope_phase < self.scope.decimation as u32 {
            return;
        }
        self.scope_phase = 0;
        let channels = self.scope.channels.clone();
        let frame: Vec<f32> = channels.iter().map(|&c| self.channel_value(c)).collect();
        let rate = DEMO_LOOP_HZ / self.scope.decimation as f32;
        let first = self.scope_frame;
        let batch = self
            .scope_pending
            .get_or_insert_with(|| ScopeBatch::new(&channels, first, rate));
        batch.push_frame(&frame);
        self.scope_frame = self.scope_frame.wrapping_add(1);
        if batch.is_full() {
            out.extend(self.scope_pending.take());
        }
    }

    /// Current status message.
    pub fn status_now(&mut self) -> Status {
        self.status()
    }
}

impl Handler for FakeDevice {
    fn device_info(&mut self) -> DeviceInfo {
        DeviceInfo {
            firmware: FirmwareVersion {
                major: 0,
                minor: 1,
                patch: 0,
            },
            protocol: protocol::PROTOCOL_VERSION,
            settings_version: protocol::settings::SETTINGS_VERSION,
            board: "demo (simulated)".try_into().unwrap_or_default(),
            serial: "DEMO00000000000000000001".try_into().unwrap_or_default(),
        }
    }

    fn status(&mut self) -> Status {
        Status {
            state: self.state,
            faults: self.faults,
            armed: self.armed,
            vbus_v: self.vbus(),
            fet_temp_c: self.fet_temp_c,
            motor_temp_c: None,
            position_deg: self.position_deg(),
            velocity_deg_s: self.vel_deg_s,
            torque_nm: self.torque_nm,
            iq_a: self.iq_a,
            uptime_ms: (self.time_s * 1000.0) as u32,
        }
    }

    fn get_param(&mut self, id: ParamId) -> ParamValue {
        self.settings.get(id)
    }

    fn set_param(&mut self, req: SetParamRequest) -> SetParamResult {
        self.settings.set(req.id, req.value)
    }

    fn get_settings(&mut self) -> Settings {
        self.settings
    }

    fn set_settings(&mut self, s: Settings) -> SetParamResult {
        s.validate()?;
        self.settings = s;
        Ok(())
    }

    fn save_settings(&mut self) -> CommandResult {
        if self.armed {
            return Err(CommandError::NotWhileArmed);
        }
        self.saved = self.settings;
        Ok(())
    }

    fn load_defaults(&mut self) -> CommandResult {
        // Keep calibration results, like the firmware is expected to.
        let motor = self.settings.motor;
        self.settings = Settings::default();
        if motor.calibrated {
            self.settings.motor = motor;
        }
        Ok(())
    }

    fn arm(&mut self) -> CommandResult {
        if !self.faults.is_empty() {
            return Err(CommandError::Faulted);
        }
        if matches!(self.state, DeviceState::Calibrating(_)) {
            return Err(CommandError::Busy);
        }
        if !self.settings.motor.calibrated {
            return Err(CommandError::NotCalibrated);
        }
        self.armed = true;
        self.state = DeviceState::Armed;
        Ok(())
    }

    fn disarm(&mut self) -> CommandResult {
        self.armed = false;
        if self.state == DeviceState::Armed {
            self.state = DeviceState::Idle;
        }
        Ok(())
    }

    fn clear_faults(&mut self) -> CommandResult {
        self.faults = FaultFlags::NONE;
        if self.state == DeviceState::Fault {
            self.state = DeviceState::Idle;
        }
        if self.fet_temp_c > self.settings.safety.fet_temp_max_c {
            self.fet_temp_c = self.settings.safety.fet_temp_derate_c - 5.0;
        }
        Ok(())
    }

    fn start_calibration(&mut self, kind: CalibrationKind) -> CommandResult {
        if self.armed {
            return Err(CommandError::NotWhileArmed);
        }
        if !self.faults.is_empty() {
            return Err(CommandError::Faulted);
        }
        if matches!(self.state, DeviceState::Calibrating(_)) {
            return Err(CommandError::Busy);
        }
        if kind == CalibrationKind::Anticogging && !self.settings.motor.calibrated {
            return Err(CommandError::NotCalibrated);
        }
        self.cal_queue = match kind {
            CalibrationKind::All => vec![
                CalibrationKind::Resistance,
                CalibrationKind::Inductance,
                CalibrationKind::Encoder,
            ],
            k => vec![k],
        };
        self.state = DeviceState::Calibrating(self.cal_queue[0]);
        self.cal_left_s = cal_step_s(self.cal_queue[0]);
        Ok(())
    }

    fn recenter(&mut self) -> CommandResult {
        self.settings.wheel.center_offset_deg = (-self.raw_pos_deg).clamp(-1800.0, 1800.0);
        Ok(())
    }

    fn reboot_to_dfu(&mut self) -> CommandResult {
        if self.armed {
            return Err(CommandError::NotWhileArmed);
        }
        self.rebooted = true;
        Ok(())
    }

    fn read_fault_log(&mut self, req: FaultLogRequest) -> FaultLogPage {
        let start = req.start as usize;
        let entries = self
            .fault_log
            .iter()
            .skip(start)
            .take(FAULT_LOG_PAGE_LEN)
            .copied()
            .collect();
        FaultLogPage {
            total: self.fault_log.len() as u16,
            start: req.start,
            entries,
        }
    }

    fn set_scope_config(&mut self, cfg: ScopeConfig) -> ScopeConfigResult {
        if cfg.decimation == 0 && !cfg.channels.is_empty() {
            return Err(ScopeError::ZeroDecimation);
        }
        // Pretend the link sustains ~16 k samples/s.
        let rate = DEMO_LOOP_HZ / cfg.decimation.max(1) as f32 * cfg.channels.len() as f32;
        if rate > 16_000.0 {
            return Err(ScopeError::RateTooHigh);
        }
        self.scope = cfg;
        self.scope_frame = 0;
        self.scope_phase = 0;
        self.scope_pending = None;
        Ok(())
    }

    fn get_scope_config(&mut self) -> ScopeConfig {
        self.scope.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm_requires_calibration_then_works() {
        let mut d = FakeDevice::new();
        assert_eq!(d.arm(), Err(CommandError::NotCalibrated));
        d.start_calibration(CalibrationKind::All).unwrap();
        assert_eq!(
            d.start_calibration(CalibrationKind::All),
            Err(CommandError::Busy)
        );
        assert!(matches!(d.status().state, DeviceState::Calibrating(_)));
        for _ in 0..300 {
            d.tick(0.02);
        }
        assert_eq!(d.status().state, DeviceState::Idle);
        let m = d.get_settings().motor;
        assert!(m.calibrated);
        assert_eq!(m.pole_pairs, 15);
        assert!((m.resistance_ohm - 0.112).abs() < 0.01);
        d.arm().unwrap();
        assert!(d.status().armed);
        assert_eq!(d.save_settings(), Err(CommandError::NotWhileArmed));
        d.disarm().unwrap();
        assert!(!d.status().armed);
        d.save_settings().unwrap();
    }

    #[test]
    fn anticogging_needs_encoder_calibration_and_completes() {
        let mut d = FakeDevice::new();
        assert_eq!(
            d.start_calibration(CalibrationKind::Anticogging),
            Err(CommandError::NotCalibrated)
        );
        d.settings.motor.calibrated = true;
        d.start_calibration(CalibrationKind::Anticogging).unwrap();
        assert_eq!(
            d.status().state,
            DeviceState::Calibrating(CalibrationKind::Anticogging)
        );
        for _ in 0..(ANTICOGGING_S / 0.02) as usize + 5 {
            d.tick(0.02);
        }
        assert_eq!(d.status().state, DeviceState::Idle);
        assert!(d.status().faults.is_empty());
    }

    #[test]
    fn scope_produces_full_batches() {
        let mut d = FakeDevice::new();
        let cfg = ScopeConfig {
            channels: [ScopeChannel::Iq, ScopeChannel::Vbus].into_iter().collect(),
            decimation: 2,
        };
        d.set_scope_config(cfg).unwrap();
        let batches = d.tick(0.5); // 1000 loop steps → 500 frames
        assert!(!batches.is_empty());
        let mut next = 0;
        for b in &batches {
            assert_eq!(b.first_frame, next);
            assert_eq!(b.sample_rate_hz, 1000.0);
            assert!(b.is_full());
            next += b.frame_count() as u32;
            for f in b.frames() {
                assert!((f[1] - 24.0).abs() < 1.0, "vbus {}", f[1]);
            }
        }
        assert_eq!(
            d.set_scope_config(ScopeConfig {
                channels: [ScopeChannel::Iq].into_iter().collect(),
                decimation: 0
            }),
            Err(ScopeError::ZeroDecimation)
        );
    }

    #[test]
    fn fault_log_pages() {
        let mut d = FakeDevice::new();
        let p = d.read_fault_log(FaultLogRequest { start: 0 });
        assert_eq!(p.total, 13);
        assert_eq!(p.entries.len(), FAULT_LOG_PAGE_LEN);
        let p = d.read_fault_log(FaultLogRequest { start: 8 });
        assert_eq!(p.entries.len(), 5);
        let p = d.read_fault_log(FaultLogRequest { start: 20 });
        assert!(p.entries.is_empty());
    }

    #[test]
    fn simulation_stays_bounded_when_armed() {
        let mut d = FakeDevice::new();
        d.settings.motor.calibrated = true;
        d.arm().unwrap();
        for _ in 0..2000 {
            d.tick(0.02);
        }
        let s = d.status();
        assert!(s.position_deg.is_finite() && s.position_deg.abs() < 1000.0);
        assert!(s.torque_nm.abs() <= d.settings.wheel.max_torque_nm + 1e-3);
    }
}
