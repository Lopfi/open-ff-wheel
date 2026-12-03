//! Host ⇄ device configuration and telemetry protocol.
//!
//! Shared by the firmware (`no_std`, no alloc) and the host tools/app (enable
//! the `std` feature). Contents:
//!
//! - [`icd`]: the `postcard-rpc` interface — endpoints, topics and their
//!   message types.
//! - [`settings`]: the persisted/wire [`Settings`] struct and defaults.
//! - [`params`]: per-field access by [`ParamId`] with range validation.
//! - [`storage`]: versioned, CRC-protected flash format for [`Settings`].
//! - [`scope`]: scope channel selection and sample batches.
//! - [`version`]: protocol version and compatibility check.
#![cfg_attr(not(feature = "std"), no_std)]
#![deny(missing_docs)]

pub mod icd;
pub mod params;
pub mod scope;
pub mod server;
pub mod settings;
pub mod storage;
pub mod version;

pub use icd::*;
pub use params::{ParamError, ParamId, ParamKind, ParamValue};
pub use scope::{ScopeBatch, ScopeChannel, ScopeConfig};
pub use settings::Settings;
pub use storage::{decode_settings, encode_settings, StorageError};
pub use version::{check_compatibility, ProtocolVersion, PROTOCOL_VERSION};

/// Re-export so users of the ICD don't need a direct dependency.
pub use postcard_rpc;

/// USB identifiers for the vendor (postcard-rpc) interface.
pub mod usb {
    /// USB vendor ID.
    ///
    /// ⚠️ PLACEHOLDER: pid.codes test VID. Decision D5 (own VID/PID) is open;
    /// never ship hardware with this ID.
    pub const VID: u16 = 0x1209;
    /// USB product ID.
    ///
    /// ⚠️ PLACEHOLDER: pid.codes test PID 0x0001 (see [`VID`]).
    pub const PID: u16 = 0x0001;
    /// Interface class of the vendor bulk interface (vendor specific).
    pub const VENDOR_INTERFACE_CLASS: u8 = 0xFF;
}
