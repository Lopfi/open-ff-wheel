//! Shared SPI3 bus (DRV8301 + AS5047P + header J4).
//!
//! The bus lives in a critical-section mutex so it can be used both from the
//! FOC interrupt (encoder) and from tasks (gate driver). A task transaction
//! (~10 µs) briefly delays the FOC interrupt; that is accepted.
//!
//! [`CsDevice`] adds chip-select setup/hold busy-waits, needed because the
//! AS5047P CS line goes through an RC filter (3.3 kΩ + 100 pF, τ ≈ 330 ns).

use core::cell::RefCell;
use embassy_stm32::gpio::Output;
use embassy_stm32::mode::Blocking;
use embassy_stm32::spi::{self, mode::Master, Spi};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::blocking_mutex::Mutex;
use embedded_hal::spi::{ErrorType, Operation, SpiBus, SpiDevice};

/// The shared bus.
pub type Bus = Mutex<CriticalSectionRawMutex, RefCell<Spi<'static, Blocking, Master>>>;

/// SPI clock (APB1 42 MHz / 8). Both chips allow ≤ 10 MHz.
pub const SPI_HZ: u32 = 5_250_000;

/// SPI mode 1 (CPOL 0, CPHA 1), used by both DRV8301 and AS5047P.
pub fn config() -> spi::Config {
    let mut c = spi::Config::default();
    c.mode = spi::MODE_1;
    c.frequency = embassy_stm32::time::Hertz(SPI_HZ);
    c
}

/// A device on the shared bus with its own chip select.
pub struct CsDevice {
    bus: &'static Bus,
    cs: Output<'static>,
    /// Busy-wait after asserting and after deasserting CS (CPU cycles).
    settle_cycles: u32,
}

impl CsDevice {
    /// `settle_ns` is waited after CS goes low, after the last clock, and
    /// after CS goes high.
    pub fn new(bus: &'static Bus, mut cs: Output<'static>, settle_ns: u32) -> Self {
        cs.set_high();
        Self {
            bus,
            cs,
            settle_cycles: settle_ns * (crate::board::SYSCLK_HZ / 1_000_000) / 1000,
        }
    }
}

impl ErrorType for CsDevice {
    type Error = spi::Error;
}

impl SpiDevice<u8> for CsDevice {
    fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), spi::Error> {
        let settle = self.settle_cycles;
        let cs = &mut self.cs;
        self.bus.lock(|bus| {
            let mut bus = bus.borrow_mut();
            cs.set_low();
            cortex_m::asm::delay(settle);
            let mut res = Ok(());
            for op in ops.iter_mut() {
                res = match op {
                    Operation::Read(b) => SpiBus::read(&mut *bus, b),
                    Operation::Write(b) => SpiBus::write(&mut *bus, b),
                    Operation::Transfer(r, w) => SpiBus::transfer(&mut *bus, r, w),
                    Operation::TransferInPlace(b) => SpiBus::transfer_in_place(&mut *bus, b),
                    Operation::DelayNs(ns) => {
                        cortex_m::asm::delay(*ns * (crate::board::SYSCLK_HZ / 1_000_000) / 1000);
                        Ok(())
                    }
                };
                if res.is_err() {
                    break;
                }
            }
            let flushed = SpiBus::<u8>::flush(&mut *bus);
            cortex_m::asm::delay(settle);
            cs.set_high();
            cortex_m::asm::delay(settle);
            res.and(flushed)
        })
    }
}
