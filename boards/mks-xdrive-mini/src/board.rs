//! MKS XDrive Mini board constants and clock setup.
//!
//! Source: `docs/schematics/MKS ODRIVE MINI V1.0 Schematic.pdf`, summarised in
//! `docs/hardware/xdrive-mini-pinmap.md`. 🔍 Values are read off the schematic
//! and not yet verified on hardware.
#![allow(dead_code)]

use embassy_stm32::rcc::*;
use embassy_stm32::time::Hertz;
use embassy_stm32::Config;

/// HSE crystal X1 (8 MHz).
pub const HSE_HZ: u32 = 8_000_000;
/// Target system clock.
pub const SYSCLK_HZ: u32 = 168_000_000;

/// Current shunts R16 (phase C) and R17 (phase B).
pub const SHUNT_OHMS: f32 = 0.0005;
/// Vbus divider R43 (18 k) / R44 (1 k).
pub const VBUS_DIVIDER: f32 = (18_000.0 + 1_000.0) / 1_000.0;
/// Thermistor divider: NTC (10 k @ 25 °C, R36) from AVCC, 3.3 k (R38) to GND.
pub const NTC_R25_OHMS: f32 = 10_000.0;
/// Fixed resistor of the thermistor divider.
pub const NTC_PULLDOWN_OHMS: f32 = 3_300.0;
/// 🔍 NTC beta value — not specified on the schematic.
pub const NTC_BETA: f32 = 3435.0;

/// Clock tree: HSE 8 MHz → PLL (/4 ×168 /2) → 168 MHz SYSCLK, PLL Q /7 → 48 MHz USB.
/// AHB 168 MHz, APB1 42 MHz (timers 84 MHz), APB2 84 MHz (timers 168 MHz).
pub fn clock_config() -> Config {
    let mut config = Config::default();
    config.rcc.hse = Some(Hse {
        freq: Hertz(HSE_HZ),
        mode: HseMode::Oscillator,
    });
    config.rcc.pll_src = PllSource::HSE;
    config.rcc.pll = Some(Pll {
        prediv: PllPreDiv::DIV4,
        mul: PllMul::MUL168,
        divp: Some(PllPDiv::DIV2),
        divq: Some(PllQDiv::DIV7),
        divr: None,
    });
    config.rcc.sys = Sysclk::PLL1_P;
    config.rcc.ahb_pre = AHBPrescaler::DIV1;
    config.rcc.apb1_pre = APBPrescaler::DIV4;
    config.rcc.apb2_pre = APBPrescaler::DIV2;
    config
}
