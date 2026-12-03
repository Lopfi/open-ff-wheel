//! Device-side request dispatcher, independent of any USB stack or executor.
//!
//! It speaks postcard-rpc's wire format (a `VarHeader` followed by a postcard
//! body) without using postcard-rpc's embassy server, so the firmware is not
//! tied to the embassy versions that server is built against. The board feeds
//! each complete frame received on the vendor bulk OUT endpoint into
//! [`dispatch`] and writes the returned bytes to the bulk IN endpoint.
//!
//! Responses use 8-byte keys and echo the request's sequence number; the
//! postcard-rpc host client accepts this because `VarKey` equality compares
//! keys of different lengths.

use crate::icd::*;
use crate::{ParamId, ParamValue, ScopeConfig, Settings};
use postcard_rpc::header::{VarHeader, VarKey, VarSeq};
use postcard_rpc::standard_icd::{WireError, ERROR_KEY};
use postcard_rpc::{Endpoint, Topic};
use serde::{Deserialize, Serialize};

/// Implemented by the firmware: one method per endpoint.
#[allow(missing_docs)]
pub trait Handler {
    fn device_info(&mut self) -> DeviceInfo;
    fn status(&mut self) -> Status;
    fn get_param(&mut self, id: ParamId) -> ParamValue;
    fn set_param(&mut self, req: SetParamRequest) -> SetParamResult;
    fn get_settings(&mut self) -> Settings;
    fn set_settings(&mut self, s: Settings) -> SetParamResult;
    fn save_settings(&mut self) -> CommandResult;
    fn load_defaults(&mut self) -> CommandResult;
    fn arm(&mut self) -> CommandResult;
    fn disarm(&mut self) -> CommandResult;
    fn clear_faults(&mut self) -> CommandResult;
    fn start_calibration(&mut self, kind: CalibrationKind) -> CommandResult;
    fn recenter(&mut self) -> CommandResult;
    /// Called for the DFU request. The firmware should send the response
    /// first and reboot afterwards.
    fn reboot_to_dfu(&mut self) -> CommandResult;
    fn read_fault_log(&mut self, req: FaultLogRequest) -> FaultLogPage;
    fn set_scope_config(&mut self, cfg: ScopeConfig) -> ScopeConfigResult;
    fn get_scope_config(&mut self) -> ScopeConfig;
}

/// Encode `header + body` into `out`, returning the length.
fn encode<T: Serialize + ?Sized>(
    key: postcard_rpc::Key,
    seq: VarSeq,
    body: &T,
    out: &mut [u8],
) -> Option<usize> {
    let hdr = VarHeader {
        key: VarKey::Key8(key),
        seq_no: seq,
    };
    let (used, rest) = hdr.write_to_slice(out)?;
    let hlen = used.len();
    let blen = postcard::to_slice(body, rest).ok()?.len();
    Some(hlen + blen)
}

fn handle<E, H>(
    h: &mut H,
    seq: VarSeq,
    body: &[u8],
    out: &mut [u8],
    f: impl FnOnce(&mut H, E::Request) -> E::Response,
) -> Option<usize>
where
    E: Endpoint,
    E::Request: for<'de> Deserialize<'de>,
    E::Response: Serialize,
{
    match postcard::from_bytes::<E::Request>(body) {
        Ok(req) => {
            let resp = f(h, req);
            encode(E::RESP_KEY, seq, &resp, out)
        }
        Err(_) => encode(ERROR_KEY, seq, &WireError::DeserFailed, out),
    }
}

/// Handle one request frame. Returns the number of response bytes written
/// to `out`, or `None` if the frame was too short to carry a header (it is
/// then dropped silently) or `out` was too small.
pub fn dispatch<H: Handler>(h: &mut H, frame: &[u8], out: &mut [u8]) -> Option<usize> {
    let (hdr, body) = VarHeader::take_from_slice(frame)?;
    let seq = hdr.seq_no;
    let k = hdr.key;

    macro_rules! route {
        ($($ep:ty => $f:expr),* $(,)?) => {
            $(
                if k == VarKey::Key8(<$ep as Endpoint>::REQ_KEY) {
                    return handle::<$ep, H>(h, seq, body, out, $f);
                }
            )*
        };
    }
    route! {
        GetDeviceInfo => |h, ()| h.device_info(),
        GetStatus => |h, ()| h.status(),
        GetParam => |h, id| h.get_param(id),
        SetParam => |h, r| h.set_param(r),
        GetSettings => |h, ()| h.get_settings(),
        SetSettings => |h, s| h.set_settings(s),
        SaveSettings => |h, ()| h.save_settings(),
        LoadDefaults => |h, ()| h.load_defaults(),
        Arm => |h, ()| h.arm(),
        Disarm => |h, ()| h.disarm(),
        ClearFaults => |h, ()| h.clear_faults(),
        StartCalibration => |h, k| h.start_calibration(k),
        Recenter => |h, ()| h.recenter(),
        RebootToDfu => |h, ()| h.reboot_to_dfu(),
        ReadFaultLog => |h, r| h.read_fault_log(r),
        SetScopeConfig => |h, c| h.set_scope_config(c),
        GetScopeConfig => |h, ()| h.get_scope_config(),
    }
    encode(ERROR_KEY, seq, &WireError::UnknownKey, out)
}

/// Encode a topic message (device → host) with sequence number `seq`.
pub fn encode_topic<T>(msg: &T::Message, seq: u32, out: &mut [u8]) -> Option<usize>
where
    T: Topic,
    T::Message: Serialize,
{
    encode(T::TOPIC_KEY, VarSeq::Seq4(seq), msg, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::ScopeError;

    fn status() -> Status {
        Status {
            state: DeviceState::Idle,
            faults: FaultFlags::default(),
            armed: false,
            vbus_v: 24.0,
            fet_temp_c: 30.0,
            motor_temp_c: None,
            position_deg: 0.0,
            velocity_deg_s: 0.0,
            torque_nm: 0.0,
            iq_a: 0.0,
            uptime_ms: 1,
        }
    }

    #[derive(Default)]
    struct Fake {
        armed: bool,
        settings: Settings,
    }

    impl Handler for Fake {
        fn device_info(&mut self) -> DeviceInfo {
            DeviceInfo {
                firmware: FirmwareVersion {
                    major: 0,
                    minor: 1,
                    patch: 0,
                },
                protocol: crate::PROTOCOL_VERSION,
                settings_version: 1,
                board: Default::default(),
                serial: Default::default(),
            }
        }
        fn status(&mut self) -> Status {
            status()
        }
        fn get_param(&mut self, id: ParamId) -> ParamValue {
            self.settings.get(id)
        }
        fn set_param(&mut self, r: SetParamRequest) -> SetParamResult {
            self.settings.set(r.id, r.value)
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
            Ok(())
        }
        fn load_defaults(&mut self) -> CommandResult {
            Ok(())
        }
        fn arm(&mut self) -> CommandResult {
            self.armed = true;
            Ok(())
        }
        fn disarm(&mut self) -> CommandResult {
            self.armed = false;
            Ok(())
        }
        fn clear_faults(&mut self) -> CommandResult {
            Ok(())
        }
        fn start_calibration(&mut self, _: CalibrationKind) -> CommandResult {
            if self.armed {
                Err(CommandError::NotWhileArmed)
            } else {
                Ok(())
            }
        }
        fn recenter(&mut self) -> CommandResult {
            Ok(())
        }
        fn reboot_to_dfu(&mut self) -> CommandResult {
            Ok(())
        }
        fn read_fault_log(&mut self, r: FaultLogRequest) -> FaultLogPage {
            FaultLogPage {
                total: 0,
                start: r.start,
                entries: Default::default(),
            }
        }
        fn set_scope_config(&mut self, _: ScopeConfig) -> ScopeConfigResult {
            Err(ScopeError::RateTooHigh)
        }
        fn get_scope_config(&mut self) -> ScopeConfig {
            ScopeConfig::default()
        }
    }

    fn request<E: Endpoint>(req: &E::Request, seq: u16) -> ([u8; 1024], usize)
    where
        E::Request: Serialize,
    {
        let mut buf = [0u8; 1024];
        let n = encode(E::REQ_KEY, VarSeq::Seq2(seq), req, &mut buf).unwrap();
        (buf, n)
    }

    fn call<E: Endpoint>(h: &mut Fake, req: &E::Request) -> E::Response
    where
        E::Request: Serialize,
        E::Response: for<'de> Deserialize<'de>,
    {
        let (buf, n) = request::<E>(req, 42);
        let mut out = [0u8; 1024];
        let m = dispatch(h, &buf[..n], &mut out).unwrap();
        let (hdr, body) = VarHeader::take_from_slice(&out[..m]).unwrap();
        assert_eq!(hdr.key, VarKey::Key8(E::RESP_KEY));
        assert_eq!(hdr.seq_no, VarSeq::Seq2(42));
        postcard::from_bytes(body).unwrap()
    }

    #[test]
    fn round_trips_through_dispatch() {
        let mut h = Fake::default();
        assert_eq!(call::<Arm>(&mut h, &()), Ok(()));
        assert_eq!(
            call::<StartCalibration>(&mut h, &CalibrationKind::All),
            Err(CommandError::NotWhileArmed)
        );
        assert_eq!(call::<Disarm>(&mut h, &()), Ok(()));
        let id = ParamId::RotationRange;
        assert_eq!(
            call::<SetParam>(
                &mut h,
                &SetParamRequest {
                    id,
                    value: ParamValue::F32(540.0)
                }
            ),
            Ok(())
        );
        assert_eq!(call::<GetParam>(&mut h, &id), ParamValue::F32(540.0));
        let s = call::<GetSettings>(&mut h, &());
        assert_eq!(s.wheel.rotation_range_deg, 540.0);
    }

    #[test]
    fn unknown_key_and_bad_body_report_errors() {
        let mut h = Fake::default();
        let mut out = [0u8; 256];

        let (buf, n) = request::<GetStatus>(&(), 1);
        let mut bad = buf;
        bad[1] ^= 0xFF; // corrupt the key
        let m = dispatch(&mut h, &bad[..n], &mut out).unwrap();
        let (hdr, body) = VarHeader::take_from_slice(&out[..m]).unwrap();
        assert_eq!(hdr.key, VarKey::Key8(ERROR_KEY));
        assert!(matches!(
            postcard::from_bytes::<WireError>(body),
            Ok(WireError::UnknownKey)
        ));

        // SetParam with an empty body can't deserialize.
        let mut frame = [0u8; 16];
        let hdr = VarHeader {
            key: VarKey::Key8(SetParam::REQ_KEY),
            seq_no: VarSeq::Seq1(3),
        };
        let (used, _) = hdr.write_to_slice(&mut frame).unwrap();
        let hl = used.len();
        let m = dispatch(&mut h, &frame[..hl], &mut out).unwrap();
        let (hdr, body) = VarHeader::take_from_slice(&out[..m]).unwrap();
        assert_eq!(hdr.key, VarKey::Key8(ERROR_KEY));
        assert!(matches!(
            postcard::from_bytes::<WireError>(body),
            Ok(WireError::DeserFailed)
        ));

        assert_eq!(dispatch(&mut h, &[], &mut out), None);
    }

    #[test]
    fn topic_encoding() {
        let mut out = [0u8; 256];
        let n = encode_topic::<StatusTopic>(&status(), 7, &mut out).unwrap();
        let (hdr, body) = VarHeader::take_from_slice(&out[..n]).unwrap();
        assert_eq!(hdr.key, VarKey::Key8(StatusTopic::TOPIC_KEY));
        assert_eq!(postcard::from_bytes::<Status>(body).unwrap(), status());
    }
}
