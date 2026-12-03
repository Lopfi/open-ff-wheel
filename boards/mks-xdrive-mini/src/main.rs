//! Open-FF-Wheel firmware for the MKS XDrive Mini.
//!
//! Phase 0 bring-up: clocks at 168 MHz, defmt logging over RTT, a heartbeat
//! on a header pin (the board has no MCU-controlled LED) and the independent
//! watchdog. See `docs/hardware/xdrive-mini-pinmap.md` for every pin.
#![no_std]
#![no_main]

mod board;

use cortex_m::peripheral::DWT;
use defmt::info;
use embassy_executor::Spawner;
use embassy_stm32::gpio::{Level, Output, Speed};
use embassy_stm32::wdg::IndependentWatchdog;
use embassy_time::{Duration, Instant, Ticker, Timer};
use {defmt_rtt as _, panic_probe as _};

#[embassy_executor::main]
async fn main(_spawner: Spawner) {
    let p = embassy_stm32::init(board::clock_config());
    info!(
        "Open-FF-Wheel {} on MKS XDrive Mini",
        env!("CARGO_PKG_VERSION")
    );

    // Safe state first: keep the DRV8301 disabled until the motor stack is up.
    let _en_gate = Output::new(p.PB12, Level::Low, Speed::Low);

    // ⚠️ Watchdog: 250 ms timeout, fed by the heartbeat loop below.
    let mut wdg = IndependentWatchdog::new(p.IWDG, 250_000);
    wdg.unleash();

    measure_sysclk().await;

    // Heartbeat on GPIO_3 (PA2, J6 pin 4) — scope or LED + resistor to GND.
    let mut heartbeat = Output::new(p.PA2, Level::Low, Speed::Low);
    let mut ticker = Ticker::every(Duration::from_millis(100));
    let mut n: u32 = 0;
    loop {
        heartbeat.toggle();
        wdg.pet();
        n = n.wrapping_add(1);
        if n.is_multiple_of(10) {
            info!("alive, uptime {} ms", Instant::now().as_millis());
        }
        ticker.next().await;
    }
}

/// Cross-check SYSCLK (DWT cycle counter) against the embassy-time timer
/// (TIM4 on APB1). Both come from the PLL, so a wrong PLL setting shows up
/// as a wrong absolute frequency here.
async fn measure_sysclk() {
    // SAFETY: we are the only user of DCB/DWT at this point.
    let mut core = unsafe { cortex_m::Peripherals::steal() };
    core.DCB.enable_trace();
    core.DWT.enable_cycle_counter();

    let t0 = Instant::now();
    let c0 = DWT::cycle_count();
    Timer::after_millis(100).await;
    let c1 = DWT::cycle_count();
    let dt_us = t0.elapsed().as_micros() as u32;
    let mhz = c1.wrapping_sub(c0) / dt_us;
    info!(
        "SYSCLK ≈ {} MHz (expected {})",
        mhz,
        board::SYSCLK_HZ / 1_000_000
    );
    if mhz.abs_diff(board::SYSCLK_HZ / 1_000_000) > 2 {
        defmt::warn!("SYSCLK mismatch — check HSE crystal / PLL settings");
    }
}
