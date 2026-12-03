//! The `postcard-rpc` interface: endpoints, topics and message types.
//!
//! Errors at the transport level (unknown key, undecodable request, …) use
//! postcard-rpc's standard `WireError` on [`ERROR_PATH`]. Application-level
//! failures are carried inside each response (`Result<_, _>` aliases below).
//!
//! All enums here are append-only on the wire (see [`crate::version`]).

use heapless::{String, Vec};
use postcard_rpc::{endpoints, topics, TopicDirection};
use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

pub use postcard_rpc::standard_icd::{WireError, ERROR_PATH};

use crate::params::{ParamError, ParamId, ParamValue};
use crate::scope::{ScopeBatch, ScopeConfig, ScopeError};
use crate::settings::Settings;
use crate::version::ProtocolVersion;

/// Max length of [`DeviceInfo::board`].
pub const BOARD_NAME_LEN: usize = 32;
/// Max length of [`DeviceInfo::serial`] (STM32 96-bit UID as hex = 24).
pub const SERIAL_LEN: usize = 24;
/// Max entries returned per [`FaultLogPage`].
pub const FAULT_LOG_PAGE_LEN: usize = 8;

/// Firmware semantic version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct FirmwareVersion {
    /// Major.
    pub major: u16,
    /// Minor.
    pub minor: u16,
    /// Patch.
    pub patch: u16,
}

/// Static device identification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct DeviceInfo {
    /// Firmware version.
    pub firmware: FirmwareVersion,
    /// Protocol version the firmware implements.
    pub protocol: ProtocolVersion,
    /// Storage layout version of [`Settings`] the firmware writes.
    pub settings_version: u16,
    /// Board name, e.g. `mks-xdrive-mini`.
    pub board: String<BOARD_NAME_LEN>,
    /// Unique serial (MCU UID as hex).
    pub serial: String<SERIAL_LEN>,
}

/// Top-level device state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum DeviceState {
    /// Starting up, peripherals not ready.
    Boot,
    /// Ready, motor output disabled.
    Idle,
    /// Running a calibration routine.
    Calibrating(CalibrationKind),
    /// Motor output enabled.
    Armed,
    /// Stopped because of a latched fault; see [`Status::faults`].
    Fault,
}

/// Fault bit set. Bits are append-only on the wire.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct FaultFlags(pub u32);

impl FaultFlags {
    /// Bus voltage above `safety.vbus_max_v`.
    pub const OVERVOLTAGE: u32 = 1 << 0;
    /// Bus voltage below `safety.vbus_min_v`.
    pub const UNDERVOLTAGE: u32 = 1 << 1;
    /// Phase current exceeded the hard limit.
    pub const OVERCURRENT: u32 = 1 << 2;
    /// FET temperature above `safety.fet_temp_max_c`.
    pub const FET_OVERTEMP: u32 = 1 << 3;
    /// Motor temperature above `safety.motor_temp_max_c`.
    pub const MOTOR_OVERTEMP: u32 = 1 << 4;
    /// Encoder error (missing signal, implausible jump).
    pub const ENCODER: u32 = 1 << 5;
    /// Gate driver reported a fault.
    pub const DRIVER: u32 = 1 << 6;
    /// Host stopped sending within `safety.host_timeout_ms`.
    pub const HOST_TIMEOUT: u32 = 1 << 7;
    /// Arm requested but the motor is not calibrated.
    pub const NOT_CALIBRATED: u32 = 1 << 8;
    /// A calibration routine failed.
    pub const CALIBRATION_FAILED: u32 = 1 << 9;
    /// Control loop overran its deadline.
    pub const LOOP_OVERRUN: u32 = 1 << 10;
    /// Stored settings were unreadable; defaults loaded.
    pub const SETTINGS_RESET: u32 = 1 << 11;
    /// Watchdog reset occurred.
    pub const WATCHDOG: u32 = 1 << 12;
    /// Emergency stop input asserted.
    pub const ESTOP: u32 = 1 << 13;
    /// Wheel velocity above the runaway limit.
    pub const VELOCITY_RUNAWAY: u32 = 1 << 14;

    /// Names of all defined bits, indexed by bit position.
    pub const NAMES: &'static [&'static str] = &[
        "overvoltage",
        "undervoltage",
        "overcurrent",
        "fet_overtemp",
        "motor_overtemp",
        "encoder",
        "driver",
        "host_timeout",
        "not_calibrated",
        "calibration_failed",
        "loop_overrun",
        "settings_reset",
        "watchdog",
        "estop",
        "velocity_runaway",
    ];

    /// No faults.
    pub const NONE: Self = Self(0);

    /// `true` if any bit in `mask` is set.
    pub const fn contains(self, mask: u32) -> bool {
        self.0 & mask != 0
    }

    /// `true` if no bit is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Names of the set bits (unknown bits are reported as `"unknown"`).
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        (0..32)
            .filter(move |b| self.0 & (1 << b) != 0)
            .map(|b| Self::NAMES.get(b).copied().unwrap_or("unknown"))
    }
}

/// Low-rate status (10–50 Hz) on [`StatusTopic`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct Status {
    /// State machine state.
    pub state: DeviceState,
    /// Active (latched) faults.
    pub faults: FaultFlags,
    /// Motor output enabled.
    pub armed: bool,
    /// Bus voltage (V).
    pub vbus_v: f32,
    /// FET temperature (°C).
    pub fet_temp_c: f32,
    /// Motor temperature (°C), if a sensor is fitted.
    pub motor_temp_c: Option<f32>,
    /// Wheel position relative to center (°).
    pub position_deg: f32,
    /// Wheel velocity (°/s).
    pub velocity_deg_s: f32,
    /// Torque command (N·m).
    pub torque_nm: f32,
    /// Measured q-axis current (A).
    pub iq_a: f32,
    /// Time since boot (ms).
    pub uptime_ms: u32,
}

/// Calibration routine to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum CalibrationKind {
    /// Phase resistance measurement.
    Resistance,
    /// Phase inductance measurement.
    Inductance,
    /// Encoder offset, direction and pole-pair check (motor turns!).
    Encoder,
    /// Resistance, inductance and encoder in sequence.
    All,
    /// Anticogging table (needs a calibrated encoder; the wheel must be free
    /// and turns one revolution each way, ≈ 3.5 min). Not part of `All`.
    /// The table is kept in RAM only (not persisted yet).
    Anticogging,
}

/// Why a command was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub enum CommandError {
    /// Must be disarmed first (e.g. flash write, calibration, DFU).
    NotWhileArmed,
    /// Active faults; clear them first.
    Faulted,
    /// Motor calibration required first.
    NotCalibrated,
    /// Another operation (e.g. calibration) is in progress.
    Busy,
    /// Flash erase/write failed.
    Flash,
    /// Not supported by this board/firmware.
    Unsupported,
}

impl core::fmt::Display for CommandError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NotWhileArmed => "not allowed while armed",
            Self::Faulted => "device has active faults",
            Self::NotCalibrated => "motor not calibrated",
            Self::Busy => "device busy",
            Self::Flash => "flash write failed",
            Self::Unsupported => "not supported",
        })
    }
}

#[cfg(feature = "std")]
impl std::error::Error for CommandError {}

/// Request for one parameter write.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct SetParamRequest {
    /// Parameter.
    pub id: ParamId,
    /// New value.
    pub value: ParamValue,
}

/// One fault log entry.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct FaultRecord {
    /// Boot counter when the fault happened.
    pub boot: u32,
    /// Uptime when the fault happened (ms).
    pub uptime_ms: u32,
    /// Fault bits that were raised.
    pub faults: FaultFlags,
    /// Bus voltage at the time (V).
    pub vbus_v: f32,
    /// FET temperature at the time (°C).
    pub fet_temp_c: f32,
}

/// Request one page of the fault log.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct FaultLogRequest {
    /// Index of the first entry to return; 0 is the newest.
    pub start: u16,
}

/// A page of the fault log, newest first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Schema)]
pub struct FaultLogPage {
    /// Total entries stored.
    pub total: u16,
    /// Index of `entries[0]`.
    pub start: u16,
    /// Up to [`FAULT_LOG_PAGE_LEN`] entries; empty past the end.
    pub entries: Vec<FaultRecord, FAULT_LOG_PAGE_LEN>,
}

/// Result of commands without a payload.
pub type CommandResult = Result<(), CommandError>;
/// Result of a parameter or settings write.
pub type SetParamResult = Result<(), ParamError>;
/// Result of a scope configuration change.
pub type ScopeConfigResult = Result<(), ScopeError>;

endpoints! {
    list = ENDPOINT_LIST;
    | EndpointTy            | RequestTy         | ResponseTy        | Path                  |
    | ----------            | ---------         | ----------        | ----                  |
    | GetDeviceInfo         | ()                | DeviceInfo        | "ffw/info"            |
    | GetStatus             | ()                | Status            | "ffw/status"          |
    | GetParam              | ParamId           | ParamValue        | "ffw/param/get"       |
    | SetParam              | SetParamRequest   | SetParamResult    | "ffw/param/set"       |
    | GetSettings           | ()                | Settings          | "ffw/settings/get"    |
    | SetSettings           | Settings          | SetParamResult    | "ffw/settings/set"    |
    | SaveSettings          | ()                | CommandResult     | "ffw/settings/save"   |
    | LoadDefaults          | ()                | CommandResult     | "ffw/settings/defaults" |
    | Arm                   | ()                | CommandResult     | "ffw/arm"             |
    | Disarm                | ()                | CommandResult     | "ffw/disarm"          |
    | ClearFaults           | ()                | CommandResult     | "ffw/faults/clear"    |
    | StartCalibration      | CalibrationKind   | CommandResult     | "ffw/calibrate"       |
    | Recenter              | ()                | CommandResult     | "ffw/recenter"        |
    | RebootToDfu           | ()                | CommandResult     | "ffw/dfu"             |
    | ReadFaultLog          | FaultLogRequest   | FaultLogPage      | "ffw/faults/log"      |
    | SetScopeConfig        | ScopeConfig       | ScopeConfigResult | "ffw/scope/set"       |
    | GetScopeConfig        | ()                | ScopeConfig       | "ffw/scope/get"       |
}

topics! {
    list = TOPICS_IN_LIST;
    direction = TopicDirection::ToServer;
    | TopicTy               | MessageTy         | Path                  |
    | -------               | ---------         | ----                  |
}

topics! {
    list = TOPICS_OUT_LIST;
    direction = TopicDirection::ToClient;
    | TopicTy               | MessageTy         | Path                  |
    | -------               | ---------         | ----                  |
    | StatusTopic           | Status            | "ffw/status/stream"   |
    | ScopeTopic            | ScopeBatch        | "ffw/scope/stream"    |
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::ScopeChannel;
    use core::fmt::Debug;
    use postcard_rpc::{Endpoint, Topic};
    use serde::de::DeserializeOwned;

    /// Buffer comfortably above the largest message; sizes are asserted below.
    const BUF: usize = 1024;

    fn round_trip<T: Serialize + DeserializeOwned + PartialEq + Debug>(v: &T) -> usize {
        let mut buf = [0u8; BUF];
        let bytes = postcard::to_slice(v, &mut buf).unwrap();
        let n = bytes.len();
        let back: T = postcard::from_bytes(bytes).unwrap();
        assert_eq!(&back, v);
        n
    }

    fn rt_req<E: Endpoint>(req: &E::Request, resp: &E::Response) -> usize
    where
        E::Request: Serialize + DeserializeOwned + PartialEq + Debug,
        E::Response: Serialize + DeserializeOwned + PartialEq + Debug,
    {
        round_trip(req).max(round_trip(resp))
    }

    fn rt_topic<T: Topic>(msg: &T::Message) -> usize
    where
        T::Message: Serialize + DeserializeOwned + PartialEq + Debug,
    {
        round_trip(msg)
    }

    fn info() -> DeviceInfo {
        DeviceInfo {
            firmware: FirmwareVersion {
                major: 0,
                minor: 1,
                patch: 0,
            },
            protocol: crate::PROTOCOL_VERSION,
            settings_version: crate::settings::SETTINGS_VERSION,
            board: String::try_from("mks-xdrive-mini").unwrap(),
            serial: String::try_from("0123456789ABCDEF01234567").unwrap(),
        }
    }

    fn status() -> Status {
        Status {
            state: DeviceState::Calibrating(CalibrationKind::Encoder),
            faults: FaultFlags(FaultFlags::OVERVOLTAGE | FaultFlags::ENCODER),
            armed: false,
            vbus_v: 36.5,
            fet_temp_c: 41.0,
            motor_temp_c: Some(30.0),
            position_deg: -123.4,
            velocity_deg_s: 50.0,
            torque_nm: 1.5,
            iq_a: 3.0,
            uptime_ms: 123_456,
        }
    }

    fn full_scope_batch() -> ScopeBatch {
        let ch = &ScopeChannel::ALL[..crate::scope::MAX_SCOPE_CHANNELS];
        let mut b = ScopeBatch::new(ch, u32::MAX, 20_000.0);
        let frame = [1.0f32; crate::scope::MAX_SCOPE_CHANNELS];
        while b.push_frame(&frame) {}
        b
    }

    #[test]
    fn all_messages_round_trip() {
        let s = Settings::default();
        let mut max = 0;
        let mut rec = |n: usize| max = max.max(n);
        rec(rt_req::<GetDeviceInfo>(&(), &info()));
        rec(rt_req::<GetStatus>(&(), &status()));
        for &id in ParamId::ALL {
            rec(rt_req::<GetParam>(&id, &s.get(id)));
        }
        rec(rt_req::<SetParam>(
            &SetParamRequest {
                id: ParamId::BrakeFullV,
                value: ParamValue::F32(54.0),
            },
            &Err(ParamError::OutOfRange(ParamId::BrakeFullV)),
        ));
        rec(rt_req::<GetSettings>(&(), &s));
        rec(rt_req::<SetSettings>(&s, &Ok(())));
        rec(rt_req::<SaveSettings>(&(), &Err(CommandError::Flash)));
        rec(rt_req::<LoadDefaults>(&(), &Ok(())));
        rec(rt_req::<Arm>(&(), &Err(CommandError::NotCalibrated)));
        rec(rt_req::<Disarm>(&(), &Ok(())));
        rec(rt_req::<ClearFaults>(&(), &Ok(())));
        for k in [
            CalibrationKind::Resistance,
            CalibrationKind::Inductance,
            CalibrationKind::Encoder,
            CalibrationKind::All,
        ] {
            rec(rt_req::<StartCalibration>(&k, &Err(CommandError::Busy)));
        }
        rec(rt_req::<Recenter>(&(), &Ok(())));
        rec(rt_req::<RebootToDfu>(
            &(),
            &Err(CommandError::NotWhileArmed),
        ));
        let rec_entry = FaultRecord {
            boot: 3,
            uptime_ms: 1000,
            faults: FaultFlags(FaultFlags::HOST_TIMEOUT),
            vbus_v: 24.0,
            fet_temp_c: 30.0,
        };
        let mut entries = Vec::new();
        while entries.push(rec_entry).is_ok() {}
        rec(rt_req::<ReadFaultLog>(
            &FaultLogRequest { start: 8 },
            &FaultLogPage {
                total: 20,
                start: 8,
                entries,
            },
        ));
        let cfg = ScopeConfig {
            channels: Vec::from_slice(&[ScopeChannel::Iq, ScopeChannel::FfbEndstop]).unwrap(),
            decimation: 4,
        };
        rec(rt_req::<SetScopeConfig>(
            &cfg,
            &Err(ScopeError::Unsupported(ScopeChannel::FetTemp)),
        ));
        rec(rt_req::<GetScopeConfig>(&(), &cfg));
        rec(rt_topic::<StatusTopic>(&status()));
        rec(rt_topic::<ScopeTopic>(&full_scope_batch()));

        // Largest message (full scope batch) plus postcard-rpc header (≤ 13
        // bytes) must fit the recommended 1024-byte device buffers.
        assert!(max + 16 <= 1024, "largest message {max} bytes");
    }

    #[test]
    fn status_without_motor_temp() {
        let s = Status {
            motor_temp_c: None,
            state: DeviceState::Idle,
            ..status()
        };
        round_trip(&s);
    }

    #[test]
    fn keys_unique() {
        let eps = ENDPOINT_LIST.endpoints;
        for (i, a) in eps.iter().enumerate() {
            for b in &eps[i + 1..] {
                assert_ne!(a.0, b.0, "duplicate path");
                assert_ne!(a.1, b.1, "duplicate request key {}", a.0);
            }
        }
        assert_ne!(StatusTopic::TOPIC_KEY, ScopeTopic::TOPIC_KEY);
    }

    #[test]
    fn fault_names() {
        let f = FaultFlags(FaultFlags::OVERCURRENT | FaultFlags::ESTOP | 1 << 31);
        let mut it = f.names();
        assert_eq!(it.next(), Some("overcurrent"));
        assert_eq!(it.next(), Some("estop"));
        assert_eq!(it.next(), Some("unknown"));
        assert_eq!(it.next(), None);
        assert_eq!(FaultFlags::NAMES.len(), 15);
        assert!(FaultFlags(FaultFlags::ESTOP).contains(1 << 13));
    }
}
