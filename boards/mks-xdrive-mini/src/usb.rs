//! USB composite device:
//! - interface 0: vendor bulk (WinUSB via MS OS 2.0) carrying postcard-rpc
//!   for the companion app / CLI;
//! - interface 1: HID wheel + PID force feedback (1 ms polling).
//!
//! Any completed transfer counts as host activity for the safety host
//! timeout.
//!
//! 🧪 Not yet enumerated on a real PC.

use embassy_futures::join::join;
use embassy_stm32::peripherals::USB_OTG_FS;
use embassy_stm32::usb::Driver;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::mutex::Mutex as AsyncMutex;
use embassy_time::{Duration, Instant, Ticker};
use embassy_usb::class::hid::{self, HidReader, HidWriter, ReportId, RequestHandler};
use embassy_usb::control::OutResponse;
use embassy_usb::driver::{Endpoint, EndpointError, EndpointIn, EndpointOut};
use embassy_usb::{msos, Builder, UsbDevice};
use hid_pid::report_id;
use portable_atomic::{AtomicBool, Ordering};
use protocol::server::{dispatch, encode_topic};
use protocol::{ScopeTopic, StatusTopic};
use static_cell::StaticCell;

use crate::control::{host_activity, with_app};
use crate::rpc::RpcHandler;

/// USB driver type.
pub type UsbDriver = Driver<'static, USB_OTG_FS>;

const MAX_PACKET: u16 = 64;
const FRAME: usize = 1024;

/// Set by the RPC handler; the vendor task reboots after sending the reply.
pub static REBOOT_TO_DFU: AtomicBool = AtomicBool::new(false);

// --- vendor bulk ------------------------------------------------------------

/// Vendor bulk endpoints.
pub struct Vendor {
    rx: <UsbDriver as embassy_usb::driver::Driver<'static>>::EndpointOut,
    tx: <UsbDriver as embassy_usb::driver::Driver<'static>>::EndpointIn,
}

fn vendor(builder: &mut Builder<'static, UsbDriver>) -> Vendor {
    let mut function = builder.function(0xFF, 0, 0);
    function.msos_feature(msos::CompatibleIdFeatureDescriptor::new("WINUSB", ""));
    function.msos_feature(msos::RegistryPropertyFeatureDescriptor::new(
        "DeviceInterfaceGUIDs",
        msos::PropertyData::RegMultiSz(&["{7A9E2C41-3B7F-4E8A-9F1D-0FFB0E15A001}"]),
    ));
    let mut interface = function.interface();
    let mut alt = interface.alt_setting(protocol::usb::VENDOR_INTERFACE_CLASS, 0, 0, None);
    let rx = alt.endpoint_bulk_out(None, MAX_PACKET);
    let tx = alt.endpoint_bulk_in(None, MAX_PACKET);
    drop(function);
    Vendor { rx, tx }
}

/// Write one frame, terminated by a short (possibly zero-length) packet.
async fn write_frame<E: EndpointIn>(ep: &mut E, data: &[u8]) -> Result<(), EndpointError> {
    for chunk in data.chunks(MAX_PACKET as usize) {
        ep.write(chunk).await?;
    }
    if data.len().is_multiple_of(MAX_PACKET as usize) {
        ep.write(&[]).await?;
    }
    Ok(())
}

/// Read one frame (until a short packet). Oversized frames are truncated.
async fn read_frame<E: EndpointOut>(ep: &mut E, buf: &mut [u8]) -> Result<usize, EndpointError> {
    let mut n = 0;
    loop {
        let mut pkt = [0u8; MAX_PACKET as usize];
        let i = ep.read(&mut pkt).await?;
        let take = i.min(buf.len() - n);
        buf[n..n + take].copy_from_slice(&pkt[..take]);
        n += take;
        if i < MAX_PACKET as usize {
            return Ok(n);
        }
    }
}

type Tx = AsyncMutex<
    CriticalSectionRawMutex,
    <UsbDriver as embassy_usb::driver::Driver<'static>>::EndpointIn,
>;

/// Request/response loop plus topic streaming.
#[embassy_executor::task]
pub async fn vendor_task(v: Vendor, mut rpc: RpcHandler) {
    static TX: StaticCell<Tx> = StaticCell::new();
    let Vendor { mut rx, tx } = v;
    let tx: &'static Tx = TX.init(AsyncMutex::new(tx));

    let requests = async {
        let mut inbuf = [0u8; FRAME];
        let mut outbuf = [0u8; FRAME];
        loop {
            rx.wait_enabled().await;
            let Ok(n) = read_frame(&mut rx, &mut inbuf).await else {
                continue;
            };
            host_activity();
            if let Some(m) = dispatch(&mut rpc, &inbuf[..n], &mut outbuf) {
                let _ = write_frame(&mut *tx.lock().await, &outbuf[..m]).await;
            }
            if REBOOT_TO_DFU.load(Ordering::Relaxed) {
                embassy_time::Timer::after_millis(20).await;
                if with_app(|c| c.app.is_disarmed()).unwrap_or(true) {
                    crate::dfu::reboot_to_dfu();
                }
                REBOOT_TO_DFU.store(false, Ordering::Relaxed);
            }
        }
    };

    let topics = async {
        let mut buf = [0u8; FRAME];
        let mut seq: u32 = 0;
        let mut ticker = Ticker::every(Duration::from_millis(5));
        let mut n_tick: u32 = 0;
        loop {
            ticker.next().await;
            n_tick = n_tick.wrapping_add(1);
            // Status at 20 Hz.
            if n_tick.is_multiple_of(10) {
                if let Some(st) = with_app(|c| c.app.status()) {
                    if let Some(m) = encode_topic::<StatusTopic>(&st, seq, &mut buf) {
                        seq = seq.wrapping_add(1);
                        let _ = write_frame(&mut *tx.lock().await, &buf[..m]).await;
                    }
                }
            }
            // Scope batches as they fill (flush every 50 ms).
            while let Some(b) = with_app(|c| c.scope.take_batch(n_tick.is_multiple_of(10))).flatten() {
                if let Some(m) = encode_topic::<ScopeTopic>(&b, seq, &mut buf) {
                    seq = seq.wrapping_add(1);
                    let _ = write_frame(&mut *tx.lock().await, &buf[..m]).await;
                }
            }
        }
    };
    join(requests, topics).await;
}

// --- HID --------------------------------------------------------------------

/// Feature / GET_REPORT handling for the PID reports.
pub struct PidRequests;

impl RequestHandler for PidRequests {
    fn get_report(&mut self, id: ReportId, buf: &mut [u8]) -> Option<usize> {
        host_activity();
        with_app(|c| match id {
            ReportId::Feature(report_id::BLOCK_LOAD) => c.app.hid_block_load().write(buf).ok(),
            ReportId::Feature(report_id::POOL) => c.app.hid_pool().write(buf).ok(),
            ReportId::In(report_id::GAMEPAD) => c.app.gamepad_report().write(buf).ok(),
            ReportId::In(report_id::PID_STATE) => c.app.hid_pid_state().write(buf).ok(),
            _ => None,
        })
        .flatten()
    }

    fn set_report(&mut self, id: ReportId, data: &[u8]) -> OutResponse {
        host_activity();
        let now = Instant::now().as_micros();
        let ok = with_app(|c| match id {
            ReportId::Feature(report_id::CREATE_NEW_EFFECT) => {
                c.app.hid_create_effect(data);
                true
            }
            ReportId::Out(_) => c.app.hid_output(data, now),
            _ => false,
        })
        .unwrap_or(false);
        if ok {
            OutResponse::Accepted
        } else {
            OutResponse::Rejected
        }
    }
}

/// Input reports: gamepad every 1 ms, PID state when it changes.
#[embassy_executor::task]
pub async fn hid_in_task(mut w: HidWriter<'static, UsbDriver, 64>) {
    let mut buf = [0u8; 64];
    let mut last_state = [0u8; 8];
    loop {
        let (pad, state) = match with_app(|c| (c.app.gamepad_report(), c.app.hid_pid_state())) {
            Some(x) => x,
            None => {
                embassy_time::Timer::after_millis(10).await;
                continue;
            }
        };
        let mut sbuf = [0u8; 8];
        if let Ok(n) = state.write(&mut sbuf) {
            if sbuf[..n] != last_state[..n] {
                last_state = sbuf;
                if w.write(&sbuf[..n]).await.is_ok() {
                    host_activity();
                }
            }
        }
        if let Ok(n) = pad.write(&mut buf) {
            // Completes when the host polls (1 ms), which paces this loop.
            if w.write(&buf[..n]).await.is_ok() {
                host_activity();
            } else {
                embassy_time::Timer::after_millis(10).await;
            }
        }
    }
}

/// Output reports (effect parameters, operations, device control).
#[embassy_executor::task]
pub async fn hid_out_task(mut r: HidReader<'static, UsbDriver, 64>) {
    let mut buf = [0u8; 64];
    loop {
        match r.read(&mut buf).await {
            Ok(n) => {
                host_activity();
                let now = Instant::now().as_micros();
                with_app(|c| c.app.hid_output(&buf[..n], now));
            }
            Err(_) => embassy_time::Timer::after_millis(1).await,
        }
    }
}

/// Device task.
#[embassy_executor::task]
pub async fn usb_task(mut dev: UsbDevice<'static, UsbDriver>) {
    dev.run().await;
}

/// Everything `main` needs to spawn.
pub struct Usb {
    /// The device.
    pub device: UsbDevice<'static, UsbDriver>,
    /// Vendor endpoints.
    pub vendor: Vendor,
    /// HID IN.
    pub hid_in: HidWriter<'static, UsbDriver, 64>,
    /// HID OUT.
    pub hid_out: HidReader<'static, UsbDriver, 64>,
}

/// Build the composite device.
pub fn build(driver: UsbDriver, serial: &'static str) -> Usb {
    let mut cfg = embassy_usb::Config::new(protocol::usb::VID, protocol::usb::PID);
    cfg.manufacturer = Some("Open-FF-Wheel");
    cfg.product = Some("Open-FF-Wheel direct drive");
    cfg.serial_number = Some(serial);
    cfg.max_power = 100;
    cfg.max_packet_size_0 = 64;
    cfg.composite_with_iads = true;
    cfg.device_class = 0xEF;
    cfg.device_sub_class = 0x02;
    cfg.device_protocol = 0x01;

    static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static MSOS_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static CONTROL_BUF: StaticCell<[u8; 128]> = StaticCell::new();
    static HID_STATE: StaticCell<hid::State<'static>> = StaticCell::new();
    static HANDLER: StaticCell<PidRequests> = StaticCell::new();

    let mut builder = Builder::new(
        driver,
        cfg,
        CONFIG_DESC.init([0; 256]),
        BOS_DESC.init([0; 256]),
        MSOS_DESC.init([0; 256]),
        CONTROL_BUF.init([0; 128]),
    );
    builder.msos_descriptor(msos::windows_version::WIN8_1, 0);

    // Interface 0 must be the vendor interface (the host tools rely on it).
    let vendor = vendor(&mut builder);

    let hid_cfg = hid::Config {
        report_descriptor: hid_pid::REPORT_DESCRIPTOR,
        request_handler: Some(HANDLER.init(PidRequests)),
        poll_ms: 1,
        max_packet_size: 64,
        hid_subclass: hid::HidSubclass::No,
        hid_boot_protocol: hid::HidBootProtocol::None,
    };
    let rw = hid::HidReaderWriter::<_, 64, 64>::new(
        &mut builder,
        HID_STATE.init(hid::State::new()),
        hid_cfg,
    );
    let (hid_out, hid_in) = rw.split();

    Usb {
        device: builder.build(),
        vendor,
        hid_in,
        hid_out,
    }
}
