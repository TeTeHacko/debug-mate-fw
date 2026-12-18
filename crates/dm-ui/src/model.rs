//! What the pages display: [`Model`], plain data the firmware fills (the measurement snapshot,
//! the chart columns, the UART bridge's activity, the target's summary, the host clients) and
//! the formatting helpers that turn numbers into the strings of `ui.c`.
//!
//! The navigation state (which page, which view, the selected tile) is not here: it is
//! [`dm_core::ui::Ui`], which [`crate::render`] takes next to the model.

use core::fmt::Write;
use dm_core::chart::{COLS, Col};
use dm_core::current::Range;
use dm_core::nrfpins;
use dm_core::power::{Stats, fmt_si};
use dm_core::target::FixedStr;
use dm_core::targetprobe;
use dm_core::uartlog::Line;
use dm_core::ui::CHART_TIMEBASES;

/// Scrollback lines the monitor takes into [`Model::mon_lines`] (`MONITOR_LINES`): older ones
/// would not fit the box anyway.
pub const MONITOR_LINES: usize = 9;
/// Width of the logic view's trace area in px = the number of columns in [`LogicView::cols`]
/// (`LA_W`).
pub const LA_W: usize = 240;
/// Longest tail text of the logic view: three rows of at most 33 characters and their breaks.
pub const LA_TAIL: usize = 112;
/// Size of the I²C / IO live text ([`Model::port_live`]; `port_live_text`'s buffer).
pub const PORT_LIVE: usize = 512;

/// The calibration frame (`dmctl pattern R [inset]`): `show_pattern`'s parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pattern {
    /// Radius of the red frame's corners.
    pub radius: i32,
    /// Distance of the frame from the screen's edge.
    pub inset: i32,
}

/// The boot splash (`build_splash`): the trace draws itself, `points` of it so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Splash {
    /// Trace points drawn, 2 ..= [`crate::pages::splash::TRACE_POINTS`] (the animation's value).
    pub points: usize,
}

/// The port's logic view (`update_logic`): what the firmware drew from the analyzer's capture
/// and the text under it.
#[derive(Clone, Debug)]
pub struct LogicView {
    /// There is a capture to show; else the trace area is blank.
    pub have: bool,
    /// What each pixel column shows ([`dm_core::la::columns`] of the window [`crate::pages::port::la_window`]
    /// returns): bit 0 pin 1 high, bit 1 pin 1 low, bit 2 pin 2 high, bit 3 pin 2 low.
    pub cols: [u8; LA_W],
    /// The column of the trigger (drawn as a grid line), if inside the window.
    pub trig_x: Option<i32>,
    /// A PC's capture is shown (the info line says "PC capture" instead of "wheel = time").
    pub host: bool,
    /// The newest three whole log lines under the traces, `'\n'` separated, each at most 33
    /// characters (the sniffer's transaction with its meaning, or the UART text).
    pub tail: FixedStr<LA_TAIL>,
}

/// Everything the implemented pages show. The firmware refreshes it (the values on the display
/// at 2 Hz, like a multimeter) and calls [`crate::render`].
#[derive(Clone, Debug)]
#[allow(clippy::struct_excessive_bools)] // a flat state record, as in C
pub struct Model {
    // ── power (`power_snapshot_t`) ──
    /// The INA228 answers; else the pages say "INA228 error".
    pub ina_ok: bool,
    /// The calibration data is valid; else the status line adds "NO CAL!".
    pub calib_ok: bool,
    /// Current, A, unsmoothed (red text above 1 A, the "stuck range" hint).
    pub current_a: f64,
    /// Displayed voltage, V (smoothed by `power::display_filter`).
    pub disp_voltage_v: f64,
    /// Displayed current, A.
    pub disp_current_a: f64,
    /// Displayed power, W.
    pub disp_power_w: f64,
    /// The HW range.
    pub range: Range,
    /// Session statistics.
    pub stats: Stats,
    /// The time of the snapshot, µs (the statistics' elapsed time).
    pub now_us: u64,
    /// The graph's columns per time base, oldest first; the first `chart_len[tb]` are valid.
    pub chart_cols: [[Col; COLS]; CHART_TIMEBASES],
    /// Valid columns per time base.
    pub chart_len: [usize; CHART_TIMEBASES],
    /// Width of one column in µs per time base (the status line's time span).
    pub chart_bin_us: [u32; CHART_TIMEBASES],

    // ── menu: UART / port tile ──
    /// Bytes arrived from the target recently (`dm_activity_t`): the RX word lights.
    pub rx_active: bool,
    /// Bytes went to the target recently: the TX word lights.
    pub tx_active: bool,
    /// The bridge's baud rate (`bridge_get_baud`), shown in UART mode.
    pub baud: u32,
    /// The second line of the port tile in I²C / IO mode (`port_tile_text`: `"sniff 12"`, `"H L"`…).
    pub port_tile: FixedStr<24>,

    // ── menu: board bubble ──
    /// The board's name (`"nRF52840-QIAA"`, `"no board"`, `"board, no SWD"`).
    pub board_name: FixedStr<32>,
    /// Its firmware (the SWD-found one, else the UART's `FW-ID`).
    pub board_fw: FixedStr<64>,
    /// Its memories (`"1024 KB flash, 256 KB RAM"`).
    pub board_mem: FixedStr<64>,
    /// Scroll position of a firmware line wider than the bubble, px (the firmware advances it).
    pub board_fw_scroll: i32,
    /// What the PC does with the Mate: the menu's status line (`dm_pcbar`).
    pub pc: dm_core::pcbar::PcBar,
    /// Who talks to the Mate (`dm_client`): its icon before the status line's pictograms, `None`
    /// without a fresh hello.
    pub client: Option<dm_core::client::Icon>,

    // ── board page ──
    /// The board in the XIAO socket: probe state, SWD result and what the UART said; the
    /// summary rows are built from it ([`dm_core::target::rows`], as `update_board`).
    pub target: targetprobe::Info,
    /// The nRF52840's pins for the pins view, `None` while they cannot be read (no board on
    /// SWD): the view then says "needs an nRF52840 on SWD".
    pub pins: Option<[nrfpins::Pin; nrfpins::PINS]>,

    // ── port page ──
    /// Bytes received from the target since boot (`bridge_stats_t.rx_bytes`; the monitor's info line).
    pub rx_bytes: u32,
    /// The serial port is open on the PC ("PC open" / "PC closed" on the info line).
    pub pc_open: bool,
    /// Transactions the I²C sniffer saw (`port_sniff_count`; the info line in I²C).
    pub i2c_transactions: u32,
    /// Lines in the scrollback (`bridge_log_count`; the "-n / count lines" info line).
    pub log_count: u32,
    /// The monitor's lines, **oldest first**: the scrollback lines `Ui::uart_scroll + k` back
    /// from the newest for `k` = 8 down to 0 (missing ones skipped), the first
    /// [`Model::mon_len`] valid. `uart_scroll` must be clamped to `log_count - 1` first.
    pub mon_lines: [Line; MONITOR_LINES],
    /// Valid entries of [`Model::mon_lines`].
    pub mon_len: usize,
    /// The I²C / IO modes' live text (`port_live_text`), wrapped at 240 px by the page.
    pub port_live: FixedStr<PORT_LIVE>,
    /// The logic view.
    pub la: LogicView,

    // ── whole screen ──
    /// The firmware's version string (the splash, the settings).
    pub version: FixedStr<32>,
    /// The commit the firmware was built from (the settings' About row; empty = unknown).
    pub build: FixedStr<16>,
    /// The USB serial number, the Mate's MAC (the About row).
    pub serial: FixedStr<16>,
    /// The hardware layer the firmware runs on, e.g. `esp-hal 1.2.3` (the About row).
    pub hal: FixedStr<16>,
    /// Seconds since the start (the About row; kept current only while it is shown).
    pub uptime_s: u32,
    /// The enclosure cut-out's corner radius (`s_corner_r`, `DISP_CORNER_R` = 64 by default); 0
    /// draws no mask.
    pub corner_r: i32,
    /// The calibration frame replaces the page while it is `Some`.
    pub pattern: Option<Pattern>,
    /// The splash replaces the page while it is `Some` (and no pattern is shown).
    pub splash: Option<Splash>,
}

impl Default for Model {
    fn default() -> Self {
        Self::new()
    }
}

impl Model {
    /// An all-quiet model: INA228 ok, zero values, µA range, nothing connected, a corner radius
    /// of 80 px.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            ina_ok: true,
            calib_ok: true,
            current_a: 0.0,
            disp_voltage_v: 0.0,
            disp_current_a: 0.0,
            disp_power_w: 0.0,
            range: Range::Low,
            stats: Stats {
                started: false,
                start_us: 0,
                last_us: 0,
                min_a: 0.0,
                max_a: 0.0,
                min_w: 0.0,
                max_w: 0.0,
                charge_ah: 0.0,
                energy_wh: 0.0,
                samples: 0,
                stopped: false,
            },
            now_us: 0,
            chart_cols: [[Col {
                min_a: 0.0,
                max_a: 0.0,
                mean_a: 0.0,
            }; COLS]; CHART_TIMEBASES],
            chart_len: [0; CHART_TIMEBASES],
            chart_bin_us: [10_000, 50_000, 250_000, 1_250_000],
            rx_active: false,
            tx_active: false,
            baud: 9600,
            port_tile: FixedStr::new(),
            board_name: FixedStr::new(),
            board_fw: FixedStr::new(),
            board_mem: FixedStr::new(),
            board_fw_scroll: 0,
            pc: dm_core::pcbar::PcBar {
                cdc_open: false,
                acts: 0,
                ota_percent: None,
                stream: false,
                swd: false,
                swd_bps: 0,
            },
            client: None,
            target: targetprobe::Info::new(),
            pins: None,
            rx_bytes: 0,
            pc_open: false,
            i2c_transactions: 0,
            log_count: 0,
            mon_lines: [Line::EMPTY; MONITOR_LINES],
            mon_len: 0,
            port_live: FixedStr::new(),
            la: LogicView {
                have: false,
                cols: [0; LA_W],
                trig_x: None,
                host: false,
                tail: FixedStr::new(),
            },
            version: FixedStr::new(),
            build: FixedStr::new(),
            serial: FixedStr::new(),
            hal: FixedStr::new(),
            uptime_s: 0,
            corner_r: 64,
            pattern: None,
            splash: None,
        }
    }
}

/// A value with an SI prefix and four significant digits (`dm_fmt_si`): `"12.34 mA"`.
#[must_use]
pub fn si(value: f64, unit: &str) -> FixedStr<16> {
    let mut buf = [0u8; 16];
    let n = fmt_si(&mut buf, value, unit);
    FixedStr::from_bytes(&buf[..n])
}

/// The two columns of [`si`]: the number (`"12.34"`) and the unit with its prefix (`"mA"`), for a
/// display that aligns them separately. Joined with a space they give `si` back.
#[must_use]
pub fn si_cols(value: f64, unit: &str) -> (FixedStr<16>, FixedStr<8>) {
    let s = si(value, unit);
    let (num, un) = s.as_str().split_once(' ').unwrap_or((s.as_str(), ""));
    (
        FixedStr::from_bytes(num.as_bytes()),
        FixedStr::from_bytes(un.as_bytes()),
    )
}

/// `printf("%.4g")` for the magnitudes the UI shows (0.001 ..< 10^4, no exponent form): four
/// significant digits, trailing zeros dropped (`"2.4"`, `"12"`, `"300"`).
#[must_use]
pub fn g4(value: f64) -> FixedStr<16> {
    let mut out = FixedStr::new();
    let a = value.abs();
    let exp = if a > 0.0 {
        libm::floor(libm::log10(a)) as i32
    } else {
        0
    };
    let decimals = (3 - exp).clamp(0, 9) as usize;
    let mut tmp: FixedStr<24> = FixedStr::new();
    let _ = write!(tmp, "{value:.decimals$}");
    let mut s = tmp.as_str();
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.');
    }
    let _ = out.write_str(s);
    out
}
