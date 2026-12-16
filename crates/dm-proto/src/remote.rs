//! Remote control of the Mate from a PC via USB vendor control requests on EP0 (`bmRequestType`:
//! vendor, recipient device) — port of `dm_remote.h` / `dm_remote.c`. Consumes no IN endpoint
//! (limit of 4 on the S3) and does not interfere with the transparent CDC bridge. Host tool:
//! `tools/dmctl.py`.
//!
//! This is a wire protocol shared with the host: request numbers and payload layouts are
//! byte-exact (little endian, independent of any struct layout) and tested against the C header.
//!
//! Status (`GET_STATUS`, IN) — Python struct format `"<BBBBIfffffIIIIB"` (45 B; firmware before the
//! backlight byte sends the first 44 B, which [`Status::unpack`] still accepts):
//! `u8` version (=1), `u8` target (0 XIAO, 1 Grove), `u8` range, `u8` flags, `u32` baud,
//! `f32` `voltage_v`, `current_a`, `power_w`, `f32` `charge_ah`, `energy_wh` (session statistics),
//! `u32` `elapsed_s`, `uart_rx`, `uart_tx`, `uptime_ms`, `u8` `backlight` (offset 44, display
//! backlight %, 5..100 in steps of 5; 0 = not reported).

/// Protocol version in the first status byte (`DM_REMOTE_VERSION`).
pub const REMOTE_VERSION: u8 = 1;

/// Encode the first word of a DIAG reply from an ESP32-S3 ROM reset reason.
///
/// The input is the hardware value exposed by `esp_hal::rtc_cntl::SocResetReason`.
/// The output follows ESP-IDF's ESP32-S3 mapping to `esp_reset_reason_t` without
/// software reset hints. A missing or unsupported reason encodes as `ESP_RST_UNKNOWN`.
#[must_use]
pub const fn esp32s3_diag_reset_word(reason: Option<u32>) -> [u8; 4] {
    let code: u32 = match reason {
        Some(0x01) => 1,                                    // ChipPowerOn
        Some(0x03 | 0x0C) => 3,                             // CoreSw, CpuSw
        Some(0x05) => 8,                                    // CoreDeepSleep
        Some(0x07) => 6,                                    // CoreMwdt0
        Some(0x08) => 5,                                    // CoreMwdt1
        Some(0x09 | 0x0B | 0x0D | 0x10 | 0x11 | 0x12) => 7, // RTC, CPU main and super watchdogs
        Some(0x0F) => 9,                                    // SysBrownOut
        Some(0x15 | 0x16) => 11,                            // CoreUsbUart, CoreUsbJtag
        _ => 0,
    };
    code.to_le_bytes()
}

/// Vendor request numbers (`DM_REQ_*`, `bRequest`). Documentation after each name is the C
/// header's comment. 0x0F–0x12 are removed (WiFi provisioning, WiFi status, OTA key, BLE probe)
/// and must not be reused.
#[allow(clippy::doc_markdown)] // the docs are the C header's prose, full of identifiers
pub mod req {
    /// IN: dm_status (45 B; older firmware sends 44 B without the backlight)
    pub const GET_STATUS: u8 = 0x01;
    /// wValue: 0 = XIAO, 1 = Grove
    pub const SET_TARGET: u8 = 0x02;
    /// baud = wValue | (wIndex \<\< 16)
    pub const SET_BAUD: u8 = 0x03;
    /// reset the measurement statistics
    pub const RESET_STATS: u8 = 0x04;
    /// reboot into ROM download mode
    pub const BOOTLOADER: u8 = 0x05;
    /// IN: the last ≤ wLength characters from the target (ASCII)
    pub const GET_MONITOR: u8 = 0x06;
    /// IN: FW version (ASCII)
    pub const GET_VERSION: u8 = 0x07;
    /// test frame: wValue = radius (0 = hide), wIndex = inset
    pub const PATTERN: u8 = 0x08;
    /// corner mask radius at runtime: wValue = radius
    pub const SET_CORNER: u8 = 0x09;
    /// IN: u16 LE current corner mask radius
    pub const GET_CORNER: u8 = 0x0a;
    /// IN: dm_sampler_status (44 B, "\<IIIIIffIIII"; older firmware sends 28 or 36 B)
    pub const GET_SAMPLER: u8 = 0x0c;
    /// IN: raw INA228 register wValue, wLength = 2 or 3 bytes (MSB first); read-only
    pub const INA_READ: u8 = 0x0b;
    /// wValue = Power view (3 = graph, 0xFD = board, 0xFC = board pins, 0xFE = boot splash preview, other ≥ 4 = menu), wIndex = graph time base (0xFFFF keep)
    pub const SET_VIEW: u8 = 0x0e;
    /// IN: "\<IIII" internal free, internal largest block, internal minimum ever, PSRAM free
    pub const HEAP: u8 = 0x13;
    /// IN: wValue 1 = start detection; returns "\<BIIII" state (0 idle, 1 running, 2 ok, 3 failed), measured Bd, shortest pulse \[25 ns\], bit time \[1/16 × 25 ns\], pulses
    pub const AUTOBAUD: u8 = 0x14;
    /// IN: scrollback line wValue|wIndex\<\<16 back from the newest: "\<IIBB" seq, t_ms, flags, len + text; STALL past the end
    pub const LOG: u8 = 0x15;
    /// wValue 1/0: internal UART TX→RX loopback (self-test without a target)
    pub const LOOPBACK: u8 = 0x16;
    /// wValue 0 = stock compensation, 1 = raw INA228 current
    pub const COMP: u8 = 0x17;
    /// IN: wValue 1 = capture; returns "\<BHH" ready, width, height
    pub const SCREENSHOT: u8 = 0x18;
    /// IN: RGB565 LE bytes from offset wValue|wIndex\<\<16, up to wLength (≤ 4096)
    pub const SCREEN_READ: u8 = 0x19;
    /// wValue = dm_ev_t (0 CW, 1 CCW, 2 click, 3 long press): remote wheel / button
    pub const INPUT: u8 = 0x1a;
    /// IN: wValue 0 = query, DM_BACKLIGHT_MIN..MAX = set display backlight %; returns u8 current % (saved to NVS)
    pub const BACKLIGHT: u8 = 0x1b;
    /// IN: graph columns of time base wValue: "\<II" bin_us, n + n × "\<fff" min, max, mean \[A\] (≤ 2888 B)
    pub const CHART: u8 = 0x1c;
    /// IN: the board in the XIAO socket as "key=value\\n" text; wValue 1 = probe it now
    pub const TARGET: u8 = 0x1f;
    /// IN: the port's live view as text (I2C devices + readings, IO values); "" in UART mode
    pub const PORT_LIVE: u8 = 0x22;
    /// OUT data: addr, rn, write bytes (≤ 32): a raw transaction on the Grove I2C bus (I2C mode)
    pub const I2C: u8 = 0x23;
    /// IN: "\<BBB" seq, status (dm_i2c_status_t, 0xFF pending), rn + the bytes read
    pub const I2C_RESULT: u8 = 0x24;
    /// wValue 1 = release pin 1 (high), 0 = drive it low (IO output mode)
    pub const IO_OUT: u8 = 0x25;
    /// OUT data "\<BBI4f" (22 B): emulated I2C device kind (dm_emu_kind_t), address (0 = keep / default), DS3231 Unix time (0 = keep), its values (dm_emu_value_name order, NaN = keep)
    pub const EMU: u8 = 0x27;
    /// IN: logic analyzer; wValue 1 = arm (wIndex = trigger 0 now / 1 edge / 2 I2C START | blocks of 16 KB \<\< 8, 0 = all), 0 = query; returns "\<BBIIIIII" state (0 idle 1 armed 2 capturing 3 done), trigger, len, trigger sample, rate Hz, block bytes, capacity, captures finished
    pub const LA: u8 = 0x28;
    /// IN: wValue 0 / 1 sets the internal pull-ups of the XIAO port's D6 / D7 (I2C / IO; 0xFFFF = only read); reply 1 byte: in effect
    pub const PULLUP: u8 = 0x2a;
    /// IN: capture bytes from offset wValue | wIndex \<\< 16, up to wLength (≤ 4096): 4 samples per byte, bit 1 = pin 2, bit 0 = pin 1
    pub const LA_READ: u8 = 0x29;
    /// firmware update (dm_ota.h): OUT wValue 1 + "\<I" size = begin; IN wValue 0 = status, 2 = finish (STALL until all written), 3 = abort; IN returns the dm_ota status (16 B); the image goes to bulk OUT 0x04 in 4 KB chunks, each after READY. Boot area (`bootarea`): OUT wValue 4 + "\<IBxxxI" size, target (1 bootloader, 2 partition table), cut_at (test hook, only with wIndex 0xC0DE) = begin; IN wValue 5 = "\<IB3x32s32sI16s" bootloader generation, flags (bit 0 dirty), IDF version, SHA-256 and length of the bootloader at 0x0 (0 = none), MD5 of the table at 0x8000 (zero = invalid). Older firmware STALLs both; the status byte 3 is the target
    pub const OTA: u8 = 0x2b;
    /// IN: the stored crash core dump's summary (dm_coredump_text); wValue 1 = erase it, 2 with wIndex 0xC0DE = crash test (abort after the answer)
    pub const COREDUMP: u8 = 0x2d;
    /// IN: the core dump's bytes from offset wValue | wIndex \<\< 16, up to wLength (≤ 4096); STALL past the end
    pub const COREDUMP_READ: u8 = 0x2e;
    /// IN, wLength 1: wValue 0xFFFF = query; else bit 0 = LEDs off, bit 1 = backlight off (both set from wValue, 0 = all on; not persisted, local input clears them); returns u8 flags in effect
    pub const DARK: u8 = 0x2f;
    /// IN, wLength 8 (a shorter wLength gets the first bytes; older firmware sends 3, 4, 5 or 6 B): wValue low byte = saver minutes (0, 1, 5, 10, 30; 0xFF = keep), high byte = back LEDs (0 off, 1 on, 0xFF = keep); wValue 0xFFFF = query only; wIndex bit 0 = wake (restart the idle timer, undim), bits 1..2 = physical wheel direction, bits 4..5 = UART log timestamps, bits 6..7 = display fit inside the corners (each: 0 keep, 1 off/fill, 2 on/inside, 3 ignored), bits 8..9 = display rotation (0 keep, 1 = 0°, 2 = 180°), bits 12..14 = boot screen (0 keep, 1 menu, 2 power, 3 port, 4 last; 5..7 ignored); returns "\<BBBBBBBB" saver minutes, back LEDs, dimmed (0/1), rotation (0/1), boot screen (0 menu, 1 power, 2 port, 3 last), physical wheel inverted (0/1), UART timestamps (0/1), display fit inside (0/1) now in effect; older 3/4/5/6-byte replies have no wheel/timestamps/fit bytes as applicable. Persistent settings are saved (deferred, like the rest); the two runtime UI options reset after a restart; an invalid value is ignored (kept).
    pub const PREFS: u8 = 0x30;
    /// IN: "\<II" esp_reset_reason() of the last boot, port breadcrumb (RTC no-init)
    pub const DIAG: u8 = 0x26;
    /// IN: wValue = dm_port_mode_t, wIndex = dm_io_type_t | dm_i2c_role_t \<\< 8 (wValue 0xFFFF = query only); returns "\<BBBBB" mode, IO type, grove, I2C role (normalized to what the port allows), pull-ups (DM_REQ_PULLUP)
    pub const PORT: u8 = 0x21;
    /// IN: XIAO pin state over SWD (nRF52840): "age_ms=N\\n" + dm_nrfpins_text lines, or empty; wValue 1 = read again (async)
    pub const PINS: u8 = 0x20;
    /// OUT data (≤ DM_UART_TX_MAX B): bytes sent to the target UART, like typing into the CDC port
    pub const UART_TX: u8 = 0x1e;
    /// IN: session extremes "\<ffff" I avg, I min, I max \[A\], P max \[W\] (0 before the first sample)
    pub const STATS: u8 = 0x1d;
    /// IN: wValue 1 = start a new stream session, 0 = stop; returns u8 session (dm_stream.h)
    pub const STREAM: u8 = 0x0d;
    /// IN: [`ViewInfo`] (8 B): the page / subview the UI task has applied; read-only. Older firmware
    /// STALLs 0x31 (no reply): that is the unambiguous unsupported signal.
    pub const GET_VIEW: u8 = 0x31;
    /// OUT, no data: client hello / heartbeat; wValue = [`ClientKind`](super::ClientKind) (0 =
    /// clear), wIndex low byte = the hello version ([`CLIENT_VERSION`](super::CLIENT_VERSION)),
    /// high byte = flags (0). Older firmware STALLs 0x32: a client ignores it and stops sending.
    pub const CLIENT: u8 = 0x32;
}

/// Who talks to the Mate (`CLIENT` wValue, `dm_client_kind_t`). Informational only: any host can
/// claim any kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum ClientKind {
    /// Unknown / clear: no icon (`DM_CLIENT_NONE`).
    None = 0,
    /// The Android app (`DM_CLIENT_ANDROID`).
    Android = 1,
    /// `dmctl` on a PC, a command line call (`DM_CLIENT_DMCTL`).
    Dmctl = 2,
    /// `dmctl web` (`DM_CLIENT_WEB`).
    Web = 3,
    /// `dmctl tui` (`DM_CLIENT_TUI`).
    Tui = 4,
}

impl ClientKind {
    /// The kind of a `CLIENT` wValue; a kind this side does not know is [`ClientKind::None`] (no
    /// icon, as the firmware shows it).
    #[must_use]
    pub const fn from_wire(w_value: u16) -> Self {
        match w_value {
            1 => Self::Android,
            2 => Self::Dmctl,
            3 => Self::Web,
            4 => Self::Tui,
            _ => Self::None,
        }
    }
}

/// The hello version in `CLIENT`'s wIndex low byte (`DM_CLIENT_VERSION`).
pub const CLIENT_VERSION: u8 = 1;
/// How often a client repeats its hello, ms (`DM_CLIENT_HEARTBEAT_MS`).
pub const CLIENT_HEARTBEAT_MS: u32 = 2000;
/// The Mate forgets a client this long after its last hello, ms (`DM_CLIENT_TIMEOUT_MS`).
pub const CLIENT_TIMEOUT_MS: u32 = 6000;

/// Status flag: INA228 answers (`DM_STATUS_FLAG_INA_OK`).
pub const STATUS_FLAG_INA_OK: u8 = 1 << 0;
/// Status flag: calibration read from the EEPROM (`DM_STATUS_FLAG_CALIB_OK`).
pub const STATUS_FLAG_CALIB_OK: u8 = 1 << 1;
/// Status flag: host has the CDC open (DTR) (`DM_STATUS_FLAG_USB_OPEN`).
pub const STATUS_FLAG_USB_OPEN: u8 = 1 << 2;
/// Status flag: current without stock compensation (`DM_STATUS_FLAG_RAW`).
pub const STATUS_FLAG_RAW: u8 = 1 << 3;
/// Status flag: the UART TX→RX loopback is on, valid only when [`STATUS_FLAG_LOOPBACK_KNOWN`] is set
/// (`DM_STATUS_FLAG_LOOPBACK`).
pub const STATUS_FLAG_LOOPBACK: u8 = 1 << 4;
/// Status flag: the firmware reports the loopback bit (`DM_STATUS_FLAG_LOOPBACK_KNOWN`); older
/// firmware leaves it 0, so [`Status::loopback`] is then `None` (unknown, not off).
pub const STATUS_FLAG_LOOPBACK_KNOWN: u8 = 1 << 7;

/// Size of the packed status (`DM_STATUS_SIZE`).
pub const STATUS_SIZE: usize = 45;
/// The status of firmware before the backlight byte (`DM_STATUS_SIZE_V0`), the shortest a host accepts.
pub const STATUS_MIN_SIZE: usize = 44;
/// Maximum payload of `UART_TX` (`DM_UART_TX_MAX`).
pub const UART_TX_MAX: usize = 256;
/// Size of the packed sampler status (`DM_SAMPLER_STATUS_SIZE`).
pub const SAMPLER_STATUS_SIZE: usize = 44;
/// The full sampler status (same as [`SAMPLER_STATUS_SIZE`]); older firmware sends the first 28 or
/// 36 bytes, which [`SamplerStatus::unpack`] still accepts.
pub const SAMPLER_STATUS_FULL_SIZE: usize = SAMPLER_STATUS_SIZE;
/// The shortest sampler status a host accepts.
pub const SAMPLER_STATUS_MIN_SIZE: usize = 28;

/// Measurement and UART status (`dm_status_t`).
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Status {
    /// UART target: 0 XIAO, 1 Grove.
    pub target: u8,
    /// Current range (`dm_range_t`).
    pub range: u8,
    /// `STATUS_FLAG_*` bits.
    pub flags: u8,
    /// UART baud rate.
    pub baud: u32,
    /// Latest voltage, V.
    pub voltage_v: f32,
    /// Latest current, A.
    pub current_a: f32,
    /// Latest power, W.
    pub power_w: f32,
    /// Session charge, Ah.
    pub charge_ah: f32,
    /// Session energy, Wh.
    pub energy_wh: f32,
    /// Session time, s.
    pub elapsed_s: u32,
    /// UART bytes received from the target.
    pub uart_rx: u32,
    /// UART bytes sent to the target.
    pub uart_tx: u32,
    /// Uptime, ms.
    pub uptime_ms: u32,
    /// Display backlight, % (the saved level, 5..100; 0 = unknown, what firmware without this byte reads as).
    pub backlight: u8,
}

impl Status {
    /// The actual UART loopback state when the firmware reports it (`STATUS_FLAG_LOOPBACK_KNOWN`),
    /// else `None` (old firmware does not report it; do not treat `None` as off).
    #[must_use]
    pub fn loopback(&self) -> Option<bool> {
        (self.flags & STATUS_FLAG_LOOPBACK_KNOWN != 0)
            .then_some(self.flags & STATUS_FLAG_LOOPBACK != 0)
    }

    /// Port of `dm_status_pack()`: exactly [`STATUS_SIZE`] bytes, little endian.
    #[must_use]
    pub fn pack(&self) -> [u8; STATUS_SIZE] {
        let mut w = Packer::<STATUS_SIZE>::new();
        w.u8(REMOTE_VERSION);
        w.u8(self.target);
        w.u8(self.range);
        w.u8(self.flags);
        w.u32(self.baud);
        w.f32(self.voltage_v);
        w.f32(self.current_a);
        w.f32(self.power_w);
        w.f32(self.charge_ah);
        w.f32(self.energy_wh);
        w.u32(self.elapsed_s);
        w.u32(self.uart_rx);
        w.u32(self.uart_tx);
        w.u32(self.uptime_ms);
        w.u8(self.backlight);
        w.finish()
    }
}

/// Sampler health (`GET_SAMPLER`, `dm_sampler_status_t`), little endian `"<IIIIIffIIII"`.
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SamplerStatus {
    /// Samples per second.
    pub sample_rate: u32,
    /// ALERT pin rate.
    pub alert_rate: u32,
    /// I²C errors.
    pub i2c_errors: u32,
    /// Range switches.
    pub range_switches: u32,
    /// Blanked samples.
    pub blanked: u32,
    /// Window minimum current, A.
    pub win_min_a: f32,
    /// Window maximum current, A.
    pub win_max_a: f32,
    /// Stream frames sent.
    pub stream_frames: u32,
    /// Stream frames lost on the device.
    pub stream_dropped: u32,
    /// LCD flush calls, cumulative (C: LVGL flush calls; Rust: one per flushed band).
    pub lcd_flushes: u32,
    /// Flushed LCD pixels, cumulative (area width × height).
    pub lcd_pixels: u32,
}

impl SamplerStatus {
    /// Port of `dm_sampler_status_pack()`: exactly [`SAMPLER_STATUS_SIZE`] bytes, little endian.
    #[must_use]
    pub fn pack(&self) -> [u8; SAMPLER_STATUS_SIZE] {
        let mut w = Packer::<SAMPLER_STATUS_SIZE>::new();
        w.u32(self.sample_rate);
        w.u32(self.alert_rate);
        w.u32(self.i2c_errors);
        w.u32(self.range_switches);
        w.u32(self.blanked);
        w.f32(self.win_min_a);
        w.f32(self.win_max_a);
        w.u32(self.stream_frames);
        w.u32(self.stream_dropped);
        w.u32(self.lcd_flushes);
        w.u32(self.lcd_pixels);
        w.finish()
    }
}

/// Little-endian writer into a fixed array; overrunning it is a bug of the packer, not input.
struct Packer<const N: usize> {
    buf: [u8; N],
    n: usize,
}

impl<const N: usize> Packer<N> {
    fn new() -> Self {
        Self { buf: [0; N], n: 0 }
    }

    fn u8(&mut self, v: u8) {
        self.buf[self.n] = v;
        self.n += 1;
    }

    fn u32(&mut self, v: u32) {
        self.buf[self.n..self.n + 4].copy_from_slice(&v.to_le_bytes());
        self.n += 4;
    }

    fn f32(&mut self, v: f32) {
        self.u32(v.to_bits());
    }

    fn finish(self) -> [u8; N] {
        debug_assert_eq!(self.n, N);
        self.buf
    }
}

/// Why a reply from the Mate is not a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnpackError {
    /// The reply has the wrong length.
    BadLength {
        /// Bytes received.
        got: usize,
        /// Bytes expected (the shortest accepted length when several are).
        expected: usize,
    },
    /// A status of a version this crate does not know.
    Version(u8),
}

impl core::fmt::Display for UnpackError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BadLength { got, expected } => {
                write!(f, "reply has {got} B, expected {expected}")
            }
            Self::Version(v) => write!(f, "unsupported reply version {v}"),
        }
    }
}

#[cfg(feature = "std")]
impl std::error::Error for UnpackError {}

/// Little-endian reader over a reply whose length was checked.
struct Reader<'a> {
    b: &'a [u8],
    n: usize,
}

impl Reader<'_> {
    fn u8(&mut self) -> u8 {
        let v = self.b.get(self.n).copied().unwrap_or(0);
        self.n += 1;
        v
    }

    /// A field the reply may not carry (an older firmware's shorter reply) reads as 0.
    fn u32(&mut self) -> u32 {
        let v = self
            .b
            .get(self.n..self.n + 4)
            .map_or(0, |s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));
        self.n += 4;
        v
    }

    fn f32(&mut self) -> f32 {
        f32::from_bits(self.u32())
    }
}

impl Status {
    /// Parses a `GET_STATUS` reply of [`STATUS_MIN_SIZE`] to [`STATUS_SIZE`] bytes (or more: a newer
    /// firmware's extra bytes are ignored) of version [`REMOTE_VERSION`]; a missing backlight byte
    /// reads as 0.
    ///
    /// # Errors
    /// [`UnpackError::BadLength`] for a reply shorter than [`STATUS_MIN_SIZE`],
    /// [`UnpackError::Version`] for another version byte.
    pub fn unpack(b: &[u8]) -> Result<Self, UnpackError> {
        if b.len() < STATUS_MIN_SIZE {
            return Err(UnpackError::BadLength {
                got: b.len(),
                expected: STATUS_MIN_SIZE,
            });
        }
        if b[0] != REMOTE_VERSION {
            return Err(UnpackError::Version(b[0]));
        }
        let mut r = Reader { b, n: 1 };
        Ok(Self {
            target: r.u8(),
            range: r.u8(),
            flags: r.u8(),
            baud: r.u32(),
            voltage_v: r.f32(),
            current_a: r.f32(),
            power_w: r.f32(),
            charge_ah: r.f32(),
            energy_wh: r.f32(),
            elapsed_s: r.u32(),
            uart_rx: r.u32(),
            uart_tx: r.u32(),
            uptime_ms: r.u32(),
            backlight: r.u8(),
        })
    }
}

impl SamplerStatus {
    /// Parses a `GET_SAMPLER` reply of [`SAMPLER_STATUS_MIN_SIZE`] to [`SAMPLER_STATUS_FULL_SIZE`]
    /// bytes (older firmware sends fewer fields; what the reply does not carry reads as 0).
    ///
    /// # Errors
    /// [`UnpackError::BadLength`] for a reply shorter than [`SAMPLER_STATUS_MIN_SIZE`].
    pub fn unpack(b: &[u8]) -> Result<Self, UnpackError> {
        if b.len() < SAMPLER_STATUS_MIN_SIZE {
            return Err(UnpackError::BadLength {
                got: b.len(),
                expected: SAMPLER_STATUS_MIN_SIZE,
            });
        }
        let mut r = Reader { b, n: 0 };
        Ok(Self {
            sample_rate: r.u32(),
            alert_rate: r.u32(),
            i2c_errors: r.u32(),
            range_switches: r.u32(),
            blanked: r.u32(),
            win_min_a: r.f32(),
            win_max_a: r.f32(),
            stream_frames: r.u32(),
            stream_dropped: r.u32(),
            lcd_flushes: r.u32(),
            lcd_pixels: r.u32(),
        })
    }
}

/// The bridge pins' mode (`dm_port_mode_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortMode {
    /// UART bridge.
    Uart = 0,
    /// I²C (master, sniffer or emulated device).
    I2c = 1,
    /// Plain IO.
    Io = 2,
}

impl PortMode {
    /// The mode of a reply byte (a value the firmware does not know wraps, like `dmctl`).
    #[must_use]
    pub fn from_raw(v: u8) -> Self {
        match v % 3 {
            0 => Self::Uart,
            1 => Self::I2c,
            _ => Self::Io,
        }
    }
}

/// The `PORT` reply (`"<BBBBB"`): mode, IO type, grove, I²C role, pull-ups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortInfo {
    /// The bridge pins' mode.
    pub mode: PortMode,
    /// `dm_io_type_t`.
    pub io_type: u8,
    /// The UART target is the Grove connector (otherwise the XIAO socket).
    pub grove: bool,
    /// `dm_i2c_role_t`.
    pub i2c_role: u8,
    /// The I²C pull-ups are on.
    pub pullups: bool,
}

impl PortInfo {
    /// Parses a `PORT` reply: 5 bytes, older firmware sends 3 or 4 (the rest reads as master /
    /// pull-ups off).
    ///
    /// # Errors
    /// [`UnpackError::BadLength`] for fewer than 3 bytes.
    pub fn unpack(b: &[u8]) -> Result<Self, UnpackError> {
        if b.len() < 3 {
            return Err(UnpackError::BadLength {
                got: b.len(),
                expected: 3,
            });
        }
        Ok(Self {
            mode: PortMode::from_raw(b[0]),
            io_type: b[1],
            grove: b[2] != 0,
            i2c_role: b.get(3).copied().unwrap_or(0),
            pullups: b.get(4).is_some_and(|&v| v != 0),
        })
    }
}

/// `PREFS` reply layout: 8 bytes with the wheel-inversion byte and two runtime UI options; older
/// firmware sends 3, 4, 5 or 6.
pub const PREFS_SIZE: usize = 8;
/// The previous 6-byte reply (with the wheel byte, without the runtime UI options).
pub const PREFS_SIZE_V1: usize = 6;
/// The shortest `PREFS` reply (the original three bytes).
pub const PREFS_MIN_SIZE: usize = 3;
/// `PREFS` `wIndex` bits 1..2: keep the stored physical wheel direction.
pub const PREFS_WHEEL_KEEP: u16 = 0;
/// `PREFS` `wIndex` bits 1..2: physical wheel normal (the current direction).
pub const PREFS_WHEEL_NORMAL: u16 = 1;
/// `PREFS` `wIndex` bits 1..2: physical wheel inverted.
pub const PREFS_WHEEL_INVERTED: u16 = 2;

/// Parses the `PREFS` `wIndex` bits 1..2: `None` keeps, `Some(false)` normal, `Some(true)`
/// inverted; 3 is invalid and also keeps.
#[must_use]
pub fn prefs_wheel(w_index: u16) -> Option<bool> {
    match (w_index >> 1) & 3 {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Encodes the `PREFS` `wIndex` bits 1..2 for the desired wheel direction.
#[must_use]
pub fn prefs_wheel_bits(wheel_inverted: Option<bool>) -> u16 {
    let field = match wheel_inverted {
        None => PREFS_WHEEL_KEEP,
        Some(false) => PREFS_WHEEL_NORMAL,
        Some(true) => PREFS_WHEEL_INVERTED,
    };
    field << 1
}

/// `PREFS` `wIndex` bits 4..5: keep the runtime UART timestamps option.
pub const PREFS_UART_TS_KEEP: u16 = 0;
/// `PREFS` `wIndex` bits 4..5: UART timestamps off.
pub const PREFS_UART_TS_OFF: u16 = 1;
/// `PREFS` `wIndex` bits 4..5: UART timestamps on.
pub const PREFS_UART_TS_ON: u16 = 2;
/// `PREFS` `wIndex` bits 6..7: keep the runtime display fit option.
pub const PREFS_DISP_INSIDE_KEEP: u16 = 0;
/// `PREFS` `wIndex` bits 6..7: display fills the screen.
pub const PREFS_DISP_INSIDE_FILL: u16 = 1;
/// `PREFS` `wIndex` bits 6..7: display fits inside the rounded corners.
pub const PREFS_DISP_INSIDE_INSIDE: u16 = 2;

/// Parses the `PREFS` `wIndex` bits 4..5: `None` keeps, `Some(false)` off, `Some(true)` on;
/// 3 is invalid and also keeps.
#[must_use]
pub fn prefs_uart_ts(w_index: u16) -> Option<bool> {
    match (w_index >> 4) & 3 {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Encodes the `PREFS` `wIndex` bits 4..5 for the desired UART timestamps option.
#[must_use]
pub fn prefs_uart_ts_bits(uart_ts: Option<bool>) -> u16 {
    let field = match uart_ts {
        None => PREFS_UART_TS_KEEP,
        Some(false) => PREFS_UART_TS_OFF,
        Some(true) => PREFS_UART_TS_ON,
    };
    field << 4
}

/// Parses the `PREFS` `wIndex` bits 6..7: `None` keeps, `Some(false)` fill, `Some(true)` inside;
/// 3 is invalid and also keeps.
#[must_use]
pub fn prefs_disp_inside(w_index: u16) -> Option<bool> {
    match (w_index >> 6) & 3 {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

/// Encodes the `PREFS` `wIndex` bits 6..7 for the desired display fit option.
#[must_use]
pub fn prefs_disp_inside_bits(disp_inside: Option<bool>) -> u16 {
    let field = match disp_inside {
        None => PREFS_DISP_INSIDE_KEEP,
        Some(false) => PREFS_DISP_INSIDE_FILL,
        Some(true) => PREFS_DISP_INSIDE_INSIDE,
    };
    field << 6
}

/// The `PREFS` reply (`"<BBBBBBBB"`): settings in effect. Older firmware replies 3, 4, 5 or 6
/// bytes: missing rotation / boot screen read as 0 and [`Prefs::wheel_inverted`],
/// [`Prefs::uart_timestamps`] and [`Prefs::disp_inside`] are `None` when not reported.
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prefs {
    /// Screen saver minutes (0 = off).
    pub saver_minutes: u8,
    /// The back LEDs are on.
    pub back_leds: bool,
    /// The display is dimmed right now.
    pub dimmed: bool,
    /// Display rotation: 0 = 0°, 1 = 180°.
    pub rotation: u8,
    /// Boot screen: 0 menu, 1 power, 2 port, 3 last.
    pub boot_screen: u8,
    /// Physical wheel inverted; `None` on a firmware without the sixth reply byte.
    pub wheel_inverted: Option<bool>,
    /// UART log timestamps on; `None` on older firmware (fewer than 8 bytes).
    pub uart_timestamps: Option<bool>,
    /// Display view fits inside the rounded corners; `None` on older firmware (fewer than 8 bytes).
    pub disp_inside: Option<bool>,
}

impl Prefs {
    /// Parses a `PREFS` reply of 3 to 8 bytes (extra bytes of a newer firmware are ignored):
    /// fields an older firmware does not send read as 0 / `None`.
    ///
    /// # Errors
    /// [`UnpackError::BadLength`] for fewer than [`PREFS_MIN_SIZE`] bytes.
    pub fn unpack(b: &[u8]) -> Result<Self, UnpackError> {
        if b.len() < PREFS_MIN_SIZE {
            return Err(UnpackError::BadLength {
                got: b.len(),
                expected: PREFS_MIN_SIZE,
            });
        }
        Ok(Self {
            saver_minutes: b[0],
            back_leds: b[1] != 0,
            dimmed: b[2] != 0,
            rotation: b.get(3).copied().unwrap_or(0),
            boot_screen: b.get(4).copied().unwrap_or(0),
            wheel_inverted: b.get(5).map(|&v| v != 0),
            uart_timestamps: b.get(6).map(|&v| v != 0),
            disp_inside: b.get(7).map(|&v| v != 0),
        })
    }
}

// ── GET_VIEW ────────────────────────────────────────────────────────────────────────────────────

/// Size of the `GET_VIEW` reply (`DM_VIEW_SIZE`).
pub const VIEW_SIZE: usize = 8;
/// Reply format version (`DM_VIEW_VERSION`).
pub const VIEW_VERSION: u8 = 1;
/// `GET_VIEW` page: the menu.
pub const VIEW_PAGE_MENU: u8 = 0;
/// `GET_VIEW` page: the port page (live view or Settings).
pub const VIEW_PAGE_PORT: u8 = 1;
/// `GET_VIEW` page: the Power page.
pub const VIEW_PAGE_POWER: u8 = 2;
/// `GET_VIEW` page: the Board page.
pub const VIEW_PAGE_BOARD: u8 = 3;
/// `GET_VIEW` flag: the port page shows its live view (else the Settings list).
pub const VIEW_FLAG_PORT_LIVE: u8 = 1 << 0;
/// `GET_VIEW` flag: a Settings row's value is being edited.
pub const VIEW_FLAG_SETTINGS_EDITING: u8 = 1 << 1;
/// `GET_VIEW` flag: Power HOLD is on.
pub const VIEW_FLAG_POWER_HOLD: u8 = 1 << 2;
/// `GET_VIEW` flag: the Power statistics window is stopped.
pub const VIEW_FLAG_STATS_STOPPED: u8 = 1 << 3;
/// `GET_VIEW` options byte bit 0: UART log timestamps are on (`DM_VIEW_OPT_UART_TS`).
pub const VIEW_OPT_UART_TS: u8 = 1 << 0;
/// `GET_VIEW` options byte bit 1: display fits inside the rounded corners (`DM_VIEW_OPT_DISP_INSIDE`).
pub const VIEW_OPT_DISP_INSIDE: u8 = 1 << 1;
/// `GET_VIEW` options byte bit 7: the extension fields are present (`DM_VIEW_OPT_EXT`); old
/// firmware leaves bytes 5..7 zero, so the options and the stored Power view are then `None`.
pub const VIEW_OPT_EXT: u8 = 1 << 7;

/// The applied UI state (`GET_VIEW` reply, 8 B). Older firmware STALLs `GET_VIEW` (no reply):
/// the host sees the control transfer fail; a newer reply format has another version byte.
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ViewInfo {
    /// `VIEW_PAGE_*` (same codes as the boot page / last page setting).
    pub page: u8,
    /// Page-specific: menu item (`0` port, `1` power, `2` board); port live view
    /// ([`PortInfo`]-style index: 0 main, 1 log, 2 logic, 3 display) while
    /// [`VIEW_FLAG_PORT_LIVE`] is set, else the selected Settings row; Power view (0 U/I/P,
    /// 1 low power, 2 statistics, 3 graph); Board view (0 summary, 1 pins).
    pub subview: u8,
    /// Page-specific: menu 0; port live: logic analyzer time base 0..3 (0 when not in the logic
    /// view); port Settings 0; Power: graph time base 0..3; Board 0.
    pub param: u8,
    /// `VIEW_FLAG_*` bits; 0 outside their page.
    pub flags: u8,
    /// UART log timestamps on; `None` on old firmware without the extension.
    pub uart_timestamps: Option<bool>,
    /// Display view fits inside the rounded corners; `None` on old firmware without the extension.
    pub disp_inside: Option<bool>,
    /// The stored Power page view 0..3, reported on every page; `None` on old firmware.
    pub power_view: Option<u8>,
}

impl Default for ViewInfo {
    /// The boot state before the UI task has published anything: the menu.
    fn default() -> Self {
        Self::new()
    }
}

impl ViewInfo {
    /// The menu / port item 0 state (the boot default); the extended fields are not set.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            page: VIEW_PAGE_MENU,
            subview: 0,
            param: 0,
            flags: 0,
            uart_timestamps: None,
            disp_inside: None,
            power_view: None,
        }
    }

    /// Packs the reply: version, page, subview, param, flags, options (extension bit set when any
    /// extended field is set), stored Power view and a zero reserved byte.
    #[must_use]
    pub fn pack(&self) -> [u8; VIEW_SIZE] {
        let extended = self.uart_timestamps.is_some()
            || self.disp_inside.is_some()
            || self.power_view.is_some();
        let mut options = 0u8;
        if extended {
            options |= VIEW_OPT_EXT;
        }
        if self.uart_timestamps == Some(true) {
            options |= VIEW_OPT_UART_TS;
        }
        if self.disp_inside == Some(true) {
            options |= VIEW_OPT_DISP_INSIDE;
        }
        [
            VIEW_VERSION,
            self.page,
            self.subview,
            self.param,
            self.flags,
            options,
            self.power_view.unwrap_or(0),
            0,
        ]
    }

    /// Parses a `GET_VIEW` reply (`>= 8` bytes; extra bytes of a newer firmware are ignored).
    /// The extended fields are `Some` only when the options byte has [`VIEW_OPT_EXT`]; old
    /// firmware's zero reserved bytes therefore read as unknown, not off/0. An older firmware
    /// STALLs the request: no bytes arrive.
    ///
    /// # Errors
    /// [`UnpackError::BadLength`] for fewer than [`VIEW_SIZE`] bytes, [`UnpackError::Version`]
    /// for another version byte.
    pub fn unpack(b: &[u8]) -> Result<Self, UnpackError> {
        if b.len() < VIEW_SIZE {
            return Err(UnpackError::BadLength {
                got: b.len(),
                expected: VIEW_SIZE,
            });
        }
        if b[0] != VIEW_VERSION {
            return Err(UnpackError::Version(b[0]));
        }
        let extended = b[5] & VIEW_OPT_EXT != 0;
        Ok(Self {
            page: b[1],
            subview: b[2],
            param: b[3],
            flags: b[4],
            uart_timestamps: extended.then_some(b[5] & VIEW_OPT_UART_TS != 0),
            disp_inside: extended.then_some(b[5] & VIEW_OPT_DISP_INSIDE != 0),
            power_view: extended.then_some(b[6]),
        })
    }
}

// ── AUTOBAUD and the baud presets ───────────────────────────────────────────────────────────────

/// `AUTOBAUD` reply layout: 5-byte state / measured-rate prefix plus a 12-byte diagnostic tail.
pub const AUTOBAUD_SIZE: usize = 17;
/// The shortest `AUTOBAUD` reply (state + measured rate).
pub const AUTOBAUD_MIN_SIZE: usize = 5;

/// The firmware's BAUD menu presets (`dm_baud_rates`, `dm_core::leds::BAUD_RATES`), 4800 .. 5 Mbd.
pub const BAUD_PRESETS: [u32; 15] = [
    4800, 9600, 19_200, 38_400, 57_600, 115_200, 230_400, 460_800, 921_600, 1_000_000, 1_500_000,
    2_000_000, 3_000_000, 4_000_000, 5_000_000,
];

/// State of the one-shot auto-baud detector (`bridge_autobaud_state_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutobaudState {
    /// Nothing started yet (0).
    Idle,
    /// Measuring (1).
    Running,
    /// A rate was measured (2).
    Ok,
    /// No supported rate found (3).
    Failed,
    /// A state this crate does not know (a newer firmware).
    Unknown(u8),
}

impl AutobaudState {
    /// Maps the wire byte; unknown values are kept in [`AutobaudState::Unknown`].
    #[must_use]
    pub const fn from_raw(v: u8) -> Self {
        match v {
            0 => Self::Idle,
            1 => Self::Running,
            2 => Self::Ok,
            3 => Self::Failed,
            other => Self::Unknown(other),
        }
    }

    /// The wire byte.
    #[must_use]
    pub const fn to_raw(self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Running => 1,
            Self::Ok => 2,
            Self::Failed => 3,
            Self::Unknown(v) => v,
        }
    }
}

/// The diagnostic tail of the `AUTOBAUD` reply (offsets 5, 9, 13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutobaudDiagnostics {
    /// Shortest pulse, in 25 ns ticks.
    pub shortest_pulse_25ns: u32,
    /// Bit time in 1/16 × 25 ns ticks.
    pub bit_time_16x25ns: u32,
    /// Pulses in the capture.
    pub pulses: u32,
}

/// The `AUTOBAUD` reply (`"<BIIII"`, 17 B; older firmware or a short read may carry only the
/// 5-byte state / measured-rate prefix).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutobaudStatus {
    /// Detector state.
    pub state: AutobaudState,
    /// Raw measured baud rate (may differ from the applied rate; 0 until a successful detection).
    pub measured_baud: u32,
    /// The 12-byte diagnostic tail; `None` when the reply was only the 5-byte prefix.
    pub diagnostics: Option<AutobaudDiagnostics>,
}

impl AutobaudStatus {
    /// Packs the 17-byte reply (missing diagnostics are written as zero).
    #[must_use]
    pub fn pack(&self) -> [u8; AUTOBAUD_SIZE] {
        let mut w = Packer::<AUTOBAUD_SIZE>::new();
        w.u8(self.state.to_raw());
        w.u32(self.measured_baud);
        let d = self.diagnostics.unwrap_or(AutobaudDiagnostics {
            shortest_pulse_25ns: 0,
            bit_time_16x25ns: 0,
            pulses: 0,
        });
        w.u32(d.shortest_pulse_25ns);
        w.u32(d.bit_time_16x25ns);
        w.u32(d.pulses);
        w.finish()
    }

    /// Parses an `AUTOBAUD` reply: at least the 5-byte prefix; the 12-byte diagnostic tail is read
    /// when the reply has all 17 bytes (anything shorter leaves `diagnostics` as `None`).
    ///
    /// # Errors
    /// [`UnpackError::BadLength`] for fewer than [`AUTOBAUD_MIN_SIZE`] bytes.
    pub fn unpack(b: &[u8]) -> Result<Self, UnpackError> {
        if b.len() < AUTOBAUD_MIN_SIZE {
            return Err(UnpackError::BadLength {
                got: b.len(),
                expected: AUTOBAUD_MIN_SIZE,
            });
        }
        let mut r = Reader { b, n: 1 };
        let measured_baud = r.u32();
        let diagnostics = if b.len() >= AUTOBAUD_SIZE {
            let mut d = Reader {
                b,
                n: AUTOBAUD_MIN_SIZE,
            };
            Some(AutobaudDiagnostics {
                shortest_pulse_25ns: d.u32(),
                bit_time_16x25ns: d.u32(),
                pulses: d.u32(),
            })
        } else {
            None
        };
        Ok(Self {
            state: AutobaudState::from_raw(b[0]),
            measured_baud,
            diagnostics,
        })
    }
}

/// The `STATS` reply (`"<ffff"`): the session's current extremes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SessionStats {
    /// Average current, A.
    pub avg_a: f32,
    /// Lowest current, A.
    pub min_a: f32,
    /// Highest current, A.
    pub max_a: f32,
    /// Highest power, W.
    pub max_w: f32,
}

impl SessionStats {
    /// Parses a `STATS` reply of exactly 16 bytes.
    ///
    /// # Errors
    /// [`UnpackError::BadLength`] for any other length.
    pub fn unpack(b: &[u8]) -> Result<Self, UnpackError> {
        if b.len() != 16 {
            return Err(UnpackError::BadLength {
                got: b.len(),
                expected: 16,
            });
        }
        let mut r = Reader { b, n: 0 };
        Ok(Self {
            avg_a: r.f32(),
            min_a: r.f32(),
            max_a: r.f32(),
            max_w: r.f32(),
        })
    }
}

/// The session number a `STREAM` start request answers with (1 byte).
///
/// # Errors
/// [`UnpackError::BadLength`] unless the reply is exactly 1 byte.
pub fn stream_session(b: &[u8]) -> Result<u8, UnpackError> {
    match b {
        [s] => Ok(*s),
        _ => Err(UnpackError::BadLength {
            got: b.len(),
            expected: 1,
        }),
    }
}

// ── requests a host sends ─────────────────────────────────────────────────────────────────────

/// The UART target (`SET_TARGET` wValue).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UartTarget {
    /// The board in the XIAO socket.
    Xiao,
    /// The Grove connector.
    Grove,
}

/// What the wheel / button of the Mate can be told to do remotely (`INPUT` wValue, `dm_ev_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    /// Wheel clockwise.
    Cw = 0,
    /// Wheel counter-clockwise.
    Ccw = 1,
    /// Short press.
    Click = 2,
    /// Long press (one level up).
    LongPress = 3,
}

/// A control request a host can send, in the terms of the protocol. [`Command::spec`] turns it into
/// the USB control transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    /// `GET_STATUS`: reply [`Status`].
    GetStatus,
    /// `GET_SAMPLER`: reply [`SamplerStatus`].
    GetSampler,
    /// `GET_VERSION`: reply the firmware version as ASCII.
    GetVersion,
    /// `STATS`: reply [`SessionStats`].
    GetStats,
    /// `GET_VIEW`: reply [`ViewInfo`]. Older firmware STALLs it (unsupported).
    GetView,
    /// `PREFS`: read or change settings; `None` keeps a value. Reply: [`Prefs`].
    Prefs {
        /// Screen saver minutes (0, 1, 5, 10, 30), `None` keeps.
        saver_minutes: Option<u8>,
        /// Back LEDs on/off, `None` keeps.
        back_leds: Option<bool>,
        /// Restart the idle timer and undim.
        wake: bool,
        /// Display rotation: 0 = 0°, 1 = 180°, `None` keeps.
        rotation: Option<u8>,
        /// Boot screen: 0 menu, 1 power, 2 port, 3 last, `None` keeps.
        boot_screen: Option<u8>,
        /// Physical wheel inverted, `None` keeps.
        wheel_inverted: Option<bool>,
        /// UART log timestamps on (runtime), `None` keeps.
        uart_timestamps: Option<bool>,
        /// Display fits inside the rounded corners (runtime), `None` keeps.
        disp_inside: Option<bool>,
    },
    /// `STREAM`: start (reply: the session, [`stream_session`]) or stop the sample stream.
    Stream {
        /// Start (true) or stop.
        on: bool,
    },
    /// `SET_TARGET`.
    SetTarget {
        /// The UART target.
        target: UartTarget,
    },
    /// `SET_BAUD` (1 … 5 000 000).
    SetBaud {
        /// The UART baud rate.
        baud: u32,
    },
    /// `RESET_STATS`.
    ResetStats,
    /// `INPUT`: the wheel / button.
    Input {
        /// The event.
        ev: Input,
    },
    /// `BACKLIGHT`: set the display backlight (1 … 100 %), `None` = query. Reply: 1 byte, the %.
    Backlight {
        /// The new percentage.
        percent: Option<u8>,
    },
    /// `PORT`: set the bridge pins' mode, `None` = query. Reply: [`PortInfo`].
    Port {
        /// The new mode.
        mode: Option<PortMode>,
    },
    /// `AUTOBAUD`: start the detection, or ask for its state. Requests the full
    /// [`AutobaudStatus`] reply, including diagnostics when the firmware supplies them.
    Autobaud {
        /// Start (true) or ask.
        start: bool,
    },
    /// `CLIENT`: the client hello / heartbeat (repeat it every [`CLIENT_HEARTBEAT_MS`]). Older
    /// firmware STALLs it: ignore that and stop sending.
    Client {
        /// Who is talking ([`ClientKind::None`] clears the icon).
        kind: ClientKind,
    },
    /// `UART_TX`: bytes to the target's UART (≤ [`UART_TX_MAX`]).
    UartTx {
        /// The bytes.
        data: &'a [u8],
    },
}

/// A USB control transfer: what the host's USB stack needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ControlSpec<'a> {
    /// `bmRequestType`.
    pub request_type: u8,
    /// `bRequest`.
    pub request: u8,
    /// `wValue`.
    pub value: u16,
    /// `wIndex`.
    pub index: u16,
    /// `wLength`: for an IN transfer the room for the reply, for an OUT one `data.len()`.
    pub length: u16,
    /// The OUT payload (empty for IN).
    pub data: &'a [u8],
}

/// Why a [`Command`] cannot be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandError {
    /// A value outside what the firmware accepts.
    OutOfRange(&'static str),
}

impl core::fmt::Display for CommandError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Self::OutOfRange(what) = self;
        write!(f, "value out of range: {what}")
    }
}

#[cfg(feature = "std")]
impl std::error::Error for CommandError {}

impl Command<'_> {
    /// The control transfer of this command.
    ///
    /// # Errors
    /// [`CommandError::OutOfRange`] for a baud rate of 0 or above 5 Mbd, a backlight outside
    /// 1 … 100 % or a `UartTx` longer than [`UART_TX_MAX`].
    pub fn spec(&self) -> Result<ControlSpec<'_>, CommandError> {
        use crate::usb::{REQ_IN, REQ_OUT};
        let inp = |request: u8, value: u16, length: u16| ControlSpec {
            request_type: REQ_IN,
            request,
            value,
            index: 0,
            length,
            data: &[],
        };
        let out = |request: u8, value: u16, index: u16| ControlSpec {
            request_type: REQ_OUT,
            request,
            value,
            index,
            length: 0,
            data: &[],
        };
        Ok(match *self {
            Self::GetStatus => inp(req::GET_STATUS, 0, 64),
            Self::GetSampler => inp(req::GET_SAMPLER, 0, 64),
            Self::GetVersion => inp(req::GET_VERSION, 0, 64),
            Self::GetStats => inp(req::STATS, 0, 16),
            Self::GetView => inp(req::GET_VIEW, 0, VIEW_SIZE as u16),
            Self::Prefs {
                saver_minutes,
                back_leds,
                wake,
                rotation,
                boot_screen,
                wheel_inverted,
                uart_timestamps,
                disp_inside,
            } => {
                let value = (u16::from(back_leds.map_or(0xFF, u8::from)) << 8)
                    | u16::from(saver_minutes.unwrap_or(0xFF));
                let mut index = u16::from(wake)
                    | prefs_wheel_bits(wheel_inverted)
                    | prefs_uart_ts_bits(uart_timestamps)
                    | prefs_disp_inside_bits(disp_inside);
                if let Some(rotation) = rotation {
                    index |= (u16::from(rotation) + 1) << 8;
                }
                if let Some(boot) = boot_screen {
                    index |= (u16::from(boot) + 1) << 12;
                }
                ControlSpec {
                    request_type: REQ_IN,
                    request: req::PREFS,
                    value,
                    index,
                    length: PREFS_SIZE as u16,
                    data: &[],
                }
            }
            Self::Stream { on } => inp(req::STREAM, u16::from(on), 1),
            Self::SetTarget { target } => {
                out(req::SET_TARGET, u16::from(target == UartTarget::Grove), 0)
            }
            Self::SetBaud { baud } => {
                if baud == 0 || baud > 5_000_000 {
                    return Err(CommandError::OutOfRange("baud"));
                }
                out(req::SET_BAUD, baud as u16, (baud >> 16) as u16)
            }
            Self::ResetStats => out(req::RESET_STATS, 0, 0),
            Self::Input { ev } => out(req::INPUT, ev as u16, 0),
            Self::Backlight { percent } => match percent {
                None => inp(req::BACKLIGHT, 0, 1),
                Some(p @ 1..=100) => inp(req::BACKLIGHT, u16::from(p), 1),
                Some(_) => return Err(CommandError::OutOfRange("backlight")),
            },
            Self::Port { mode } => inp(req::PORT, mode.map_or(0xFFFF, |m| m as u16), 5),
            Self::Autobaud { start } => inp(req::AUTOBAUD, u16::from(start), AUTOBAUD_SIZE as u16),
            Self::Client { kind } => out(req::CLIENT, kind as u16, u16::from(CLIENT_VERSION)),
            Self::UartTx { data } => {
                if data.len() > UART_TX_MAX {
                    return Err(CommandError::OutOfRange("uart tx"));
                }
                ControlSpec {
                    request_type: REQ_OUT,
                    request: req::UART_TX,
                    value: 0,
                    index: 0,
                    length: data.len() as u16,
                    data,
                }
            }
        })
    }
}

/// The CDC class request that sets DTR on the communication interface `comm_interface`. The Mate
/// sends CDC data (the UART bridge, the display) only while DTR is set, and blocks the bridge while
/// the host does not read. Never send `SET_LINE_CODING`: it changes the baud rate of the Mate's UART.
#[must_use]
pub fn cdc_set_dtr(comm_interface: u8, on: bool) -> ControlSpec<'static> {
    ControlSpec {
        request_type: crate::usb::CDC_REQ_TYPE,
        request: crate::usb::CDC_SET_CONTROL_LINE_STATE,
        value: u16::from(on),
        index: u16::from(comm_interface),
        length: 0,
        data: &[],
    }
}

/// Port of `dm_remote_baud()`: baud from `wValue` / `wIndex`; `None` for 0 or > 5 Mbd.
#[must_use]
pub fn baud(w_value: u16, w_index: u16) -> Option<u32> {
    let b = u32::from(w_value) | (u32::from(w_index) << 16);
    (b != 0 && b <= 5_000_000).then_some(b)
}
