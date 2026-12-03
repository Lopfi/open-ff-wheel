//! Independent watchdog helpers.
//!
//! The IWDG is fed by the control loop. A flash sector erase (settings save)
//! stalls the CPU for 1–2 s, so the timeout is stretched around it.

use embassy_stm32::pac;

/// Normal timeout configured in `main` (µs).
pub const TIMEOUT_US: u32 = 250_000;

/// True if the last reset was caused by the IWDG. Clears the reset flags.
pub fn was_watchdog_reset() -> bool {
    let csr = pac::RCC.csr().read();
    let iwdg = csr.wdgrstf();
    pac::RCC.csr().modify(|w| w.set_rmvf(true));
    iwdg
}

/// Run `f` with the IWDG timeout stretched to ~32 s.
pub fn with_long_timeout<R>(f: impl FnOnce() -> R) -> R {
    let iwdg = pac::IWDG;
    let (pr, rlr) = (iwdg.pr().read(), iwdg.rlr().read());
    iwdg.kr().write(|w| w.set_key(pac::iwdg::vals::Key::RESET));
    iwdg.kr().write(|w| w.set_key(pac::iwdg::vals::Key::ENABLE));
    iwdg.pr()
        .write(|w| w.set_pr(pac::iwdg::vals::Pr::DIVIDE_BY256));
    iwdg.rlr().write(|w| w.set_rl(0xFFF));
    while iwdg.sr().read().pvu() || iwdg.sr().read().rvu() {}
    iwdg.kr().write(|w| w.set_key(pac::iwdg::vals::Key::RESET));
    let r = f();
    iwdg.kr().write(|w| w.set_key(pac::iwdg::vals::Key::ENABLE));
    iwdg.pr().write_value(pr);
    iwdg.rlr().write_value(rlr);
    while iwdg.sr().read().pvu() || iwdg.sr().read().rvu() {}
    iwdg.kr().write(|w| w.set_key(pac::iwdg::vals::Key::RESET));
    r
}
