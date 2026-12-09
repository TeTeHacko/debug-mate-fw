//! Direct use of SWD from firmware code (not through DAP packets): connect, power up the debug
//! domain, read the target's memory through AP 0 (MEM-AP).
//!
//! It is the same transfer code the DAP command processor runs ([`crate::swd`]), so a [`Session`]
//! and a host's `OpenOCD` see the same line behavior. The firmware uses it for the target
//! identification (`dm-fw`'s `target.rs`): it must only be created while no debugger is
//! connected, because it takes the pins (`port_setup`) and gives them back (`port_off`).
//!
//! The API is **read-only on the target**: there is no memory write on purpose (the Mate only
//! reads boards it does not own). The only writes are to the debug port itself (ABORT, CTRL/STAT,
//! SELECT) and to the MEM-AP's CSW / TAR, which are the probe's own registers.

use crate::dap::Config;
use crate::io::SwdIo;
use crate::proto::{
    ACK_ERROR, ACK_FAULT, ACK_OK, ACK_WAIT, DP_ABORT, DP_CTRL_STAT, DP_RDBUFF, DP_SELECT,
    TRANSFER_APNDP, TRANSFER_RNW,
};
use crate::swd::Swd;

/// MEM-AP CSW register (bank 0).
const AP_CSW: u32 = 0x00;
/// MEM-AP TAR register.
const AP_TAR: u32 = 0x04;
/// MEM-AP DRW register.
const AP_DRW: u32 = 0x0C;
/// CSW: 32-bit access, auto-increment single, `HProt` / `MasterType` as the usual debuggers set.
const CSW_32_INC: u32 = 0x2300_0012;
/// CTRL/STAT: `CSYSPWRUPREQ` | `CDBGPWRUPREQ`.
const PWRUP_REQ: u32 = 0x5000_0000;
/// CTRL/STAT: `CSYSPWRUPACK` | `CDBGPWRUPACK`.
const PWRUP_ACK: u32 = 0xA000_0000;
/// ABORT: clear the sticky error flags (`STKCMPCLR | STKERRCLR | WDERRCLR | ORUNERRCLR`).
const ABORT_CLEAR: u32 = 0x1E;
/// Power-up ACK polls before giving up (as the C probe).
const POWERUP_POLLS: u32 = 20;
/// WAIT retries per transfer (`DAP_TransferConfigure` default of the C probe).
const WAIT_RETRIES: u32 = 100;
/// TAR auto-increment is only guaranteed within a 1 KB block (`ADIv5`).
const TAR_BLOCK: u32 = 0x400;

/// Why an SWD operation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Nobody answered (ACK 7 / no target), or a protocol error; the raw ACK is attached.
    NoTarget(u32),
    /// The target kept answering WAIT after all retries.
    Wait,
    /// The target answered FAULT (a sticky error flag is cleared again).
    Fault,
    /// A read had a parity error.
    Parity,
    /// The debug domain did not acknowledge the power-up request.
    PowerUp,
    /// A memory address that is not 4-byte aligned.
    Unaligned,
}

/// An SWD connection to the target's DP and MEM-AP 0, over a borrowed [`SwdIo`].
///
/// Create it with [`Session::new`], run [`connect`](Session::connect), [`open_memory`](Session::open_memory),
/// then the reads, and always end with [`close`](Session::close) (it powers the debug domain down
/// and releases the pins).
pub struct Session<'a, IO: SwdIo> {
    io: &'a mut IO,
    swd: Swd,
    /// The DP answered the IDCODE read: a debug power-down is worth writing in `close`.
    answered: bool,
}

impl<'a, IO: SwdIo> Session<'a, IO> {
    /// Takes the pins (`port_setup`) and sets the SWCLK frequency (`clock_hz`, as `DAP_SWJ_Clock`
    /// with the DAP `config`'s timing constants). Turnaround 1, no data phase, no idle cycles.
    pub fn new(io: &'a mut IO, config: &Config, clock_hz: u32) -> Self {
        io.port_setup();
        let mut swd = Swd {
            fast: false,
            delay: 1,
            turnaround: 1,
            data_phase: false,
            idle_cycles: 0,
            timestamp: 0,
        };
        swd.set_clock(config, clock_hz.max(1));
        Self {
            io,
            swd,
            answered: false,
        }
    }

    /// Line reset, JTAG-to-SWD switch, line reset, idle, then reads the DP IDCODE (DPIDR) and
    /// clears the sticky errors. Returns the DPIDR.
    ///
    /// # Errors
    /// [`Error::NoTarget`] (nothing answers) or any transfer error of the DPIDR read.
    pub fn connect(&mut self) -> Result<u32, Error> {
        const ONES: [u8; 7] = [0xFF; 7];
        self.swd.swj_sequence(self.io, 51, &ONES);
        self.swd.swj_sequence(self.io, 16, &[0x9E, 0xE7]);
        self.swd.swj_sequence(self.io, 51, &ONES);
        self.swd.swj_sequence(self.io, 8, &[0]);
        let idcode = self.dp_read(0x00)?;
        self.answered = true;
        // Best effort: the ABORT write only clears flags.
        let _ = self.dp_write(DP_ABORT, ABORT_CLEAR);
        Ok(idcode)
    }

    /// Requests the system and debug power domains and waits for both ACK bits.
    ///
    /// # Errors
    /// [`Error::PowerUp`] if they do not come up in time, or a transfer error.
    pub fn power_up(&mut self) -> Result<(), Error> {
        self.dp_write(DP_CTRL_STAT, PWRUP_REQ)?;
        for _ in 0..POWERUP_POLLS {
            if self.dp_read(DP_CTRL_STAT)? & PWRUP_ACK == PWRUP_ACK {
                return Ok(());
            }
        }
        Err(Error::PowerUp)
    }

    /// Selects AP 0 / bank 0 and sets 32-bit auto-incrementing accesses (what makes memory
    /// readable; it fails on a read-protected target, whose AP answers FAULT).
    ///
    /// # Errors
    /// A transfer error.
    pub fn select_ap0(&mut self) -> Result<(), Error> {
        self.dp_write(DP_SELECT, 0)?;
        self.ap_write(AP_CSW, CSW_32_INC)
    }

    /// [`power_up`](Session::power_up) and [`select_ap0`](Session::select_ap0): after this the
    /// memory can be read.
    ///
    /// # Errors
    /// The error of either step.
    pub fn open_memory(&mut self) -> Result<(), Error> {
        self.power_up()?;
        self.select_ap0()
    }

    /// Reads the 32-bit word at `addr`.
    ///
    /// # Errors
    /// [`Error::Unaligned`] or a transfer error.
    pub fn read32(&mut self, addr: u32) -> Result<u32, Error> {
        if addr & 3 != 0 {
            return Err(Error::Unaligned);
        }
        self.ap_write(AP_TAR, addr)?;
        self.ap_read_posted(AP_DRW)?;
        self.dp_read(DP_RDBUFF)
    }

    /// Reads `out.len()` words from `addr` with the TAR auto-increment. A read never crosses a
    /// 1 KB boundary without rewriting TAR (it wraps on some targets; the nRF52 UF2 bootloader
    /// version read as garbage once).
    ///
    /// # Errors
    /// [`Error::Unaligned`] or a transfer error; `out` is partly filled then.
    pub fn read_block(&mut self, mut addr: u32, out: &mut [u32]) -> Result<(), Error> {
        if addr & 3 != 0 {
            return Err(Error::Unaligned);
        }
        let mut done = 0usize;
        while done < out.len() {
            let room = ((TAR_BLOCK - (addr & (TAR_BLOCK - 1))) / 4) as usize;
            let n = room.min(out.len() - done);
            self.ap_write(AP_TAR, addr)?;
            // Post the first read; every following read returns the previous word, the last
            // one comes from RDBUFF (`DAP_TransferBlock`).
            self.ap_read_posted(AP_DRW)?;
            for slot in &mut out[done..done + n - 1] {
                *slot = self.ap_read_posted(AP_DRW)?;
            }
            out[done + n - 1] = self.dp_read(DP_RDBUFF)?;
            done += n;
            addr = addr.wrapping_add(n as u32 * 4);
        }
        Ok(())
    }

    /// Powers the debug domain down (left up, an nRF52 draws about 1 mA more) and releases the pins.
    pub fn close(mut self) {
        if self.answered {
            let _ = self.dp_write(DP_CTRL_STAT, 0);
        }
        self.io.port_off();
    }

    /// One transfer, repeated on WAIT; FAULT clears the sticky flags before it is reported.
    fn xfer(&mut self, request: u32, data: &mut u32) -> Result<(), Error> {
        let mut retries = WAIT_RETRIES;
        loop {
            let ack = self.swd.transfer(self.io, request, data);
            match ack {
                ACK_OK => return Ok(()),
                ACK_WAIT if retries > 0 => retries -= 1,
                ACK_WAIT => return Err(Error::Wait),
                ACK_FAULT => {
                    let mut abort = ABORT_CLEAR;
                    self.swd.transfer(self.io, DP_ABORT, &mut abort);
                    return Err(Error::Fault);
                }
                ACK_ERROR => return Err(Error::Parity),
                other => return Err(Error::NoTarget(other)),
            }
        }
    }

    fn dp_read(&mut self, addr: u32) -> Result<u32, Error> {
        let mut v = 0;
        self.xfer(TRANSFER_RNW | (addr & 0x0C), &mut v)?;
        Ok(v)
    }

    fn dp_write(&mut self, addr: u32, mut v: u32) -> Result<(), Error> {
        self.xfer(addr & 0x0C, &mut v)
    }

    fn ap_write(&mut self, addr: u32, mut v: u32) -> Result<(), Error> {
        self.xfer(TRANSFER_APNDP | (addr & 0x0C), &mut v)
    }

    /// An AP read returns the result of the previous AP read and posts the new one.
    fn ap_read_posted(&mut self, addr: u32) -> Result<u32, Error> {
        let mut v = 0;
        self.xfer(TRANSFER_APNDP | TRANSFER_RNW | (addr & 0x0C), &mut v)?;
        Ok(v)
    }
}
