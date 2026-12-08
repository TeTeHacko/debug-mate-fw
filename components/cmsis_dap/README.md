# cmsis_dap

`vendor/` = verbatim files from [ARM-software/CMSIS-DAP](https://github.com/ARM-software/CMSIS-DAP)
@ `12636590eec66fae2d1bba4518749426ad5a4595` (2026-07-15, DAP FW 2.1.2), licensed Apache-2.0
(`vendor/LICENSE`). Only `DAP.c`, `SW_DP.c`, `DAP_vendor.c` and `DAP.h` were taken, nothing from the stock
Seeed firmware (unclear license).

**Modifications** (each marked `debug-mate-fw:`; carry them over when updating from upstream):

- `DAP.h` — an `#elif defined(__XTENSA__)` branch for `PIN_DELAY_SLOW` (the ARM version is Thumb inline assembly).
- `DAP.c` `DAP_Delay` — skips the delay for 0 µs: `PIN_DELAY_SLOW` decrements before testing, so 0 wrapped to
  2³² iterations and froze the DAP for ~53 s. Upstream bug.
- `DAP.c` `DAP_SWJ_Pins` — the wait compares only the pin's bit of `value`: upstream shifted without masking, so
  with a higher bit also set (e.g. nRESET) the comparison never matched and every wait ran into its timeout.

`tests/native/test_cmsis_dap.cpp` builds `DAP.c` on the host against mocked pins and covers both fixes.

`port/` = our code: `DAP_config.h` (ESP32-S3 pins, see `docs/HARDWARE.md` §2) and a minimal
`cmsis_compiler.h`. The USB transport (vendor bulk, CMSIS-DAP v2) is in `main/dap.c`.
