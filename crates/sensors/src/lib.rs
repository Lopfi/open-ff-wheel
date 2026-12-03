//! Drivers for the gate driver, rotor encoder and analog sensors.
//!
//! - [`drv8301`]: TI DRV8301 smart gate driver (SPI register access,
//!   implements [`drive_hal::GateDriver`]).
//! - [`as5047`]: ams AS5047P magnetic angle sensor (SPI, implements
//!   [`drive_hal::AngleSensor`], plus a pipelined fast read for the FOC ISR).
//! - [`analog`]: pure conversion functions (ADC counts, bus voltage, NTC,
//!   shunt amplifier, phase current reconstruction).
//!
//! The SPI drivers are written against `embedded-hal` 1.0 [`SpiDevice`]
//! with **8-bit words**: one 16-bit device frame is sent as two bytes, MSB
//! first, inside a single chip-select assertion. Both chips accept this
//! (the DRV8301 datasheet explicitly allows two 8-bit words; the AS5047P
//! only counts clocks). Because `SpiDevice` owns chip select, the shared
//! SPI3 bus on the MKS XDrive Mini works through
//! `embassy-embedded-hal`'s shared-bus devices. Both chips need SPI mode 1
//! (CPOL = 0, CPHA = 1), at most 10 MHz.
//!
//! Everything is `no_std` and allocation-free.
//!
//! [`SpiDevice`]: embedded_hal::spi::SpiDevice
#![no_std]
#![deny(missing_docs)]

pub mod analog;
pub mod as5047;
pub mod drv8301;

#[cfg(test)]
mod mock;

use embedded_hal::spi::SpiDevice;

/// Exchange one 16-bit frame (two bytes, MSB first) in one CS assertion.
fn transfer_word<S: SpiDevice<u8>>(spi: &mut S, word: u16) -> Result<u16, S::Error> {
    let mut buf = word.to_be_bytes();
    spi.transfer_in_place(&mut buf)?;
    Ok(u16::from_be_bytes(buf))
}
