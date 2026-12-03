//! DRV8301 gate driver monitor (runs on the control executor).
//!
//! nFAULT (PD2) is watched with EXTI: on a falling edge the TIM1 outputs are
//! disabled immediately and the status registers are read to classify the
//! fault. The registers are also polled at 20 Hz for warnings (OTW / OC
//! reports), because nOCTW is not wired to the MCU on the XDrive Mini.
//!
//! The DRV8301 also protects itself (OC latch / OTSD), so the MCU reaction
//! time here is not safety-critical.

use embassy_futures::select::{select, Either};
use embassy_stm32::exti::ExtiInput;
use embassy_stm32::gpio::Output;
use embassy_time::{Delay, Duration, Ticker};
use sensors::drv8301::Drv8301;

use crate::control::{GateStatus, GATE};
use crate::power_stage;
use crate::spi_bus::CsDevice;

/// The gate driver type on this board.
pub type Driver = Drv8301<CsDevice, Output<'static>, Delay>;

/// Monitor task.
#[embassy_executor::task]
pub async fn monitor(mut drv: Driver, mut nfault: ExtiInput<'static, embassy_stm32::mode::Async>) {
    let mut ticker = Ticker::every(Duration::from_millis(50));
    loop {
        match select(nfault.wait_for_falling_edge(), ticker.next()).await {
            Either::First(()) => {
                power_stage::emergency_disable();
                defmt::error!("DRV8301 nFAULT asserted");
            }
            Either::Second(()) => {}
        }
        let status = match drv.read_status() {
            Ok(s) => {
                let mut f = s.to_gate_fault();
                // nFAULT low but no status bit: still a fault.
                if nfault.is_low() && !f.any() {
                    f.gate_drive = true;
                }
                GateStatus {
                    fault: f,
                    warning: s.status1.otw(),
                }
            }
            // Driver disabled (EN_GATE low) or SPI error: report nFAULT only.
            Err(_) => GateStatus {
                fault: drive_hal::GateFault {
                    gate_drive: nfault.is_low(),
                    ..Default::default()
                },
                warning: false,
            },
        };
        GATE.lock(|g| g.set(status));
    }
}
