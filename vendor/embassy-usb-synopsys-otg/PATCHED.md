# embassy-usb-synopsys-otg 0.4.0, patched for debug-mate-fw

License: MIT OR Apache-2.0, as upstream (`LICENSE-MIT`, `LICENSE-APACHE`: the embassy repository's
files, which the crates.io package does not carry); the patches are under the same terms.

The crates.io 0.4.0 release (the version esp-hal 1.2.3, the latest, depends on) with these changes in
`src/lib.rs`, marked `debug-mate-fw patch`:

- `unless_new_setup`: every wait of a control stage (`data_out`, `data_in`, the status stage,
  `accept`) ends when the next SETUP is handed over (STUP), as 0.5.0's
  `abort_on_new_setup_or_reset` does in part;
- **buffer DMA mode** (as TinyUSB's DWC2 port with `CFG_TUD_DWC2_DMA_ENABLE`, which the C
  firmware's esp_tinyusb uses): GAHBCFG DMAEN with INCR4 bursts, GDFIFOCFG EPINFOBASE below the
  DMA address words (one per endpoint and direction at the top of the FIFO RAM). The CPU never
  reads the RX FIFO: in slave mode the ESP32-S3 core now and then handed out an invalid RX status
  entry (PKTSTS 0, a non-existent endpoint) and the read pointer ended one word off — a control
  OUT data stage arrived shifted by four bytes (~5 % of the UART bridge's `UART_TX` requests while
  IN traffic ran). RXFLVL is never unmasked;
  - EP0 SETUPs by DMA into a static buffer (DOEPDMA0, STUPCNT 3, a 48-byte guard before it for the
    erratum "Device Controller does not drop short SETUP packets"); at "SETUP phase done" the last
    valid SETUP is the 8 bytes before DOEPDMA0. A SETUP drops an unread EP0 OUT packet and stops
    an unfinished EP0 IN transfer (TinyUSB). EP0 OUT is armed for one packet per data / status
    stage packet (`data_out` knows the last one) and set up for SETUPs again after the last, after
    a SETUP without a data stage, after `reject` and at a bus reset;
  - OUT endpoints other than EP0 (FS, packets of up to 64 bytes) receive into a ring of 8
    word-aligned slots (`OutRing`): armed for one packet into the next free slot, the interrupt
    publishes it at XFRC and arms the next at once, `read` takes from the ring. One packet per
    transfer, so a full packet is at hand at once (CMSIS-DAP's request / response). 0.4.0 held
    one packet and armed the endpoint again only in `read` (an update's data ~320 KB/s);
  - IN data from a word-aligned bounce buffer per endpoint in internal RAM (callers' buffers may
    be in flash or PSRAM, which the core's DMA cannot reach), carved from the buffer given to
    `Driver::new` (its OUT buffer before): the max packet size, or `IN_XFER_BYTES` for the
    endpoint. A `write` that fits is one transfer of several packets, a longer one goes out in
    such transfers one after the other; the last one is left running (its data is the driver's),
    so dropping a `write` that waits for the previous transfer leaves nothing half sent. 0.4.0
    sent one packet per transfer; behind a USB 2.0 hub the host then often took the next only in
    the next frame (~64 KB/s for the UART bridge's 5 Mbaud stream; now ~490 KiB/s with the
    bridge's 2 KB transfers, `crates/dm-fw/src/bridge.rs`);
  - `IN_FIFO_WORDS`: the firmware can give an IN endpoint a TX FIFO of several packets (the CDC
    data endpoint: 80 words), which the DMA keeps filled ahead of the host's IN tokens;
  - `CONTROL_DEBUG_EP0`: EP0 DMA events (EP0 OUT set up again while still enabled elsewhere, a
    SETUP pointer outside the buffer) for the firmware's `DIAG`;
- `SETUP_LOG`: the last four SETUP packets as the interrupt received them, for the stall record;
- `CONTROL_DEBUG`: SETUPs received / taken and the pipe's current wait, for the firmware's USB stall
  watch (`crates/dm-fw/src/usbwatch.rs`), which records the state and restarts the Mate when the
  control pipe stops taking SETUPs;
- DCFG.NZLSOHSK and GUSBCFG.TOCAL = 7 as TinyUSB's init;
- `src/otg_v1.rs`: the DIEPDMA register accessor (`diepdma`), missing from 0.4.0.

Background (found on HW, 2026-12-08): when the host gives up on a control transfer — it timed out
while the Mate had its interrupts off — 0.4.0's control pipe can wait for that transfer forever and
EP0 never answers again (a USB reset from the host or a replug cures it). The stall record showed
the pipe in the status stage with SETUPs received but no STUP (EP0 OUT not enabled), so the abort
above does not cover every case; 0.5.0 reworked the whole EP0 handling for it, and a partial
backport of that (taking a SETUP before STUP) corrupted the RX FIFO. The stall watch restarts the
Mate if it happens; the firmware's interrupt-off windows (64 KB flash erases, ~0.3 s) stay well
under the host's time-outs.

0.5.0 needs embassy-usb-driver 0.3, which esp-hal 1.2.3 does not use: drop this copy and the
`[patch.crates-io]` entry once esp-hal moves to 0.5.

License: MIT OR Apache-2.0 (unchanged, see `Cargo.toml`).
