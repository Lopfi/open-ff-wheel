//! Protocol versioning.
//!
//! Rules: bump **major** for any wire-incompatible change (changed/removed
//! message fields, reordered enum variants, changed endpoint paths). Bump
//! **minor** for additive changes (new endpoints/topics, new enum variants
//! appended at the end). A host requiring `x.y` works with any device
//! `x.z` where `z >= y`.

use postcard_schema::Schema;
use serde::{Deserialize, Serialize};

/// A `major.minor` protocol version.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Schema)]
pub struct ProtocolVersion {
    /// Incompatible changes.
    pub major: u16,
    /// Backwards-compatible additions.
    pub minor: u16,
}

/// The protocol version implemented by this crate.
pub const PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion { major: 1, minor: 0 };

/// Why a device is incompatible with the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Incompatibility {
    /// Major versions differ; nothing can be assumed about the wire format.
    MajorMismatch {
        /// Device version.
        device: ProtocolVersion,
        /// Version the host requires.
        required: ProtocolVersion,
    },
    /// Device is older than the minimum minor version the host needs.
    DeviceTooOld {
        /// Device version.
        device: ProtocolVersion,
        /// Version the host requires.
        required: ProtocolVersion,
    },
}

impl core::fmt::Display for Incompatibility {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::MajorMismatch { device, required } => write!(
                f,
                "protocol major mismatch: device {}.{}, host needs {}.{}",
                device.major, device.minor, required.major, required.minor
            ),
            Self::DeviceTooOld { device, required } => write!(
                f,
                "device protocol {}.{} too old, host needs ≥ {}.{} (update firmware)",
                device.major, device.minor, required.major, required.minor
            ),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for Incompatibility {}

/// Check that a device speaking `device` can serve a host that needs
/// `required`: majors must match and the device minor must be ≥ required.
pub fn check_compatibility(
    device: ProtocolVersion,
    required: ProtocolVersion,
) -> Result<(), Incompatibility> {
    if device.major != required.major {
        Err(Incompatibility::MajorMismatch { device, required })
    } else if device.minor < required.minor {
        Err(Incompatibility::DeviceTooOld { device, required })
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn v(major: u16, minor: u16) -> ProtocolVersion {
        ProtocolVersion { major, minor }
    }

    #[test]
    fn compatibility() {
        assert_eq!(check_compatibility(v(1, 0), v(1, 0)), Ok(()));
        assert_eq!(check_compatibility(v(1, 3), v(1, 2)), Ok(()));
        assert_eq!(
            check_compatibility(v(1, 1), v(1, 2)),
            Err(Incompatibility::DeviceTooOld {
                device: v(1, 1),
                required: v(1, 2)
            })
        );
        assert!(matches!(
            check_compatibility(v(2, 0), v(1, 0)),
            Err(Incompatibility::MajorMismatch { .. })
        ));
        assert!(matches!(
            check_compatibility(v(0, 9), v(1, 0)),
            Err(Incompatibility::MajorMismatch { .. })
        ));
        assert_eq!(
            check_compatibility(PROTOCOL_VERSION, PROTOCOL_VERSION),
            Ok(())
        );
    }
}
