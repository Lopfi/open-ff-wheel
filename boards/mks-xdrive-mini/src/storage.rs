//! Settings storage in the last two 128 KB flash sectors (10 and 11,
//! 0x080C_0000..0x0810_0000) using `sequential-storage` for wear levelling
//! and power-loss safety. `memory.x` limits the firmware to the first 768 KB.
//!
//! ⚠️ Erasing a 128 KB sector stalls flash reads for 1–2 s, which stops the
//! CPU (code runs from flash) — including the FOC interrupt. The caller must
//! only save while the power stage is disabled (decision recorded in
//! PLAN.md Phase 8). `save` re-checks this through the `is_disarmed` hook.
//!
//! 🧪 Not yet run on hardware.

use drive_hal::ConfigStore;
use embassy_embedded_hal::adapter::BlockingAsync;
use embassy_stm32::flash::{Bank1Region3, Blocking, Flash};
use embassy_stm32::peripherals::FLASH;
use embassy_stm32::Peri;
use sequential_storage::cache::{Cache, Uncached};
use sequential_storage::map::{MapConfig, MapStorage};

/// Offset of sector 10 inside bank 1 region 3 (which starts at sector 5).
const START: u32 = 5 * 128 * 1024;
/// End of sector 11.
const END: u32 = 7 * 128 * 1024;
/// Largest settings blob, including the map's key and alignment.
pub const MAX_BLOB: usize = 1024;

type Region = BlockingAsync<Bank1Region3<'static, Blocking>>;

/// Storage error.
#[derive(Debug, defmt::Format)]
pub enum StorageError {
    /// Refused because the motor is armed (flash erase would stall the FOC loop).
    Armed,
    /// Blob larger than [`MAX_BLOB`].
    TooLarge,
    /// Flash or format error from `sequential-storage`.
    Flash,
}

/// Settings blob store.
pub struct SettingsStore {
    map: MapStorage<(), Region, Cache<Uncached, Uncached, Uncached, ()>>,
    buf: [u8; MAX_BLOB + 32],
    is_disarmed: fn() -> bool,
}

impl SettingsStore {
    /// Take the flash peripheral. `is_disarmed` must return true only while
    /// the power stage is off.
    pub fn new(flash: Peri<'static, FLASH>, is_disarmed: fn() -> bool) -> Self {
        let region = Flash::new_blocking(flash)
            .into_blocking_regions()
            .bank1_region3;
        Self {
            map: MapStorage::new(
                BlockingAsync::new(region),
                MapConfig::new(START..END),
                Cache::new_uncached(),
            ),
            buf: [0; MAX_BLOB + 32],
            is_disarmed,
        }
    }
}

impl ConfigStore for SettingsStore {
    type Error = StorageError;

    fn load(&mut self, out: &mut [u8]) -> Result<Option<usize>, StorageError> {
        // BlockingAsync futures complete immediately.
        let item: Option<&[u8]> =
            embassy_futures::block_on(self.map.fetch_item(&mut self.buf, &()))
                .map_err(|_| StorageError::Flash)?;
        match item {
            None => Ok(None),
            Some(data) if data.len() <= out.len() => {
                out[..data.len()].copy_from_slice(data);
                Ok(Some(data.len()))
            }
            Some(_) => Err(StorageError::TooLarge),
        }
    }

    fn save(&mut self, data: &[u8]) -> Result<(), StorageError> {
        if !(self.is_disarmed)() {
            return Err(StorageError::Armed);
        }
        if data.len() > MAX_BLOB {
            return Err(StorageError::TooLarge);
        }
        embassy_futures::block_on(self.map.store_item(&mut self.buf, &(), &data))
            .map_err(|_| StorageError::Flash)
    }
}
