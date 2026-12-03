//! HID PID effect engine: effect pool, report handling and the sum of game
//! effects.

use crate::config::ConditionScaling;
use crate::effect::{Condition, Effect, Envelope};
use crate::WheelState;
use hid_pid::{
    BlockLoad, BlockLoadStatus, CreateNewEffect, DeviceControl, EffectOp, EffectType, OutputReport,
    PidPool, PidState, POOL_BYTES_PER_EFFECT,
};

/// Error from [`EffectEngine::apply`]. The report is ignored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyError {
    /// The block index refers to a slot that is not allocated (or beyond
    /// this engine's pool size).
    NotAllocated(u8),
}

/// Game effect forces on the wheel per effect category, after effect gain
/// and device gain, before per-type gain sliders. Sign: see crate docs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GameForces {
    /// Constant force.
    pub constant: f32,
    /// Ramp.
    pub ramp: f32,
    /// Periodic effects.
    pub periodic: f32,
    /// Spring.
    pub spring: f32,
    /// Damper.
    pub damper: f32,
    /// Inertia.
    pub inertia: f32,
    /// Friction.
    pub friction: f32,
    /// Number of effects that produced force this update.
    pub active_effects: u8,
}

/// Effect pool and PID device state, `N` slots (block indices `1..=N`).
///
/// `N` must be ≤ [`hid_pid::MAX_EFFECTS`] (the descriptor's limit).
#[derive(Clone, Debug)]
pub struct EffectEngine<const N: usize = 40> {
    slots: [Option<Effect>; N],
    block_load: BlockLoad,
    actuators_enabled: bool,
    paused_at: Option<u64>,
    pause_offset_us: u64,
    device_gain: f32,
}

impl<const N: usize> Default for EffectEngine<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> EffectEngine<N> {
    const _CHECK: () = assert!(N >= 1 && N <= hid_pid::MAX_EFFECTS as usize);

    /// Empty pool, actuators disabled, device gain 100 %.
    pub const fn new() -> Self {
        #[allow(clippy::let_unit_value)]
        let _ = Self::_CHECK;
        Self {
            slots: [None; N],
            block_load: BlockLoad {
                block_index: 0,
                status: BlockLoadStatus::Error,
                ram_pool_available: N as u16 * POOL_BYTES_PER_EFFECT,
            },
            actuators_enabled: false,
            paused_at: None,
            pause_offset_us: 0,
            device_gain: 1.0,
        }
    }

    fn free_slots(&self) -> usize {
        self.slots.iter().filter(|s| s.is_none()).count()
    }

    fn ram_available(&self) -> u16 {
        self.free_slots() as u16 * POOL_BYTES_PER_EFFECT
    }

    /// Time base with pauses removed.
    fn effective(&self, now: u64) -> u64 {
        self.paused_at
            .unwrap_or(now)
            .saturating_sub(self.pause_offset_us)
    }

    /// Handle a Create New Effect SET_FEATURE: allocate a slot. The result
    /// is also stored for [`Self::block_load`] (the host reads it back with
    /// GET_FEATURE).
    pub fn create_effect(&mut self, req: &CreateNewEffect) -> BlockLoad {
        self.block_load = match self.slots.iter().position(|s| s.is_none()) {
            Some(i) => {
                self.slots[i] = Some(Effect::new(req.effect_type));
                BlockLoad {
                    block_index: i as u8 + 1,
                    status: BlockLoadStatus::Success,
                    ram_pool_available: self.ram_available(),
                }
            }
            None => BlockLoad {
                block_index: 0,
                status: BlockLoadStatus::Full,
                ram_pool_available: 0,
            },
        };
        self.block_load
    }

    /// Handle a raw Create New Effect SET_FEATURE buffer (with report ID);
    /// unparsable requests produce a Block Load Error.
    pub fn handle_create_new_effect(&mut self, data: &[u8]) -> BlockLoad {
        match CreateNewEffect::parse(data) {
            Ok(req) => self.create_effect(&req),
            Err(_) => {
                self.block_load = BlockLoad {
                    block_index: 0,
                    status: BlockLoadStatus::Error,
                    ram_pool_available: self.ram_available(),
                };
                self.block_load
            }
        }
    }

    /// PID Block Load report for GET_FEATURE (result of the last create).
    pub fn block_load(&self) -> BlockLoad {
        self.block_load
    }

    /// PID Pool report for GET_FEATURE.
    pub fn pool(&self) -> PidPool {
        PidPool {
            ram_pool_size: N as u16 * POOL_BYTES_PER_EFFECT,
            max_simultaneous_effects: N as u8,
            device_managed_pool: true,
            shared_parameter_blocks: false,
        }
    }

    /// PID State input report. `actuator_power` comes from the safety layer
    /// (true when the drive is armed).
    pub fn pid_state(&self, actuator_power: bool) -> PidState {
        PidState {
            device_paused: self.paused_at.is_some(),
            actuators_enabled: self.actuators_enabled,
            safety_switch: false,
            actuator_power,
            effect_playing: self.slots.iter().flatten().any(|e| e.playing),
        }
    }

    /// True if game effects are allowed to produce force (actuators enabled
    /// and not paused).
    pub fn output_enabled(&self) -> bool {
        self.actuators_enabled && self.paused_at.is_none()
    }

    /// Actuators enabled (DC Enable/Disable Actuators).
    pub fn actuators_enabled(&self) -> bool {
        self.actuators_enabled
    }

    /// Device paused (DC Pause/Continue).
    pub fn paused(&self) -> bool {
        self.paused_at.is_some()
    }

    /// Device gain, `0..=1`.
    pub fn device_gain(&self) -> f32 {
        self.device_gain
    }

    /// Number of allocated effects.
    pub fn allocated(&self) -> usize {
        N - self.free_slots()
    }

    /// The effect in block `block_index` (1-based), if allocated.
    pub fn effect(&self, block_index: u8) -> Option<&Effect> {
        self.slots
            .get((block_index as usize).wrapping_sub(1))
            .and_then(|s| s.as_ref())
    }

    fn slot(&mut self, block_index: u8) -> Result<&mut Effect, ApplyError> {
        self.slots
            .get_mut((block_index as usize).wrapping_sub(1))
            .and_then(|s| s.as_mut())
            .ok_or(ApplyError::NotAllocated(block_index))
    }

    fn free_all(&mut self) {
        self.slots = [None; N];
    }

    fn device_control(&mut self, dc: DeviceControl, now: u64) {
        if dc.has(DeviceControl::ENABLE_ACTUATORS) {
            self.actuators_enabled = true;
        }
        if dc.has(DeviceControl::DISABLE_ACTUATORS) {
            self.actuators_enabled = false;
        }
        if dc.has(DeviceControl::STOP_ALL) {
            self.slots.iter_mut().flatten().for_each(Effect::stop);
        }
        if dc.has(DeviceControl::RESET) {
            // PID spec: clear pause, enable actuators, free all effects.
            self.free_all();
            self.paused_at = None;
            self.pause_offset_us = 0;
            self.actuators_enabled = true;
            self.device_gain = 1.0;
        }
        if dc.has(DeviceControl::PAUSE) && self.paused_at.is_none() {
            self.paused_at = Some(now);
        }
        if dc.has(DeviceControl::CONTINUE) {
            if let Some(p) = self.paused_at.take() {
                self.pause_offset_us += now.saturating_sub(p);
            }
        }
    }

    /// Apply a parsed PID output report received at time `now_us`.
    pub fn apply(&mut self, report: &OutputReport, now_us: u64) -> Result<(), ApplyError> {
        let now = self.effective(now_us);
        match report {
            OutputReport::SetEffect(r) => {
                self.slot(r.block_index)?.set_effect(r);
                // 🔍 OpenFFBoard enables FFB on any Set Effect, since some
                // hosts never send DC Enable Actuators.
                self.actuators_enabled = true;
            }
            OutputReport::SetEnvelope(r) => {
                self.slot(r.block_index)?.envelope = Some(Envelope::from_report(r));
            }
            OutputReport::SetCondition(r) => {
                let e = self.slot(r.block_index)?;
                // Single-axis device: only the X parameter block is used.
                if r.parameter_block_offset == 0 {
                    e.condition = Condition::from_report(r);
                }
            }
            OutputReport::SetPeriodic(r) => self.slot(r.block_index)?.set_periodic(r),
            OutputReport::SetConstantForce(r) => {
                self.slot(r.block_index)?.magnitude =
                    (r.magnitude as f32 / 32767.0).clamp(-1.0, 1.0)
            }
            OutputReport::SetRampForce(r) => {
                let e = self.slot(r.block_index)?;
                e.ramp_start = (r.start as f32 / 32767.0).clamp(-1.0, 1.0);
                e.ramp_end = (r.end as f32 / 32767.0).clamp(-1.0, 1.0);
            }
            OutputReport::EffectOperation(r) => {
                self.slot(r.block_index)?;
                match r.op {
                    EffectOp::Stop => self.slot(r.block_index)?.stop(),
                    EffectOp::Start => self.slot(r.block_index)?.start(now, r.loop_count),
                    EffectOp::StartSolo => {
                        self.slots.iter_mut().flatten().for_each(Effect::stop);
                        self.slot(r.block_index)?.start(now, r.loop_count);
                    }
                }
            }
            OutputReport::BlockFree(r) => {
                self.slot(r.block_index)?;
                self.slots[r.block_index as usize - 1] = None;
            }
            OutputReport::DeviceControl(dc) => self.device_control(*dc, now_us),
            OutputReport::DeviceGain(g) => self.device_gain = g.gain as f32 / 255.0,
        }
        Ok(())
    }

    /// Sum all playing game effects at time `now_us` for wheel state `s`.
    ///
    /// Returns zero forces (but still advances effect timing) while the
    /// actuators are disabled or the device is paused.
    pub fn compute(&mut self, now_us: u64, s: &WheelState, sc: &ConditionScaling) -> GameForces {
        let mut f = GameForces::default();
        let paused = self.paused_at.is_some();
        let now = self.effective(now_us);
        let fs = |v: f32, full: f32| if full > 0.0 { v / full } else { 0.0 };
        let vel_d = fs(s.velocity_dps, sc.damper_full_scale_dps);
        let vel_f = fs(s.velocity_dps, sc.friction_full_scale_dps);
        let acc = fs(s.acceleration_dps2, sc.inertia_full_scale_dps2);
        for e in self.slots.iter_mut().flatten() {
            if paused {
                continue;
            }
            let Some(t) = e.time_in_loop(now) else {
                continue;
            };
            f.active_effects += 1;
            // Conditions act on the wheel directly (projection 1 on a single
            // axis); force opposes the metric. 🔍 Unlike OpenFFBoard, the
            // per-effect gain also scales conditions (the PID spec applies
            // Gain to every effect type).
            let c = &e.condition;
            let g = e.gain;
            match e.effect_type {
                EffectType::Spring => f.spring -= c.metric_force(s.position) * g,
                EffectType::Damper => f.damper -= c.metric_force(vel_d) * g,
                EffectType::Inertia => f.inertia -= c.metric_force(acc) * g,
                EffectType::Friction => {
                    f.friction -= c.friction_force(vel_f, sc.friction_rampup) * g
                }
                ty => {
                    // DirectInput: a force "comes from" its direction, so the
                    // wheel force is the negated projection (as OpenFFBoard).
                    let v = -e.waveform_value(t, now) * e.direction;
                    match ty {
                        EffectType::Constant => f.constant += v,
                        EffectType::Ramp => f.ramp += v,
                        _ => f.periodic += v,
                    }
                }
            }
        }
        let k = if self.output_enabled() {
            self.device_gain
        } else {
            0.0
        };
        f.constant *= k;
        f.ramp *= k;
        f.periodic *= k;
        f.spring *= k;
        f.damper *= k;
        f.inertia *= k;
        f.friction *= k;
        f
    }
}
