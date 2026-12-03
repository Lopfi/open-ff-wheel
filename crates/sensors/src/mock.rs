//! Host-test doubles: behavioural models of the SPI chips plus a pin and delay.
extern crate std;

use crate::as5047::{parity_ok, reg, with_parity};
use core::convert::Infallible;
use embedded_hal::spi::{ErrorType, Operation, SpiDevice};
use std::vec::Vec;

/// Run every 16-bit frame of a transaction through `f` (one frame per
/// `transaction` call, as the drivers do).
fn one_frame(ops: &mut [Operation<'_, u8>], mut f: impl FnMut(u16) -> u16) {
    assert_eq!(ops.len(), 1, "one operation per frame expected");
    match &mut ops[0] {
        Operation::TransferInPlace(buf) => {
            assert_eq!(buf.len(), 2, "16-bit frames expected");
            let rx = f(u16::from_be_bytes([buf[0], buf[1]]));
            buf.copy_from_slice(&rx.to_be_bytes());
        }
        _ => panic!("unexpected SPI operation"),
    }
}

/// DRV8301 model: response to frame N is shifted out in frame N + 1.
#[derive(Default)]
pub struct Drv8301Model {
    pub regs: [u16; 4],
    pub out: u16,
    /// Bits of Control 2 that never latch a 1.
    pub stuck_low: u16,
    /// Set the frame-fault bit in every response.
    pub force_frame_fault: bool,
    /// MISO stuck low (no device).
    pub dead: bool,
    pub gate_resets: u32,
}

impl ErrorType for Drv8301Model {
    type Error = Infallible;
}

impl SpiDevice<u8> for Drv8301Model {
    fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), Infallible> {
        one_frame(ops, |cmd| {
            let rx = if self.dead {
                0
            } else if self.force_frame_fault {
                self.out | 0x8000
            } else {
                self.out
            };
            let addr = ((cmd >> 11) & 0xF) as usize;
            let data = cmd & 0x07FF;
            if cmd & 0x8000 != 0 {
                self.out = ((addr as u16) << 11) | self.regs[addr];
            } else {
                match addr {
                    2 => {
                        if data & (1 << 2) != 0 {
                            self.gate_resets += 1;
                            self.regs[0] = 0;
                        }
                        self.regs[2] = data & !(1 << 2);
                    }
                    3 => self.regs[3] = data & !self.stuck_low,
                    _ => {}
                }
                self.out = self.regs[0];
            }
            rx
        });
        Ok(())
    }
}

/// AS5047P model: data for command N in frame N + 1, angle latched at the
/// end of the command frame.
#[derive(Default)]
pub struct As5047Model {
    pub angle: u16,
    pub diaagc: u16,
    pub errfl: u16,
    /// Pretend the next command frame was erroneous: ORed into ERRFL and EF
    /// set in the following response.
    pub inject_error: u16,
    /// Flip a data bit in every response.
    pub corrupt_parity: bool,
    pub out: u16,
    pub sent: Vec<u16>,
}

impl As5047Model {
    pub fn with_angle(angle: u16) -> Self {
        Self {
            angle,
            diaagc: 0x0180,
            ..Default::default()
        }
    }
}

impl ErrorType for As5047Model {
    type Error = Infallible;
}

impl SpiDevice<u8> for As5047Model {
    fn transaction(&mut self, ops: &mut [Operation<'_, u8>]) -> Result<(), Infallible> {
        one_frame(ops, |cmd| {
            self.sent.push(cmd);
            let rx = if self.corrupt_parity {
                self.out ^ 1
            } else {
                self.out
            };
            let mut ef = false;
            if self.inject_error != 0 {
                self.errfl |= self.inject_error;
                self.inject_error = 0;
                ef = true;
            }
            if !parity_ok(cmd) {
                self.errfl |= 0b100;
                ef = true;
            }
            let data = if ef {
                0
            } else {
                match cmd & 0x3FFF {
                    reg::ANGLECOM | reg::ANGLEUNC => self.angle,
                    reg::DIAAGC => self.diaagc,
                    reg::ERRFL => core::mem::take(&mut self.errfl),
                    _ => 0,
                }
            };
            self.out = with_parity(((ef as u16) << 14) | data);
            rx
        });
        Ok(())
    }
}

/// Output pin recording its level.
#[derive(Default)]
pub struct MockPin {
    pub high: bool,
}

impl embedded_hal::digital::ErrorType for MockPin {
    type Error = Infallible;
}

impl embedded_hal::digital::OutputPin for MockPin {
    fn set_low(&mut self) -> Result<(), Infallible> {
        self.high = false;
        Ok(())
    }
    fn set_high(&mut self) -> Result<(), Infallible> {
        self.high = true;
        Ok(())
    }
}

/// Delay that only sums the requested time.
#[derive(Default)]
pub struct MockDelay {
    pub total_ns: u64,
}

impl embedded_hal::delay::DelayNs for MockDelay {
    fn delay_ns(&mut self, ns: u32) {
        self.total_ns += ns as u64;
    }
}
