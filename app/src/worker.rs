//! Device I/O on a background thread with its own tokio runtime. The UI
//! sends [`Request`]s and drains [`Event`]s; it never blocks on the device.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ffwheel_tools::device::{list_devices, Device, FoundDevice};
use postcard_rpc::host_client::MultiSubRxError;
use protocol::*;
use tokio::sync::mpsc as tmpsc;
use tokio::task::JoinHandle;

use crate::backend::Backend;
use crate::demo::FakeDevice;

/// Demo simulation step (s); also the demo status rate (50 Hz).
const DEMO_TICK: Duration = Duration::from_millis(20);

/// Something the UI asks the worker to do.
#[derive(Clone, Debug)]
pub enum Request {
    /// List attached devices.
    Scan,
    /// Connect to a USB device (first match, or the one with this serial).
    Connect {
        /// Serial number filter.
        serial: Option<String>,
    },
    /// Connect to the in-process simulated device.
    ConnectDemo,
    /// Close the connection.
    Disconnect,
    /// A device operation (needs a connection).
    Op(Op),
}

/// Device operations.
#[derive(Clone, Debug)]
pub enum Op {
    /// Read all settings (answered by [`Event::Settings`]).
    GetSettings,
    /// Write all settings (RAM), then re-read them.
    SetSettings(Settings),
    /// Persist settings to flash.
    SaveSettings,
    /// Load defaults into RAM, then re-read them.
    LoadDefaults,
    /// Enable motor output.
    Arm,
    /// Disable motor output. Bypasses the request queue (E-STOP).
    Disarm,
    /// Clear latched faults.
    ClearFaults,
    /// Start a calibration routine.
    Calibrate(CalibrationKind),
    /// Set current position as center, then re-read settings.
    Recenter,
    /// Reboot to the DFU bootloader.
    RebootToDfu,
    /// Read one fault log page (answered by [`Event::FaultLog`]).
    ReadFaultLog(u16),
    /// Configure (or, with no channels, stop) the scope stream.
    SetScope(ScopeConfig),
}

/// Which operation an [`Event::Done`] refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    /// A read (settings, fault log).
    Read,
    /// [`Op::SetSettings`].
    Apply,
    /// [`Op::SaveSettings`].
    Save,
    /// [`Op::LoadDefaults`].
    Defaults,
    /// [`Op::Arm`].
    Arm,
    /// [`Op::Disarm`].
    Disarm,
    /// [`Op::ClearFaults`].
    ClearFaults,
    /// [`Op::Calibrate`].
    Calibrate(CalibrationKind),
    /// [`Op::Recenter`].
    Recenter,
    /// [`Op::RebootToDfu`].
    Dfu,
    /// [`Op::SetScope`].
    Scope,
}

impl Op {
    /// The label used in [`Event::Done`].
    pub fn kind(&self) -> OpKind {
        match self {
            Op::GetSettings | Op::ReadFaultLog(_) => OpKind::Read,
            Op::SetSettings(_) => OpKind::Apply,
            Op::SaveSettings => OpKind::Save,
            Op::LoadDefaults => OpKind::Defaults,
            Op::Arm => OpKind::Arm,
            Op::Disarm => OpKind::Disarm,
            Op::ClearFaults => OpKind::ClearFaults,
            Op::Calibrate(k) => OpKind::Calibrate(*k),
            Op::Recenter => OpKind::Recenter,
            Op::RebootToDfu => OpKind::Dfu,
            Op::SetScope(_) => OpKind::Scope,
        }
    }
}

/// Something the worker reports to the UI.
#[derive(Clone, Debug)]
pub enum Event {
    /// Result of [`Request::Scan`].
    Devices(Result<Vec<FoundDevice>, String>),
    /// Connected. `compat` is the protocol check; if it failed only
    /// [`Op::RebootToDfu`] should be offered.
    Connected {
        /// Device identification.
        info: DeviceInfo,
        /// Protocol compatibility.
        compat: Result<(), String>,
        /// Simulated device.
        demo: bool,
    },
    /// Connecting failed.
    ConnectFailed(String),
    /// Connection closed; `Some(reason)` if not requested by the user.
    Disconnected(Option<String>),
    /// Status topic message.
    Status(Status),
    /// Scope topic batch.
    Scope(Box<ScopeBatch>),
    /// Current device settings.
    Settings(Settings),
    /// A fault log page.
    FaultLog(FaultLogPage),
    /// The scope configuration now active on the device.
    ScopeConfig(ScopeConfig),
    /// An operation finished.
    Done {
        /// Which.
        op: OpKind,
        /// Outcome (error text on failure).
        result: Result<(), String>,
    },
}

/// Sends events to the UI and wakes it.
#[derive(Clone)]
pub struct Emitter {
    tx: mpsc::Sender<Event>,
    notify: Arc<dyn Fn() + Send + Sync>,
}

impl Emitter {
    fn send(&self, e: Event) {
        if self.tx.send(e).is_ok() {
            (self.notify)();
        }
    }

    fn done(&self, op: OpKind, result: Result<(), String>) {
        self.send(Event::Done { op, result });
    }
}

/// UI side of the worker.
pub struct WorkerHandle {
    tx: tmpsc::UnboundedSender<Internal>,
    rx: mpsc::Receiver<Event>,
}

impl WorkerHandle {
    /// Queue a request.
    pub fn send(&self, r: Request) {
        let _ = self.tx.send(Internal::Ui(r));
    }

    /// Shorthand for `send(Request::Op(op))`.
    pub fn op(&self, op: Op) {
        self.send(Request::Op(op));
    }

    /// Next pending event, if any.
    pub fn try_recv(&self) -> Option<Event> {
        self.rx.try_recv().ok()
    }

    /// Block up to `timeout` for the next event (tests).
    #[cfg(test)]
    pub fn recv_timeout(&self, timeout: Duration) -> Option<Event> {
        self.rx.recv_timeout(timeout).ok()
    }
}

enum Internal {
    Ui(Request),
    /// The connection with this generation went away.
    Lost(u64, String),
}

/// Start the worker thread. `notify` is called after every event (use it
/// to request a UI repaint).
pub fn spawn(timeout: Duration, notify: impl Fn() + Send + Sync + 'static) -> WorkerHandle {
    let (tx, rx) = tmpsc::unbounded_channel();
    let (etx, erx) = mpsc::channel();
    let emit = Emitter {
        tx: etx,
        notify: Arc::new(notify),
    };
    let self_tx = tx.clone();
    std::thread::Builder::new()
        .name("device-worker".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("tokio runtime");
            rt.block_on(run(rx, self_tx, emit, timeout));
        })
        .expect("spawn worker thread");
    WorkerHandle { tx, rx: erx }
}

struct Conn {
    backend: Arc<Backend>,
    /// Ops tagged with the E-STOP count at the time they were queued.
    queue: tmpsc::UnboundedSender<(u64, Op)>,
    /// Incremented by every Disarm; queued Arm/Calibrate requests from
    /// before an E-STOP are dropped instead of executed afterwards.
    estops: Arc<AtomicU64>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for Conn {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
        if let Backend::Usb(d) = &*self.backend {
            d.close();
        }
    }
}

async fn run(
    mut rx: tmpsc::UnboundedReceiver<Internal>,
    self_tx: tmpsc::UnboundedSender<Internal>,
    emit: Emitter,
    timeout: Duration,
) {
    let mut conn: Option<Conn> = None;
    let mut generation = 0u64;
    while let Some(msg) = rx.recv().await {
        match msg {
            Internal::Lost(g, reason) => {
                if g == generation && conn.take().is_some() {
                    emit.send(Event::Disconnected(Some(reason)));
                }
            }
            Internal::Ui(Request::Scan) => {
                let r = tokio::task::spawn_blocking(list_devices)
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| format!("{e:#}")));
                emit.send(Event::Devices(r));
            }
            Internal::Ui(Request::Disconnect) => {
                generation += 1;
                if conn.take().is_some() {
                    emit.send(Event::Disconnected(None));
                }
            }
            Internal::Ui(Request::Connect { serial }) => {
                generation += 1;
                // Close the old connection before opening a new one.
                drop(conn.take());
                match Device::connect(serial.as_deref(), timeout) {
                    Ok(dev) => {
                        conn = start(Backend::Usb(dev), generation, &self_tx, &emit).await;
                    }
                    Err(e) => emit.send(Event::ConnectFailed(format!("{e:#}"))),
                }
            }
            Internal::Ui(Request::ConnectDemo) => {
                generation += 1;
                drop(conn.take());
                let fake = Arc::new(Mutex::new(FakeDevice::new()));
                conn = start(Backend::Demo(fake), generation, &self_tx, &emit).await;
            }
            Internal::Ui(Request::Op(op)) => match &conn {
                None => emit.done(op.kind(), Err("not connected".into())),
                // E-STOP must never wait behind a slow request.
                Some(c) if matches!(op, Op::Disarm) => {
                    c.estops.fetch_add(1, Ordering::SeqCst);
                    let (b, e) = (c.backend.clone(), emit.clone());
                    tokio::spawn(async move { exec(&b, op, &e).await });
                }
                Some(c) => {
                    let _ = c.queue.send((c.estops.load(Ordering::SeqCst), op));
                }
            },
        }
    }
}

/// Identify the device, start streams and the request queue.
async fn start(
    backend: Backend,
    generation: u64,
    self_tx: &tmpsc::UnboundedSender<Internal>,
    emit: &Emitter,
) -> Option<Conn> {
    let demo = backend.is_demo();
    let info = match backend.call::<GetDeviceInfo>(&()).await {
        Ok(i) => i,
        Err(e) => {
            emit.send(Event::ConnectFailed(format!("{e:#}")));
            return None;
        }
    };
    let compat = check_compatibility(info.protocol, PROTOCOL_VERSION).map_err(|e| e.to_string());
    let ok = compat.is_ok();
    emit.send(Event::Connected { info, compat, demo });
    let backend = Arc::new(backend);
    let mut tasks = Vec::new();

    // Ordered request queue.
    let (qtx, mut qrx) = tmpsc::unbounded_channel::<(u64, Op)>();
    let estops = Arc::new(AtomicU64::new(0));
    {
        let (b, e, estops) = (backend.clone(), emit.clone(), estops.clone());
        tasks.push(tokio::spawn(async move {
            while let Some((tag, op)) = qrx.recv().await {
                let moves_motor = matches!(op, Op::Arm | Op::Calibrate(_));
                if moves_motor && tag != estops.load(Ordering::SeqCst) {
                    e.done(op.kind(), Err("cancelled by E-STOP".into()));
                    continue;
                }
                exec(&b, op, &e).await;
            }
        }));
    }

    match &*backend {
        Backend::Usb(dev) => {
            if ok {
                if let Ok(mut sub) = dev.subscribe::<StatusTopic>().await {
                    let e = emit.clone();
                    tasks.push(tokio::spawn(async move {
                        loop {
                            match sub.recv().await {
                                Ok(s) => e.send(Event::Status(s)),
                                Err(MultiSubRxError::Lagged(_)) => {}
                                Err(MultiSubRxError::IoClosed) => break,
                            }
                        }
                    }));
                }
                if let Ok(mut sub) = dev.subscribe::<ScopeTopic>().await {
                    let e = emit.clone();
                    tasks.push(tokio::spawn(async move {
                        loop {
                            match sub.recv().await {
                                Ok(b) => e.send(Event::Scope(Box::new(b))),
                                Err(MultiSubRxError::Lagged(_)) => {}
                                Err(MultiSubRxError::IoClosed) => break,
                            }
                        }
                    }));
                }
            }
            let (b, tx) = (backend.clone(), self_tx.clone());
            tasks.push(tokio::spawn(async move {
                if let Backend::Usb(d) = &*b {
                    d.wait_closed().await;
                }
                let _ = tx.send(Internal::Lost(generation, "device disconnected".into()));
            }));
        }
        Backend::Demo(fake) => {
            let (fake, e, tx) = (fake.clone(), emit.clone(), self_tx.clone());
            tasks.push(tokio::spawn(async move {
                let mut iv = tokio::time::interval(DEMO_TICK);
                iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    iv.tick().await;
                    let (status, batches, rebooted) = {
                        let Ok(mut f) = fake.lock() else { break };
                        let batches = f.tick(DEMO_TICK.as_secs_f32());
                        (f.status_now(), batches, f.rebooted)
                    };
                    if rebooted {
                        let _ = tx.send(Internal::Lost(
                            generation,
                            "device rebooted into DFU (demo)".into(),
                        ));
                        break;
                    }
                    e.send(Event::Status(status));
                    for b in batches {
                        e.send(Event::Scope(Box::new(b)));
                    }
                }
            }));
        }
    }

    if ok {
        let _ = qtx.send((0, Op::GetSettings));
    }
    Some(Conn {
        backend,
        queue: qtx,
        estops,
        tasks,
    })
}

fn flat<T, E: std::fmt::Display>(r: anyhow::Result<Result<T, E>>) -> Result<T, String> {
    match r {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(e.to_string()),
        Err(e) => Err(format!("{e:#}")),
    }
}

async fn refresh_settings(b: &Backend, e: &Emitter) {
    match b.call::<GetSettings>(&()).await {
        Ok(s) => e.send(Event::Settings(s)),
        Err(err) => e.done(OpKind::Read, Err(format!("{err:#}"))),
    }
}

async fn exec(b: &Backend, op: Op, e: &Emitter) {
    let kind = op.kind();
    let r: Result<(), String> = match op {
        Op::GetSettings => {
            refresh_settings(b, e).await;
            return;
        }
        Op::ReadFaultLog(start) => {
            match b.call::<ReadFaultLog>(&FaultLogRequest { start }).await {
                Ok(p) => e.send(Event::FaultLog(p)),
                Err(err) => e.done(kind, Err(format!("{err:#}"))),
            }
            return;
        }
        Op::SetSettings(s) => flat(b.call::<SetSettings>(&s).await),
        Op::SaveSettings => flat(b.call::<SaveSettings>(&()).await),
        Op::LoadDefaults => flat(b.call::<LoadDefaults>(&()).await),
        Op::Arm => flat(b.call::<Arm>(&()).await),
        Op::Disarm => flat(b.call::<Disarm>(&()).await),
        Op::ClearFaults => flat(b.call::<ClearFaults>(&()).await),
        Op::Calibrate(k) => flat(b.call::<StartCalibration>(&k).await),
        Op::Recenter => flat(b.call::<Recenter>(&()).await),
        Op::RebootToDfu => flat(b.call::<RebootToDfu>(&()).await),
        Op::SetScope(cfg) => {
            let r = match b.call::<SetScopeConfig>(&cfg).await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(se)) => Err(format!("scope config refused: {se:?}")),
                Err(err) => Err(format!("{err:#}")),
            };
            if r.is_ok() {
                e.send(Event::ScopeConfig(cfg));
            }
            r
        }
    };
    let refetch = r.is_ok() && matches!(kind, OpKind::Apply | OpKind::Defaults | OpKind::Recenter);
    e.done(kind, r);
    if refetch {
        refresh_settings(b, e).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    const T: Duration = Duration::from_secs(5);

    /// Wait for the first event matching `f`.
    fn wait<R>(w: &WorkerHandle, mut f: impl FnMut(&Event) -> Option<R>) -> R {
        let end = Instant::now() + T;
        while Instant::now() < end {
            if let Some(ev) = w.recv_timeout(Duration::from_millis(100)) {
                if let Some(r) = f(&ev) {
                    return r;
                }
            }
        }
        panic!("timed out waiting for event");
    }

    fn done(w: &WorkerHandle, op: OpKind) -> Result<(), String> {
        wait(w, |e| match e {
            Event::Done { op: o, result } if *o == op => Some(result.clone()),
            _ => None,
        })
    }

    #[test]
    fn demo_session() {
        let w = spawn(Duration::from_secs(1), || {});
        w.op(Op::Arm);
        assert_eq!(done(&w, OpKind::Arm), Err("not connected".into()));

        w.send(Request::ConnectDemo);
        let compat = wait(&w, |e| match e {
            Event::Connected { compat, demo, .. } => Some((compat.clone(), *demo)),
            _ => None,
        });
        assert_eq!(compat, (Ok(()), true));
        let s = wait(&w, |e| match e {
            Event::Settings(s) => Some(*s),
            _ => None,
        });
        wait(&w, |e| matches!(e, Event::Status(_)).then_some(()));

        // Apply valid and invalid settings.
        let mut s2 = s;
        s2.wheel.rotation_range_deg = 720.0;
        w.op(Op::SetSettings(s2));
        assert_eq!(done(&w, OpKind::Apply), Ok(()));
        let back = wait(&w, |e| match e {
            Event::Settings(s) => Some(*s),
            _ => None,
        });
        assert_eq!(back.wheel.rotation_range_deg, 720.0);
        s2.brake.full_v = 1.0;
        w.op(Op::SetSettings(s2));
        assert!(done(&w, OpKind::Apply)
            .unwrap_err()
            .contains("brake.full_v"));

        // Not calibrated yet.
        w.op(Op::Arm);
        assert_eq!(done(&w, OpKind::Arm), Err("motor not calibrated".into()));

        // Scope stream.
        let cfg = ScopeConfig {
            channels: [ScopeChannel::Iq, ScopeChannel::Position]
                .into_iter()
                .collect(),
            decimation: 4,
        };
        w.op(Op::SetScope(cfg.clone()));
        assert_eq!(done(&w, OpKind::Scope), Ok(()));
        let b = wait(&w, |e| match e {
            Event::Scope(b) => Some(b.clone()),
            _ => None,
        });
        assert_eq!(b.channels, cfg.channels);

        w.op(Op::ReadFaultLog(8));
        let p = wait(&w, |e| match e {
            Event::FaultLog(p) => Some(p.clone()),
            _ => None,
        });
        assert_eq!(p.start, 8);

        // DFU reboot drops the (demo) connection.
        w.op(Op::RebootToDfu);
        assert_eq!(done(&w, OpKind::Dfu), Ok(()));
        let reason = wait(&w, |e| match e {
            Event::Disconnected(r) => Some(r.clone()),
            _ => None,
        });
        assert!(reason.unwrap().contains("DFU"));
    }

    #[test]
    fn disconnect_is_reported() {
        let w = spawn(Duration::from_secs(1), || {});
        w.send(Request::ConnectDemo);
        wait(&w, |e| matches!(e, Event::Connected { .. }).then_some(()));
        w.send(Request::Disconnect);
        let r = wait(&w, |e| match e {
            Event::Disconnected(r) => Some(r.clone()),
            _ => None,
        });
        assert_eq!(r, None);
        w.op(Op::Disarm);
        assert!(done(&w, OpKind::Disarm).is_err());
    }
}
