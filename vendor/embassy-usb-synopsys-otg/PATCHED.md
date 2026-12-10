# embassy-usb-synopsys-otg 0.4.0, patched for debug-mate-fw

License: MIT OR Apache-2.0, as upstream (`LICENSE-MIT`, `LICENSE-APACHE`: the embassy repository's
files, which the crates.io package does not carry); the patches are under the same terms.

The crates.io 0.4.0 release (the version esp-hal 1.2.3, the latest, depends on) with these changes in
`src/lib.rs`, marked `debug-mate-fw patch`:

- `unless_new_setup`: every wait of a control stage (`data_out`, `data_in`, the status stage,
  `accept`) ends when the next SETUP is handed over (STUP), as 0.5.0's
  `abort_on_new_setup_or_reset` does in part;
- a SETUP drops an unread EP0 OUT packet in the interrupt: with interrupts delayed (a flash
  erase), a status ZLP, the next SETUP and its data stage queued up in the RX FIFO, and 0.4.0
  discarded the new data as an overflow of EP0's one-packet buffer — `data_out` returned the stale
  packet (an OTA begin with a garbage size) or waited forever;
- EP0 OUT is armed completely when a SETUP is taken, and an OUT endpoint is re-enabled (EPENA, not
  only CNAK) after each packet, as 0.5.0 does: the core clears EPENA after a transfer, and with EP0
  OUT disabled a SETUP raised no STUP — the pipe waited in `setup()` forever (stall record: EPENA 0,
  SETUPs received but not taken);
- `SETUP_LOG`: the last four SETUP packets as the interrupt received them, for the stall record;
- `CONTROL_DEBUG`: SETUPs received / taken and the pipe's current wait, for the firmware's USB stall
  watch (`crates/dm-fw/src/usbwatch.rs`), which records the state and restarts the Mate when the
  control pipe stops taking SETUPs;
- a ring of 8 received packets per OUT endpoint other than EP0 (`OutRing`): the endpoint is armed
  for as many packets as the ring has free slots, the interrupt moves each packet from the RX FIFO
  into it and arms it again when the transfer completes (XFRC, now unmasked in DOEPMSK), `read`
  takes from the ring. 0.4.0 held one packet and armed the endpoint for the next only in `read`, so
  every 64 bytes waited for the task (an update's data ~320 KB/s; now as C's TinyUSB, ~450).
- `IN_FIFO_WORDS`: the firmware can give an IN endpoint a TX FIFO of several packets (the CDC data
  endpoint: 80 words); `write` on such an endpoint takes up to its FIFO as one transfer, and a
  longer buffer (up to 1023 packets) as one transfer whose packets go into the FIFO as room frees
  up (TXFE), as 0.5.0's `write_transfer` — with 0.5.0's `InXferGuard`, which stops the endpoint and
  flushes its FIFO when such a write is dropped (a timeout) half way. 0.4.0 sent one packet per
  transfer; behind a USB 2.0 hub the host then often took the next one only in the next frame
  (~64 KB/s for the UART bridge's 5 Mbaud stream). With the bridge's two-buffer CDC pipeline
  (`crates/dm-fw/src/bridge.rs`: up to 2 KB per transfer, the next one queued while one is in
  flight) the stream goes at ~490 KiB/s, as C's TinyUSB.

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
