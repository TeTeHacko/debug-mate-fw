use esp_rom_sys as _;
use esp_rom_sys::rom::spiflash::*;
use procmacros::ram;

use crate::maybe_with_critical_section;

#[ram]
pub(crate) fn spiflash_read(src_addr: u32, data: *const u32, len: u32) -> i32 {
    maybe_with_critical_section(|| unsafe { esp_rom_spiflash_read(src_addr, data, len) })
}

#[ram]
pub(crate) fn spiflash_unlock() -> i32 {
    maybe_with_critical_section(|| unsafe { esp_rom_spiflash_unlock() })
}

#[ram]
pub(crate) fn spiflash_erase_sector(sector_number: u32) -> i32 {
    maybe_with_critical_section(|| unsafe { esp_rom_spiflash_erase_sector(sector_number) })
}

#[ram]
pub(crate) fn spiflash_erase_block(block_number: u32) -> i32 {
    maybe_with_critical_section(|| unsafe { esp_rom_spiflash_erase_block(block_number) })
}

#[ram]
pub(crate) fn spiflash_write(dest_addr: u32, data: *const u32, len: u32) -> i32 {
    maybe_with_critical_section(|| unsafe { esp_rom_spiflash_write(dest_addr, data, len) })
}

#[ram]
pub(crate) fn spiflash_write_encrypted(dest_addr: u32, data: *mut u32, len: u32) -> i32 {
    maybe_with_critical_section(|| {
        let rc = unsafe { esp_rom_spiflash_write_encrypted(dest_addr, data, len) };
        if rc == 0 {
            // Some chips turn the cache off to invalidate it, which no interrupt handler in
            // flash must interrupt.
            crate::mmu::invalidate_flash_cache(dest_addr, len);
        }
        rc
    })
}

pub(crate) fn read_flash_encrypted(
    offset: u32,
    bytes: &mut [u8],
) -> Result<(), crate::FlashStorageError> {
    crate::mmu::read_flash_encrypted(offset, bytes)
}

/// The flash size (debug-mate-fw patch: a constant on the chips with RDID detection).
pub(crate) fn get_flash_size() -> u32 {
    // On ESP32 the hardware RDID mechanism does not work reliably, so we
    // read the flash size from the ROM global `g_rom_flashchip` instead.
    #[cfg(esp32)]
    {
        #[repr(C)]
        struct RomSpiflashChip {
            device_id: u32,
            chip_size: u32,
        }
        unsafe extern "C" {
            static g_rom_flashchip: RomSpiflashChip;
        }
        unsafe { g_rom_flashchip.chip_size }
    }

    #[cfg(not(esp32))]
    {
        // debug-mate-fw patch: the hardware RDID gives garbage after a reset out of the ROM download
        // mode (a boot after esptool / `tools/flash.sh` / a boot area repair through the ROM): the
        // size came out as 0 and every flash operation failed with `OutOfBounds`. The XIAO Debug
        // Mate has one flash chip, 8 MB: no detection. See vendor/esp-storage/PATCHED.md.
        8 * 1024 * 1024
    }
}
