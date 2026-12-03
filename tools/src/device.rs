//! Thin wrapper around the postcard-rpc host client.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use postcard_rpc::header::VarSeqKind;
use postcard_rpc::host_client::{HostClient, MultiSubscription};
use postcard_rpc::{Endpoint, Topic};
use protocol::{check_compatibility, usb, DeviceInfo, WireError, ERROR_PATH, PROTOCOL_VERSION};

/// A device found on the bus (not yet opened).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundDevice {
    /// USB serial number string, if the device reports one.
    pub serial: Option<String>,
    /// USB product string, if the device reports one.
    pub product: Option<String>,
    /// Bus number.
    pub bus: u8,
    /// Device address on the bus.
    pub address: u8,
}

impl std::fmt::Display for FoundDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} (serial {}, bus {} addr {})",
            self.product.as_deref().unwrap_or("Open-FF-Wheel"),
            self.serial.as_deref().unwrap_or("?"),
            self.bus,
            self.address
        )
    }
}

/// List all attached devices matching the protocol VID/PID.
pub fn list_devices() -> Result<Vec<FoundDevice>> {
    Ok(nusb::list_devices()
        .context("enumerating USB devices")?
        .filter(|d| d.vendor_id() == usb::VID && d.product_id() == usb::PID)
        .map(|d| FoundDevice {
            serial: d.serial_number().map(str::to_owned),
            product: d.product_string().map(str::to_owned),
            bus: d.bus_number(),
            address: d.device_address(),
        })
        .collect())
}

/// A connected device.
pub struct Device {
    client: HostClient<WireError>,
    timeout: Duration,
}

impl Device {
    /// Connect to the first device matching VID/PID (and `serial`, if given).
    pub fn connect(serial: Option<&str>, timeout: Duration) -> Result<Self> {
        let client = HostClient::try_new_raw_nusb(
            |d| {
                d.vendor_id() == usb::VID
                    && d.product_id() == usb::PID
                    && serial.is_none_or(|s| d.serial_number() == Some(s))
            },
            ERROR_PATH,
            8,
            VarSeqKind::Seq2,
        )
        .map_err(|e| anyhow!("{e}"))
        .with_context(|| {
            format!(
                "no device found (VID {:04x} PID {:04x})",
                usb::VID,
                usb::PID
            )
        })?;
        Ok(Self { client, timeout })
    }

    /// Send a request and wait for the response.
    pub async fn call<E: Endpoint>(&self, req: &E::Request) -> Result<E::Response>
    where
        E::Request: serde::Serialize + postcard_rpc::postcard_schema::Schema,
        E::Response: serde::de::DeserializeOwned + postcard_rpc::postcard_schema::Schema,
    {
        match tokio::time::timeout(self.timeout, self.client.send_resp::<E>(req)).await {
            Err(_) => bail!("{}: timed out", E::PATH),
            Ok(Err(postcard_rpc::host_client::HostErr::Wire(e))) => {
                bail!("{}: device error: {e}", E::PATH)
            }
            Ok(Err(e)) => bail!("{}: {e}", E::PATH),
            Ok(Ok(r)) => Ok(r),
        }
    }

    /// Fetch device info and check protocol compatibility.
    pub async fn info_checked(&self) -> Result<DeviceInfo> {
        let info = self.call::<protocol::GetDeviceInfo>(&()).await?;
        check_compatibility(info.protocol, PROTOCOL_VERSION)?;
        Ok(info)
    }

    /// `true` once the USB connection has been closed (e.g. unplugged).
    pub fn is_closed(&self) -> bool {
        self.client.is_closed()
    }

    /// Resolves once the connection is closed.
    pub async fn wait_closed(&self) {
        self.client.wait_closed().await
    }

    /// Close the connection.
    pub fn close(&self) {
        self.client.close();
    }

    /// Subscribe to a device → host topic.
    pub async fn subscribe<T: Topic>(&self) -> Result<MultiSubscription<T::Message>>
    where
        T::Message: serde::de::DeserializeOwned,
    {
        self.client
            .subscribe_multi::<T>(64)
            .await
            .map_err(|_| anyhow!("connection closed"))
    }
}
