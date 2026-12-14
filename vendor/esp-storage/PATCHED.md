# esp-storage 0.10.0, patched for debug-mate-fw

License: MIT OR Apache-2.0, as upstream (`LICENSE-MIT`, `LICENSE-APACHE`: the esp-hal repository's
files, which the crates.io package does not carry); the patch is under the same terms.

The crates.io 0.10.0 release (the version dm-fw uses) with one change in `src/hardware.rs`, marked
`debug-mate-fw patch`:

- `get_flash_size()` returns 8 MB instead of decoding the hardware RDID command. After a reset out of
  the ROM download mode (a boot after `esptool`, `tools/flash.sh`, `dmctl update --via-rom` — the
  repair path of the boot area update) the RDID value read at `FlashStorage::new` is garbage, the
  size came out as 0 and every operation of the firmware failed with `OutOfBounds`: no settings, no
  OTA ("image too large for the app slot": the slot size read as 0), no boot info (found on HW, #83).
  The XIAO Debug Mate has exactly one flash chip, 8 MB (`partitions.csv`, `sdkconfig.defaults`).
