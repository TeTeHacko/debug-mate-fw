//! USB composite — the Rust counterpart of `main/usb.c` + the EP0 part of `main/remote.c`.
//!
//! Same device as the C firmware, so the host tools need no change: VID:PID `303A:8440`, the same
//! strings, the serial number = the MAC, CDC-ACM (bridge to the target) + vendor bulk CMSIS-DAP v2
//! (`0x03` / `0x83`) + vendor bulk sample stream / OTA (`0x04` / `0x84`). The S3 has exactly 4 data
//! IN FIFOs, all used: CDC notification `0x81`, CDC data `0x82`, DAP `0x83`, stream `0x84`.
//! FIFO RAM (256 words): RX 30 + 4 × 16 (EP0 + 3 OUT), TX 4 × 16 + 80 (CDC data), 14 words of DMA
//! addresses at the top (EPINFO: buffer DMA mode) — 252 words.
//!
//! The CDC endpoints are allocated by `embassy-usb`'s class (OUT `0x01` instead of C's `0x02`) and its
//! interface has no string (C: "Debug Mate UART"): the host finds the CDC by class, nothing depends
//! on either.
//!
//! Vendor control requests on EP0 (`dm_core::remote`) are served by [`Remote`]: so far the
//! measurement (status, sampler, stats, chart, INA228 register, compensation mode), the stream, OTA,
//! the UART bridge, the version and the bootloader; the others STALL as an unknown request does in C.

use dm_core::bridge::{HostBaud, Touch};
use dm_core::current::CompMode;
use dm_core::remote::req;
use dm_core::remote::{
    STATUS_FLAG_CALIB_OK, STATUS_FLAG_INA_OK, STATUS_FLAG_LOOPBACK, STATUS_FLAG_LOOPBACK_KNOWN,
    STATUS_FLAG_RAW, STATUS_FLAG_USB_OPEN, SamplerStatus, Status,
};
use embassy_executor::Spawner;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Timer};
use embassy_usb::class::cdc_acm::{self, CdcAcmClass};
use embassy_usb::control::{InResponse, OutResponse, Recipient, Request, RequestType};
use embassy_usb::driver::EndpointAddress;
use embassy_usb::types::StringIndex;
use embassy_usb::{Builder, Handler, UsbDevice};
use esp_hal::usb::otg::Usb;
use esp_hal::usb::otg::embassy_usb_device::{Config as OtgConfig, Driver};
use static_cell::StaticCell;

use crate::{bridge, crash, input, ota, port, power, stream, target, ui};
use dm_core::ui::Ev;
use dm_core::ui::{I2cRole, IoType, PortMode};

const VID: u16 = 0x303A;
/// Allocated by Espressif (`espressif/usb-pids`) to this open firmware.
const PID: u16 = 0x8440;
const MANUFACTURER: &str = "tth";
/// The DAP interface and the product carry "CMSIS-DAP": that is how `OpenOCD` and its udev rule find it.
const PRODUCT: &str = "XIAO Debug Mate CMSIS-DAP";
const STR_DAP: &str = "XIAO Debug Mate CMSIS-DAP";
const STR_STREAM: &str = "Debug Mate Sample Stream";

const EP_DAP_OUT: u8 = 0x03;
const EP_DAP_IN: u8 = 0x83;
const EP_STREAM_OUT: u8 = 0x04;
const EP_STREAM_IN: u8 = 0x84;
/// Full-speed bulk.
const MPS: u16 = 64;
/// The longest EP0 data stage: `SCREEN_READ` / `COREDUMP_READ` chunks of 4 KB (`CHART` 2.9 KB).
const CONTROL_BUF: usize = 4096;
/// The IN endpoints' DMA bounce buffers (the OTG core runs in buffer DMA mode; the vendored
/// driver sends from internal RAM): EP0, CDC notification, CDC data (one bridge transfer), DAP one
/// packet, the stream one frame, a word of alignment each.
const DMA_BUF_LEN: usize = 64 + 16 + crate::bridge::CDC_XFER + 64 + stream::FRAME_SIZE + 5 * 4;
/// Where the RX loss counters start in the `DIAG` reply: after the USB stall record.
const RXD: usize = 44 + 4 * crate::usbwatch::RECORD_WORDS;

/// The OTG driver type of the composite.
pub type UsbDriver = Driver<'static>;

/// A bulk IN endpoint of the composite.
pub type EpIn = <UsbDriver as embassy_usb::driver::Driver<'static>>::EndpointIn;
/// A bulk OUT endpoint of the composite.
pub type EpOut = <UsbDriver as embassy_usb::driver::Driver<'static>>::EndpointOut;

/// The vendor bulk endpoints of one interface, handed to the task that serves it.
pub struct BulkPair {
    /// Host → device.
    pub out: EpOut,
    /// Device → host.
    pub inp: EpIn,
}

/// Brings the USB composite up: spawns the device task, returns the CDC port (the UART bridge's),
/// the DAP and the stream endpoints for their owners.
pub fn start(
    spawner: Spawner,
    usb: Usb<'static>,
    version: &'static str,
) -> (CdcAcmClass<'static, UsbDriver>, BulkPair, BulkPair) {
    static DMA_BUF: StaticCell<[u8; DMA_BUF_LEN]> = StaticCell::new();
    static CONFIG_DESC: StaticCell<[u8; 256]> = StaticCell::new();
    static BOS_DESC: StaticCell<[u8; 64]> = StaticCell::new();
    static CONTROL: StaticCell<[u8; CONTROL_BUF]> = StaticCell::new();
    static CDC_STATE: StaticCell<cdc_acm::State<'static>> = StaticCell::new();
    static CDC_CONTROL: StaticCell<CdcControl> = StaticCell::new();
    static REMOTE: StaticCell<Remote> = StaticCell::new();
    static SERIAL: StaticCell<heapless_str::Str12> = StaticCell::new();

    // The CDC data IN endpoint 0x82 gets room for several packets: the bridge's target → host
    // stream at up to 5 Mbaud goes out as multi-packet transfers (the vendored driver's patch).
    embassy_usb_synopsys_otg::IN_FIFO_WORDS[2].store(
        crate::bridge::CDC_FIFO_WORDS,
        core::sync::atomic::Ordering::Relaxed,
    );
    // … and sends a bridge transfer of up to 2 KB from one DMA bounce buffer.
    embassy_usb_synopsys_otg::IN_XFER_BYTES[2].store(
        crate::bridge::CDC_XFER as u16,
        core::sync::atomic::Ordering::Relaxed,
    );
    // The stream endpoint 0x84 sends a whole 512 B frame as one transfer of 8 packets, as C does:
    // one packet per transfer needed an executor turn on core 0 for every 64 bytes, so a backlog
    // after the host had paused drained only ~3x faster than the sampler fills it (~240 KB/s
    // against 72 KB/s; one transfer: ~800 KB/s), and a slower host (the Android app in an
    // emulator) lost frames on the device.
    embassy_usb_synopsys_otg::IN_XFER_BYTES[usize::from(EP_STREAM_IN & 0x0f)].store(
        stream::FRAME_SIZE as u16,
        core::sync::atomic::Ordering::Relaxed,
    );
    // A clean disconnect / connect at every boot, even after a reset that skipped `restart` (a
    // hardware watchdog): D+ stays off long enough for the host to see the old device go.
    detach();
    esp_hal::delay::Delay::new().delay_millis(DETACH_MS);
    let driver = Driver::new(usb, DMA_BUF.init([0; DMA_BUF_LEN]), OtgConfig::default());

    let serial: &'static heapless_str::Str12 = SERIAL.init(heapless_str::Str12::mac(
        esp_hal::efuse::base_mac_address().as_bytes(),
    ));
    let mut config = embassy_usb::Config::new(VID, PID);
    config.manufacturer = Some(MANUFACTURER);
    config.product = Some(PRODUCT);
    config.serial_number = Some(serial.as_str());
    SERIAL_STR.store(
        core::ptr::from_ref(serial).cast_mut(),
        core::sync::atomic::Ordering::Release,
    );
    config.device_release = 0x0100;
    config.max_power = 100;
    config.max_packet_size_0 = 64;
    // IAD composite, as the C descriptor.
    config.composite_with_iads = true;
    config.device_class = 0xEF;
    config.device_sub_class = 0x02;
    config.device_protocol = 0x01;

    let mut builder = Builder::new(
        driver,
        config,
        CONFIG_DESC.init([0; 256]),
        BOS_DESC.init([0; 64]),
        &mut [], // no MS OS descriptors: Linux only
        CONTROL.init([0; CONTROL_BUF]),
    );
    builder.handler(CDC_CONTROL.init(CdcControl::default()));
    let cdc = CdcAcmClass::new(&mut builder, CDC_STATE.init(cdc_acm::State::new()), MPS);
    let (dap, dap_name) = vendor_interface(&mut builder, EP_DAP_OUT, EP_DAP_IN);
    let (stream, stream_name) = vendor_interface(&mut builder, EP_STREAM_OUT, EP_STREAM_IN);
    builder.handler(REMOTE.init(Remote {
        version,
        strings: [(dap_name, STR_DAP), (stream_name, STR_STREAM)],
    }));

    let device = builder.build();
    spawner.spawn(usb_task(device).expect("spawned once"));
    spawner.spawn(reboot_task().expect("spawned once"));
    (cdc, dap, stream)
}

/// Observe the host's CDC requests in EP0 order before the CDC class accepts them.
#[derive(Default)]
struct CdcControl {
    dtr: bool,
    host_baud: HostBaud,
    touch: Touch,
}

impl Handler for CdcControl {
    fn reset(&mut self) {
        *self = Self::default();
        bridge::cdc_line_state(false);
        stream::enable(false);
    }

    fn control_out(&mut self, r: Request, data: &[u8]) -> Option<OutResponse> {
        // CDC communication interface (allocated first above).
        if (r.request_type, r.recipient, r.index) != (RequestType::Class, Recipient::Interface, 0) {
            return None;
        }
        let baud = match (r.request, r.length, data) {
            // SET_LINE_CODING. The CDC class defaults are never fed to the baud policy.
            (0x20, _, [a, b, c, d, _, _, _, ..]) => {
                let baud = u32::from_le_bytes([*a, *b, *c, *d]);
                self.touch.line_coding(baud);
                self.host_baud.line_coding(baud)
            }
            // SET_CONTROL_LINE_STATE.
            (0x22, 0, _) => {
                let dtr = r.value & 1 != 0;
                if self.dtr && !dtr {
                    stream::enable(false);
                }
                self.dtr = dtr;
                bridge::cdc_line_state(dtr);
                if self.touch.line_state(dtr) {
                    REBOOT.signal(());
                }
                self.host_baud.line_state(dtr)
            }
            _ => None,
        };
        if let Some(baud) = baud {
            bridge::set_baud(baud);
        }
        None // the CDC class still owns the request and its response
    }
}

/// One vendor-class interface with a bulk OUT / IN pair at fixed addresses; returns the endpoints
/// and the index of the interface's name string.
fn vendor_interface(
    builder: &mut Builder<'static, UsbDriver>,
    out: u8,
    inp: u8,
) -> (BulkPair, StringIndex) {
    let mut func = builder.function(0xFF, 0, 0);
    let mut iface = func.interface();
    let name = iface.string();
    let mut alt = iface.alt_setting(0xFF, 0, 0, Some(name));
    let pair = BulkPair {
        out: alt.endpoint_bulk_out(Some(EndpointAddress::from(out)), MPS),
        inp: alt.endpoint_bulk_in(Some(EndpointAddress::from(inp)), MPS),
    };
    (pair, name)
}

#[embassy_executor::task]
async fn usb_task(mut device: UsbDevice<'static, UsbDriver>) -> ! {
    device.run().await
}

/// EP0 vendor requests (`dm_core::remote`), device recipient.
struct Remote {
    version: &'static str,
    /// Interface names: embassy-usb asks the handler for strings it did not get in the config.
    strings: [(StringIndex, &'static str); 2],
}

/// `GET_STATUS`.
fn status() -> Status {
    let p = power::get();
    let (uart_rx, uart_tx, usb_open) = bridge::stats();
    let flags = if p.ina_ok { STATUS_FLAG_INA_OK } else { 0 }
        | if p.calib_ok { STATUS_FLAG_CALIB_OK } else { 0 }
        | if usb_open { STATUS_FLAG_USB_OPEN } else { 0 }
        | if power::comp_mode() == CompMode::Raw {
            STATUS_FLAG_RAW
        } else {
            0
        }
        | STATUS_FLAG_LOOPBACK_KNOWN
        | if bridge::loopback() {
            STATUS_FLAG_LOOPBACK
        } else {
            0
        };
    Status {
        target: u8::from(bridge::grove()),
        range: p.range as u8,
        flags,
        baud: bridge::baud(),
        voltage_v: p.voltage_v as f32,
        current_a: p.current_a as f32,
        power_w: p.power_w as f32,
        charge_ah: p.stats.charge_ah as f32,
        energy_wh: p.stats.energy_wh as f32,
        elapsed_s: p.stats.elapsed_s(p.now_us),
        uart_rx,
        uart_tx,
        uptime_ms: (p.now_us / 1000) as u32,
        backlight: ui::backlight(),
    }
}

/// An IN data stage: `data` cut to what the host asked for and the control buffer holds.
#[expect(
    clippy::unnecessary_wraps,
    reason = "every arm of control_in returns Option"
)]
fn reply<'a>(buf: &'a mut [u8], want: usize, data: &[u8]) -> Option<InResponse<'a>> {
    let n = data.len().min(want).min(buf.len());
    buf[..n].copy_from_slice(&data[..n]);
    Some(InResponse::Accepted(&buf[..n]))
}

/// The reply already written to `buf[..n]`.
fn reply_in_place(buf: &mut [u8], want: usize, n: usize) -> InResponse<'_> {
    let n = n.min(want).min(buf.len());
    InResponse::Accepted(&buf[..n])
}

/// What the PC did lately, by activity (the menu's PC status line, `dm_core::pcbar`). Written by
/// the USB task, read by the UI task.
static PC_ACT: embassy_sync::blocking_mutex::Mutex<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    core::cell::Cell<dm_core::pcbar::Activity>,
> = embassy_sync::blocking_mutex::Mutex::new(
    core::cell::Cell::new(dm_core::pcbar::Activity::new()),
);

/// The activities (bits `1 << PcAct`) of the PC's vendor requests in the last 3 s (C
/// `remote_activities`).
pub fn remote_activities() -> u32 {
    let now = embassy_time::Instant::now().as_millis() as u32;
    PC_ACT.lock(|a| a.get().recent(now))
}

/// The last client hello (`CLIENT`, `dm_core::client`). Written by the USB task, read by the UI.
static CLIENT: embassy_sync::blocking_mutex::Mutex<
    embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex,
    core::cell::Cell<dm_core::client::Client>,
> = embassy_sync::blocking_mutex::Mutex::new(core::cell::Cell::new(dm_core::client::Client::new()));

/// The client whose hello is fresh (C `remote_client`).
pub fn remote_client() -> dm_core::remote::ClientKind {
    let now = embassy_time::Instant::now().as_millis() as u32;
    CLIENT.lock(|c| c.get().current(now))
}

/// A `CLIENT` hello / heartbeat (C `dm_client_hello`); always accepted.
fn client_hello(r: &Request) -> bool {
    let now = embassy_time::Instant::now().as_millis() as u32;
    CLIENT.lock(|c| {
        let mut v = c.get();
        v.hello(r.value, r.index, now);
        c.set(v);
    });
    true
}

fn note_request(r: &Request) {
    crate::usbwatch::REQUESTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if let Some(act) = dm_core::pcbar::classify(r.request, r.value) {
        let now = embassy_time::Instant::now().as_millis() as u32;
        PC_ACT.lock(|a| {
            let mut v = a.get();
            v.note(act, now);
            a.set(v);
        });
    }
}

impl Handler for Remote {
    fn configured(&mut self, configured: bool) {
        if configured {
            ota::healthy(dm_core::health::USB);
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one dispatch over the vendor requests, as remote.c"
    )]
    fn control_in<'a>(&'a mut self, r: Request, buf: &'a mut [u8]) -> Option<InResponse<'a>> {
        if r.request_type != RequestType::Vendor || r.recipient != Recipient::Device {
            return None;
        }
        note_request(&r);
        let want = usize::from(r.length);
        match r.request {
            req::GET_VERSION => reply(buf, want, self.version.as_bytes()),
            req::HEAP => {
                let mut b = [0u8; 20];
                for (o, x) in b.chunks_exact_mut(4).zip(crate::mem::heap()) {
                    o.copy_from_slice(&x.to_le_bytes());
                }
                reply(buf, want, &b)
            }
            req::GET_STATUS => reply(buf, want, &status().pack()),
            req::GET_VIEW => reply(buf, want, &ui::view_info().pack()),
            req::GET_SAMPLER => {
                let p = power::get();
                let (stream_frames, stream_dropped) = stream::counters();
                let (lcd_flushes, lcd_pixels) = crate::ui::flush_counters();
                reply(
                    buf,
                    want,
                    &SamplerStatus {
                        sample_rate: p.sample_rate,
                        alert_rate: p.alert_rate,
                        i2c_errors: p.i2c_errors,
                        range_switches: p.range_switches,
                        blanked: p.blanked,
                        win_min_a: p.win_min_a as f32,
                        win_max_a: p.win_max_a as f32,
                        stream_frames,
                        stream_dropped,
                        lcd_flushes,
                        lcd_pixels,
                    }
                    .pack(),
                )
            }
            req::STATS => {
                let s = power::get().stats;
                let on = s.started;
                let v = [
                    s.mean_a() as f32,
                    if on { s.min_a as f32 } else { 0.0 },
                    if on { s.max_a as f32 } else { 0.0 },
                    if on { s.max_w as f32 } else { 0.0 },
                ];
                let mut b = [0u8; 16];
                for (o, x) in b.chunks_exact_mut(4).zip(v) {
                    o.copy_from_slice(&x.to_le_bytes());
                }
                reply(buf, want, &b)
            }
            req::CHART => {
                let mut b = [0u8; 8 + dm_core::chart::COLS * 12];
                let n = power::chart_pack(usize::from(r.value), &mut b);
                reply(buf, want, &b[..n])
            }
            req::INA_READ => {
                let mut v = [0u8; 3];
                let n = usize::from(r.length).min(3);
                match power::ina_read_raw(r.value as u8, &mut v[..n]) {
                    Some(()) => reply(buf, want, &v[..n]),
                    None => Some(InResponse::Rejected),
                }
            }
            req::STREAM => reply(buf, want, &[stream::enable(r.value != 0)]),
            req::COREDUMP => {
                if r.value == 1 {
                    crash::request_erase();
                } else if r.value == 2 && r.index == 0xC0DE {
                    crash::request_crash_test(); // the panic comes from a task after the answer
                }
                let mut b = [0u8; 512];
                let n = crash::summary(&mut b);
                reply(buf, want, &b[..n])
            }
            req::COREDUMP_READ => {
                let offset = usize::from(r.value) | usize::from(r.index) << 16;
                let mut b = [0u8; crash::RECORD_LEN];
                match crash::read(offset, &mut b) {
                    0 => Some(InResponse::Rejected),
                    n => reply(buf, want, &b[..n]),
                }
            }
            req::DIAG => {
                // As C, the reset reason first (C's second word is the port breadcrumb); then the
                // UART RX state: DMA ring restarts, RX task turns, CDC drops, bytes available.
                let reason =
                    esp_hal::rtc_cntl::reset_reason(esp_hal::system::Cpu::ProCpu).map(|r| r as u32);
                // After the USB record (offset 44 + 4 * RECORD_WORDS) come the RX loss counters,
                // all u32, cumulative since boot: magic 0x52584431 ("RXD1"), UART RX FIFO
                // overflows, framing errors, parity errors, glitches, longest RX task turn (µs),
                // longest `dispview::feed` (µs), bytes fed to the decoder, packets decoded,
                // damaged packets, packets that did not fit, lost frames, frames shown, CDC bytes dropped on close.
                let mut b = [0u8; RXD + 4 * (14 + 6 + 3 + 4)];
                b[..4].copy_from_slice(&dm_core::remote::esp32s3_diag_reset_word(reason));
                // then the last USB stall's record (crate::usbwatch)
                for (o, x) in b[44..].chunks_exact_mut(4).zip(crate::usbwatch::record()) {
                    o.copy_from_slice(&x.to_le_bytes());
                }
                for (o, x) in b[4..20].chunks_exact_mut(4).zip(bridge::rx_diag()) {
                    o.copy_from_slice(&x.to_le_bytes());
                }
                // The last UART RX stall: count, UART STATUS / INT_RAW, GDMA IN_STATE / INFIFO_STATUS.
                let regs = bridge::rx_stall();
                b[40..44].copy_from_slice(
                    &crate::ui::STATE
                        .load(core::sync::atomic::Ordering::Relaxed)
                        .to_le_bytes(),
                );
                for (o, x) in b[20..40].chunks_exact_mut(4).zip(regs) {
                    o.copy_from_slice(&x.to_le_bytes());
                }
                let [fed, packets, errors, bad, lost, frames, feed_us] = crate::dispview::diag();
                let [ovf, frm, parity, glitch] = bridge::uart_events();
                let words = [
                    0x5258_4431,
                    ovf,
                    frm,
                    parity,
                    glitch,
                    bridge::rx_turn_max_us(),
                    feed_us,
                    fed,
                    packets,
                    errors,
                    bad,
                    lost,
                    frames,
                    bridge::cdc_close_drops(),
                ];
                // Then the CDC task's transfer statistics from the magic 0x31434443 ("CDC1"):
                // transfers, bytes in them, longest write_packet (µs), gathers ended by the
                // timeout, gathers ended by a full buffer.
                let [xf, xb, wmax, gt, gf] = bridge::cdc_diag();
                let cdc = [0x3143_4443, xf, xb, wmax, gt, gf];
                // Last, from the magic 0x31545348 ("HST1"): CDC pipe-full drop events and the
                // largest pipe fill. (Earlier builds had a snapshot "OVF1" and histograms here.)
                let [drops, fill] = bridge::cdc_pipe();
                let hst = [0x3154_5348, drops, fill];
                // Then "EPD1": the USB driver's EP0 DMA events (`CONTROL_DEBUG_EP0`: EP0 OUT set
                // up for SETUPs again while still enabled elsewhere, SETUPs whose DMA pointer was
                // outside the buffer, SETUP-dones with no SETUP written).
                let e = &embassy_usb_synopsys_otg::CONTROL_DEBUG_EP0;
                let ld = |i: usize| e[i].load(core::sync::atomic::Ordering::Relaxed);
                let epd = [0x3144_5045, ld(0), ld(1), ld(2)];
                for (o, x) in b[RXD..]
                    .chunks_exact_mut(4)
                    .zip(words.into_iter().chain(cdc).chain(hst).chain(epd))
                {
                    o.copy_from_slice(&x.to_le_bytes());
                }
                reply(buf, want, &b)
            }
            req::PORT => {
                if r.value != 0xFFFF {
                    let (grove, ..) = port::get();
                    let mode =
                        PortMode::from_index(usize::from(r.value) % 3).unwrap_or(PortMode::Uart);
                    let io = [
                        IoType::Levels,
                        IoType::Dht,
                        IoType::Ultrasonic,
                        IoType::Output,
                    ][usize::from(r.index & 0xFF) % 4];
                    let role = I2cRole::from_index(usize::from(r.index >> 8) % 3)
                        .unwrap_or(I2cRole::Master);
                    port::set(grove, mode, io, role);
                }
                let (grove, mode, io, role) = port::get();
                reply(
                    buf,
                    want,
                    &[
                        mode as u8,
                        io as u8,
                        u8::from(grove),
                        role as u8,
                        u8::from(port::pullup()),
                    ],
                )
            }
            req::PULLUP => {
                if r.value != 0xFFFF {
                    port::set_pullup(r.value != 0);
                }
                reply(buf, want, &[u8::from(port::pullup())])
            }
            req::PORT_LIVE => {
                let n = port::live_text(buf);
                Some(reply_in_place(buf, want, n))
            }
            req::LA => {
                crate::sniff::la_host();
                if r.value == 1
                    && !crate::sniff::la_arm(
                        (r.index & 0xFF) as u8,
                        usize::from(r.index >> 8) * crate::sniff::BLOCK,
                    )
                {
                    return Some(InResponse::Rejected);
                }
                reply(buf, want, &crate::sniff::la_status())
            }
            req::LA_READ => {
                crate::sniff::la_host();
                let off = usize::from(r.value) | usize::from(r.index) << 16;
                let k = want.min(buf.len());
                let n = crate::sniff::la_read(off, &mut buf[..k]);
                Some(reply_in_place(buf, want, n))
            }
            req::I2C_RESULT => {
                let mut b = [0u8; 3 + port::I2C_MAX];
                let n = port::i2c_result(&mut b);
                reply(buf, want, &b[..n])
            }
            req::GET_CORNER => reply(buf, want, &(ui::corner() as u16).to_le_bytes()),
            req::SCREENSHOT => {
                if r.value == 1 {
                    ui::request_screenshot();
                }
                let (w, h) = (crate::display::WIDTH as u16, crate::display::HEIGHT as u16);
                let [w0, w1] = w.to_le_bytes();
                let [h0, h1] = h.to_le_bytes();
                reply(
                    buf,
                    want,
                    &[u8::from(ui::screenshot_ready()), w0, w1, h0, h1],
                )
            }
            req::SCREEN_READ => {
                let offset = usize::from(r.value) | usize::from(r.index) << 16;
                let n = want.min(buf.len());
                match ui::screenshot_read(offset, &mut buf[..n]) {
                    0 => Some(InResponse::Rejected),
                    k => Some(InResponse::Accepted(&buf[..k])),
                }
            }
            req::BACKLIGHT => {
                // the reply is the value that applies: the request rounded to 5 %
                let now = if r.value != 0 {
                    ui::request_backlight(r.value)
                } else {
                    ui::backlight()
                };
                reply(buf, want, &[now])
            }
            req::DARK => reply(buf, want, &[ui::request_dark(r.value)]),
            req::PREFS => reply(buf, want, &ui::request_prefs(r.value, r.index)),
            req::AUTOBAUD => {
                if r.value == 1 {
                    bridge::autobaud_start();
                }
                reply(buf, want, &bridge::autobaud_status())
            }
            req::GET_MONITOR => {
                let mut b = [0u8; 512];
                let n = bridge::monitor_tail(&mut b);
                reply(buf, want, &b[..n])
            }
            req::LOG => {
                let mut b = [0u8; 10 + dm_core::uartlog::LINE_MAX];
                let back = u32::from(r.value) | u32::from(r.index) << 16;
                match bridge::log_line(back, &mut b) {
                    Some(n) => reply(buf, want, &b[..n]),
                    None => Some(InResponse::Rejected), // past the oldest line
                }
            }
            req::TARGET => {
                if r.value == 1 {
                    target::request_probe();
                }
                let mut b = [0u8; 512];
                let n = dm_core::targetprobe::text(&target::get(), &mut b);
                reply(buf, want, &b[..n])
            }
            req::PINS => {
                if r.value == 1 {
                    target::request_pins();
                }
                let mut b = [0u8; 512];
                let n = target::pins_text(&mut b);
                reply(buf, want, &b[..n])
            }
            req::OTA => {
                if r.value == 5 {
                    // the boot area: bootloader generation / hash, partition table MD5
                    return reply(buf, want, &crate::bootarea::info_bytes());
                }
                if (r.value == 2 && !ota::finish()) || r.value > 3 {
                    return Some(InResponse::Rejected);
                }
                if r.value == 3 {
                    ota::abort();
                }
                reply(buf, want, &ota::status())
            }
            _ => Some(InResponse::Rejected), // STALL, as an unknown request in C
        }
    }

    fn control_out(&mut self, r: Request, data: &[u8]) -> Option<OutResponse> {
        if r.request_type != RequestType::Vendor || r.recipient != Recipient::Device {
            return None;
        }
        note_request(&r);
        let ok = match r.request {
            req::BOOTLOADER => {
                REBOOT.signal(()); // the task waits, so the status stage still gets out
                true
            }
            req::RESET_STATS => {
                power::reset_stats();
                true
            }
            req::SET_TARGET => {
                bridge::set_grove(r.value != 0);
                true
            }
            req::SET_BAUD => match dm_core::remote::baud(r.value, r.index) {
                Some(b) => {
                    bridge::set_baud(b);
                    true
                }
                None => false,
            },
            req::EMU => match dm_core::remote::emu(data) {
                Some(e) => {
                    crate::emu::set(e.kind, e.addr, e.unix_s, Some(e.values));
                    true
                }
                None => false,
            },
            req::INPUT => {
                const EVS: [Ev; 4] = [Ev::Cw, Ev::Ccw, Ev::Click, Ev::Long];
                EVS.get(usize::from(r.value))
                    .is_some_and(|&ev| input::inject(ev))
            }
            req::IO_OUT => {
                port::io_out(r.value != 0);
                true
            }
            req::I2C => {
                data.len() >= 2
                    && data.len() <= 2 + port::I2C_MAX
                    && port::i2c_request(data[0], &data[2..], usize::from(data[1]))
            }
            req::SET_VIEW => {
                ui::request_view(r.value, r.index);
                true
            }
            req::CLIENT => client_hello(&r),
            req::PATTERN => {
                ui::request_pattern(r.value, r.index);
                true
            }
            req::SET_CORNER => {
                ui::request_corner(r.value);
                true
            }
            req::LOOPBACK => {
                bridge::set_loopback(r.value != 0);
                true
            }
            req::UART_TX => {
                !data.is_empty()
                    && data.len() <= dm_core::remote::UART_TX_MAX
                    && bridge::write(data)
            }
            req::COMP => {
                power::set_comp_mode(if r.value != 0 {
                    CompMode::Raw
                } else {
                    CompMode::Stock
                });
                true
            }
            req::OTA => {
                let size = data
                    .first_chunk::<4>()
                    .map_or(0, |b| u32::from_le_bytes(*b));
                if r.value == 4 && data.len() == 12 {
                    // a boot area update: "<IBxxxI" size, target, cut_at (the test hook is for
                    // the bench only: wIndex 0xC0DE)
                    let cut = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
                    match dm_core::ota::Target::from_wire(data[4]) {
                        Some(
                            t @ (dm_core::ota::Target::Bootloader | dm_core::ota::Target::Table),
                        ) if cut <= 3 && (cut == 0 || r.index == 0xC0DE) => {
                            ota::begin_target(t, size, cut as u8)
                        }
                        _ => false,
                    }
                } else {
                    r.value == 1 && data.len() == 4 && ota::begin(size)
                }
            }
            _ => false,
        };
        Some(if ok {
            OutResponse::Accepted
        } else {
            OutResponse::Rejected
        })
    }

    fn get_string(&mut self, index: StringIndex, _lang_id: u16) -> Option<&str> {
        self.strings
            .iter()
            .find(|(i, _)| *i == index)
            .map(|(_, s)| *s)
    }
}

/// How long D+ stays off before a restart and at boot: more than a host's debounce (hubs take
/// ~100 ms to notice a detach, the spec's minimum is 2.5 us, but 50+ ms is what hosts reliably
/// treat as a disconnect).
const DETACH_MS: u32 = 100;

/// Soft disconnect: DCTL.SftDiscon takes the D+ pull-up off the bus. Register writes only, so it
/// is safe anywhere (panic handler, interrupts off).
pub fn detach() {
    esp_hal::peripherals::USB_FS::regs()
        .dctl()
        .modify(|_, w| w.sftdiscon().set_bit());
}

/// The one way to restart the chip: detach from the USB, wait until the host has noticed, then a
/// software reset. A reset with the pull-up still on leaves the host a device that stops answering
/// and a "new" one with no disconnect in between (found on HW: "device not accepting address",
/// the hub port wedged until the hub was replugged). Busy-waits, no allocation and no locks, so
/// the panic path may use it.
pub fn restart() -> ! {
    detach();
    esp_hal::delay::Delay::new().delay_millis(DETACH_MS);
    esp_hal::system::software_reset()
}

/// A request for the ROM bootloader (1200 bps touch or `BOOTLOADER` on EP0).
pub static REBOOT: Signal<CriticalSectionRawMutex, ()> = Signal::new();

/// Its own task, existing from boot: the way back to the bootloader never depends on anything else.
#[embassy_executor::task]
async fn reboot_task() -> ! {
    REBOOT.wait().await;
    reboot_to_rom().await
}

/// Reboot into the ROM's download mode on USB-Serial-JTAG (as C `bridge.c` / Arduino's
/// `usb_switch_to_cdc_jtag` + `RTC_CNTL_FORCE_DOWNLOAD_BOOT`): the internal PHY is switched back to
/// USB-Serial-JTAG in an RTC register that survives the reset.
async fn reboot_to_rom() -> ! {
    // Let the host finish the control transfer and close the port.
    Timer::after(Duration::from_millis(100)).await;
    // Soft disconnect (D+ pull-up off): without it the host does not notice the detach and the ROM
    // on USB-Serial-JTAG stays invisible under the old enumeration (C firmware, verified on HW).
    esp_hal::peripherals::USB_FS::regs()
        .dctl()
        .modify(|_, w| w.sftdiscon().set_bit());
    Timer::after(Duration::from_millis(200)).await;
    let rtc = esp_hal::peripherals::LPWR::regs();
    rtc.usb_conf().modify(|_, w| {
        w.sw_hw_usb_phy_sel().clear_bit();
        w.sw_usb_phy_sel().clear_bit();
        w.usb_pad_enable().clear_bit()
    });
    rtc.option1().write(|w| w.force_download_boot().set_bit());
    restart()
}

static SERIAL_STR: core::sync::atomic::AtomicPtr<heapless_str::Str12> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

/// The USB serial number (the MAC), once `start` ran; "" before.
pub fn serial() -> &'static str {
    let p = SERIAL_STR.load(core::sync::atomic::Ordering::Acquire);
    // SAFETY: set once from a `'static` StaticCell value, never changed.
    unsafe { p.as_ref() }.map_or("", heapless_str::Str12::as_str)
}

/// A 12-character ASCII string without allocation: the USB serial number.
mod heapless_str {
    pub struct Str12([u8; 12]);

    impl Str12 {
        /// The MAC as 12 upper-case hex digits (`A1B2C3D4E5F6`), the C firmware's serial number.
        pub fn mac(mac: &[u8]) -> Self {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            let mut s = [b'0'; 12];
            for (i, b) in mac.iter().take(6).enumerate() {
                s[2 * i] = HEX[usize::from(b >> 4)];
                s[2 * i + 1] = HEX[usize::from(b & 15)];
            }
            Self(s)
        }

        pub fn as_str(&self) -> &str {
            core::str::from_utf8(&self.0).unwrap_or("")
        }
    }
}
