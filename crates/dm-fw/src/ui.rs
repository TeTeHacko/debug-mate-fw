//! The display UI task — the Rust counterpart of `main/ui.c`'s loop. The state machine is
//! `dm_core::ui`, the drawing `dm_ui::render` (both host-tested); this task feeds them: input
//! events and remote requests in, measurement / bridge / target data into the `Model`, the frame
//! out to the ST7789, the LEDs, and a copy for `dmctl screenshot`.
//!
//! Every tick (100 ms, 10 ms in the fast views) renders the whole screen into the PSRAM frame and
//! flushes it (~28 ms of SPI DMA at 40 MHz, the CPU free meanwhile).

use core::cell::{Cell, RefCell};
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, Ordering};

use dm_core::bridge::Activity;
use dm_core::dark::Dark;
use dm_core::leds::{View, back_frame};
use dm_core::power::{Hold, Readout};
use dm_core::remote::ViewInfo;
use dm_core::saver::ScreenSaver;
use dm_core::target::FixedStr;
use dm_core::targetprobe::{Info, State};
use dm_core::ui::{Act, Ev, Page, PortView, Ui};
use dm_ui::fb::{Canvas, to_wire_order};
use dm_ui::model::{Model, Pattern, Splash};
use dm_ui::pages::splash::TRACE_POINTS;
use embassy_futures::select::{Either, Either3, select, select3};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::{Duration, Instant, Timer};
use static_cell::StaticCell;

use crate::display::{Display, Frame, Rect};
use crate::leds::Leds;
use crate::{bridge, dap, input, port, power, sniff, stream, target, usb};

const TICK_MS: u64 = 100;
const FAST_TICK_MS: u64 = 10;
/// The boot splash; its trace draws itself in the first 60 %.
const SPLASH_MS: u64 = 1200;
const GRAPH_REFRESH_MS: u64 = 200;
const PINS_REFRESH_MS: u64 = 1000;
const CORNER_STEP: i32 = 2;
const CORNER_MAX: i32 = 120;
/// The corner radius until the stored one is loaded (`DISP_CORNER_R`).
const CORNER_DEFAULT: i32 = dm_core::settings::CORNER_R_DEFAULT as i32;
const WIDTH: usize = crate::display::WIDTH;
const HEIGHT: usize = crate::display::HEIGHT;

/// Bring-up state for `DIAG`: 0 = no display, 1 = created, 2 = initialised, 3 = flushed; 0x10 |
/// stage = that stage failed (with the error's code in bits 8..).
pub static STATE: AtomicU32 = AtomicU32::new(0);

static FLUSHES: AtomicU32 = AtomicU32::new(0);
static PIXELS: AtomicU32 = AtomicU32::new(0);

/// Display flushes and flushed pixels, total (C: `display_flush_counters`).
pub fn flush_counters() -> (u32, u32) {
    (
        FLUSHES.load(Ordering::Relaxed),
        PIXELS.load(Ordering::Relaxed),
    )
}

/// Records a failed stage.
pub fn failed(stage: u32, e: crate::display::Error) {
    let code = match e {
        crate::display::Error::Spi => 1,
        crate::display::Error::Rect => 2,
        crate::display::Error::Setup => 3,
    };
    STATE.store(0x10 | stage | code << 8, Ordering::Relaxed);
}

// ── remote requests (EP0), taken by the task on its next tick ──

static REQ_VIEW: AtomicI32 = AtomicI32::new(-1);
static REQ_TB: AtomicI32 = AtomicI32::new(-1);
static REQ_PATTERN: AtomicI32 = AtomicI32::new(-1);
static REQ_INSET: AtomicI32 = AtomicI32::new(0);
static REQ_CORNER: AtomicI32 = AtomicI32::new(-1);
static REQ_SHOT: AtomicBool = AtomicBool::new(false);
static REQ_BACKLIGHT: AtomicI32 = AtomicI32::new(-1);
static CORNER: AtomicI32 = AtomicI32::new(CORNER_DEFAULT);
static BACKLIGHT: AtomicI32 = AtomicI32::new(100);
/// The Power page's view, for the settings (C key `pview`).
static POWER_VIEW: AtomicU32 = AtomicU32::new(0);

/// The UI's part of the settings (C `persist_settings`): Power view, backlight, corner radius.
pub fn persisted(s: &mut dm_core::settings::Settings) {
    s.power_view = POWER_VIEW.load(Ordering::Relaxed) as u8;
    s.backlight = BACKLIGHT.load(Ordering::Relaxed) as u8;
    s.saver_min = SAVER.lock(|c| c.get().minutes());
    s.back_leds = BACK_LEDS.load(Ordering::Relaxed);
    s.rotation = ROTATION.load(Ordering::Relaxed);
    s.boot_screen = BOOT_SCREEN.load(Ordering::Relaxed);
    s.last_page = LAST_PAGE.load(Ordering::Relaxed);
    s.wheel_invert = WHEEL_INVERT.load(Ordering::Relaxed);
    s.corner_r = CORNER
        .load(Ordering::Relaxed)
        .clamp(1, i32::from(dm_core::settings::CORNER_R_MAX)) as u8;
}

/// `dmctl view`: 0..3 the Power views, 0xF8 settings, 0xFB display, 0xFC pins, 0xFD board, 0xFE splash, 0xFF menu.
const VIEW_DISPLAY: i32 = 0xFB;
/// The port's live view; the argument a `PortView` index (C `UI_VIEW_PORT`).
const VIEW_PORT: i32 = 0xFA;
/// The Settings list; the argument the selected row, counted over the whole list (C
/// `UI_VIEW_SETTINGS`).
const VIEW_SETTINGS: i32 = 0xF9;
/// The Settings list on its first row (C `UI_VIEW_PREFS`).
const VIEW_PREFS: i32 = 0xF8;
const VIEW_PINS: i32 = 0xFC;
const VIEW_BOARD: i32 = 0xFD;
const VIEW_SPLASH: i32 = 0xFE;

/// A request from the PC for the UI task: it acts at once instead of at its next tick (a
/// screenshot waited up to a tick for its copy).
static WAKE: embassy_sync::signal::Signal<CriticalSectionRawMutex, ()> =
    embassy_sync::signal::Signal::new();

/// Wakes the UI task at once (an input it has to see before its next tick).
pub fn wake() {
    WAKE.signal(());
}

/// `SET_VIEW` (C `ui_request_view`).
pub fn request_view(view: u16, timebase: u16) {
    REQ_TB.store(
        if timebase == 0xFFFF {
            -1
        } else {
            i32::from(timebase)
        },
        Ordering::Relaxed,
    );
    REQ_VIEW.store(i32::from(view), Ordering::Relaxed);
    WAKE.signal(());
}

/// `PATTERN`: the corner calibration frame of `radius` (0 hides it), `inset` px from the edge.
pub fn request_pattern(radius: u16, inset: u16) {
    REQ_INSET.store(i32::from(inset), Ordering::Relaxed);
    REQ_PATTERN.store(i32::from(radius), Ordering::Relaxed);
    WAKE.signal(());
}

/// `SET_CORNER`.
pub fn request_corner(radius: u16) {
    REQ_CORNER.store(i32::from(radius), Ordering::Relaxed);
    WAKE.signal(());
}

/// `GET_CORNER`.
pub fn corner() -> i32 {
    CORNER.load(Ordering::Relaxed)
}

/// `SCREENSHOT` wValue 1.
pub fn request_screenshot() {
    SHOT_READY.store(false, Ordering::Relaxed);
    REQ_SHOT.store(true, Ordering::Relaxed);
    WAKE.signal(());
}

/// The dark flags (`DARK`): shared by the USB handler, the input task and the UI task.
static DARK: Mutex<CriticalSectionRawMutex, Cell<Dark>> = Mutex::new(Cell::new(Dark::new()));

fn dark() -> Dark {
    DARK.lock(Cell::get)
}

/// `DARK` request: sets the flags from `w_value` (or only queries); returns the flags in effect.
pub fn request_dark(w_value: u16) -> u8 {
    let flags = DARK.lock(|c| {
        let mut d = c.get();
        let f = d.request(w_value);
        c.set(d);
        f
    });
    WAKE.signal(());
    flags
}

/// The screen saver's idle timer and dimmed flag (`PREFS`, the settings page, the input task).
static SAVER: Mutex<CriticalSectionRawMutex, Cell<ScreenSaver>> = Mutex::new(Cell::new(
    ScreenSaver::new(dm_core::saver::DEFAULT_MINUTES, 0),
));
/// The LEDs on the back are on (persisted).
static BACK_LEDS: AtomicBool = AtomicBool::new(true);
/// The display's rotation, 0 = normal, 1 = 180° (persisted); the UI task turns the panel to it.
static ROTATION: AtomicU8 = AtomicU8::new(0);
/// What the Mate shows after the splash: 0 menu, 1 power, 2 port, 3 the last page (persisted).
static BOOT_SCREEN: AtomicU8 = AtomicU8::new(0);
/// The page shown last (`Ui::page_code`); only followed while the boot screen is "last", so
/// navigating costs no flash writes otherwise (persisted).
static LAST_PAGE: AtomicU8 = AtomicU8::new(0);
/// Physical wheel detents inverted (persisted); false = the current direction.
static WHEEL_INVERT: AtomicBool = AtomicBool::new(false);
/// UART monitor timestamps (runtime UI option, `PREFS`; not persisted).
static UART_TS: AtomicBool = AtomicBool::new(false);
/// Display view fits inside the rounded corners (runtime UI option, `PREFS`; not persisted).
static DISP_INSIDE: AtomicBool = AtomicBool::new(false);
/// The UI task's applied view (`GET_VIEW`), published for the USB task.
static VIEW_INFO: Mutex<CriticalSectionRawMutex, Cell<ViewInfo>> =
    Mutex::new(Cell::new(ViewInfo::new()));

/// The physical wheel inversion setting (`false` = the current direction).
pub fn wheel_inverted() -> bool {
    WHEEL_INVERT.load(Ordering::Relaxed)
}

/// Sets the stored physical wheel inversion before the tasks start.
pub fn set_wheel_inverted(inverted: bool) {
    WHEEL_INVERT.store(inverted, Ordering::Relaxed);
}

/// The applied UI view (`GET_VIEW`): the state published by the UI task.
pub fn view_info() -> ViewInfo {
    VIEW_INFO.lock(Cell::get)
}

/// A local input event (wheel, click, long press): no dark Mate nobody can explain, and it
/// restarts the screen saver's idle timer. Returns true when the input only woke a dimmed screen
/// and must not act (the caller drops the event).
pub fn local_input() -> bool {
    let was = DARK.lock(|c| c.replace(Dark::new()));
    let now = Instant::now().as_millis();
    let swallow = SAVER.lock(|c| {
        let mut s = c.get();
        let swallow = s.local_input(now);
        c.set(s);
        swallow
    });
    if swallow || was != Dark::new() {
        WAKE.signal(());
    }
    swallow
}

/// `PREFS`: sets the screen saver minutes (low byte) and the back LEDs (high byte) from
/// `w_value`, keeping what is 0xFF or invalid (0xFFFF only queries); `w_index` bit 0 wakes the
/// screen, bits 1..2 set the physical wheel direction (0 keep, 1 = normal, 2 = inverted), bits
/// 4..5 set UART timestamps (0 keep, 1 off, 2 on), bits 6..7 set display fit inside the corners
/// (0 keep, 1 fill, 2 inside), bits 8..9 set the rotation (0 keep, 1 = 0°, 2 = 180°), bits
/// 12..14 the boot screen. Returns 8 bytes: saver minutes, back LEDs, dimmed, rotation, boot
/// screen, wheel inverted, UART timestamps, display fit inside.
pub fn request_prefs(w_value: u16, w_index: u16) -> [u8; 8] {
    BOOT_SCREEN.store(
        dm_core::saver::prefs_boot(w_index, BOOT_SCREEN.load(Ordering::Relaxed)),
        Ordering::Relaxed,
    );
    ROTATION.store(
        dm_core::saver::prefs_rotation(w_index, ROTATION.load(Ordering::Relaxed)),
        Ordering::Relaxed,
    );
    let wheel = dm_core::saver::prefs_wheel_invert(w_index, WHEEL_INVERT.load(Ordering::Relaxed));
    WHEEL_INVERT.store(wheel, Ordering::Relaxed);
    // Store only the options this request targets: a concurrent local edit applies its own option
    // only, so the other one must not be rewritten from a stale snapshot.
    if let Some(ts) = dm_core::remote::prefs_uart_ts(w_index) {
        UART_TS.store(ts, Ordering::Relaxed);
    }
    if let Some(fit) = dm_core::remote::prefs_disp_inside(w_index) {
        DISP_INSIDE.store(fit, Ordering::Relaxed);
    }
    let ts = UART_TS.load(Ordering::Relaxed);
    let fit = DISP_INSIDE.load(Ordering::Relaxed);
    let now = Instant::now().as_millis();
    let out = SAVER.lock(|c| {
        let mut s = c.get();
        let (min, back) =
            dm_core::saver::prefs(w_value, s.minutes(), BACK_LEDS.load(Ordering::Relaxed));
        s.set_minutes(min, now);
        BACK_LEDS.store(back, Ordering::Relaxed);
        if w_index & 1 == 1 {
            s.wake(now);
        }
        s.tick(now);
        c.set(s);
        [
            s.minutes(),
            u8::from(back),
            u8::from(s.dimmed()),
            ROTATION.load(Ordering::Relaxed),
            BOOT_SCREEN.load(Ordering::Relaxed),
            u8::from(wheel),
            u8::from(ts),
            u8::from(fit),
        ]
    });
    WAKE.signal(());
    out
}

/// `BACKLIGHT` with a value: rounded to the nearest 5 % (5 ... 100, like the Settings row) before
/// it is applied and stored; brings a dark backlight back. Returns the value that applies.
pub fn request_backlight(percent: u16) -> u8 {
    let percent = dm_core::settings::backlight_round(percent);
    DARK.lock(|c| {
        let mut d = c.get();
        d.backlight_set();
        c.set(d);
    });
    REQ_BACKLIGHT.store(i32::from(percent), Ordering::Relaxed);
    // the reply must not wait for the UI task to apply it
    BACKLIGHT.store(i32::from(percent), Ordering::Relaxed);
    WAKE.signal(());
    percent
}

/// The backlight in % (`BACKLIGHT` reply).
pub fn backlight() -> u8 {
    BACKLIGHT.load(Ordering::Relaxed) as u8
}

// ── screenshot copy ──

static SHOT: Mutex<CriticalSectionRawMutex, RefCell<Option<&'static mut [u16]>>> =
    Mutex::new(RefCell::new(None));
static SHOT_READY: AtomicBool = AtomicBool::new(false);

/// `SCREENSHOT` status: a screenshot is ready.
pub fn screenshot_ready() -> bool {
    SHOT_READY.load(Ordering::Relaxed)
}

/// `SCREEN_READ`: bytes of the screenshot (RGB565 little endian, row by row) from `offset`.
pub fn screenshot_read(offset: usize, out: &mut [u8]) -> usize {
    if !screenshot_ready() {
        return 0;
    }
    SHOT.lock(|s| {
        let s = s.borrow();
        let Some(px) = s.as_deref() else { return 0 };
        let total = px.len() * 2;
        if offset >= total {
            return 0;
        }
        let n = out.len().min(total - offset);
        for (i, o) in out[..n].iter_mut().enumerate() {
            let b = offset + i;
            *o = px[b / 2].to_le_bytes()[b % 2];
        }
        n
    })
}

/// Fills the menu's board bubble as C's `update_menu_uart` does.
/// The text under the logic view's traces, from the scrollback.
fn logic_tail() -> FixedStr<{ dm_ui::model::LA_TAIL }> {
    let mut raw = [[0u8; 10 + dm_core::uartlog::LINE_MAX]; 12];
    let mut len = [0usize; 12];
    for (back, (r, l)) in raw.iter_mut().zip(len.iter_mut()).enumerate() {
        match bridge::log_line(back as u32, r) {
            Some(n) => *l = n,
            None => break,
        }
    }
    dm_ui::pages::port::logic_tail(|back| {
        let (r, n) = (&raw[back as usize], len[back as usize]);
        (n >= 10).then(|| (r[8], &r[10..n]))
    })
}

fn fill_board(model: &mut Model, t: &Info) {
    let chip = t.probe.chip.as_str();
    let board: FixedStr<32> = match chip.find(',') {
        Some(n) if n > 0 => FixedStr::from_bytes(&chip.as_bytes()[..n]),
        _ => dm_core::target::short::<32>(chip, t.uart.chip.as_str(), t.present),
    };
    model.board_name = if board.as_str().is_empty() {
        FixedStr::from_bytes(b"no board")
    } else if board.as_str() == "board" && t.state == State::Done && !t.probe.swd {
        FixedStr::from_bytes(b"board, no SWD")
    } else {
        board
    };
    let fw = if t.probe.firmware.as_str().is_empty() {
        t.uart.firmware.as_bytes()
    } else {
        t.probe.firmware.as_bytes()
    };
    model.board_fw = FixedStr::from_bytes(fw);
    model.board_mem = match chip.find(',') {
        Some(n) => FixedStr::from_bytes(chip[n + 1..].trim_start().as_bytes()),
        None => FixedStr::default(),
    };
}

struct Runner {
    ui: Ui,
    model: &'static mut Model,
    display: Display,
    frame: Option<Frame>,
    /// The picture the display shows (wire order): each draw sends only the rows that differ.
    sent: Option<&'static mut [u16]>,
    /// `sent` matches the panel (false: send the whole frame).
    sent_ok: bool,
    leds: Leds<'static>,
    bar: i32,
    /// The backlight is currently switched off by the dark flag.
    bl_dark: bool,
    /// The backlight is currently dimmed by the screen saver.
    bl_dimmed: bool,
    /// The back LEDs' line: UART activity of the bridge.
    traffic: dm_core::leds::Traffic,
    rx: Activity,
    tx: Activity,
    /// The SWD throughput (the menu's status line).
    swd_rate: dm_core::pcbar::Rate,
    last_graph: u64,
    last_pins: u64,
    logic: Logic,
    /// The port's view before the board's frames switched it to the display (`dm_core::rxsense`).
    auto_prev_view: Option<PortView>,
    /// The Power page's HOLD: the readout copied when it was engaged.
    hold: Hold,
    /// A panel sequence running instead of the pages (`panelseq`).
    seq: Option<crate::panelseq::Seq>,
    /// Its frames between runs (PSRAM is taken once).
    seq_bufs: Option<crate::panelseq::Buffers>,
    /// When its next frame is due.
    seq_frame_at: Instant,
    /// A long press held back while another press may follow.
    held_long: dm_core::input::HeldLong,
}

/// The logic view's state between ticks (C `update_logic`'s statics).
struct Logic {
    /// When the last capture was armed from here.
    armed_ms: Option<u64>,
    shown_zoom: i32,
    shown_seq: u32,
    /// The armed capture is an AUTO one (no edge came).
    auto_shot: bool,
    /// When the last triggered capture was shown.
    edge_ms: u64,
    /// The shown window's bytes, copied out of the capture (the longest time base: 80 000 samples).
    window: &'static mut [u8],
}

/// Bytes of the longest logic-view window (20 ms at 4 MS/s, 4 samples per byte, one spare).
const LA_WINDOW: usize = 80_000 / 4 + 1;

/// No edge for this long: capture anyway (a scope's AUTO).
const LA_AUTO_MS: u64 = 20;
/// … but a triggered capture stays shown this long before AUTO replaces it.
const LA_HOLD_MS: u64 = 1000;

impl Runner {
    /// Publishes the applied UI state for `GET_VIEW`.
    fn publish_view(&self) {
        VIEW_INFO.lock(|c| c.set(self.ui.view_info()));
    }

    fn apply(&mut self, act: Act) {
        match act {
            Act::BaudChanged => bridge::set_baud(dm_core::leds::BAUD_RATES[self.ui.baud_idx]),
            Act::PortChanged => {
                port::set(
                    self.ui.grove,
                    self.ui.port_mode,
                    self.ui.io_type,
                    self.ui.i2c_role,
                );
                port::set_pullup(self.ui.pullups);
            }
            Act::SettingsChanged => {
                // the wheel changed a value on the settings page: live, saved by the settings task
                let now = Instant::now().as_millis();
                SAVER.lock(|c| {
                    let mut s = c.get();
                    s.set_minutes(self.ui.saver_min, now);
                    c.set(s);
                });
                BACK_LEDS.store(self.ui.back_leds, Ordering::Relaxed);
                ROTATION.store(self.ui.rotation, Ordering::Relaxed);
                BOOT_SCREEN.store(self.ui.boot_screen, Ordering::Relaxed);
                WHEEL_INVERT.store(self.ui.wheel_invert, Ordering::Relaxed);
                CORNER.store(i32::from(self.ui.corner_r), Ordering::Relaxed);
                // the same persisted value as `dmctl backlight`
                self.display.set_brightness(self.ui.backlight);
                BACKLIGHT.store(i32::from(self.display.brightness()), Ordering::Relaxed);
            }
            Act::ViewOptsChanged => {
                // Only the option(s) the confirmed edit changed; a host PREFS write to the other
                // one meanwhile stays in its atomic.
                let (ts, fit) = self.ui.take_view_opts_changed();
                if ts {
                    UART_TS.store(self.ui.uart_ts, Ordering::Relaxed);
                }
                if fit {
                    DISP_INSIDE.store(self.ui.disp_inside, Ordering::Relaxed);
                }
            }
            Act::IoOut => port::io_out(self.ui.io_out),
            Act::PowerReset => power::reset_stats(),
            Act::PowerStop => power::stop_stats(),
            // HOLD engaged: a copy of what is on the screen at the click (releasing needs nothing,
            // the readout is live again once `power_hold` is off)
            Act::PowerHold if self.ui.power_hold => {
                let m = &*self.model;
                self.hold.engage(Readout {
                    current_a: m.current_a,
                    voltage_v: m.disp_voltage_v,
                    disp_current_a: m.disp_current_a,
                    power_w: m.disp_power_w,
                });
            }
            Act::TargetProbe => target::request_probe(),
            Act::PinsRead => target::request_pins(),
            Act::EmuKind => crate::emu::set(
                dm_core::i2cemu::EmuKind::from_raw(self.ui.i2c_emu as i32),
                0,
                0,
                None,
            ),
            // The display view's keys are async (`act_async`).
            _ => {}
        }
    }

    /// Whether press timing is observed on the current page (no splash or sequence showing; only
    /// the page where a click has no action, and a long press is held back).
    fn cadence_screen(&self) -> bool {
        self.model.splash.is_none() && self.model.pattern.is_none() && self.ui.about_selected()
    }

    /// Starts a panel sequence in place of the pages (its frames from PSRAM, once).
    fn start_seq(&mut self) {
        self.held_long.clear();
        input::listen(false);
        input::clear_events();
        let Some(bufs) = self.seq_bufs.take().or_else(crate::panelseq::Buffers::take) else {
            return;
        };
        let now = Instant::now();
        self.model.splash = None;
        crate::dispview::set_active(false);
        self.seq = Some(crate::panelseq::Seq::new(
            bufs,
            now.as_ticks() as u32 | 1,
            if self.model.corner_r > 0 { corner() } else { 0 },
            now.as_millis(),
        ));
    }

    /// Ends the panel sequence: back to the page it was started over, the whole picture again.
    fn stop_seq(&mut self) {
        if let Some(seq) = self.seq.take() {
            self.seq_bufs = Some(seq.into_buffers());
        }
        self.sent_ok = false;
        WAKE.signal(());
    }

    /// One frame of the running panel sequence: the inputs, a host request (another view ends
    /// it), the screen saver and the LEDs as usual, the changed areas to the panel.
    async fn run_seq(&mut self) {
        let next = self.seq_frame_at;
        if let Either::First(ev) = select(input::EVENTS.receive(), Timer::at(next)).await
            && let Some(seq) = self.seq.as_mut()
        {
            seq.event(ev);
        }
        let now = Instant::now();
        if now >= self.seq_frame_at {
            self.seq_frame_at = now + Duration::from_millis(crate::panelseq::FRAME_MS);
        }
        if REQ_VIEW.load(Ordering::Relaxed) >= 0 {
            // the PC asked for a view: the sequence ends, the request is applied as usual
            if let Some(seq) = self.seq.as_mut() {
                seq.finish();
            }
        }
        if self.seq.as_ref().is_none_or(crate::panelseq::Seq::done) {
            self.stop_seq();
            return;
        }
        self.remote_requests();
        self.sync();
        crate::dispview::tick().await;
        self.leds(now.as_millis());
        let Some(seq) = self.seq.as_mut() else {
            return;
        };
        let Some(frame) = self.frame.as_mut() else {
            return;
        };
        match seq.frame(now.as_millis(), &mut self.display, frame).await {
            Ok((flushes, pixels)) => {
                FLUSHES.fetch_add(flushes, Ordering::Relaxed);
                PIXELS.fetch_add(pixels, Ordering::Relaxed);
                crate::ota::healthy(dm_core::health::UI);
            }
            Err(e) => failed(3, e),
        }
        if REQ_SHOT.swap(false, Ordering::Relaxed) {
            SHOT.lock(|s| {
                if let Some(dst) = s.borrow_mut().as_deref_mut() {
                    seq.screenshot(dst);
                    SHOT_READY.store(true, Ordering::Relaxed);
                }
            });
        }
    }

    /// The display view's keys: HID Keypad 4 / 6 held while the wheel turns (a board can tell the
    /// wheel from a keyboard's arrows), the button = Enter + Ctrl.
    async fn act_async(act: Act) {
        match act {
            Act::DispLeft => crate::dispview::wheel_now(0x5C),
            Act::DispRight => crate::dispview::wheel_now(0x5E),
            Act::DispClick => crate::dispview::click().await,
            _ => {}
        }
    }

    /// The corner calibration owns the wheel while `dmctl pattern` shows its pattern (C
    /// `handle_calibration`); the menu's long press no longer starts it, the Settings list's corner
    /// radius row does the job.
    fn calibration(&mut self, ev: Ev) -> bool {
        let Some(p) = self.model.pattern else {
            return false;
        };
        match ev {
            Ev::Cw => {
                self.model.pattern = Some(Pattern {
                    radius: (p.radius + CORNER_STEP).min(CORNER_MAX),
                    ..p
                });
            }
            Ev::Ccw => {
                self.model.pattern = Some(Pattern {
                    radius: (p.radius - CORNER_STEP).max(CORNER_STEP),
                    ..p
                });
            }
            Ev::Click => {
                CORNER.store(p.radius, Ordering::Relaxed);
                self.model.pattern = None;
            }
            Ev::Long => self.model.pattern = None,
        }
        true
    }

    /// The screen saver: the backlight at its minimum while idle (a DARK-off backlight stays off).
    fn screen_saver(&mut self) {
        let now = Instant::now().as_millis();
        let dim = SAVER.lock(|c| {
            let mut s = c.get();
            let d = s.tick(now);
            c.set(s);
            d
        });
        if dim != self.bl_dimmed {
            self.bl_dimmed = dim;
            self.display.set_dimmed(dim);
        }
    }

    fn remote_requests(&mut self) {
        let r = REQ_CORNER.swap(-1, Ordering::Relaxed);
        if r >= 0 {
            CORNER.store(r, Ordering::Relaxed);
        }
        let r = REQ_PATTERN.swap(-1, Ordering::Relaxed);
        if r >= 0 {
            self.model.pattern = (r > 0).then(|| Pattern {
                radius: r,
                inset: REQ_INSET.load(Ordering::Relaxed),
            });
        }
        let b = REQ_BACKLIGHT.swap(-1, Ordering::Relaxed);
        if b > 0 {
            self.display.set_brightness(b as u8);
            BACKLIGHT.store(i32::from(self.display.brightness()), Ordering::Relaxed);
        }
        // dark mode: PWM duty 0 while the flag is set (the display keeps running)
        let bl_off = dark().backlight_off();
        if bl_off != self.bl_dark {
            self.bl_dark = bl_off;
            self.display.backlight(!bl_off);
        }
        self.screen_saver();
        let v = REQ_VIEW.swap(-1, Ordering::Relaxed);
        if v < 0 {
            return;
        }
        self.ui.power_hold = false; // another view asked for: a hold ends with its view
        self.model.splash = None;
        let tb = REQ_TB.swap(-1, Ordering::Relaxed);
        match v {
            VIEW_SPLASH => {
                self.model.splash = Some(Splash {
                    points: TRACE_POINTS,
                });
            }
            VIEW_DISPLAY => {
                if self.ui.port_mode == dm_core::ui::PortMode::Uart {
                    self.ui.page = Page::Port;
                    self.ui.port_live = true;
                    self.ui.port_sel = -1;
                    self.ui.port_view = PortView::Display;
                }
            }
            VIEW_PORT | VIEW_SETTINGS => {
                // dmctl view port|log|logic|settings
                self.ui.page = Page::Port;
                self.ui.port_live = v == VIEW_PORT;
                self.ui.port_sel = -1;
                let views = [
                    PortView::Main,
                    PortView::Log,
                    PortView::Logic,
                    PortView::Display,
                ];
                if v == VIEW_PORT
                    && let Some(&pv) = usize::try_from(tb).ok().and_then(|i| views.get(i))
                    && self.ui.view_allowed(pv)
                {
                    self.ui.port_view = pv;
                }
                if v == VIEW_SETTINGS {
                    let row = usize::try_from(tb).unwrap_or(0);
                    self.ui.open_settings(row);
                }
            }
            VIEW_PREFS => {
                // the first common row (Backlight), after the port rows
                self.ui.open_settings(self.ui.common_start());
            }
            VIEW_BOARD | VIEW_PINS => {
                self.ui.page = Page::Board;
                self.ui.board_view = if v == VIEW_PINS {
                    dm_core::ui::BOARD_VIEW_PINS
                } else {
                    0
                };
                if v == VIEW_PINS {
                    target::request_pins();
                }
            }
            v if (0..dm_core::ui::POWER_VIEWS as i32).contains(&v) => {
                if self.ui.page != Page::Power && self.ui.power_entry_resets() {
                    power::reset_stats(); // as entering the page by hand
                }
                self.ui.page = Page::Power;
                self.ui.power_view = v as usize;
                if (0..dm_core::ui::CHART_TIMEBASES as i32).contains(&tb) {
                    self.ui.chart_tb = tb as usize;
                }
            }
            _ => self.ui.page = Page::Menu,
        }
    }

    /// External changes (dmctl / the host's line coding) reflected in the UI state, as C's loop.
    fn sync(&mut self) {
        // dmctl / the Web UI may have changed the port; not while a port row is being edited (the
        // state in the UI is then a draft that only the click applies)
        if !self.ui.editing_port() {
            let (grove, mode, io, role) = port::get();
            self.ui.grove = grove;
            self.ui.port_mode = mode;
            self.ui.io_type = io;
            self.ui.i2c_role = role;
            self.ui.pullups = port::pullup();
            self.ui.i2c_emu = crate::emu::kind().index();
        }
        // the statistics window may have been restarted from the host (`dmctl reset-stats`)
        self.ui.stats_stopped = power::stats_stopped();
        self.ui.saver_min = SAVER.lock(|c| c.get().minutes());
        self.ui.back_leds = BACK_LEDS.load(Ordering::Relaxed);
        self.ui.rotation = ROTATION.load(Ordering::Relaxed);
        self.ui.boot_screen = BOOT_SCREEN.load(Ordering::Relaxed);
        self.ui.wheel_invert = WHEEL_INVERT.load(Ordering::Relaxed);
        self.ui.uart_ts = UART_TS.load(Ordering::Relaxed);
        self.ui.disp_inside = DISP_INSIDE.load(Ordering::Relaxed);
        self.ui.backlight = BACKLIGHT.load(Ordering::Relaxed).clamp(0, 100) as u8;
        self.ui.corner_r = CORNER
            .load(Ordering::Relaxed)
            .clamp(1, i32::from(dm_core::settings::CORNER_R_MAX)) as u8;
        if BOOT_SCREEN.load(Ordering::Relaxed) == 3 {
            LAST_PAGE.store(self.ui.page_code(), Ordering::Relaxed);
        }
        // The board started sending display frames, or text again (`dm_core::rxsense`): the
        // port's view follows by itself, once per change; a view picked by hand afterwards stays.
        if self.ui.port_mode == dm_core::ui::PortMode::Uart {
            match bridge::sense_take() {
                Some(dm_core::rxsense::Event::Display)
                    if self.ui.port_view != PortView::Display =>
                {
                    self.auto_prev_view = Some(self.ui.port_view);
                    self.ui.port_view = PortView::Display;
                }
                Some(dm_core::rxsense::Event::Text) if self.ui.port_view == PortView::Display => {
                    if let Some(v) = self.auto_prev_view.take() {
                        self.ui.port_view = v;
                    }
                }
                _ => {}
            }
        }
        if let Some(i) = dm_core::leds::baud_index(bridge::baud())
            && i != self.ui.baud_idx
            && !self.ui.baud_editing()
        {
            self.ui.baud_idx = i;
            self.ui.baud_cursor = i;
        }
    }

    fn fill(&mut self, now_ms: u64) {
        let p = power::get();
        let m = &mut *self.model;
        // only while it is shown: it would redraw the page every second elsewhere
        if self.ui.about_selected() {
            m.uptime_s = (now_ms / 1000) as u32;
        }
        m.ina_ok = p.ina_ok;
        m.calib_ok = p.calib_ok;
        // HOLD shows the copy taken at the click instead of the live readout
        let shown = self.hold.apply(
            self.ui.page == Page::Power && self.ui.power_hold,
            Readout {
                current_a: p.current_a,
                voltage_v: p.disp_voltage_v,
                disp_current_a: p.disp_current_a,
                power_w: p.disp_power_w,
            },
        );
        m.current_a = shown.current_a;
        m.disp_voltage_v = shown.voltage_v;
        m.disp_current_a = shown.disp_current_a;
        m.disp_power_w = shown.power_w;
        m.range = p.range;
        m.stats = p.stats;
        m.now_us = p.now_us;
        let graph =
            self.ui.page == Page::Power && self.ui.power_view == dm_core::ui::POWER_VIEW_GRAPH;
        if graph && now_ms - self.last_graph >= GRAPH_REFRESH_MS {
            self.last_graph = now_ms;
            for tb in 0..dm_core::ui::CHART_TIMEBASES {
                m.chart_len[tb] = power::chart_copy(tb, &mut m.chart_cols[tb]);
                m.chart_bin_us[tb] = power::CHART_BIN_US[tb];
            }
        }
        let (rx, tx, open) = bridge::stats();
        let t = now_ms as u32;
        m.rx_active = self.rx.update(rx, t);
        m.tx_active = self.tx.update(tx, t);
        m.baud = bridge::baud();
        m.pc = dm_core::pcbar::PcBar {
            cdc_open: open,
            acts: usb::remote_activities(),
            ota_percent: crate::ota::percent(),
            stream: stream::enabled(),
            swd: dap::CONNECTED.load(Ordering::Relaxed),
            swd_bps: self.swd_rate.step(t, dap::BYTES.load(Ordering::Relaxed)),
        };
        m.client = dm_core::client::Icon::of(usb::remote_client());
        let t = target::get();
        fill_board(m, &t);
        m.target = t;
        m.pins = target::pins();
        m.rx_bytes = rx;
        m.pc_open = open;
        m.log_count = bridge::log_count();
        if self.ui.page == Page::Port {
            // `uart_scroll` stays within the scrollback (the page's contract).
            let max = m.log_count.saturating_sub(1) as i32;
            self.ui.uart_scroll = self.ui.uart_scroll.clamp(0, max);
            m.mon_len = bridge::monitor_lines(self.ui.uart_scroll as u32, &mut m.mon_lines);
        }
        m.corner_r = corner();
        if self.ui.page == Page::Port && self.ui.port_live && self.ui.port_view == PortView::Logic {
            self.update_logic(now_ms);
        }
        let m = &mut *self.model;
        let mut b = [0u8; 512];
        let n = port::live_text(&mut b);
        m.port_live = FixedStr::from_bytes(&b[..n]);
        let n = port::tile_text(&mut b);
        m.port_tile = FixedStr::from_bytes(&b[..n]);
        if self.ui.page == Page::Board
            && self.ui.board_view == dm_core::ui::BOARD_VIEW_PINS
            && now_ms - self.last_pins >= PINS_REFRESH_MS
        {
            self.last_pins = now_ms;
            target::request_pins(); // live while shown
        }
    }

    /// The logic view (C `update_logic`): draws the newest capture around its trigger in the
    /// wheel's time base and arms the next one (an edge; without one for a while, AUTO); a PC's
    /// capture is shown, not replaced. Under the traces the tail of the log.
    fn update_logic(&mut self, now_ms: u64) {
        let zoom = self.ui.la_zoom;
        let (lg, m) = (&mut self.logic, &mut *self.model);
        // Under the analyzer's lock (shared with core 1) only the window is copied out; the
        // columns are computed after.
        let win = &mut *lg.window;
        let Some((state, shown)) = sniff::la_with(|mem, len, trig, state, seq| {
            let fresh = seq != lg.shown_seq || zoom != lg.shown_zoom;
            if state != dm_core::la::State::Done || len == 0 || !fresh {
                return (state, None);
            }
            let (a, span, tx) = dm_ui::pages::port::la_window(len * 4, trig, zoom);
            let (b0, b1) = (a / 4, (a + span).div_ceil(4).min(len));
            win[..b1 - b0].copy_from_slice(&mem[b0..b1]);
            lg.shown_seq = seq;
            lg.shown_zoom = zoom;
            (state, Some((a % 4, span, b1 - b0, tx)))
        }) else {
            return; // no PSRAM: no analyzer
        };
        let drew = shown.is_some();
        if let Some((first, span, bytes, tx)) = shown {
            dm_core::la::columns(&lg.window[..bytes], first, span, &mut m.la.cols);
            m.la.trig_x = tx;
            m.la.have = true;
        }
        if drew && !lg.auto_shot {
            lg.edge_ms = now_ms; // a triggered picture: AUTO waits before it shows an idle bus
        }
        let host = sniff::la_host_busy();
        m.la.host = host;
        if host {
            // a PC's capture: nothing armed from here
        } else if matches!(state, dm_core::la::State::Done | dm_core::la::State::Idle)
            || lg.armed_ms.is_none()
        {
            if sniff::la_arm(1, 2 * sniff::BLOCK) {
                lg.armed_ms = Some(now_ms);
                lg.auto_shot = false;
            }
        } else if state == dm_core::la::State::Armed
            && !lg.auto_shot
            && lg.armed_ms.is_some_and(|t| now_ms - t > LA_AUTO_MS)
            && now_ms - lg.edge_ms > LA_HOLD_MS
        {
            lg.auto_shot = sniff::la_arm(0, sniff::BLOCK); // one block: no pre-trigger needed
        }
        m.la.tail = logic_tail();
    }

    fn leds(&mut self, now_ms: u64) {
        let t = now_ms as u32;
        let (rx, tx, _) = bridge::stats();
        let active = self.traffic.update(rx.wrapping_add(tx), t);
        // the rate the board really sends: only meaningful on the UART
        let measured = if self.ui.port_mode == dm_core::ui::PortMode::Uart {
            dm_core::leds::group_of_baud(bridge::measured_baud())
        } else {
            bridge::forget_measured();
            None
        };
        let view = match self.ui.page {
            _ if self.ui.baud_editing() => {
                self.bar = 0;
                View::Baud(self.ui.baud_cursor as i32)
            }
            Page::Power => {
                // Log bar graph (1 µA … 0.5 A over 9 groups) from the last tick's peak, falling back
                // one group per tick so short spikes stay visible.
                let level = dm_core::chart::led_level(f64::from(power::take_peak()));
                self.bar = if level >= self.bar {
                    level
                } else {
                    self.bar - 1
                };
                View::Power(self.bar)
            }
            _ => {
                self.bar = 0;
                View::Other
            }
        };
        let frame = back_frame(
            view,
            self.ui.baud_idx as i32,
            measured,
            active,
            t,
            BACK_LEDS.load(Ordering::Relaxed),
        );
        // dark: the outputs write 0, the UI's own LED state keeps running for the restore
        self.leds.write(if dark().leds_off() { 0 } else { frame });
    }

    /// The rotation setting changed (the wheel, `PREFS`): the panel turns at once and gets the
    /// whole picture again.
    async fn turn_panel(&mut self) {
        let want = ROTATION.load(Ordering::Relaxed);
        if want != self.display.rotation() {
            match self.display.set_rotation(want).await {
                Ok(()) => self.sent_ok = false,
                Err(e) => failed(3, e),
            }
        }
    }

    async fn draw(&mut self) {
        let Some(frame) = self.frame.as_mut() else {
            return;
        };
        let mut mask = false;
        let mut picture = false;
        if let Some(mut c) = Canvas::screen(frame.pixels_mut()) {
            picture = self.model.pattern.is_none()
                && self.model.splash.is_none()
                && dm_ui::pages::port::display_view(&self.ui)
                && crate::dispview::draw(&mut c, if self.ui.disp_inside { corner() } else { 0 })
                    .await;
            if picture {
                mask = self.model.corner_r > 0;
            } else {
                dm_ui::render(&self.ui, self.model, &mut c);
            }
        }
        // the screenshot without the corner mask, as C's (`dmctl screenshot`: the whole picture;
        // the masked corners clipped the bench's frame counter)
        if REQ_SHOT.swap(false, Ordering::Relaxed) {
            SHOT.lock(|s| {
                if let Some(dst) = s.borrow_mut().as_deref_mut() {
                    dst.copy_from_slice(frame.pixels_mut());
                    SHOT_READY.store(true, Ordering::Relaxed);
                }
            });
        }
        if mask && let Some(mut c) = Canvas::screen(frame.pixels_mut()) {
            dm_ui::draw::corner_mask(&mut c, self.model.corner_r);
        }
        // Only the rows that changed (LVGL's dirty areas in C): the whole frame each tick kept
        // the SPI and the PSRAM busy, ~8 mA more than C at rest (measured on HW). `sent` holds
        // what the panel shows in the UI's pixel order; only the rows sent are put in wire order
        // (every page fills the whole screen first, so no row stays swapped into the next draw).
        // Without a copy of what was sent, the whole frame.
        let mut bands = [(0, HEIGHT); 8];
        let n = match self.sent.as_deref() {
            Some(prev) if self.sent_ok => {
                dm_ui::fb::changed_rows(prev, frame.pixels(), WIDTH, 8, &mut bands)
            }
            _ => 1,
        };
        let was_sent = self.sent_ok;
        self.sent_ok = true;
        for &(y0, y1) in &bands[..n] {
            let rows = y0 * WIDTH..y1 * WIDTH;
            let cols = match self.sent.as_deref() {
                Some(prev) if was_sent && picture => dm_ui::fb::changed_columns(
                    &prev[rows.clone()],
                    &frame.pixels()[rows.clone()],
                    WIDTH,
                ),
                _ => 0..WIDTH,
            };
            if cols.len() == WIDTH {
                if let Some(prev) = self.sent.as_deref_mut() {
                    prev[rows.clone()].copy_from_slice(&frame.pixels()[rows.clone()]);
                }
                to_wire_order(&mut frame.pixels_mut()[rows]);
            } else {
                for y in y0..y1 {
                    let r = y * WIDTH + cols.start..y * WIDTH + cols.end;
                    if let Some(prev) = self.sent.as_deref_mut() {
                        prev[r.clone()].copy_from_slice(&frame.pixels()[r.clone()]);
                    }
                    to_wire_order(&mut frame.pixels_mut()[r]);
                }
            }
            let rect = Rect {
                x: cols.start as u16,
                y: y0 as u16,
                w: cols.len() as u16,
                h: (y1 - y0) as u16,
            };
            FLUSHES.fetch_add(1, Ordering::Relaxed);
            PIXELS.fetch_add(u32::from(rect.w) * u32::from(rect.h), Ordering::Relaxed);
            match self.display.flush(frame, rect).await {
                Ok(()) => {
                    STATE.store(3, Ordering::Relaxed);
                    crate::ota::healthy(dm_core::health::UI);
                }
                Err(e) => {
                    failed(3, e);
                    self.sent_ok = false; // the panel's content is unknown: all of it next time
                }
            }
        }
    }
}

/// The screen saver and the back LEDs from the stored settings.
fn apply_stored(stored: &dm_core::settings::Settings) {
    BACK_LEDS.store(stored.back_leds, Ordering::Relaxed);
    ROTATION.store(stored.rotation, Ordering::Relaxed);
    BOOT_SCREEN.store(stored.boot_screen, Ordering::Relaxed);
    LAST_PAGE.store(stored.last_page, Ordering::Relaxed);
    WHEEL_INVERT.store(stored.wheel_invert, Ordering::Relaxed);
    UART_TS.store(false, Ordering::Relaxed); // runtime UI options, not saved
    DISP_INSIDE.store(false, Ordering::Relaxed);
    SAVER.lock(|c| {
        c.set(ScreenSaver::new(
            stored.saver_min,
            Instant::now().as_millis(),
        ));
    });
}

/// Runs the display UI.
#[embassy_executor::task]
#[allow(clippy::too_many_lines)] // setup, the splash, the loop
pub async fn task(
    mut display: Display,
    leds: Leds<'static>,
    stored: dm_core::settings::Settings,
    version: &'static str,
) -> ! {
    static MODEL: StaticCell<Model> = StaticCell::new();
    STATE.store(1, Ordering::Relaxed);
    CORNER.store(i32::from(stored.corner_r), Ordering::Relaxed);
    POWER_VIEW.store(u32::from(stored.power_view), Ordering::Relaxed);
    apply_stored(&stored);
    display.preset_rotation(stored.rotation);
    display.set_brightness(stored.backlight);
    BACKLIGHT.store(i32::from(display.brightness()), Ordering::Relaxed);
    display.backlight(true);
    if let Err(e) = display.init().await {
        failed(2, e);
    } else {
        STATE.store(2, Ordering::Relaxed);
    }
    SHOT.lock(|s| *s.borrow_mut() = crate::psram::take(WIDTH * HEIGHT, 0u16));
    let model = MODEL.init(Model::new());
    model.version = FixedStr::from_bytes(version.as_bytes());
    model.build = FixedStr::from_bytes(env!("DM_FW_COMMIT").as_bytes());
    model.hal = FixedStr::from_bytes(env!("DM_FW_HAL").as_bytes());
    model.serial = FixedStr::from_bytes(crate::usb::serial().as_bytes());
    let mut ui = Ui::new();
    ui.power_view = usize::from(stored.power_view);
    ui.wheel_invert = stored.wheel_invert;
    let mut r = Runner {
        ui,
        model,
        display,
        frame: Frame::new(),
        sent: crate::psram::take(WIDTH * HEIGHT, 0u16),
        sent_ok: false,
        leds,
        bar: 0,
        bl_dark: false,
        bl_dimmed: false,
        traffic: dm_core::leds::Traffic::new(),
        rx: Activity::new(),
        tx: Activity::new(),
        swd_rate: dm_core::pcbar::Rate::new(),
        last_graph: 0,
        last_pins: 0,
        auto_prev_view: None,
        hold: Hold::new(),
        seq: None,
        seq_bufs: None,
        seq_frame_at: Instant::from_ticks(0),
        held_long: dm_core::input::HeldLong::new(),
        logic: Logic {
            armed_ms: None,
            shown_zoom: -1,
            shown_seq: u32::MAX,
            auto_shot: false,
            edge_ms: 0,
            // PSRAM, like the capture it is copied from: 20 KB of CPU-only data kept out of the
            // internal RAM the main stack lives in. Without PSRAM there is no analyzer (empty).
            window: crate::psram::take(LA_WINDOW, 0u8).unwrap_or(&mut []),
        },
    };

    // The splash: the trace draws itself over the first 60 % of SPLASH_MS.
    let t0 = Instant::now();
    loop {
        let ms = t0.elapsed().as_millis();
        if ms >= SPLASH_MS {
            break;
        }
        let drawn = (ms * 100 / (SPLASH_MS * 60 / 100)).min(100) as usize;
        r.model.splash = Some(Splash {
            points: (2 + (TRACE_POINTS - 2) * drawn / 100).min(TRACE_POINTS),
        });
        r.draw().await;
        Timer::after(Duration::from_millis(30)).await;
    }
    r.model.splash = None;
    // after the splash: the page the boot screen setting chooses
    if r.ui
        .show_page(dm_core::ui::boot_page(stored.boot_screen, stored.last_page))
    {
        power::reset_stats();
    }
    r.publish_view();

    loop {
        if r.seq.is_some() {
            r.run_seq().await;
            continue;
        }
        input::listen(r.cadence_screen());
        let live = r.ui.page == Page::Port && r.ui.port_live;
        // the logic analyzer's live view polls its captures; the display view draws when a
        // frame comes (`dispview::NEW_FRAME`; one that came during the last draw wakes the next
        // at once), a PC request (`WAKE`) at once, else at the normal tick
        let tick = if live && r.ui.port_view == PortView::Logic {
            FAST_TICK_MS
        } else {
            TICK_MS
        };
        let frame = async {
            if live && r.ui.port_view == PortView::Display {
                select(crate::dispview::NEW_FRAME.wait(), WAKE.wait()).await;
            } else {
                WAKE.wait().await;
            }
        };
        if let Either3::First(ev) = select3(
            input::EVENTS.receive(),
            Timer::after(Duration::from_millis(tick)),
            frame,
        )
        .await
        {
            r.model.splash = None;
            if ev == Ev::Long && r.cadence_screen() {
                // held back until it is clear no further press follows
                r.held_long.hold(input::press_state().1);
            } else if !r.calibration(ev) {
                let act = r.ui.handle(ev);
                r.apply(act);
                Runner::act_async(act).await;
            }
            r.publish_view();
        }
        if r.held_long.pending() {
            let (held, presses, released) = input::press_state();
            if !r.cadence_screen() {
                r.held_long.clear();
            } else if r.held_long.poll(held, presses, released) {
                let act = r.ui.handle(Ev::Long);
                r.apply(act);
                Runner::act_async(act).await;
                r.publish_view();
            }
        }
        if input::take_match() && r.cadence_screen() {
            r.start_seq();
            continue;
        }
        r.remote_requests();
        r.sync();
        r.publish_view();
        crate::dispview::set_active(dm_ui::pages::port::display_view(&r.ui));
        crate::dispview::tick().await;
        let now_ms = Instant::now().as_millis();
        r.turn_panel().await;
        r.fill(now_ms);
        r.leds(now_ms);
        POWER_VIEW.store(r.ui.power_view as u32, Ordering::Relaxed);
        r.draw().await;
    }
}
