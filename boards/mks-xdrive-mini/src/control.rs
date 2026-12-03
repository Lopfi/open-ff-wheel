//! The 2 kHz control loop (interrupt executor, priority P1) and the shared
//! application state.
//!
//! Each tick: gather feedback from the FOC ISR mailboxes, the gate driver
//! monitor and USB activity, run [`wheel::App::tick`], sample the scope, and
//! forward the resulting command to the FOC ISR. The loop also feeds the
//! watchdog, so a stalled control loop resets the MCU.

use core::cell::{Cell, RefCell};

use drive_hal::GateFault;
use embassy_stm32::wdg::IndependentWatchdog;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::blocking_mutex::Mutex;
use embassy_time::{Duration, Instant, Ticker};
use portable_atomic::{AtomicU32, Ordering};
use wheel::{App, Feedback, ScopeSampler};

use crate::foc;
use crate::lock::ControlMutex;

/// Control loop rate (decision D4, proposed).
pub const RATE_HZ: u32 = 2000;

/// Application + scope, shared between the control loop and USB.
pub struct Ctx {
    /// The application.
    pub app: App,
    /// Scope sampler.
    pub scope: ScopeSampler,
}

/// Shared application state (BASEPRI lock: never blocks the FOC ISR).
pub static APP: Mutex<ControlMutex, RefCell<Option<Ctx>>> = Mutex::new(RefCell::new(None));

/// Last USB activity from the host (ms since boot).
pub static HOST_LAST_MS: AtomicU32 = AtomicU32::new(0);

/// Record USB traffic from the host (any completed transfer).
pub fn host_activity() {
    HOST_LAST_MS.store(Instant::now().as_millis() as u32, Ordering::Relaxed);
}

/// Gate driver status, written by the gate monitor.
#[derive(Clone, Copy, Default)]
pub struct GateStatus {
    /// Fault summary.
    pub fault: GateFault,
    /// Over-temperature / over-current warning.
    pub warning: bool,
}

/// Latest gate driver status.
pub static GATE: Mutex<CriticalSectionRawMutex, Cell<GateStatus>> =
    Mutex::new(Cell::new(GateStatus {
        fault: GateFault {
            overcurrent: false,
            overtemperature: false,
            undervoltage: false,
            gate_drive: false,
            raw: 0,
        },
        warning: false,
    }));

/// Run `f` on the application.
pub fn with_app<R>(f: impl FnOnce(&mut Ctx) -> R) -> Option<R> {
    APP.lock(|a| a.borrow_mut().as_mut().map(f))
}

/// The control loop task. Owns the watchdog.
#[embassy_executor::task]
pub async fn control_loop(mut wdg: IndependentWatchdog<'static, embassy_stm32::peripherals::IWDG>) {
    let mut ticker = Ticker::every(Duration::from_hz(RATE_HZ as u64));
    loop {
        ticker.next().await;
        tick();
        wdg.pet();
    }
}

fn tick() {
    let t = foc::telemetry();
    foc::clear_events();
    let now = Instant::now();
    let gate = GATE.lock(|g| g.get());
    let host_idle_ms = (now.as_millis() as u32).wrapping_sub(HOST_LAST_MS.load(Ordering::Relaxed));

    let fb = Feedback {
        now_us: now.as_micros(),
        position: t.position,
        velocity: t.velocity,
        id: t.id,
        iq: t.iq,
        vd: t.vd,
        vq: t.vq,
        vbus: t.vbus,
        fet_temp: t.fet_temp,
        motor_temp: None,
        encoder_error: t.last_encoder_error,
        overrun: t.overrun,
        gate_fault: gate.fault,
        gate_warning: gate.warning,
        calibration: foc::take_result(),
        host_idle_us: host_idle_ms as u64 * 1000,
    };

    let Some(actions) = with_app(|c| {
        let a = c.app.tick(&fb);
        c.scope.sample(&c.app);
        a
    }) else {
        return;
    };

    foc::set_output_allowed(actions.output_allowed);
    if let Some(cfg) = actions.motor_config {
        foc::set_motor_config(cfg);
    }
    if let Some(cmd) = actions.command {
        foc::command(cmd);
    }
}
