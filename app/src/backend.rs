//! Transport-independent request path: a real USB device or the in-process
//! demo device, both reached through the same typed `call::<Endpoint>`.

use std::sync::{Arc, Mutex};

use anyhow::{anyhow, bail, Result};
use ffwheel_tools::device::Device;
use postcard_rpc::header::{VarHeader, VarKey, VarSeq};
use postcard_rpc::postcard_schema::Schema;
use postcard_rpc::standard_icd::ERROR_KEY;
use postcard_rpc::Endpoint;
use protocol::WireError;
use serde::{de::DeserializeOwned, Serialize};

use crate::demo::FakeDevice;

/// Frame buffer size for the demo path (same as the firmware's).
const FRAME: usize = 1024;

/// Where requests go.
pub enum Backend {
    /// A real device over the vendor bulk interface.
    Usb(Device),
    /// The simulated in-process device (`--demo`).
    Demo(Arc<Mutex<FakeDevice>>),
}

impl Backend {
    /// Send a request and wait for the response.
    pub async fn call<E: Endpoint>(&self, req: &E::Request) -> Result<E::Response>
    where
        E::Request: Serialize + Schema,
        E::Response: DeserializeOwned + Schema,
    {
        match self {
            Self::Usb(dev) => dev.call::<E>(req).await,
            Self::Demo(fake) => {
                let mut fake = fake.lock().map_err(|_| anyhow!("demo device poisoned"))?;
                demo_call::<E>(&mut *fake, req)
            }
        }
    }

    /// Short label for the UI.
    pub fn is_demo(&self) -> bool {
        matches!(self, Self::Demo(_))
    }
}

/// Run one request through the firmware's real dispatcher
/// ([`protocol::server::dispatch`]), encoding and decoding exactly as on the
/// wire. Keeps the demo honest about message encoding.
pub fn demo_call<E: Endpoint>(
    handler: &mut impl protocol::server::Handler,
    req: &E::Request,
) -> Result<E::Response>
where
    E::Request: Serialize,
    E::Response: DeserializeOwned,
{
    let mut frame = [0u8; FRAME];
    let hdr = VarHeader {
        key: VarKey::Key8(E::REQ_KEY),
        seq_no: VarSeq::Seq2(1),
    };
    let (used, rest) = hdr
        .write_to_slice(&mut frame)
        .ok_or_else(|| anyhow!("header encode"))?;
    let hlen = used.len();
    let blen = postcard::to_slice(req, rest)?.len();
    let mut out = [0u8; FRAME];
    let n = protocol::server::dispatch(handler, &frame[..hlen + blen], &mut out)
        .ok_or_else(|| anyhow!("{}: no response", E::PATH))?;
    let (rhdr, body) =
        VarHeader::take_from_slice(&out[..n]).ok_or_else(|| anyhow!("bad response header"))?;
    if rhdr.key == VarKey::Key8(E::RESP_KEY) {
        Ok(postcard::from_bytes(body)?)
    } else if rhdr.key == VarKey::Key8(ERROR_KEY) {
        let e: WireError = postcard::from_bytes(body)?;
        bail!("{}: device error: {e:?}", E::PATH)
    } else {
        bail!("{}: unexpected response key", E::PATH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::*;

    #[test]
    fn demo_round_trips_through_dispatcher() {
        let mut fake = FakeDevice::new();
        let info = demo_call::<GetDeviceInfo>(&mut fake, &()).unwrap();
        assert_eq!(info.protocol, PROTOCOL_VERSION);
        let mut s = demo_call::<GetSettings>(&mut fake, &()).unwrap();
        s.wheel.rotation_range_deg = 540.0;
        demo_call::<SetSettings>(&mut fake, &s).unwrap().unwrap();
        let back = demo_call::<GetSettings>(&mut fake, &()).unwrap();
        assert_eq!(back.wheel.rotation_range_deg, 540.0);
        s.wheel.rotation_range_deg = 10.0;
        assert_eq!(
            demo_call::<SetSettings>(&mut fake, &s).unwrap(),
            Err(ParamError::OutOfRange(ParamId::RotationRange))
        );
    }
}
