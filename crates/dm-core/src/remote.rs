//! Remote control of the Mate from a PC via USB vendor control requests on EP0 (`bmRequestType`:
//! vendor, recipient device) — port of `dm_remote.h` / `dm_remote.c`. Consumes no IN endpoint
//! (limit of 4 on the S3) and does not interfere with the transparent CDC bridge. Host tool:
//! `tools/dmctl.py`.
//!
//! This is a wire protocol shared with the host: request numbers and payload layouts are
//! byte-exact (little endian, independent of any struct layout) and tested against the C header.
//!
//! Status (`GET_STATUS`, IN) — Python struct format `"<BBBBIfffffIIII"` (44 B):
//! `u8` version (=1), `u8` target (0 XIAO, 1 Grove), `u8` range, `u8` flags, `u32` baud,
//! `f32` `voltage_v`, `current_a`, `power_w`, `f32` `charge_ah`, `energy_wh` (session statistics),
//! `u32` `elapsed_s`, `uart_rx`, `uart_tx`, `uptime_ms`.

/// Protocol version in the first status byte (`DM_REMOTE_VERSION`).
pub const REMOTE_VERSION: u8 = 1;

/// Vendor request numbers (`DM_REQ_*`, `bRequest`). Documentation after each name is the C
/// header's comment. 0x0F–0x12 are removed (WiFi provisioning, WiFi status, OTA key, BLE probe)
/// and must not be reused.
#[allow(clippy::doc_markdown)] // the docs are the C header's prose, full of identifiers
pub mod req {
    /// IN: dm_status (44 B)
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
    /// IN: dm_sampler_status (36 B, "\<IIIIIffII")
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
    /// IN, wLength 5 (a shorter wLength gets the first bytes): wValue low byte = saver minutes (0, 1, 5, 10, 30; 0xFF = keep), high byte = back LEDs (0 off, 1 on, 0xFF = keep); wValue 0xFFFF = query only; wIndex bit 0 = wake (restart the idle timer, undim), bits 8..9 = display rotation (0 keep, 1 = 0°, 2 = 180°), bits 12..14 = boot screen (0 keep, 1 menu, 2 power, 3 port, 4 last; 5..7 ignored); returns "\<BBBBB" saver minutes, back LEDs, dimmed (0/1), rotation (0/1), boot screen (0 menu, 1 power, 2 port, 3 last) now in effect. Settings are saved (deferred, like the rest); an invalid value is ignored (kept).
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
}

/// Status flag: INA228 answers (`DM_STATUS_FLAG_INA_OK`).
pub const STATUS_FLAG_INA_OK: u8 = 1 << 0;
/// Status flag: calibration read from the EEPROM (`DM_STATUS_FLAG_CALIB_OK`).
pub const STATUS_FLAG_CALIB_OK: u8 = 1 << 1;
/// Status flag: host has the CDC open (DTR) (`DM_STATUS_FLAG_USB_OPEN`).
pub const STATUS_FLAG_USB_OPEN: u8 = 1 << 2;
/// Status flag: current without stock compensation (`DM_STATUS_FLAG_RAW`).
pub const STATUS_FLAG_RAW: u8 = 1 << 3;

/// Size of the packed status (`DM_STATUS_SIZE`).
pub const STATUS_SIZE: usize = 44;
/// Maximum payload of `UART_TX` (`DM_UART_TX_MAX`).
pub const UART_TX_MAX: usize = 256;
/// Size of the packed sampler status (`DM_SAMPLER_STATUS_SIZE`).
pub const SAMPLER_STATUS_SIZE: usize = 36;

/// Measurement and UART status (`dm_status_t`).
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
}

impl Status {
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
        w.finish()
    }
}

/// Sampler health (`GET_SAMPLER`, `dm_sampler_status_t`), little endian `"<IIIIIffII"`.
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

/// Port of `dm_remote_baud()`: baud from `wValue` / `wIndex`; `None` for 0 or > 5 Mbd.
#[must_use]
pub fn baud(w_value: u16, w_index: u16) -> Option<u32> {
    let b = u32::from(w_value) | (u32::from(w_index) << 16);
    (b != 0 && b <= 5_000_000).then_some(b)
}

/// `EMU` OUT data (22 bytes, `"<BBI4f"`): the emulated device's kind, its address (0 = keep /
/// the default), the DS3231's time (Unix s, 0 = keep) and its values (NaN = keep).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmuRequest {
    /// [`crate::i2cemu::EmuKind`] as its index.
    pub kind: crate::i2cemu::EmuKind,
    /// I²C address, 0 = keep / the kind's default.
    pub addr: u8,
    /// DS3231 time, 0 = keep.
    pub unix_s: u32,
    /// The values in the kind's order.
    pub values: [f32; crate::i2cemu::EMU_VALUES],
}

/// Size of the `EMU` data.
pub const EMU_SIZE: usize = 22;

/// Parses `EMU` data (C `remote.c`'s `DM_REQ_EMU`); `None` for a wrong length or kind.
#[must_use]
pub fn emu(data: &[u8]) -> Option<EmuRequest> {
    if data.len() != EMU_SIZE || usize::from(data[0]) >= crate::i2cemu::EMU_KINDS {
        return None;
    }
    let mut values = [0f32; crate::i2cemu::EMU_VALUES];
    for (i, v) in values.iter_mut().enumerate() {
        let o = 6 + 4 * i;
        *v = f32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
    }
    Some(EmuRequest {
        kind: crate::i2cemu::EmuKind::from_raw(i32::from(data[0])),
        addr: data[1],
        unix_s: u32::from_le_bytes([data[2], data[3], data[4], data[5]]),
        values,
    })
}
