//! Typed PID reports: parsing of OUTPUT / SET_FEATURE reports and
//! serialisation of INPUT / GET_FEATURE reports.
//!
//! All byte slices handled here **include the report ID as the first byte**,
//! exactly as the report appears on the wire for a descriptor with report IDs.
//! If the USB stack strips the ID (tinyusb does for feature reports), use the
//! `*_payload` / `parse_with_id` variants. Multi-byte fields are little-endian
//! and packed LSB-first, as HID requires.
//!
//! Field units follow the descriptor: times in ms, levels/magnitudes in
//! `0..=32767` (or `±32767`), angles in hundredths of a degree.

use crate::{report_id, EffectType, MAX_EFFECTS};

/// Error returned when a report cannot be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The buffer was empty (no report ID).
    Empty,
    /// The report ID is not an output/feature report this device declares.
    UnknownReportId(u8),
    /// The buffer is shorter than the report declared in the descriptor.
    TooShort {
        /// Report ID.
        id: u8,
        /// Expected length in bytes, including the report ID.
        expected: usize,
        /// Actual buffer length.
        got: usize,
    },
    /// Effect block index outside `1..=MAX_EFFECTS`.
    InvalidBlockIndex(u8),
    /// Effect type outside `1..=11`.
    InvalidEffectType(u8),
    /// Effect operation outside `1..=3`.
    InvalidOperation(u8),
}

/// Error returned when a serialisation buffer is too small.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferTooSmall {
    /// Required length in bytes.
    pub needed: usize,
}

fn u16_at(d: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([d[i], d[i + 1]])
}
fn i16_at(d: &[u8], i: usize) -> i16 {
    i16::from_le_bytes([d[i], d[i + 1]])
}
fn u32_at(d: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])
}

fn check_len(d: &[u8], id: u8, expected: usize) -> Result<(), ParseError> {
    if d.len() < expected {
        Err(ParseError::TooShort {
            id,
            expected,
            got: d.len(),
        })
    } else {
        Ok(())
    }
}

fn block_index(b: u8) -> Result<u8, ParseError> {
    if (1..=MAX_EFFECTS).contains(&b) {
        Ok(b)
    } else {
        Err(ParseError::InvalidBlockIndex(b))
    }
}

fn effect_type(b: u8) -> Result<EffectType, ParseError> {
    EffectType::from_u8(b).ok_or(ParseError::InvalidEffectType(b))
}

fn write_out(buf: &mut [u8], bytes: &[u8]) -> Result<usize, BufferTooSmall> {
    let n = bytes.len();
    buf.get_mut(..n)
        .ok_or(BufferTooSmall { needed: n })?
        .copy_from_slice(bytes);
    Ok(n)
}

/// Duration value meaning "play until stopped" (PID spec).
///
/// 🔍 OpenFFBoard also treats a duration of 0 as infinite because some games
/// send 0; the effect engine does the same.
pub const DURATION_INFINITE: u16 = 0xFFFF;

/// Set Effect output report (ID [`report_id::SET_EFFECT`], 18 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetEffect {
    /// Effect block index, `1..=MAX_EFFECTS`.
    pub block_index: u8,
    /// Effect type.
    pub effect_type: EffectType,
    /// Duration in ms; [`DURATION_INFINITE`] (or 0, see there) = infinite.
    pub duration_ms: u16,
    /// Trigger repeat interval in ms (unused: no trigger buttons).
    pub trigger_repeat_ms: u16,
    /// Sample period in ms; 0 = device default (every update).
    pub sample_period_ms: u16,
    /// Start delay in ms.
    pub start_delay_ms: u16,
    /// Effect gain, `0..=255` (255 = 100 %).
    pub gain: u8,
    /// Trigger button (unused).
    pub trigger_button: u8,
    /// Axes Enable: X.
    pub axis_x_enable: bool,
    /// Direction Enable: when set, [`Self::direction`] is a polar angle.
    pub direction_enable: bool,
    /// Direction in hundredths of a degree, `0..=36000`.
    pub direction: u16,
    /// Type specific block offset (unused, device-managed pool).
    pub type_specific_block_offset: u16,
}

impl SetEffect {
    /// Report length including the report ID.
    pub const LEN: usize = 18;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::SET_EFFECT, Self::LEN)?;
        Ok(Self {
            block_index: block_index(d[1])?,
            effect_type: effect_type(d[2])?,
            duration_ms: u16_at(d, 3),
            trigger_repeat_ms: u16_at(d, 5),
            sample_period_ms: u16_at(d, 7),
            start_delay_ms: u16_at(d, 9),
            gain: d[11],
            trigger_button: d[12],
            axis_x_enable: d[13] & 0x01 != 0,
            direction_enable: d[13] & 0x02 != 0,
            direction: u16_at(d, 14),
            type_specific_block_offset: u16_at(d, 16),
        })
    }
}

/// Set Envelope output report (ID [`report_id::SET_ENVELOPE`], 14 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetEnvelope {
    /// Effect block index.
    pub block_index: u8,
    /// Attack level, `0..=32767`.
    pub attack_level: u16,
    /// Fade level, `0..=32767`.
    pub fade_level: u16,
    /// Attack time in ms.
    pub attack_time_ms: u32,
    /// Fade time in ms.
    pub fade_time_ms: u32,
}

impl SetEnvelope {
    /// Report length including the report ID.
    pub const LEN: usize = 14;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::SET_ENVELOPE, Self::LEN)?;
        Ok(Self {
            block_index: block_index(d[1])?,
            attack_level: u16_at(d, 2),
            fade_level: u16_at(d, 4),
            attack_time_ms: u32_at(d, 6),
            fade_time_ms: u32_at(d, 10),
        })
    }
}

/// Set Condition output report (ID [`report_id::SET_CONDITION`], 15 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetCondition {
    /// Effect block index.
    pub block_index: u8,
    /// Parameter block offset (axis index; 0 = X), 6 bits.
    pub parameter_block_offset: u8,
    /// Type specific block offset, 2 bits.
    pub type_specific_block_offset: u8,
    /// Center point offset, `±32767` (full metric range).
    pub cp_offset: i16,
    /// Coefficient for metric > center, `±32767`.
    pub positive_coefficient: i16,
    /// Coefficient for metric < center, `±32767`.
    pub negative_coefficient: i16,
    /// Max force for metric > center, `0..=32767`.
    pub positive_saturation: u16,
    /// Max force for metric < center, `0..=32767`.
    pub negative_saturation: u16,
    /// Dead band around the center, `0..=32767`.
    pub dead_band: u16,
}

impl SetCondition {
    /// Report length including the report ID.
    pub const LEN: usize = 15;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::SET_CONDITION, Self::LEN)?;
        Ok(Self {
            block_index: block_index(d[1])?,
            parameter_block_offset: d[2] & 0x3F,
            type_specific_block_offset: d[2] >> 6,
            cp_offset: i16_at(d, 3),
            positive_coefficient: i16_at(d, 5),
            negative_coefficient: i16_at(d, 7),
            positive_saturation: u16_at(d, 9),
            negative_saturation: u16_at(d, 11),
            dead_band: u16_at(d, 13),
        })
    }
}

/// Set Periodic output report (ID [`report_id::SET_PERIODIC`], 12 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetPeriodic {
    /// Effect block index.
    pub block_index: u8,
    /// Magnitude, `0..=32767`.
    pub magnitude: u16,
    /// Offset, `±32767`.
    pub offset: i16,
    /// Phase in hundredths of a degree, `0..=35999`.
    pub phase: u16,
    /// Period in ms, `1..=32767`.
    pub period_ms: u32,
}

impl SetPeriodic {
    /// Report length including the report ID.
    pub const LEN: usize = 12;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::SET_PERIODIC, Self::LEN)?;
        Ok(Self {
            block_index: block_index(d[1])?,
            magnitude: u16_at(d, 2),
            offset: i16_at(d, 4),
            phase: u16_at(d, 6),
            period_ms: u32_at(d, 8),
        })
    }
}

/// Set Constant Force output report (ID [`report_id::SET_CONSTANT_FORCE`], 4 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetConstantForce {
    /// Effect block index.
    pub block_index: u8,
    /// Magnitude, `±32767`.
    pub magnitude: i16,
}

impl SetConstantForce {
    /// Report length including the report ID.
    pub const LEN: usize = 4;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::SET_CONSTANT_FORCE, Self::LEN)?;
        Ok(Self {
            block_index: block_index(d[1])?,
            magnitude: i16_at(d, 2),
        })
    }
}

/// Set Ramp Force output report (ID [`report_id::SET_RAMP_FORCE`], 6 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SetRampForce {
    /// Effect block index.
    pub block_index: u8,
    /// Level at the start of the effect, `±32767`.
    pub start: i16,
    /// Level at the end of the effect, `±32767`.
    pub end: i16,
}

impl SetRampForce {
    /// Report length including the report ID.
    pub const LEN: usize = 6;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::SET_RAMP_FORCE, Self::LEN)?;
        Ok(Self {
            block_index: block_index(d[1])?,
            start: i16_at(d, 2),
            end: i16_at(d, 4),
        })
    }
}

/// Effect operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectOp {
    /// Start the effect (restarts it if running).
    Start = 1,
    /// Stop all other effects, then start this one.
    StartSolo = 2,
    /// Stop the effect.
    Stop = 3,
}

/// Effect Operation output report (ID [`report_id::EFFECT_OPERATION`], 4 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectOperation {
    /// Effect block index.
    pub block_index: u8,
    /// Operation.
    pub op: EffectOp,
    /// Number of times to play the effect.
    ///
    /// 🔍 The PID spec leaves 0 open; we treat 0 like 1 and 255 as "loop
    /// until stopped" (DirectInput maps `INFINITE` iterations to 255).
    pub loop_count: u8,
}

impl EffectOperation {
    /// Report length including the report ID.
    pub const LEN: usize = 4;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::EFFECT_OPERATION, Self::LEN)?;
        let op = match d[2] {
            1 => EffectOp::Start,
            2 => EffectOp::StartSolo,
            3 => EffectOp::Stop,
            x => return Err(ParseError::InvalidOperation(x)),
        };
        Ok(Self {
            block_index: block_index(d[1])?,
            op,
            loop_count: d[3],
        })
    }
}

/// PID Block Free output report (ID [`report_id::BLOCK_FREE`], 2 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockFree {
    /// Effect block index to free.
    pub block_index: u8,
}

impl BlockFree {
    /// Report length including the report ID.
    pub const LEN: usize = 2;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::BLOCK_FREE, Self::LEN)?;
        Ok(Self {
            block_index: block_index(d[1])?,
        })
    }
}

/// PID Device Control output report (ID [`report_id::DEVICE_CONTROL`], 2 bytes).
///
/// The descriptor declares the six commands as 1-bit variable fields (as
/// OpenFFBoard does), so the payload is a bit mask; several commands may be
/// set at once. They are meant to be applied in bit order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceControl {
    /// Raw command bits.
    pub bits: u8,
}

impl DeviceControl {
    /// Report length including the report ID.
    pub const LEN: usize = 2;
    /// DC Enable Actuators.
    pub const ENABLE_ACTUATORS: u8 = 0x01;
    /// DC Disable Actuators.
    pub const DISABLE_ACTUATORS: u8 = 0x02;
    /// DC Stop All Effects.
    pub const STOP_ALL: u8 = 0x04;
    /// DC Device Reset.
    pub const RESET: u8 = 0x08;
    /// DC Device Pause.
    pub const PAUSE: u8 = 0x10;
    /// DC Device Continue.
    pub const CONTINUE: u8 = 0x20;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::DEVICE_CONTROL, Self::LEN)?;
        Ok(Self { bits: d[1] })
    }

    /// True if `flag` (one of the associated constants) is set.
    pub fn has(&self, flag: u8) -> bool {
        self.bits & flag != 0
    }
}

/// Device Gain output report (ID [`report_id::DEVICE_GAIN`], 2 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceGain {
    /// Device gain, `0..=255` (255 = 100 %).
    pub gain: u8,
}

impl DeviceGain {
    /// Report length including the report ID.
    pub const LEN: usize = 2;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::DEVICE_GAIN, Self::LEN)?;
        Ok(Self { gain: d[1] })
    }
}

/// Any PID output report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputReport {
    /// Set Effect.
    SetEffect(SetEffect),
    /// Set Envelope.
    SetEnvelope(SetEnvelope),
    /// Set Condition.
    SetCondition(SetCondition),
    /// Set Periodic.
    SetPeriodic(SetPeriodic),
    /// Set Constant Force.
    SetConstantForce(SetConstantForce),
    /// Set Ramp Force.
    SetRampForce(SetRampForce),
    /// Effect Operation.
    EffectOperation(EffectOperation),
    /// PID Block Free.
    BlockFree(BlockFree),
    /// PID Device Control.
    DeviceControl(DeviceControl),
    /// Device Gain.
    DeviceGain(DeviceGain),
}

impl OutputReport {
    /// Parse an output report from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        let id = *d.first().ok_or(ParseError::Empty)?;
        Ok(match id {
            report_id::SET_EFFECT => Self::SetEffect(SetEffect::parse(d)?),
            report_id::SET_ENVELOPE => Self::SetEnvelope(SetEnvelope::parse(d)?),
            report_id::SET_CONDITION => Self::SetCondition(SetCondition::parse(d)?),
            report_id::SET_PERIODIC => Self::SetPeriodic(SetPeriodic::parse(d)?),
            report_id::SET_CONSTANT_FORCE => Self::SetConstantForce(SetConstantForce::parse(d)?),
            report_id::SET_RAMP_FORCE => Self::SetRampForce(SetRampForce::parse(d)?),
            report_id::EFFECT_OPERATION => Self::EffectOperation(EffectOperation::parse(d)?),
            report_id::BLOCK_FREE => Self::BlockFree(BlockFree::parse(d)?),
            report_id::DEVICE_CONTROL => Self::DeviceControl(DeviceControl::parse(d)?),
            report_id::DEVICE_GAIN => Self::DeviceGain(DeviceGain::parse(d)?),
            other => return Err(ParseError::UnknownReportId(other)),
        })
    }

    /// Parse an output report whose ID was delivered separately from the
    /// payload (USB stacks that strip the ID byte).
    pub fn parse_with_id(id: u8, payload: &[u8]) -> Result<Self, ParseError> {
        let mut buf = [0u8; SetEffect::LEN];
        let n = payload.len().min(buf.len() - 1);
        buf[0] = id;
        buf[1..=n].copy_from_slice(&payload[..n]);
        Self::parse(&buf[..=n])
    }
}

/// Create New Effect SET_FEATURE report (ID [`report_id::CREATE_NEW_EFFECT`], 4 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreateNewEffect {
    /// Requested effect type.
    pub effect_type: EffectType,
    /// Byte count (only used for custom force effects, which we don't support).
    pub byte_count: u16,
}

impl CreateNewEffect {
    /// Report length including the report ID.
    pub const LEN: usize = 4;

    /// Parse from a buffer starting with the report ID.
    pub fn parse(d: &[u8]) -> Result<Self, ParseError> {
        check_len(d, report_id::CREATE_NEW_EFFECT, Self::LEN)?;
        if d[0] != report_id::CREATE_NEW_EFFECT {
            return Err(ParseError::UnknownReportId(d[0]));
        }
        Self::parse_payload(&d[1..])
    }

    /// Parse from a buffer *without* the report ID.
    pub fn parse_payload(p: &[u8]) -> Result<Self, ParseError> {
        check_len(p, report_id::CREATE_NEW_EFFECT, Self::LEN - 1)?;
        Ok(Self {
            effect_type: effect_type(p[0])?,
            byte_count: u16_at(p, 1) & 0x03FF,
        })
    }
}

/// Block Load Status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockLoadStatus {
    /// Effect was allocated.
    Success = 1,
    /// Effect pool is full.
    Full = 2,
    /// Request was invalid.
    Error = 3,
}

/// PID Block Load GET_FEATURE report (ID [`report_id::BLOCK_LOAD`], 5 bytes).
///
/// The host reads this right after a Create New Effect to learn the block
/// index of the new effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockLoad {
    /// Allocated effect block index (`1..=MAX_EFFECTS`; 0 on failure).
    pub block_index: u8,
    /// Load status.
    pub status: BlockLoadStatus,
    /// Remaining RAM pool.
    ///
    /// 🔍 Unit is device-defined; OpenFFBoard reports free slots ×
    /// `sizeof(FFB_Effect)`. We report free slots × [`POOL_BYTES_PER_EFFECT`].
    pub ram_pool_available: u16,
}

/// Nominal RAM cost of one effect slot, used to express pool sizes in bytes.
pub const POOL_BYTES_PER_EFFECT: u16 = 64;

impl BlockLoad {
    /// Report length including the report ID.
    pub const LEN: usize = 5;

    /// Serialise (with report ID) into `buf`; returns the number of bytes written.
    pub fn write(&self, buf: &mut [u8]) -> Result<usize, BufferTooSmall> {
        let r = self.ram_pool_available.to_le_bytes();
        write_out(
            buf,
            &[
                report_id::BLOCK_LOAD,
                self.block_index,
                self.status as u8,
                r[0],
                r[1],
            ],
        )
    }
}

/// PID Pool GET_FEATURE report (ID [`report_id::POOL`], 5 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PidPool {
    /// Total RAM pool size (see [`BlockLoad::ram_pool_available`] for units).
    pub ram_pool_size: u16,
    /// Max number of simultaneously playing effects.
    pub max_simultaneous_effects: u8,
    /// Device Managed Pool flag (we always manage the pool).
    pub device_managed_pool: bool,
    /// Shared Parameter Blocks flag.
    pub shared_parameter_blocks: bool,
}

impl PidPool {
    /// Report length including the report ID.
    pub const LEN: usize = 5;

    /// Serialise (with report ID) into `buf`; returns the number of bytes written.
    pub fn write(&self, buf: &mut [u8]) -> Result<usize, BufferTooSmall> {
        let s = self.ram_pool_size.to_le_bytes();
        let flags = self.device_managed_pool as u8 | (self.shared_parameter_blocks as u8) << 1;
        write_out(
            buf,
            &[
                report_id::POOL,
                s[0],
                s[1],
                self.max_simultaneous_effects,
                flags,
            ],
        )
    }
}

/// PID State INPUT report (ID [`report_id::PID_STATE`], 2 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PidState {
    /// Device is paused.
    pub device_paused: bool,
    /// Actuators are enabled.
    pub actuators_enabled: bool,
    /// Safety switch is engaged.
    pub safety_switch: bool,
    /// Actuators have power.
    pub actuator_power: bool,
    /// At least one effect is playing.
    pub effect_playing: bool,
}

impl PidState {
    /// Report length including the report ID.
    pub const LEN: usize = 2;

    /// Status bits as sent on the wire.
    pub fn bits(&self) -> u8 {
        self.device_paused as u8
            | (self.actuators_enabled as u8) << 1
            | (self.safety_switch as u8) << 2
            | (self.actuator_power as u8) << 3
            | (self.effect_playing as u8) << 4
    }

    /// Serialise (with report ID) into `buf`; returns the number of bytes written.
    pub fn write(&self, buf: &mut [u8]) -> Result<usize, BufferTooSmall> {
        write_out(buf, &[report_id::PID_STATE, self.bits()])
    }
}

/// Number of 16-bit axes in the gamepad report.
pub const NUM_AXES: usize = 8;
/// Number of buttons in the gamepad report.
pub const NUM_BUTTONS: usize = 64;

/// Gamepad / wheel INPUT report (ID [`report_id::GAMEPAD`], 25 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GamepadReport {
    /// Buttons 1..=64; bit 0 = button 1.
    pub buttons: u64,
    /// Axes in order X (steering), Y, Z, Rx, Ry, Rz, Dial, Slider; `±32767`.
    /// Axes 1..=7 are spare (pedals, handbrake from CAN extensions).
    pub axes: [i16; NUM_AXES],
}

impl GamepadReport {
    /// Report length including the report ID.
    pub const LEN: usize = 1 + 8 + 2 * NUM_AXES;

    /// Set button `n` (0-based) pressed or released. Out-of-range is ignored.
    pub fn set_button(&mut self, n: usize, pressed: bool) {
        if n < NUM_BUTTONS {
            if pressed {
                self.buttons |= 1 << n;
            } else {
                self.buttons &= !(1 << n);
            }
        }
    }

    /// Serialise (with report ID) into `buf`; returns the number of bytes written.
    pub fn write(&self, buf: &mut [u8]) -> Result<usize, BufferTooSmall> {
        let out = buf
            .get_mut(..Self::LEN)
            .ok_or(BufferTooSmall { needed: Self::LEN })?;
        out[0] = report_id::GAMEPAD;
        out[1..9].copy_from_slice(&self.buttons.to_le_bytes());
        for (i, a) in self.axes.iter().enumerate() {
            // -32768 is outside the logical range; clamp it.
            let v = (*a).max(-32767);
            out[9 + 2 * i..11 + 2 * i].copy_from_slice(&v.to_le_bytes());
        }
        Ok(Self::LEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_effect_roundtrip() {
        let d = [
            1, 3, 4, 0xE8, 0x03, 0, 0, 5, 0, 10, 0, 200, 1, 0x03, 0x28, 0x23, 0, 0,
        ];
        let r = OutputReport::parse(&d).unwrap();
        let OutputReport::SetEffect(e) = r else {
            panic!("{r:?}")
        };
        assert_eq!(e.block_index, 3);
        assert_eq!(e.effect_type, EffectType::Sine);
        assert_eq!(e.duration_ms, 1000);
        assert_eq!(e.sample_period_ms, 5);
        assert_eq!(e.start_delay_ms, 10);
        assert_eq!(e.gain, 200);
        assert!(e.axis_x_enable && e.direction_enable);
        assert_eq!(e.direction, 9000);
    }

    #[test]
    fn rejects_bad_reports() {
        assert_eq!(OutputReport::parse(&[]), Err(ParseError::Empty));
        assert_eq!(
            OutputReport::parse(&[0x42, 0]),
            Err(ParseError::UnknownReportId(0x42))
        );
        assert_eq!(
            OutputReport::parse(&[5, 1, 0]),
            Err(ParseError::TooShort {
                id: 5,
                expected: 4,
                got: 3
            })
        );
        assert_eq!(
            OutputReport::parse(&[5, 0, 0, 0]),
            Err(ParseError::InvalidBlockIndex(0))
        );
        assert_eq!(
            OutputReport::parse(&[5, MAX_EFFECTS + 1, 0, 0]),
            Err(ParseError::InvalidBlockIndex(MAX_EFFECTS + 1))
        );
        assert_eq!(
            OutputReport::parse(&[0x0A, 1, 4, 0]),
            Err(ParseError::InvalidOperation(4))
        );
        assert_eq!(
            CreateNewEffect::parse(&[0x11, 12, 0, 0]),
            Err(ParseError::InvalidEffectType(12))
        );
    }

    #[test]
    fn parse_all_output_reports() {
        let env = OutputReport::parse(&[2, 1, 0x10, 0, 0x20, 0, 100, 0, 0, 0, 200, 0, 0, 0]);
        assert_eq!(
            env,
            Ok(OutputReport::SetEnvelope(SetEnvelope {
                block_index: 1,
                attack_level: 0x10,
                fade_level: 0x20,
                attack_time_ms: 100,
                fade_time_ms: 200
            }))
        );
        let cond = OutputReport::parse(&[
            3, 2, 0x40, 0x00, 0x80, 0xFF, 0x7F, 0x01, 0x80, 0xFF, 0x7F, 0x00, 0x10, 5, 0,
        ]);
        assert_eq!(
            cond,
            Ok(OutputReport::SetCondition(SetCondition {
                block_index: 2,
                parameter_block_offset: 0,
                type_specific_block_offset: 1,
                cp_offset: -32768,
                positive_coefficient: 32767,
                negative_coefficient: -32767,
                positive_saturation: 32767,
                negative_saturation: 0x1000,
                dead_band: 5
            }))
        );
        let per = OutputReport::parse(&[4, 1, 0xFF, 0x7F, 0x00, 0xC0, 0x50, 0x46, 100, 0, 0, 0]);
        assert_eq!(
            per,
            Ok(OutputReport::SetPeriodic(SetPeriodic {
                block_index: 1,
                magnitude: 32767,
                offset: -16384,
                phase: 18000,
                period_ms: 100
            }))
        );
        assert_eq!(
            OutputReport::parse(&[5, 1, 0x01, 0x80]),
            Ok(OutputReport::SetConstantForce(SetConstantForce {
                block_index: 1,
                magnitude: -32767
            }))
        );
        assert_eq!(
            OutputReport::parse(&[6, 1, 0x00, 0x80, 0xFF, 0x7F]),
            Ok(OutputReport::SetRampForce(SetRampForce {
                block_index: 1,
                start: -32768,
                end: 32767
            }))
        );
        assert_eq!(
            OutputReport::parse(&[0x0A, 7, 2, 255]),
            Ok(OutputReport::EffectOperation(EffectOperation {
                block_index: 7,
                op: EffectOp::StartSolo,
                loop_count: 255
            }))
        );
        assert_eq!(
            OutputReport::parse(&[0x0B, 40]),
            Ok(OutputReport::BlockFree(BlockFree { block_index: 40 }))
        );
        let OutputReport::DeviceControl(dc) = OutputReport::parse(&[0x0C, 0x09]).unwrap() else {
            panic!()
        };
        assert!(dc.has(DeviceControl::ENABLE_ACTUATORS) && dc.has(DeviceControl::RESET));
        assert!(!dc.has(DeviceControl::PAUSE));
        assert_eq!(
            OutputReport::parse(&[0x0D, 128]),
            Ok(OutputReport::DeviceGain(DeviceGain { gain: 128 }))
        );
        assert_eq!(
            OutputReport::parse_with_id(0x0D, &[77]),
            Ok(OutputReport::DeviceGain(DeviceGain { gain: 77 }))
        );
    }

    #[test]
    fn create_new_effect() {
        let c = CreateNewEffect::parse(&[0x11, 8, 0xFF, 0xFF]).unwrap();
        assert_eq!(c.effect_type, EffectType::Spring);
        assert_eq!(c.byte_count, 0x3FF); // padding bits masked off
        assert_eq!(
            CreateNewEffect::parse_payload(&[1, 0, 0])
                .unwrap()
                .effect_type,
            EffectType::Constant
        );
    }

    #[test]
    fn serialise_feature_and_input() {
        let mut b = [0u8; 32];
        let bl = BlockLoad {
            block_index: 5,
            status: BlockLoadStatus::Success,
            ram_pool_available: 0x1234,
        };
        assert_eq!(bl.write(&mut b), Ok(5));
        assert_eq!(&b[..5], &[0x12, 5, 1, 0x34, 0x12]);
        assert_eq!(bl.write(&mut b[..4]), Err(BufferTooSmall { needed: 5 }));

        let pool = PidPool {
            ram_pool_size: 40 * 64,
            max_simultaneous_effects: 40,
            device_managed_pool: true,
            shared_parameter_blocks: false,
        };
        assert_eq!(pool.write(&mut b), Ok(5));
        assert_eq!(&b[..5], &[0x13, 0x00, 0x0A, 40, 0x01]);

        let st = PidState {
            actuators_enabled: true,
            actuator_power: true,
            effect_playing: true,
            ..Default::default()
        };
        assert_eq!(st.write(&mut b), Ok(2));
        assert_eq!(&b[..2], &[2, 0b1_1010]);

        let mut g = GamepadReport::default();
        g.set_button(0, true);
        g.set_button(63, true);
        g.set_button(64, true); // ignored
        g.axes[0] = -32768;
        g.axes[7] = 0x1234;
        assert_eq!(g.write(&mut b), Ok(25));
        assert_eq!(b[0], 1);
        assert_eq!(&b[1..9], &(1u64 | 1 << 63).to_le_bytes());
        assert_eq!(&b[9..11], &(-32767i16).to_le_bytes());
        assert_eq!(&b[23..25], &[0x34, 0x12]);
    }
}
