//! The display UI task — the Rust counterpart of `main/ui.c`'s loop. The state machine is
//! `dm_core::ui`, the drawing `dm_ui::render` (both host-tested); this task feeds them: input
//! events and remote requests in, measurement / bridge / target data into the `Model`, the frame
//! out to the ST7789, the LEDs, and a copy for `dmctl screenshot`.
//!
//! Every tick (100 ms, 10 ms in the fast views) renders the whole screen into the PSRAM frame and
//! flushes it (~28 ms of SPI DMA at 40 MHz, the CPU free meanwhile).

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};

use dm_core::bridge::Activity;
use dm_core::target::FixedStr;
use dm_core::targetprobe::{Info, State};
use dm_core::ui::{Act, Ev, Page, PortView, Ui};
use dm_ui::fb::{Canvas, to_wire_order};
use dm_ui::model::{Model, Pattern, Splash};
use dm_ui::pages::splash::TRACE_POINTS;
use embassy_futures::select::{Either3, select, select3};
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
const BAUD_BLINK_MS: u64 = 250;
const CORNER_STEP: i32 = 2;
const CORNER_MAX: i32 = 120;
/// The corner radius until the stored one is loaded (`DISP_CORNER_R`).
const CORNER_DEFAULT: i32 = dm_core::settings::CORNER_R_DEFAULT as i32;
const WIDTH: usize = crate::display::WIDTH;
const HEIGHT: usize = crate::display::HEIGHT;

/// Bring-up state for `DIAG`: 0 = no display, 1 = created, 2 = initialised, 3 = flushed; 0x10 |
/// stage = that stage failed (with the error's code in bits 8..).
pub static STATE: AtomicU32 = AtomicU32::new(0);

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
    s.corner_r = CORNER
        .load(Ordering::Relaxed)
        .clamp(1, i32::from(dm_core::settings::CORNER_R_MAX)) as u8;
}

/// `dmctl view`: 0..3 the Power views, 0xFB display, 0xFC pins, 0xFD board, 0xFE splash, 0xFF menu.
const VIEW_DISPLAY: i32 = 0xFB;
/// The port's live view; the argument a `PortView` index (C `UI_VIEW_PORT`).
const VIEW_PORT: i32 = 0xFA;
/// The port's settings; the argument the selected row (C `UI_VIEW_SETTINGS`).
const VIEW_SETTINGS: i32 = 0xF9;
const VIEW_PINS: i32 = 0xFC;
const VIEW_BOARD: i32 = 0xFD;
const VIEW_SPLASH: i32 = 0xFE;

/// A request from the PC for the UI task: it acts at once instead of at its next tick (a
/// screenshot waited up to a tick for its copy).
static WAKE: embassy_sync::signal::Signal<CriticalSectionRawMutex, ()> =
    embassy_sync::signal::Signal::new();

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

/// `BACKLIGHT` with a value (clamped by the display).
pub fn request_backlight(percent: u16) {
    REQ_BACKLIGHT.store(i32::from(percent.min(100)), Ordering::Relaxed);
    WAKE.signal(());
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
    rx: Activity,
    tx: Activity,
    /// The SWD throughput (the menu's status line).
    swd_rate: dm_core::pcbar::Rate,
    last_graph: u64,
    last_pins: u64,
    logic: Logic,
    /// The port's view before the board's frames switched it to the display (`dm_core::rxsense`).
    auto_prev_view: Option<PortView>,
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
            Act::IoOut => port::io_out(self.ui.io_out),
            Act::PowerReset => power::reset_stats(),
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

    /// The display view's keys: HID Keypad 4 / 6 held while the wheel turns (a board can tell the
    /// wheel from a keyboard's arrows), the button = Enter + Ctrl.
    async fn act_async(act: Act) {
        match act {
            Act::DispLeft => crate::dispview::wheel(0x5C).await,
            Act::DispRight => crate::dispview::wheel(0x5E).await,
            Act::DispClick => crate::dispview::click().await,
            _ => {}
        }
    }

    /// The corner calibration owns the wheel while its pattern is shown (C `handle_calibration`).
    fn calibration(&mut self, ev: Ev) -> bool {
        let Some(p) = self.model.pattern else {
            if ev == Ev::Long && self.ui.page == Page::Menu {
                self.model.pattern = Some(Pattern {
                    radius: corner(),
                    inset: 0,
                });
                return true;
            }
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
        let v = REQ_VIEW.swap(-1, Ordering::Relaxed);
        if v < 0 {
            return;
        }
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
                    let (_, n) = self.ui.port_rows();
                    self.ui.port_sel = if (0..n as i32).contains(&tb) { tb } else { 0 };
                }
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
                if self.ui.page != Page::Power {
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
        // dmctl / the Web UI may have changed the port
        let (grove, mode, io, role) = port::get();
        self.ui.grove = grove;
        self.ui.port_mode = mode;
        self.ui.io_type = io;
        self.ui.i2c_role = role;
        self.ui.pullups = port::pullup();
        self.ui.i2c_emu = crate::emu::kind().index();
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
            && self.ui.page != Page::Baud
        {
            self.ui.baud_idx = i;
            self.ui.baud_cursor = i;
        }
    }

    fn fill(&mut self, now_ms: u64) {
        let p = power::get();
        let m = &mut *self.model;
        m.ina_ok = p.ina_ok;
        m.calib_ok = p.calib_ok;
        m.current_a = p.current_a;
        m.disp_voltage_v = p.disp_voltage_v;
        m.disp_current_a = p.disp_current_a;
        m.disp_power_w = p.disp_power_w;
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
        let frame = match self.ui.page {
            Page::Power => {
                // Log bar graph (1 µA … 0.5 A over 9 groups) from the last tick's peak, falling back
                // one group per tick so short spikes stay visible.
                let level = dm_core::chart::led_level(f64::from(power::take_peak()));
                self.bar = if level >= self.bar {
                    level
                } else {
                    self.bar - 1
                };
                dm_core::leds::bar_frame(self.bar, true)
            }
            Page::Baud => {
                self.bar = 0;
                let on = (now_ms / BAUD_BLINK_MS).is_multiple_of(2);
                dm_core::leds::baud_frame(self.ui.baud_cursor as i32, on)
            }
            _ => {
                self.bar = 0;
                dm_core::leds::baud_frame(self.ui.baud_idx as i32, true)
            }
        };
        self.leds.write(frame);
    }

    async fn draw(&mut self) {
        let Some(frame) = self.frame.as_mut() else {
            return;
        };
        let mut mask = false;
        if let Some(mut c) = Canvas::screen(frame.pixels_mut()) {
            dm_ui::render(&self.ui, self.model, &mut c);
            mask = self.model.pattern.is_none()
                && dm_ui::pages::port::display_view(&self.ui)
                && crate::dispview::draw(&mut c, if self.ui.disp_inside { corner() } else { 0 })
                    .await
                && self.model.corner_r > 0;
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
        self.sent_ok = true;
        for &(y0, y1) in &bands[..n] {
            let r = y0 * WIDTH..y1 * WIDTH;
            if let Some(prev) = self.sent.as_deref_mut() {
                prev[r.clone()].copy_from_slice(&frame.pixels()[r.clone()]);
            }
            to_wire_order(&mut frame.pixels_mut()[r]);
            let rect = Rect {
                x: 0,
                y: y0 as u16,
                w: WIDTH as u16,
                h: (y1 - y0) as u16,
            };
            match self.display.flush(frame, rect).await {
                Ok(()) => STATE.store(3, Ordering::Relaxed),
                Err(e) => {
                    failed(3, e);
                    self.sent_ok = false; // the panel's content is unknown: all of it next time
                }
            }
        }
    }
}

/// Runs the display UI.
#[embassy_executor::task]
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
    let mut ui = Ui::new();
    ui.power_view = usize::from(stored.power_view);
    let mut r = Runner {
        ui,
        model,
        display,
        frame: Frame::new(),
        sent: crate::psram::take(WIDTH * HEIGHT, 0u16),
        sent_ok: false,
        leds,
        bar: 0,
        rx: Activity::new(),
        tx: Activity::new(),
        swd_rate: dm_core::pcbar::Rate::new(),
        last_graph: 0,
        last_pins: 0,
        auto_prev_view: None,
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

    loop {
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
            if !r.calibration(ev) {
                let act = r.ui.handle(ev);
                r.apply(act);
                Runner::act_async(act).await;
            }
        }
        r.remote_requests();
        r.sync();
        crate::dispview::set_active(dm_ui::pages::port::display_view(&r.ui));
        crate::dispview::tick().await;
        let now_ms = Instant::now().as_millis();
        r.fill(now_ms);
        r.leds(now_ms);
        POWER_VIEW.store(r.ui.power_view as u32, Ordering::Relaxed);
        r.draw().await;
    }
}
