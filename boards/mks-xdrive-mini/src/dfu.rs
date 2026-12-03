//! Reboot into the STM32 ROM DFU bootloader (system memory at 0x1FFF_0000).
//!
//! `reboot_to_dfu()` writes a magic word into RAM that survives a reset,
//! then resets. On the next boot, `check_and_jump()` (called first thing in
//! `main`, before clocks or peripherals are touched) sees the magic and jumps
//! to the bootloader with the chip still in its reset state.
//!
//! 🧪 Not yet run on hardware.

use core::mem::MaybeUninit;
use core::ptr::{addr_of_mut, read_volatile, write_volatile};

const MAGIC: u32 = 0xDF00_B007;
const SYSTEM_MEMORY: u32 = 0x1FFF_0000;

#[unsafe(link_section = ".uninit.DFU_FLAG")]
static mut DFU_FLAG: MaybeUninit<u32> = MaybeUninit::uninit();

/// Request DFU and reset. The power stage must already be disabled.
pub fn reboot_to_dfu() -> ! {
    // SAFETY: single word, only touched here and in `check_and_jump`.
    unsafe { write_volatile(addr_of_mut!(DFU_FLAG).cast::<u32>(), MAGIC) };
    cortex_m::peripheral::SCB::sys_reset()
}

/// Jump to the ROM bootloader if DFU was requested before the last reset.
pub fn check_and_jump() {
    // SAFETY: reading possibly-uninitialised RAM as u32 is fine; any value
    // other than MAGIC is ignored.
    let flag = unsafe { read_volatile(addr_of_mut!(DFU_FLAG).cast::<u32>()) };
    if flag != MAGIC {
        return;
    }
    unsafe {
        write_volatile(addr_of_mut!(DFU_FLAG).cast::<u32>(), 0);
        // Map system memory at 0x0 (SYSCFG_MEMRMP.MEM_MODE = 01) so the
        // bootloader sees the vector table it expects.
        let rcc_apb2enr = 0x4002_3844 as *mut u32;
        write_volatile(rcc_apb2enr, read_volatile(rcc_apb2enr) | (1 << 14)); // SYSCFGEN
        let syscfg_memrmp = 0x4001_3800 as *mut u32;
        write_volatile(syscfg_memrmp, 0b01);
        cortex_m::asm::bootload(SYSTEM_MEMORY as *const u32)
    }
}
