//! Firmware update over USB: the order the host's requests are accepted in and the status it
//! polls — port of `dm_ota.c`. Pure logic; the firmware writes the image into the other app slot
//! in its own task, the USB task only checks requests against this state machine.
//!
//! Host side: `begin(size)` → wait for READY → bulk OUT chunks of [`CHUNK`] bytes, each only when
//! at most one earlier chunk is not written yet (two receive buffers: USB and the flash write
//! overlap) → wait until all is written → finish → DONE.

/// Size of one bulk chunk (and of a receive buffer).
pub const CHUNK: u32 = 4096;
/// Size of the packed status (`"<BBBBIII"`: state, error, the running image awaits its
/// confirmation, target, size, written, `esp_err_t`).
pub const STATUS_SIZE: usize = 16;
/// Chunks received but not written yet, at most.
pub const BUFFERS: u32 = 2;
/// An update (BUSY or READY) with no progress and no command for this long is aborted by
/// [`Ota::expire`]: a host that vanished must not wedge the Mate until a restart.
pub const TIMEOUT_MS: u32 = 10_000;

/// Update state (`dm_ota_state_t`); the discriminants are the wire values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum State {
    /// Nothing in progress.
    #[default]
    Idle = 0,
    /// The OTA task is working (begin / a chunk / finish).
    Busy = 1,
    /// Waits for the chunk at offset `written` (or finish when `written == size`).
    Ready = 2,
    /// The new image is the boot partition; the Mate reboots.
    Done = 3,
    /// See [`Error`]; a new begin starts over.
    Error = 4,
}

/// Error code (`dm_ota_err_t`); the discriminants are the wire values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Error {
    /// No error.
    #[default]
    Ok = 0,
    /// Larger than the app slot (or 0).
    Size = 1,
    /// `esp_ota_begin` failed.
    Begin = 2,
    /// `esp_ota_write` failed.
    Write = 3,
    /// `esp_ota_end`: not a valid image for this chip (checksum, SHA-256, header).
    Image = 4,
    /// A valid image of another firmware (project name).
    Project = 5,
    /// `esp_ota_set_boot_partition` failed.
    Boot = 6,
    /// Data arrived when the Mate was not ready for it.
    Data = 7,
    /// Boot area target: equal to what is installed, nothing was written (the host counts it as
    /// success).
    Same = 8,
    /// Not acceptable as a bootloader / table (the `esp_err` is the [`crate::bootarea::Cause`]).
    BadImage = 9,
    /// A table the rules of `bootarea` refuse (the `esp_err` is the cause).
    Incompat = 10,
    /// A table update, but the bootloader at 0x0 is older than generation 2.
    NeedBl = 11,
    /// The read-back is still wrong after the retries: the boot area is dirty, no reboot.
    Commit = 12,
}

/// What an update replaces (`dm_ota_target_t`); the discriminants are the wire values (status
/// byte 3; an older firmware reports 0 = the app).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum Target {
    /// The other app slot.
    #[default]
    App = 0,
    /// The 2nd-stage bootloader at 0x0 (through the staging area, `bootarea`).
    Bootloader = 1,
    /// The partition table at 0x8000 (through the staging area).
    Table = 2,
}

impl Target {
    /// From the wire value; `None` for an unknown one.
    #[must_use]
    pub fn from_wire(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::App),
            1 => Some(Self::Bootloader),
            2 => Some(Self::Table),
            _ => None,
        }
    }
}

/// Partial USB chunk, scoped to a single update generation.
#[derive(Default)]
pub struct RxChunk {
    generation: u32,
    fill: usize,
}

impl RxChunk {
    /// Append to the scratch chunk. Returns its length once ready to publish.
    ///
    /// # Errors
    /// Returns `Error::Data` if the packet would exceed the expected chunk length.
    pub fn push(
        &mut self,
        generation: u32,
        want: usize,
        packet: &[u8],
        chunk: &mut [u8; CHUNK as usize],
    ) -> Result<Option<usize>, Error> {
        if self.generation != generation {
            self.generation = generation;
            self.fill = 0;
        }
        let end = self.fill + packet.len();
        if end > want || end > chunk.len() {
            self.fill = 0;
            return Err(Error::Data);
        }
        chunk[self.fill..end].copy_from_slice(packet);
        self.fill = end;
        if end == want {
            self.fill = 0;
            Ok(Some(end))
        } else {
            Ok(None)
        }
    }
}

/// The update state (`dm_ota_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Ota {
    /// Current state.
    pub state: State,
    /// Error code, meaningful in [`State::Error`].
    pub err: Error,
    /// What the update replaces.
    pub target: Target,
    /// Image size announced by `begin`.
    pub size: u32,
    /// Bytes in complete chunks received over USB.
    pub received: u32,
    /// Bytes written to flash.
    pub written: u32,
    /// The ESP-IDF `esp_err_t` of the failure.
    pub esp_err: u32,
    /// Time (ms, the caller's clock) of the last progress, see [`Ota::touch`].
    pub touched: u32,
}

impl Ota {
    /// Port of `dm_ota_init()`: a fresh, idle state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Port of `dm_ota_begin()`: a new update of `size` bytes into a slot of `cap` bytes. Always
    /// accepted (`true`; unlike C, which refused while BUSY and so could stay wedged after a host
    /// died mid-update): an update in progress is dropped and the new one starts over. The result
    /// is BUSY, or ERROR/[`Error::Size`] for a bad size (the status tells why).
    pub fn begin(&mut self, size: u32, cap: u32) -> bool {
        self.begin_target(Target::App, size, cap)
    }

    /// Port of `dm_ota_begin_target()`: the same for a `target`; the capacity of a boot area
    /// target is its staging area's (`bootarea::CAP_*`), `cap` is ignored for it.
    pub fn begin_target(&mut self, target: Target, size: u32, cap: u32) -> bool {
        let touched = self.touched;
        *self = Self::new();
        self.touched = touched;
        self.target = target;
        let cap = match target {
            Target::App => cap,
            Target::Bootloader => crate::bootarea::CAP_BOOTLOADER,
            Target::Table => crate::bootarea::CAP_TABLE,
        };
        self.size = size;
        if size == 0 || size > cap {
            self.fail(Error::Size, 0);
            return true;
        }
        self.state = State::Busy;
        true
    }

    /// Port of `dm_ota_expect()`: how many bytes the next chunk to receive has; 0 = not ready for
    /// data (not READY, all received, or both buffers full). Its buffer is
    /// `(received / CHUNK) % BUFFERS`.
    #[must_use]
    pub fn expect(&self) -> u32 {
        if self.state != State::Ready
            || self.received >= self.size
            || self.received.wrapping_sub(self.written) >= BUFFERS * CHUNK
        {
            return 0;
        }
        (self.size - self.received).min(CHUNK)
    }

    /// Port of `dm_ota_received()`: a complete chunk of `len` bytes is in its buffer.
    pub fn received(&mut self, len: u32) {
        self.received = self.received.wrapping_add(len);
    }

    /// Port of `dm_ota_ready()` (the OTA task): begin done → READY. Only from BUSY: an abort that
    /// came while the task prepared the slot stays IDLE.
    pub fn ready(&mut self) {
        if self.state == State::Busy {
            self.state = State::Ready;
        }
    }

    /// Port of `dm_ota_to_write()`: bytes of the next received chunk to write (0 = none).
    #[must_use]
    pub fn to_write(&self) -> u32 {
        if self.state != State::Ready || self.written >= self.received {
            return 0;
        }
        (self.received - self.written).min(CHUNK)
    }

    /// Port of `dm_ota_wrote()`: that chunk of `len` bytes is in flash.
    pub fn wrote(&mut self, len: u32) {
        self.written = self.written.wrapping_add(len);
    }

    /// Port of `dm_ota_finish_ok()`: READY and the whole image written.
    #[must_use]
    pub fn finish_ok(&self) -> bool {
        self.state == State::Ready && self.written == self.size
    }

    /// Port of `dm_ota_finishing()`: → BUSY while the image is verified.
    pub fn finishing(&mut self) {
        self.state = State::Busy;
    }

    /// Port of `dm_ota_fail()`: → ERROR with the given codes.
    pub fn fail(&mut self, err: Error, esp_err: u32) {
        self.state = State::Error;
        self.err = err;
        self.esp_err = esp_err;
    }

    /// Port of `dm_ota_done()`: → DONE.
    pub fn done(&mut self) {
        self.state = State::Done;
    }

    /// Port of `dm_ota_abort()`: → IDLE from every state, BUSY included (C waited for the task
    /// there). The task notices that its update is gone and leaves the slot unactivated.
    pub fn abort(&mut self) {
        let touched = self.touched;
        *self = Self::new();
        self.touched = touched;
    }

    /// Progress or a command at `now_ms`: restarts the [`TIMEOUT_MS`] clock.
    pub fn touch(&mut self, now_ms: u32) {
        self.touched = now_ms;
    }

    /// An update (BUSY or READY) idle for [`TIMEOUT_MS`] at `now_ms`.
    #[must_use]
    pub fn timed_out(&self, now_ms: u32) -> bool {
        matches!(self.state, State::Busy | State::Ready)
            && now_ms.wrapping_sub(self.touched) >= TIMEOUT_MS
    }

    /// The watchdog: aborts a [`timed_out`](Self::timed_out) update; true if it did.
    pub fn expire(&mut self, now_ms: u32) -> bool {
        let t = self.timed_out(now_ms);
        if t {
            self.abort();
        }
        t
    }

    /// Port of `dm_ota_status_pack()`: `"<BBBBIII"` = state, error, unconfirmed, 0, size, written, `esp_err`,
    /// with byte 2 = `unconfirmed` (1 = the running image is new and not yet confirmed by the
    /// health check, see `health`; 0 = confirmed or nothing to confirm; an older firmware sends 0).
    #[must_use]
    pub fn status_pack(&self, unconfirmed: bool) -> [u8; STATUS_SIZE] {
        let mut out = [0u8; STATUS_SIZE];
        out[0] = self.state as u8;
        out[1] = self.err as u8;
        out[4..8].copy_from_slice(&self.size.to_le_bytes());
        out[8..12].copy_from_slice(&self.written.to_le_bytes());
        out[12..16].copy_from_slice(&self.esp_err.to_le_bytes());
        out[2] = u8::from(unconfirmed);
        out[3] = self.target as u8;
        out
    }
}
