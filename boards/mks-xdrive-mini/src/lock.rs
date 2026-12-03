//! A `RawMutex` that masks interrupts of priority P1 and lower via BASEPRI,
//! but never the FOC interrupt (P0).
//!
//! Used to share the application state between thread mode (USB) and the
//! control-loop executor (P1) without ever delaying the current loop, which a
//! global critical section would do.

use embassy_sync::blocking_mutex::raw::RawMutex;

/// Raw BASEPRI value for priority P1 (the STM32F4 implements 4 priority bits).
const P1_RAW: u8 = 1 << 4;

/// BASEPRI-based mutex for code running at priority ≥ P1 (numerically).
pub struct ControlMutex(());

// SAFETY: masking P1..P15 excludes every context that may take this lock
// (thread mode, P1 executor, P2 USB); P0 code must never use it.
unsafe impl RawMutex for ControlMutex {
    const INIT: Self = ControlMutex(());

    fn lock<R>(&self, f: impl FnOnce() -> R) -> R {
        let old = cortex_m::register::basepri::read();
        // Raising BASEPRI only masks more; restored below.
        cortex_m::register::basepri_max::write(P1_RAW);
        let r = f();
        unsafe { cortex_m::register::basepri::write(old) };
        r
    }
}
