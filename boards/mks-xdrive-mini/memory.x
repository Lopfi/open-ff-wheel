/* STM32F405RG: 1 MB flash, 128 KB SRAM (SRAM1 112 K + SRAM2 16 K, contiguous),
   64 KB CCM RAM (CPU-only, no DMA). */
MEMORY
{
  /* Sectors 10–11 (last 256 K) hold settings, see src/storage.rs. */
  FLASH  : ORIGIN = 0x08000000, LENGTH = 768K
  RAM    : ORIGIN = 0x20000000, LENGTH = 128K
  CCMRAM : ORIGIN = 0x10000000, LENGTH = 64K
}
