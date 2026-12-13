//! Fast INA228 sampler — the Rust counterpart of `main/power.c`.
//!
//! The INA228 converts continuously (VSHUNT 150 µs + VBUS 50 µs, no averaging: ~4.8 kS/s); its ALERT
//! pin (CNVR) goes low when a conversion is ready. The task waits for that level, reads `DIAG_ALRT`
//! (ends the alert), the range from MOS1/MOS2, VSHUNT and every [`VBUS_EVERY`]th sample VBUS. The
//! CURRENT register is derived in software from VSHUNT (`dm_core::ina228::current_raw_from_vshunt`),
//! so `SHUNT_CAL` is never rewritten on range changes. Per sample: the conversion of `dm_core::current`,
//! blanking after a range switch, session statistics, graph columns, the 200 ms display window and
//! — when the host streams — a sample in a 512 B stream frame.
//!
//! The INA228 lives in a blocking mutex shared with EP0 (`INA_READ`): one register read (~71 µs at
//! 1 MHz) inside a critical section, as C took its lock around each read.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use dm_core::chart::{self, Chart};
use dm_core::current::{self, Calib, CompMode, Range};
use dm_core::power::{Stats, display_filter};
use dm_core::sampler::{Blank, Window};
use dm_core::stream::{F_BLANKED, F_VBUS, FRAME_SIZE, Packer, Sample};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use esp_hal::gpio::Input;

use crate::ina228::{self, Ina228};
use crate::stream;

/// MODE=0xB (continuous shunt+bus), VBUSCT=50 µs, VSHCT=150 µs, AVG=1.
const ADC_CONFIG_FAST: u16 = ina228::ADC_CONFIG_FAST;
/// Bus voltage changes slowly: save I²C time.
const VBUS_EVERY: u32 = 16;
/// Samples replaced after a MOS range switch.
const BLANK_SAMPLES: u8 = 2;
/// Display window (5 Hz like stock).
const WINDOW_US: u64 = 200_000;
const REINIT_US: u64 = 2_000_000;
/// Display EMA α 0.2 @ 5 Hz (τ ~1 s); a jump > 10 % is taken over immediately.
const DISP_ALPHA: f64 = 0.2;
const DISP_JUMP_REL: f64 = 0.10;

/// Graph time bases: one column per bin, [`chart::COLS`] columns → 2.4 s, 12 s, 60 s, 5 min.
pub const CHART_BIN_US: [u32; TIMEBASES] = [10_000, 50_000, 250_000, 1_250_000];
/// Number of graph time bases.
pub const TIMEBASES: usize = 4;

/// What the rest of the firmware reads about the measurement (`power_snapshot_t`).
#[derive(Clone, Copy, Debug)]
pub struct Snapshot {
    /// The INA228 responds.
    pub ina_ok: bool,
    /// The EEPROM calibration was loaded and is valid.
    pub calib_ok: bool,
    /// Mean of the last 200 ms window, V.
    pub voltage_v: f64,
    /// Mean of the last 200 ms window, A.
    pub current_a: f64,
    /// Mean of the last 200 ms window, W.
    pub power_w: f64,
    /// Smoothed for the display, V.
    pub disp_voltage_v: f64,
    /// Smoothed for the display, A.
    pub disp_current_a: f64,
    /// Smoothed for the display, W.
    pub disp_power_w: f64,
    /// Smallest sample of the window, A.
    pub win_min_a: f64,
    /// Largest sample of the window, A.
    pub win_max_a: f64,
    /// The range of the latest sample.
    pub range: Range,
    /// Session statistics (every sample, µs timestamps).
    pub stats: Stats,
    /// Snapshot time, µs since boot.
    pub now_us: u64,
    /// Samples/s in the last window.
    pub sample_rate: u32,
    /// Conversions waited for per second (C counted ALERT edges in an ISR; here the level is
    /// awaited, so a conversion missed during a slow sample is not counted).
    pub alert_rate: u32,
    /// I²C errors, total.
    pub i2c_errors: u32,
    /// Range switches, total.
    pub range_switches: u32,
    /// Samples replaced after a range switch, total.
    pub blanked: u32,
}

impl Snapshot {
    const INIT: Self = Self {
        ina_ok: false,
        calib_ok: false,
        voltage_v: 0.0,
        current_a: 0.0,
        power_w: 0.0,
        disp_voltage_v: 0.0,
        disp_current_a: 0.0,
        disp_power_w: 0.0,
        win_min_a: 0.0,
        win_max_a: 0.0,
        range: Range::Invalid,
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
        sample_rate: 0,
        alert_rate: 0,
        i2c_errors: 0,
        range_switches: 0,
        blanked: 0,
    };
}

type Shared<T> = Mutex<CriticalSectionRawMutex, RefCell<T>>;

static SNAP: Shared<Snapshot> = Mutex::new(RefCell::new(Snapshot::INIT));
static CHARTS: Shared<[Chart; TIMEBASES]> = Mutex::new(RefCell::new([
    Chart::new(CHART_BIN_US[0]),
    Chart::new(CHART_BIN_US[1]),
    Chart::new(CHART_BIN_US[2]),
    Chart::new(CHART_BIN_US[3]),
]));
/// The chip, handed to the sampler at start (which then owns it alone).
static INA: Shared<Option<Ina228<'static>>> = Mutex::new(RefCell::new(None));
/// `INA_READ` (diagnostics): a register read the sampler does between two samples.
static INA_REQ: Shared<InaReq> = Mutex::new(RefCell::new(InaReq {
    pending: false,
    done: false,
    reg: 0,
    len: 0,
    ok: false,
    data: [0; 3],
}));

struct InaReq {
    pending: bool,
    done: bool,
    reg: u8,
    len: usize,
    ok: bool,
    data: [u8; 3],
}
static RESET_REQ: AtomicBool = AtomicBool::new(false);
/// The statistics window is stopped ([`stop_stats`]); a reset clears it.
static STATS_STOP: AtomicBool = AtomicBool::new(false);
static COMP_MODE: AtomicU8 = AtomicU8::new(CompMode::Raw as u8);
/// Highest current since the last [`take_peak`], `f32` bits.
static PEAK: AtomicU32 = AtomicU32::new(0);

/// The latest snapshot, stamped with the current time.
pub fn get() -> Snapshot {
    let mut s = SNAP.lock(|s| *s.borrow());
    s.now_us = Instant::now().as_micros();
    s
}

/// Restarts the session statistics (with the next sample): a new window, running.
pub fn reset_stats() {
    // the order matters: the sampler sees the reset only after the stop is gone
    STATS_STOP.store(false, Ordering::SeqCst);
    RESET_REQ.store(true, Ordering::SeqCst);
}

/// Stops the statistics window (the Power page's STOP): it keeps what it has until
/// [`reset_stats`]. Sampling, the stream and the chart go on.
pub fn stop_stats() {
    STATS_STOP.store(true, Ordering::SeqCst);
}

/// The statistics window is stopped (as the UI and the host set it, at once, before the sampler
/// has seen it).
pub fn stats_stopped() -> bool {
    STATS_STOP.load(Ordering::SeqCst)
}

/// Current conversion: stock compensation or raw INA228.
pub fn set_comp_mode(mode: CompMode) {
    COMP_MODE.store(mode as u8, Ordering::Relaxed);
}

/// The current conversion mode.
pub fn comp_mode() -> CompMode {
    if COMP_MODE.load(Ordering::Relaxed) == CompMode::Stock as u8 {
        CompMode::Stock
    } else {
        CompMode::Raw
    }
}

/// Highest current since the previous call (LED bar graph); a sample between the two may be lost.
pub fn take_peak() -> f32 {
    f32::from_bits(PEAK.swap(0, Ordering::Relaxed))
}

/// The graph columns of time base `tb` (oldest first) into `out`; returns how many.
pub fn chart_copy(tb: usize, out: &mut [chart::Col]) -> usize {
    CHARTS.lock(|c| c.borrow().get(tb).map_or(0, |ch| ch.copy(out)))
}

/// Graph columns of time base `tb` for `CHART`: `u32 bin_us, u32 n, n × f32 {min, max, mean}` (LE,
/// oldest first). Returns the length written into `out` (which must hold 8 + 12 × COLS bytes).
pub fn chart_pack(tb: usize, out: &mut [u8]) -> usize {
    let tb = if tb < TIMEBASES { tb } else { 0 };
    let mut cols = [chart::Col::default(); chart::COLS];
    let n = CHARTS.lock(|c| c.borrow()[tb].copy(&mut cols));
    if out.len() < 8 + n * 12 {
        return 0;
    }
    out[..4].copy_from_slice(&CHART_BIN_US[tb].to_le_bytes());
    out[4..8].copy_from_slice(&(n as u32).to_le_bytes());
    for (i, c) in cols[..n].iter().enumerate() {
        let o = 8 + i * 12;
        out[o..o + 4].copy_from_slice(&c.min_a.to_le_bytes());
        out[o + 4..o + 8].copy_from_slice(&c.max_a.to_le_bytes());
        out[o + 8..o + 12].copy_from_slice(&c.mean_a.to_le_bytes());
    }
    8 + n * 12
}

/// Raw read of 1..=3 bytes of an INA228 register (`INA_READ`, diagnostics); `None` on an error or
/// when the sampler does not answer within 20 ms (it owns the chip and reads between samples).
pub fn ina_read_raw(reg: u8, out: &mut [u8]) -> Option<()> {
    if out.is_empty() || out.len() > 3 {
        return None;
    }
    INA_REQ.lock(|q| {
        let mut q = q.borrow_mut();
        *q = InaReq {
            pending: true,
            done: false,
            reg,
            len: out.len(),
            ok: false,
            data: [0; 3],
        };
    });
    let until = Instant::now() + Duration::from_millis(20);
    while Instant::now() < until {
        let got = INA_REQ.lock(|q| {
            let q = q.borrow();
            q.done.then(|| (q.ok, q.data))
        });
        if let Some((ok, data)) = got {
            out.copy_from_slice(&data[..out.len()]);
            return ok.then_some(());
        }
    }
    INA_REQ.lock(|q| q.borrow_mut().pending = false);
    None
}

/// The sampler's side of [`ina_read_raw`].
fn serve_ina_req<Dm: esp_hal::DriverMode>(ina: &mut Ina228<'static, Dm>) {
    let req = INA_REQ.lock(|q| {
        let q = q.borrow();
        q.pending.then_some((q.reg, q.len))
    });
    if let Some((reg, len)) = req {
        let mut data = [0u8; 3];
        let ok = ina.read_raw(reg, &mut data[..len]).is_ok();
        INA_REQ.lock(|q| {
            let mut q = q.borrow_mut();
            q.data = data;
            q.ok = ok;
            q.pending = false;
            q.done = true;
        });
    }
}

/// A flash operation wants the sampler between two samples (`hold`).
static HOLD: AtomicBool = AtomicBool::new(false);
/// The sampler waits between samples for `release`.
static HELD: AtomicBool = AtomicBool::new(false);

/// Stops the sampler between two samples for a flash operation (then [`release`]); waits up to
/// 50 ms (the sampler may be gone: no INA228). An I2C transfer or an ALERT wait of the sampler in
/// flight while core 1 was parked froze the flash write now and then (found on HW: the watchdog
/// reset the Mate during OTAs).
pub async fn hold() {
    HOLD.store(true, Ordering::SeqCst);
    let until = Instant::now() + Duration::from_millis(50);
    while !HELD.load(Ordering::SeqCst) && Instant::now() < until {
        embassy_futures::yield_now().await;
    }
}

/// [`hold`] without an executor (the panic handler).
pub fn hold_blocking() {
    HOLD.store(true, Ordering::SeqCst);
    let until = Instant::now() + Duration::from_millis(50);
    while !HELD.load(Ordering::SeqCst) && Instant::now() < until {
        core::hint::spin_loop();
    }
}

/// The flash operation is done.
pub fn release() {
    HOLD.store(false, Ordering::SeqCst);
}

/// The pins and the chip the sampler owns.
pub struct Hw {
    /// The INA228 on I2C1.
    pub ina: Ina228<'static>,
    /// ALERT (open drain, pull-up), low = a conversion is ready.
    pub alert: Input<'static>,
    /// Auto-range comparator outputs.
    pub mos1: Input<'static>,
    /// Auto-range comparator outputs.
    pub mos2: Input<'static>,
}

/// Starts the sampler with the factory calibration (`None`: measuring without it), on core 1
/// (`spawner`), as C's sampler task: each conversion (~4.8 kS/s) has to be read before the next,
/// and in core 0's thread mode, behind the UI, USB and the port, it missed every other one
/// (2.5 kS/s, found on HW). Its INA228 reads are async, so the CPU stays free for the DAP and the
/// port sampler during a transfer (polled, they took ~70 % of the core: the sniffer overran and
/// OTAs timed out; two transactions as C's instead of one were slower — found on HW). (An
/// interrupt-mode executor above core 1's tasks froze a flash write now and then — the watchdog
/// reset the Mate during OTAs, found on HW — so it is not.)
pub fn start(spawner: embassy_executor::SendSpawner, hw: Hw, calib: Option<Calib>) {
    SNAP.lock(|s| s.borrow_mut().calib_ok = calib.is_some());
    let Hw {
        ina,
        alert,
        mos1,
        mos2,
    } = hw;
    INA.lock(|i| *i.borrow_mut() = Some(ina));
    spawner.spawn(
        sampler_task(alert, mos1, mos2, calib.unwrap_or(Calib::ZERO)).expect("spawned once"),
    );
}

/// Until ALERT is low (a conversion is ready); false after `ms` without one.
async fn wait_conversion(alert: &mut Input<'static>, ms: u64) -> bool {
    alert.is_low()
        || with_timeout(Duration::from_millis(ms), alert.wait_for_low())
            .await
            .is_ok()
}

struct Display {
    v: f64,
    i: f64,
    p: f64,
    v_init: bool,
    i_init: bool,
    p_init: bool,
}

#[embassy_executor::task]
// `allow`, not `expect`: the task macro copies attributes onto two functions.
#[allow(
    clippy::too_many_lines,
    reason = "one sample loop, as power.c's sampler_task"
)]
#[allow(
    clippy::many_single_char_names,
    reason = "n / t / i / v / r as in power.c"
)]
async fn sampler_task(
    mut alert: Input<'static>,
    mos1: Input<'static>,
    mos2: Input<'static>,
    calib: Calib,
) -> ! {
    // The chip from here on is this task's alone, on this core (core 1): esp-hal's driver
    // (blocking) sets it up, the per-sample reads are I2C1-interrupt chains (`ina_irq`).
    let Some(ina) = INA.lock(|i| i.borrow_mut().take()) else {
        crate::ota::healthy(dm_core::health::SAMPLER);
        loop {
            Timer::after(Duration::from_secs(3600)).await;
        }
    };
    let mut ina = ina;
    crate::ina_irq::bind();
    let mut ina_ok = ina.init(ADC_CONFIG_FAST, true).is_ok();
    let mut last_init = Instant::now().as_micros();

    let mut blank = Blank::new(BLANK_SAMPLES);
    let mut win = Window::default();
    let mut stats = Stats::default();
    let mut disp = Display {
        v: 0.0,
        i: 0.0,
        p: 0.0,
        v_init: false,
        i_init: false,
        p_init: false,
    };
    let mut bus_uv = 0.0f64;
    let (mut n, mut errors, mut blanked) = (0u32, 0u32, 0u32);
    let mut alerts = 0u32;
    let mut win_start = Instant::now().as_micros();
    let mut session = stream::session();
    let mut packer = Packer::new(session);
    let mut frame = [0u8; FRAME_SIZE];

    let mut loops = 0u32;
    loop {
        // the loop running is the health check's sampler flag, whether or not the INA228
        // answers (a missing chip is not the new firmware's fault)
        if loops < dm_core::health::SAMPLER_LOOPS {
            loops += 1;
            if loops == dm_core::health::SAMPLER_LOOPS {
                crate::ota::healthy(dm_core::health::SAMPLER);
            }
        }
        if HOLD.load(Ordering::SeqCst) {
            // nothing of ours in flight while core 1 is parked for a flash operation
            HELD.store(true, Ordering::SeqCst);
            while HOLD.load(Ordering::SeqCst) {
                Timer::after(Duration::from_micros(200)).await;
            }
            HELD.store(false, Ordering::SeqCst);
        }
        serve_ina_req(&mut ina);
        if !ina_ok {
            Timer::after(Duration::from_millis(100)).await;
            let t = Instant::now().as_micros();
            if t - last_init >= REINIT_US {
                ina_ok = ina.init(ADC_CONFIG_FAST, true).is_ok();
                last_init = t;
            }
            SNAP.lock(|s| s.borrow_mut().ina_ok = ina_ok);
            continue;
        }

        if !wait_conversion(&mut alert, 20).await {
            errors += 1;
            // A missed alert stays asserted until DIAG_ALRT is read: clear it.
            let _ = crate::ina_irq::read(ina228::REG_DIAG_ALRT, 2).await;
            if errors.is_multiple_of(50) {
                ina_ok = false;
            }
            continue;
        }
        alerts += 1;
        // The range as the conversion ended; then DIAG_ALRT (it ends the alert as early as
        // possible) and VSHUNT, chained in I2C1's interrupt — VSHUNT is rewritten only by the
        // next conversion (~210 µs later).
        let range = Range::from_mos(mos1.is_high(), mos2.is_high());
        let mut raw_v = 0;
        let mut r = crate::ina_irq::alert_and_vshunt().await.map(|v| raw_v = v);
        let vbus_fresh = r.is_some() && n.is_multiple_of(VBUS_EVERY);
        if vbus_fresh {
            r = crate::ina_irq::read(ina228::REG_VBUS, 3)
                .await
                .map(|b| bus_uv = f64::from(dm_core::ina228::bus_uv(b)));
        }
        if r.is_none() {
            errors += 1;
            if errors.is_multiple_of(1000) {
                ina_ok = false; // persistent trouble → re-init
            }
            continue;
        }
        let t = Instant::now().as_micros();
        n += 1;

        let (cal, lsb) = ina228::range_cal(range);
        let shunt_mv = dm_core::ina228::shunt_mv(raw_v, false);
        let cur_ma =
            dm_core::ina228::current_ma(dm_core::ina228::current_raw_from_vshunt(raw_v, cal), lsb);
        let mode = comp_mode();
        let comp = if mode == CompMode::Stock {
            current::compensation_a(shunt_mv, range, &calib)
        } else {
            0.0
        };
        let (i, was_blanked) = blank.filter(range as i32, current::current_a(cur_ma, comp, mode));
        blanked += u32::from(was_blanked);
        let v = current::stock_load_voltage_v(bus_uv as f32, shunt_mv);

        if RESET_REQ.swap(false, Ordering::SeqCst) {
            stats.reset();
        }
        if STATS_STOP.load(Ordering::SeqCst) && !stats.stopped {
            stats.stop();
            // the frozen numbers are on the display at once, not with the next window
            SNAP.lock(|s| s.borrow_mut().stats = stats);
        }
        stats.add(i, v * i, t);

        if stream::enabled() {
            if session != stream::session() {
                session = stream::session();
                packer = Packer::new(session);
            }
            let flags =
                if was_blanked { F_BLANKED } else { 0 } | if vbus_fresh { F_VBUS } else { 0 };
            let smp = Sample {
                t_us: t,
                current_a: i as f32,
                voltage_v: v as f32,
                range: range as u8,
                flags,
            };
            if packer.add(&smp, &mut frame) {
                stream::submit(&frame);
            }
        }
        win.add_current(i);
        CHARTS.lock(|c| {
            for ch in c.borrow_mut().iter_mut() {
                ch.add(t, i);
            }
        });
        if i as f32 > f32::from_bits(PEAK.load(Ordering::Relaxed)) {
            PEAK.store((i as f32).to_bits(), Ordering::Relaxed);
        }
        win.add_voltage(v);

        if t - win_start >= WINDOW_US {
            let mut mean_i = win.mean_a();
            if mean_i <= 0.000_001 {
                mean_i = 0.0; // stock: ≤ 1 µA shown as 0
            }
            let mean_v = win.mean_v();
            disp.v = display_filter(
                disp.v,
                mean_v,
                DISP_ALPHA,
                DISP_JUMP_REL,
                1e-3,
                &mut disp.v_init,
            );
            disp.i = display_filter(
                disp.i,
                mean_i,
                DISP_ALPHA,
                DISP_JUMP_REL,
                2e-6,
                &mut disp.i_init,
            );
            disp.p = display_filter(
                disp.p,
                mean_v * mean_i,
                DISP_ALPHA,
                DISP_JUMP_REL,
                1e-5,
                &mut disp.p_init,
            );
            let secs = (t - win_start) as f64 / 1e6;
            SNAP.lock(|s| {
                let mut s = s.borrow_mut();
                s.ina_ok = true;
                s.voltage_v = mean_v;
                s.current_a = mean_i;
                s.power_w = mean_v * mean_i;
                s.disp_voltage_v = disp.v;
                s.disp_current_a = disp.i;
                s.disp_power_w = disp.p;
                s.win_min_a = win.min_a;
                s.win_max_a = win.max_a;
                s.range = range;
                s.stats = stats;
                s.sample_rate = (f64::from(win.n) / secs + 0.5) as u32;
                s.alert_rate = (f64::from(alerts) / secs + 0.5) as u32;
                s.i2c_errors = errors;
                s.range_switches = blank.switches;
                s.blanked = blanked;
            });
            alerts = 0;
            win.reset();
            win_start = t;
        }
    }
}
