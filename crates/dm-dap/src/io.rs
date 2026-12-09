//! The pins and timing the DAP needs from the firmware.

/// What the firmware implements with GPIOs (SWCLK = IO39, SWDIO = IO40, nRESET = IO47 on the Mate).
///
/// Every method is tiny and meant to be inlined: the bit-bang loops are generic over the
/// implementation, so a GPIO write compiles to one register store (~4 MHz SWCLK target).
/// Levels are logic levels: `true` = high.
pub trait SwdIo {
    /// `PORT_SWD_SETUP`: SWCLK and SWDIO outputs at logic 1, nRESET released.
    fn port_setup(&mut self);
    /// `PORT_OFF`: SWCLK and SWDIO high-impedance, nRESET released.
    fn port_off(&mut self);

    /// Drives SWCLK (the pin is an output while the port is set up).
    fn swclk_write(&mut self, high: bool);
    /// Reads back SWCLK.
    fn swclk_read(&mut self) -> bool;

    /// Sets the SWDIO output latch (visible on the pin only while the output is enabled).
    fn swdio_write(&mut self, high: bool);
    /// Reads the SWDIO pin.
    fn swdio_read(&mut self) -> bool;
    /// Enables (`true`) or disables (`false`, turnaround / target drives) the SWDIO output driver.
    fn swdio_output(&mut self, enable: bool);

    /// nRESET is open drain: `false` pulls the target into reset, `true` releases the line.
    fn nreset_write(&mut self, high: bool);
    /// Reads the nRESET pin.
    fn nreset_read(&mut self) -> bool;

    /// Busy-waits `iterations` turns of a loop that takes
    /// [`Config::delay_slow_cycles`](crate::Config::delay_slow_cycles) CPU cycles each (`PIN_DELAY_SLOW`).
    /// Called after every SWCLK edge below the fast-clock threshold; `iterations >= 1`.
    fn delay(&mut self, iterations: u32);

    /// Free-running counter ticking at [`Config::timestamp_clock`](crate::Config::timestamp_clock) Hz
    /// (`TIMESTAMP_GET`), e.g. the CPU cycle counter. Wraps at 2^32.
    fn timestamp(&mut self) -> u32;

    /// `RESET_TARGET`: a device-specific reset sequence. Returns `true` if one was executed (reported
    /// as "implemented" in the `DAP_ResetTarget` response). The Mate has none.
    #[inline]
    fn reset_target(&mut self) -> bool {
        false
    }
    /// `LED_CONNECTED_OUT` (`HostStatus`, debugger connected).
    #[inline]
    fn led_connected(&mut self, _on: bool) {}
    /// `LED_RUNNING_OUT` (`HostStatus`, target running).
    #[inline]
    fn led_running(&mut self, _on: bool) {}
}
