//! Versioned flash format for [`Settings`].
//!
//! Layout (little-endian):
//!
//! | offset | size | field                                          |
//! |--------|------|------------------------------------------------|
//! | 0      | 4    | magic `b"FFWS"`                                |
//! | 4      | 2    | settings layout version ([`SETTINGS_VERSION`]) |
//! | 6      | 2    | payload length `n`                             |
//! | 8      | 4    | CRC-32 (IEEE) over bytes 4..8 and the payload  |
//! | 12     | n    | postcard-encoded settings of that version      |
//!
//! Older versions are upgraded by [`migrate`]. Anything that fails (bad
//! magic/CRC, unknown or newer version, undecodable or out-of-range values)
//! returns an error and the firmware should fall back to
//! [`Settings::default`].
//!
//! When changing [`Settings`]: copy the old struct into a `v<N>` module,
//! bump [`SETTINGS_VERSION`] and add an arm to [`migrate`].

use serde::Serialize;

use crate::params::ParamError;
use crate::settings::{Settings, SETTINGS_VERSION};

/// Magic at the start of a settings record.
pub const MAGIC: [u8; 4] = *b"FFWS";
/// Header size in bytes.
pub const HEADER_LEN: usize = 12;
/// Buffer size that always fits an encoded [`Settings`] record.
pub const MAX_ENCODED_LEN: usize = 512;

/// Settings storage errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StorageError {
    /// Output buffer too small.
    BufferTooSmall,
    /// Input shorter than the header or the declared payload.
    Truncated,
    /// No settings record (erased flash or foreign data).
    BadMagic,
    /// CRC mismatch.
    BadCrc,
    /// Version not known to this firmware (e.g. written by a newer one).
    UnknownVersion(u16),
    /// Payload could not be (de)serialized.
    Postcard,
    /// Decoded settings fail [`Settings::validate`].
    Invalid(ParamError),
}

impl core::fmt::Display for StorageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BufferTooSmall => f.write_str("buffer too small"),
            Self::Truncated => f.write_str("truncated settings record"),
            Self::BadMagic => f.write_str("no settings record"),
            Self::BadCrc => f.write_str("settings CRC mismatch"),
            Self::UnknownVersion(v) => write!(f, "unknown settings version {v}"),
            Self::Postcard => f.write_str("settings payload (de)serialization failed"),
            Self::Invalid(e) => write!(f, "invalid settings: {e}"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for StorageError {}

/// CRC-32/ISO-HDLC (the common "CRC32", as used by zlib/Ethernet).
pub fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xFFFF_FFFF, data) ^ 0xFFFF_FFFF
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

fn record_crc(version_len: &[u8], payload: &[u8]) -> u32 {
    crc32_update(crc32_update(0xFFFF_FFFF, version_len), payload) ^ 0xFFFF_FFFF
}

/// Encode any serializable payload as a record of `version`.
fn encode_versioned<T: Serialize>(
    version: u16,
    value: &T,
    out: &mut [u8],
) -> Result<usize, StorageError> {
    if out.len() < HEADER_LEN {
        return Err(StorageError::BufferTooSmall);
    }
    let (header, body) = out.split_at_mut(HEADER_LEN);
    let n = postcard::to_slice(value, body)
        .map_err(|_| StorageError::BufferTooSmall)?
        .len();
    let len = u16::try_from(n).map_err(|_| StorageError::BufferTooSmall)?;
    header[0..4].copy_from_slice(&MAGIC);
    header[4..6].copy_from_slice(&version.to_le_bytes());
    header[6..8].copy_from_slice(&len.to_le_bytes());
    let crc = record_crc(&header[4..8], &body[..n]);
    header[8..12].copy_from_slice(&crc.to_le_bytes());
    Ok(HEADER_LEN + n)
}

/// Encode `settings` (current version) into `out`; returns bytes written.
/// [`MAX_ENCODED_LEN`] bytes are always enough.
pub fn encode_settings(settings: &Settings, out: &mut [u8]) -> Result<usize, StorageError> {
    encode_versioned(SETTINGS_VERSION, settings, out)
}

/// Decode a settings record, migrating older versions with [`migrate`].
/// Trailing bytes after the record are ignored.
pub fn decode_settings(bytes: &[u8]) -> Result<Settings, StorageError> {
    decode_settings_with(bytes, migrate)
}

/// [`decode_settings`] with a custom migration function, which receives the
/// record version and its (CRC-checked) payload.
pub fn decode_settings_with(
    bytes: &[u8],
    migrate: impl FnOnce(u16, &[u8]) -> Result<Settings, StorageError>,
) -> Result<Settings, StorageError> {
    if bytes.len() < HEADER_LEN {
        return Err(StorageError::Truncated);
    }
    if bytes[0..4] != MAGIC {
        return Err(StorageError::BadMagic);
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    let len = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
    let crc = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    let payload = bytes
        .get(HEADER_LEN..HEADER_LEN + len)
        .ok_or(StorageError::Truncated)?;
    if record_crc(&bytes[4..8], payload) != crc {
        return Err(StorageError::BadCrc);
    }
    let settings = migrate(version, payload)?;
    settings.validate().map_err(StorageError::Invalid)?;
    Ok(settings)
}

/// Turn a payload of `version` into current [`Settings`].
///
/// There are no older layouts yet, so only [`SETTINGS_VERSION`] is accepted.
/// Future arms look like
/// `0 => Ok(v0::Settings::decode(payload)?.into())`.
pub fn migrate(version: u16, payload: &[u8]) -> Result<Settings, StorageError> {
    match version {
        SETTINGS_VERSION => from_payload(payload),
        v => Err(StorageError::UnknownVersion(v)),
    }
}

/// Decode a postcard payload that must be consumed exactly.
pub fn from_payload<'a, T: serde::Deserialize<'a>>(payload: &'a [u8]) -> Result<T, StorageError> {
    match postcard::take_from_bytes(payload) {
        Ok((v, [])) => Ok(v),
        _ => Err(StorageError::Postcard),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::params::{ParamId, ParamValue};
    use serde::Deserialize;

    #[test]
    fn crc_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    fn sample() -> Settings {
        let mut s = Settings::default();
        s.set(ParamId::RotationRange, ParamValue::F32(1080.0))
            .unwrap();
        s.set(ParamId::MotorCalibrated, ParamValue::Bool(true))
            .unwrap();
        s.set(ParamId::MotorEncoderOffset, ParamValue::F32(-1.25))
            .unwrap();
        s
    }

    #[test]
    fn round_trip() {
        let s = sample();
        let mut buf = [0xFFu8; MAX_ENCODED_LEN];
        let n = encode_settings(&s, &mut buf).unwrap();
        assert!(n > HEADER_LEN && n <= MAX_ENCODED_LEN);
        // Trailing erased flash is ignored.
        assert_eq!(decode_settings(&buf), Ok(s));
        assert_eq!(decode_settings(&buf[..n]), Ok(s));
        assert_eq!(decode_settings(&buf[..n - 1]), Err(StorageError::Truncated));
    }

    #[test]
    fn buffer_too_small() {
        let mut buf = [0u8; 20];
        assert_eq!(
            encode_settings(&Settings::default(), &mut buf),
            Err(StorageError::BufferTooSmall)
        );
    }

    #[test]
    fn corruption_is_detected() {
        let mut buf = [0u8; MAX_ENCODED_LEN];
        let n = encode_settings(&sample(), &mut buf).unwrap();
        // Flip each bit of the record after the magic → always rejected.
        for i in 4..n {
            for bit in 0..8 {
                let mut b = buf;
                b[i] ^= 1 << bit;
                assert!(decode_settings(&b[..n]).is_err(), "byte {i} bit {bit}");
            }
        }
        let mut b = buf;
        b[HEADER_LEN] ^= 0x01;
        assert_eq!(decode_settings(&b), Err(StorageError::BadCrc));
        assert_eq!(
            decode_settings(&[0xFF; MAX_ENCODED_LEN]),
            Err(StorageError::BadMagic)
        );
        assert_eq!(decode_settings(&[0; 4]), Err(StorageError::Truncated));
    }

    #[test]
    fn unknown_version_rejected() {
        let mut buf = [0u8; MAX_ENCODED_LEN];
        encode_versioned(SETTINGS_VERSION + 1, &Settings::default(), &mut buf).unwrap();
        assert_eq!(
            decode_settings(&buf),
            Err(StorageError::UnknownVersion(SETTINGS_VERSION + 1))
        );
    }

    #[test]
    fn out_of_range_values_rejected() {
        let mut s = Settings::default();
        s.wheel.rotation_range_deg = 10.0; // bypass set() validation
        let mut buf = [0u8; MAX_ENCODED_LEN];
        encode_settings(&s, &mut buf).unwrap();
        assert_eq!(
            decode_settings(&buf),
            Err(StorageError::Invalid(ParamError::OutOfRange(
                ParamId::RotationRange
            )))
        );
    }

    /// A pretend older layout, to exercise the migration path.
    #[derive(Serialize, Deserialize)]
    struct SettingsV0 {
        pole_pairs: u8,
        rotation_range_deg: f32,
        max_torque_nm: f32,
    }

    impl From<SettingsV0> for Settings {
        fn from(v0: SettingsV0) -> Self {
            let mut s = Settings::default();
            s.motor.pole_pairs = v0.pole_pairs;
            s.wheel.rotation_range_deg = v0.rotation_range_deg;
            s.wheel.max_torque_nm = v0.max_torque_nm;
            s
        }
    }

    fn migrate_with_v0(version: u16, payload: &[u8]) -> Result<Settings, StorageError> {
        match version {
            0 => Ok(from_payload::<SettingsV0>(payload)?.into()),
            v => migrate(v, payload),
        }
    }

    #[test]
    fn migration_from_v0() {
        let v0 = SettingsV0 {
            pole_pairs: 7,
            rotation_range_deg: 540.0,
            max_torque_nm: 12.0,
        };
        let mut buf = [0u8; MAX_ENCODED_LEN];
        encode_versioned(0, &v0, &mut buf).unwrap();

        // The production migrator does not know v0.
        assert_eq!(decode_settings(&buf), Err(StorageError::UnknownVersion(0)));

        let s = decode_settings_with(&buf, migrate_with_v0).unwrap();
        assert_eq!(s.motor.pole_pairs, 7);
        assert_eq!(s.wheel.rotation_range_deg, 540.0);
        assert_eq!(s.wheel.max_torque_nm, 12.0);
        assert_eq!(s.ffb, Settings::default().ffb);

        // Re-saving writes the current version, which decodes without migration.
        let n = encode_settings(&s, &mut buf).unwrap();
        assert_eq!(decode_settings(&buf[..n]), Ok(s));

        // Current-version records still pass through the custom migrator.
        assert_eq!(decode_settings_with(&buf[..n], migrate_with_v0), Ok(s));
    }
}
