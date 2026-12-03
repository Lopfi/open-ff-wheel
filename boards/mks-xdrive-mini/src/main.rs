//! Open-FF-Wheel firmware for the MKS XDrive Mini.
//!
//! Priorities:
//! - P0: ADC injected end-of-conversion → FOC current loop (`foc.rs`)
//! - P1: control executor (2 kHz app loop, gate monitor) + embassy-time
//! - P2: USB OTG FS
//! - thread mode: USB device/class tasks, heartbeat
//!
//! See `docs/hardware/xdrive-mini-pinmap.md` for every pin.
//!
//! 🧪 This firmware has not been run on hardware yet. Follow PLAN.md
//! phases 0–4 for bring-up: current-limited supply, small motor, brake
//! resistor connected.
#![no_std]
#![no_main]

mod board;
mod control;
mod dfu;
mod foc;
mod gate;
mod lock;
mod power_stage;
mod rpc;
mod spi_bus;
mod storage;
mod usb;
mod watchdog;

use core::cell::RefCell;

use defmt::{info, warn};
use drive_hal::{ConfigStore, GateDriver};
use embassy_executor::{InterruptExecutor, Spawner};
use embassy_stm32::exti::{self, ExtiInput};
use embassy_stm32::gpio::{Level, Output, Pull, Speed};
use embassy_stm32::interrupt::{self, InterruptExt, Priority};
use embassy_stm32::spi::Spi;
use embassy_stm32::wdg::IndependentWatchdog;
use embassy_stm32::{bind_interrupts, peripherals, usb as stm_usb};
use embassy_sync::blocking_mutex::Mutex;
use embassy_time::{Delay, Instant, Timer};
use sensors::as5047::As5047p;
use sensors::drv8301::{self, Drv8301};
use static_cell::StaticCell;
use {defmt_rtt as _, panic_probe as _};

bind_interrupts!(struct Irqs {
    OTG_FS => stm_usb::InterruptHandler<peripherals::USB_OTG_FS>;
    EXTI2 => exti::InterruptHandler<interrupt::typelevel::EXTI2>;
});

static CONTROL_EXECUTOR: InterruptExecutor = InterruptExecutor::new();

#[embassy_stm32::interrupt]
unsafe fn UART4() {
    // SAFETY: the executor is only started once, below.
    unsafe { CONTROL_EXECUTOR.on_interrupt() }
}

/// DRV8301 configuration for this board (see `crates/sensors` docs):
/// gain 40 (±82 A range), latched OC shutdown as short-circuit protection.
fn drv_config() -> drv8301::Config {
    drv8301::Config {
        gate_current: drv8301::GateCurrent::A1_7,
        pwm_mode: drv8301::PwmMode::SixPwm,
        ocp_mode: drv8301::OcpMode::LatchShutdown,
        oc_adj: drv8301::OcAdjSet::new(14).unwrap_or(drv8301::Config::RESET.oc_adj),
        octw_mode: drv8301::OctwMode::OcOnly,
        gain: drv8301::ShuntGain::G40,
        dc_cal_ch1: false,
        dc_cal_ch2: false,
        oc_toff: drv8301::OcToff::CycleByCycle,
    }
}

#[embassy_executor::main]
async fn main(spawner: Spawner) {
    dfu::check_and_jump();
    let watchdog_reset = watchdog::was_watchdog_reset();
    let p = embassy_stm32::init(board::clock_config());
    info!(
        "Open-FF-Wheel {} on MKS XDrive Mini",
        env!("CARGO_PKG_VERSION")
    );
    if watchdog_reset {
        warn!("last reset was caused by the watchdog");
    }

    // Cycle counter for ISR timing.
    {
        // SAFETY: only DCB/DWT are touched, once, before anything else uses them.
        let mut core = unsafe { cortex_m::Peripherals::steal() };
        core.DCB.enable_trace();
        core.DWT.enable_cycle_counter();
    }

    // embassy-time and USB must not preempt the FOC ISR (P0).
    interrupt::TIM4.set_priority(Priority::P1);
    interrupt::OTG_FS.set_priority(Priority::P2);
    interrupt::EXTI2.set_priority(Priority::P1);

    // --- power stage first, so the outputs are in a defined (off) state ---
    let pwm = power_stage::PowerStage::new(power_stage::PowerStagePins {
        tim: p.TIM1,
        ah: p.PA8,
        bh: p.PA9,
        ch: p.PA10,
        al: p.PB13,
        bl: p.PB14,
        cl: p.PB15,
    });
    let brake = power_stage::Brake::new(p.TIM2, p.PB10, p.PB11);
    let currents = power_stage::CurrentAdc::new(p.ADC2, p.ADC3, p.PC0, p.PC1);

    // --- shared SPI3: DRV8301 (PC13) + AS5047P (PA15) ---
    static BUS: StaticCell<spi_bus::Bus> = StaticCell::new();
    let spi = Spi::new_blocking(p.SPI3, p.PC10, p.PC12, p.PC11, spi_bus::config());
    let bus: &'static spi_bus::Bus = BUS.init(Mutex::new(RefCell::new(spi)));
    let drv_cs = Output::new(p.PC13, Level::High, Speed::Low);
    let enc_cs = Output::new(p.PA15, Level::High, Speed::Medium);
    let encoder = As5047p::new(spi_bus::CsDevice::new(bus, enc_cs, 1_000));

    let en_gate = Output::new(p.PB12, Level::Low, Speed::Low);
    let mut drv = Drv8301::new(
        spi_bus::CsDevice::new(bus, drv_cs, 100),
        en_gate,
        Delay,
        drv_config(),
    );
    match drv.init() {
        Ok(()) => info!("DRV8301 configured"),
        Err(_) => warn!("DRV8301 init failed — gate driver stays disabled"),
    }
    let nfault = ExtiInput::new(p.PD2, p.EXTI2, Pull::Up, Irqs);

    // --- settings ---
    let mut store = storage::SettingsStore::new(p.FLASH, || {
        control::with_app(|c| c.app.is_disarmed()).unwrap_or(true)
    });
    let mut buf = [0u8; protocol::storage::MAX_ENCODED_LEN];
    let (settings, settings_reset) = match store.load(&mut buf) {
        Ok(Some(n)) => match protocol::decode_settings(&buf[..n]) {
            Ok(s) => (s, false),
            Err(_) => {
                warn!("stored settings invalid — using defaults");
                (protocol::Settings::default(), true)
            }
        },
        Ok(None) => (protocol::Settings::default(), false),
        Err(_) => {
            warn!("settings flash unreadable — using defaults");
            (protocol::Settings::default(), true)
        }
    };

    // --- application + FOC ---
    let rate = control::RATE_HZ as f32;
    let now = Instant::now().as_micros();
    control::APP.lock(|a| {
        a.replace(Some(control::Ctx {
            app: wheel::App::new(settings, settings_reset, watchdog_reset, rate, now),
            scope: wheel::ScopeSampler::new(rate),
        }))
    });
    foc::start(
        foc::FocParts {
            pwm,
            currents,
            adc1: p.ADC1,
            vbus_pin: p.PA6,
            fet_temp_pin: p.PC5,
            _aux_temp_pin: p.PA5,
            encoder,
            brake,
        },
        wheel::config::motor_config(&settings),
        wheel::config::brake_config(&settings),
        drv_config().gain.gain(),
    );

    // --- control executor (P1): app loop + gate monitor ---
    let mut wdg = IndependentWatchdog::new(p.IWDG, watchdog::TIMEOUT_US);
    wdg.unleash();
    interrupt::UART4.set_priority(Priority::P1);
    let ctrl = CONTROL_EXECUTOR.start(interrupt::UART4);
    ctrl.spawn(control::control_loop(wdg).unwrap());
    ctrl.spawn(gate::monitor(drv, nfault).unwrap());

    // --- USB (thread mode) ---
    static EP_OUT: StaticCell<[u8; 256]> = StaticCell::new();
    let mut usb_cfg = stm_usb::Config::default();
    usb_cfg.vbus_detection = false; // PA9 is a gate drive output on this board
    let driver = stm_usb::Driver::new_fs(
        p.USB_OTG_FS,
        Irqs,
        p.PA12,
        p.PA11,
        EP_OUT.init([0; 256]),
        usb_cfg,
    );
    let u = usb::build(driver, embassy_stm32::uid::uid_hex());
    spawner.spawn(usb::usb_task(u.device).unwrap());
    spawner.spawn(usb::vendor_task(u.vendor, rpc::RpcHandler::new(store)).unwrap());
    spawner.spawn(usb::hid_in_task(u.hid_in).unwrap());
    spawner.spawn(usb::hid_out_task(u.hid_out).unwrap());

    // Heartbeat on GPIO_3 (PA2, J6 pin 4) — the board has no MCU LED.
    let mut heartbeat = Output::new(p.PA2, Level::Low, Speed::Low);
    loop {
        heartbeat.toggle();
        Timer::after_millis(250).await;
        let t = foc::telemetry();
        defmt::debug!(
            "vbus {} V, fet {} °C, isr {} cycles",
            t.vbus,
            t.fet_temp,
            t.isr_cycles
        );
    }
}
