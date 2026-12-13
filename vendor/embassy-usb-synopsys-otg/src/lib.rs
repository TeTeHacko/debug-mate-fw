#![cfg_attr(not(test), no_std)]
#![allow(async_fn_in_trait)]
#![allow(unsafe_op_in_unsafe_fn)]
#![doc = include_str!("../README.md")]
#![warn(missing_docs)]

// This must go FIRST so that all the other modules see its macros.
mod fmt;

use core::cell::UnsafeCell;
use core::future::poll_fn;
use core::marker::PhantomData;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};
use core::task::Poll;

use embassy_sync::waitqueue::AtomicWaker;
use embassy_usb_driver::{
    Bus as _, Direction, EndpointAddress, EndpointAllocError, EndpointError, EndpointIn, EndpointInfo,
    EndpointType, Event, Unsupported,
};

use crate::fmt::Bytes;

pub mod otg_v1;

#[cfg(feature = "host")]
pub mod host;

use otg_v1::{Otg, regs, vals};

/// Handle interrupts.
///
/// debug-mate-fw patch: the core runs in buffer DMA mode (as TinyUSB's DWC2 port with
/// `CFG_TUD_DWC2_DMA_ENABLE`, the C firmware's): SETUP packets, OUT and IN data move between the
/// FIFOs and memory by the core's own DMA, the CPU never reads the RX FIFO. In slave mode the
/// ESP32-S3 core now and then handed out an invalid RX status entry and the FIFO read pointer
/// ended one word off: a control OUT data stage arrived shifted by four bytes (#79).
pub unsafe fn on_interrupt(r: Otg, state: &State<'_>) {
    trace!("irq");
    let ep_count = state.endpoint_count();

    let ints = r.gintsts().read();
    if ints.wkupint() || ints.usbsusp() || ints.usbrst() || ints.enumdne() || ints.otgint() || ints.srqint() {
        CONTROL_DEBUG[3].fetch_add(1, Ordering::Relaxed);
        // Mask interrupts and notify `Bus` to process them
        r.gintmsk().write(|w| {
            w.set_iepint(true);
            w.set_oepint(true);
        });
        state.bus_waker.wake();
    }

    // IN endpoint interrupt
    if ints.iepint() {
        let mut ep_mask = r.daint().read().iepint();
        let mut ep_num = 0;

        // Iterate over endpoints while there are non-zero bits in the mask
        while ep_mask != 0 {
            if ep_mask & 1 != 0 {
                let ep_ints = r.diepint(ep_num).read();

                // clear all
                r.diepint(ep_num).write_value(ep_ints);

                // a transfer done (XFRC): `write` waits for EPENA to clear
                state.ep_states[ep_num].in_waker.wake();
                trace!("in ep={} irq val={:08x}", ep_num, ep_ints.0);
            }

            ep_mask >>= 1;
            ep_num += 1;
        }
    }

    // out endpoint interrupt
    if ints.oepint() {
        trace!("oepint");
        let mut ep_mask = r.daint().read().oepint();
        let mut ep_num = 0;

        // Iterate over endpoints while there are non-zero bits in the mask
        while ep_mask != 0 {
            if ep_mask & 1 != 0 {
                let ep_ints = r.doepint(ep_num).read();
                // clear all
                r.doepint(ep_num).write_value(ep_ints);

                if ep_num == 0 {
                    critical_section::with(|_| ep0_out_irq(r, state, ep_ints));
                } else if ep_ints.xfrc()
                    && let Some(ring) = out_ring(ep_num)
                {
                    // debug-mate-fw patch: the packet is in its ring slot; the next one goes
                    // straight into the next free slot
                    critical_section::with(|_| {
                        ring_done(r, ep_num, ring);
                        ring_arm(r, ep_num, ring);
                    });
                }
                state.ep_states[ep_num].out_waker.wake();
                trace!("out ep={} irq val={:08x}", ep_num, ep_ints.0);
            }

            ep_mask >>= 1;
            ep_num += 1;
        }
    }

    if ints.eopf() {
        let frame_number = r.dsts().read().fnsof();
        let frame_is_odd = frame_number & 0x01 == 1;

        // If an isochronous endpoint has an IN message waiting in its FIFO, but the host didn't poll for it before eof,
        // switch the packet polarity, in the hope that it will be polled for in the next frame.
        for ep_num in (0..ep_count).into_iter().filter(|ep_num| {
            let diepctl = r.diepctl(*ep_num).read();
            // Find iso endpoints
            diepctl.eptyp() == vals::Eptyp::ISOCHRONOUS
                // That have and unsent IN message
                && diepctl.epena()
                // Where the frame polarity matches the current frame
                && diepctl.eonum_dpid() == frame_is_odd
        }) {
            trace!("Unsent message at EOF for ep: {}, frame: {}", ep_num, frame_number);

            let ep_diepctl = r.diepctl(ep_num);
            let ep_diepint = r.diepint(ep_num);

            // Set NAK
            ep_diepctl.modify(|m| m.set_snak(true));
            while !ep_diepint.read().inepne() {}

            // Disable the endpoint
            ep_diepctl.modify(|m| {
                m.set_snak(true);
                m.set_epdis(true);
            });
            while !ep_diepint.read().epdisd() {}
            ep_diepint.modify(|m| m.set_epdisd(true));

            // Switch the packet polarity
            ep_diepctl.modify(|r| {
                if frame_is_odd {
                    r.set_sd0pid_sevnfrm(true);
                } else {
                    r.set_soddfrm_sd1pid(true);
                }
            });

            // Enable the endpoint again
            ep_diepctl.modify(|w| {
                w.set_cnak(true);
                w.set_epena(true);
            });
        }
    }
}

// debug-mate-fw patch: EP0 OUT in buffer DMA mode, as TinyUSB's `dma_setup_prepare` /
// `handle_epout_dma`. EP0 OUT waits for SETUPs with DOEPDMA0 at `EP0_SETUP` (room for the three
// back-to-back SETUPs the core takes, STUPCNT 3); the core writes each SETUP there and advances
// DOEPDMA0, so the last valid one is the 8 bytes before it when "SETUP phase done" (STUP) comes.
// A data stage or a status stage arms it for one packet into `EP0_DATA` (`ep0_out_arm`); its end
// (XFRC) hands the length to the control pipe and, after the last packet, EP0 OUT waits for
// SETUPs again. A SETUP that comes while it is armed for data lands at DOEPDMA0 just the same.

/// Bytes kept free before the SETUP area: the DWC2 buffer-DMA erratum "Device Controller does not
/// drop short SETUP packets" can rewind DOEPDMA0 below the address programmed (TinyUSB's guard).
const EP0_GUARD: usize = 48;
/// The SETUP area: three back-to-back SETUP packets.
const EP0_SETUP: usize = EP0_GUARD;
/// EP0's OUT data packet (after the SETUP area, so a SETUP written while EP0 waits for data stays
/// inside the buffer as well).
const EP0_DATA: usize = EP0_SETUP + 24;
/// The EP0 OUT DMA buffer: guard, SETUPs, one 64-byte packet and as much again of slack.
const EP0_DMA_LEN: usize = EP0_DATA + 2 * 64;

#[repr(C, align(4))]
struct DmaBuf<const N: usize>(UnsafeCell<[u8; N]>);

// SAFETY: written by the core's DMA and read by the driver only as the protocol of EP0 allows (a
// packet is read after its XFRC / STUP, before EP0 OUT is armed for the next one).
unsafe impl<const N: usize> Sync for DmaBuf<N> {}

static EP0_DMA: DmaBuf<EP0_DMA_LEN> = DmaBuf(UnsafeCell::new([0; EP0_DMA_LEN]));

fn ep0_dma_addr(offset: usize) -> u32 {
    EP0_DMA.0.get().cast::<u8>().wrapping_add(offset) as u32
}

/// EP0 OUT is armed for a data / status packet (`ep0_out_arm`), not only for SETUPs.
static EP0_ARMED: AtomicBool = AtomicBool::new(false);
/// More data packets follow the armed one (a multi-packet control OUT data stage): EP0 OUT is not
/// set up for SETUPs when it ends — the next `data_out` arms it again.
static EP0_MORE: AtomicBool = AtomicBool::new(false);

/// Lets EP0 OUT take SETUP packets into the SETUP area (TinyUSB's `dma_setup_prepare`), unless it
/// is enabled already. `moved`: from the interrupt, right after a SETUP or the end of a control
/// transfer, when no SETUP can be on its way: an EP0 OUT still enabled with DOEPDMA0 elsewhere (a
/// SETUP taken, armed for data) is programmed again, as Linux's dwc2 does for EP0 — the next
/// SETUPs would otherwise land further and further into the buffer. A SETUP the DMA has written
/// but whose "SETUP phase done" has not come yet would be lost by setting DOEPDMA0 anew, so the
/// control pipe's task does it only in `reject` (the host waits for the stall then). Call in a
/// critical section.
fn ep0_setup_prepare(r: Otg, moved: bool) {
    if r.doepctl(0).read().epena() {
        if !moved || r.doepdma(0).read() == ep0_dma_addr(EP0_SETUP) {
            return;
        }
        CONTROL_DEBUG_EP0[0].fetch_add(1, Ordering::Relaxed);
    }
    r.doeptsiz(0).write(|w| w.set_rxdpid_stupcnt(3));
    r.doepdma(0).write_value(ep0_dma_addr(EP0_SETUP));
    r.doepctl(0).modify(|w| {
        w.set_epena(true);
        w.set_usbaep(true);
    });
}

/// Arms EP0 OUT for one data / status packet into `EP0_DATA`; `more`: further packets follow.
fn ep0_out_arm(r: Otg, state: &EpState, max_packet_size: u16, more: bool) {
    critical_section::with(|_| {
        state.out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);
        EP0_MORE.store(more, Ordering::Relaxed);
        EP0_ARMED.store(true, Ordering::Release);
        r.doeptsiz(0).write(|w| {
            w.set_rxdpid_stupcnt(3);
            w.set_pktcnt(1);
            w.set_xfrsiz(u32::from(max_packet_size));
        });
        r.doepdma(0).write_value(ep0_dma_addr(EP0_DATA));
        r.doepctl(0).modify(|w| {
            w.set_epena(true);
            w.set_cnak(true);
        });
    });
}

/// EP0 OUT's interrupt: a SETUP, or the end of a data / status packet. In a critical section.
fn ep0_out_irq(r: Otg, state: &State<'_>, ints: regs::Doepint) {
    if ints.stup() {
        trace!("SETUP done");
        // an unfinished EP0 IN transfer of the previous control transfer is stopped (TinyUSB)
        abort_ep0_in(r);
        // DOEPDMA0 has moved past the last SETUP received: the 8 bytes before it
        let dma = r.doepdma(0).read();
        let at = dma.wrapping_sub(8);
        let unmoved = dma == ep0_dma_addr(EP0_SETUP);
        if unmoved || at < ep0_dma_addr(EP0_SETUP) || at > ep0_dma_addr(EP0_DMA_LEN - 8) || at % 4 != 0 {
            // nothing written (a SETUP-done whose SETUP a bus reset dropped: EP0 OUT set up anew
            // in between), or the erratum's rewind: no SETUP to hand over — the last one again
            // would run a request twice
            CONTROL_DEBUG_EP0[if unmoved { 2 } else { 1 }].fetch_add(1, Ordering::Relaxed);
            ep0_setup_prepare(r, true);
            return;
        }
        // SAFETY: inside `EP0_DMA` (checked above), word-aligned, the DMA is done with it (STUP)
        let (w0, w1) = unsafe {
            let p = at as *const u32;
            (p.read_volatile(), p.add(1).read_volatile())
        };
        CONTROL_DEBUG[0].fetch_add(1, Ordering::Relaxed);
        let data = &state.cp_state.setup_data;
        data[0].store(w0, Ordering::Relaxed);
        data[1].store(w1, Ordering::Relaxed);
        // the last SETUPs, for the firmware's USB stall record
        let k = SETUP_LOG_N.fetch_add(1, Ordering::Relaxed) as usize % SETUP_LOG_LEN;
        SETUP_LOG[2 * k].store(w0, Ordering::Relaxed);
        SETUP_LOG[2 * k + 1].store(w1, Ordering::Relaxed);
        // a new SETUP makes an unread EP0 OUT packet and an armed data stage obsolete
        state.ep_states[0].out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);
        EP0_ARMED.store(false, Ordering::Release);
        state.cp_state.setup_ready.store(true, Ordering::Release);
        // no data stage (wLength 0): EP0 OUT waits for the next SETUP right away
        if w1 >> 16 == 0 {
            ep0_setup_prepare(r, true);
        }
        state.ep_states[0].out_waker.wake();
        return;
    }
    // XFRC of the armed data / status packet (a SETUP does not take its packet count)
    if ints.xfrc() && EP0_ARMED.load(Ordering::Acquire) {
        let tsiz = r.doeptsiz(0).read();
        if tsiz.pktcnt() == 0 {
            let armed = ep0_max_packet(r);
            let len = armed.saturating_sub(tsiz.xfrsiz() as u16);
            EP0_ARMED.store(false, Ordering::Release);
            if !EP0_MORE.load(Ordering::Relaxed) {
                ep0_setup_prepare(r, true);
            }
            state.ep_states[0].out_size.store(len, Ordering::Release);
        }
    }
}

/// EP0's max packet size from DOEPCTL0.MPSIZ.
fn ep0_max_packet(r: Otg) -> u16 {
    match r.doepctl(0).read().mpsiz() & 0b11 {
        0b11 => 8,
        0b10 => 16,
        0b01 => 32,
        _ => 64,
    }
}

/// debug-mate-fw patch: EP0 DMA events worth a look on the hardware: `[EP0 OUT set up for SETUPs
/// again while still enabled elsewhere, SETUP-dones with DOEPDMA0 outside the SETUP's range (the
/// erratum), SETUP-dones with no SETUP written]` — the last two are not handed over.
pub static CONTROL_DEBUG_EP0: [AtomicU32; 3] = [const { AtomicU32::new(0) }; 3];

/// debug-mate-fw patch: stops EP0 IN if it is still enabled and flushes its TX FIFO, in TinyUSB's
/// `edpt_disable` order (NAK, wait for the NAK to take effect, disable, wait, flush). Bounded waits:
/// this runs in the interrupt.
fn abort_ep0_in(r: Otg) {
    let ctl = r.diepctl(0);
    if ctl.read().epena() {
        ctl.modify(|w| w.set_snak(true));
        wait_for(|| r.diepint(0).read().inepne());
        ctl.modify(|w| {
            w.set_snak(true);
            w.set_epdis(true);
        });
        wait_for(|| r.diepint(0).read().epdisd());
        r.diepint(0).write(|w| w.set_epdisd(true));
    } else if r.dieptsiz(0).read().pktcnt() == 0 {
        return; // nothing queued
    }
    r.grstctl().modify(|w| {
        w.set_txfnum(0);
        w.set_txfflsh(true);
    });
    wait_for(|| !r.grstctl().read().txfflsh());
}

/// USB PHY type
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum PhyType {
    /// Internal Full-Speed PHY
    ///
    /// Available on most High-Speed peripherals.
    InternalFullSpeed,
    /// Internal High-Speed PHY
    ///
    /// Available on a few STM32 chips.
    InternalHighSpeed,
    /// External ULPI Full-Speed PHY (or High-Speed PHY in Full-Speed mode)
    ExternalFullSpeed,
    /// External ULPI High-Speed PHY
    ExternalHighSpeed,
}

impl PhyType {
    /// Get whether this PHY is any of the internal types.
    pub fn internal(&self) -> bool {
        match self {
            PhyType::InternalFullSpeed | PhyType::InternalHighSpeed => true,
            PhyType::ExternalHighSpeed | PhyType::ExternalFullSpeed => false,
        }
    }

    /// Get whether this PHY is any of the high-speed types.
    pub fn high_speed(&self) -> bool {
        match self {
            PhyType::InternalFullSpeed | PhyType::ExternalFullSpeed => false,
            PhyType::ExternalHighSpeed | PhyType::InternalHighSpeed => true,
        }
    }

    fn to_dspd(&self) -> vals::Dspd {
        match self {
            PhyType::InternalFullSpeed => vals::Dspd::FULL_SPEED_INTERNAL,
            PhyType::InternalHighSpeed => vals::Dspd::HIGH_SPEED,
            PhyType::ExternalFullSpeed => vals::Dspd::FULL_SPEED_EXTERNAL,
            PhyType::ExternalHighSpeed => vals::Dspd::HIGH_SPEED,
        }
    }
}

// debug-mate-fw patch: a ring of received packets per OUT endpoint other than EP0. 0.4.0 kept one
// packet and armed the endpoint for the next only when the task had read it (`read`), so the host
// got NAKs meanwhile and every 64 bytes waited for the task to be polled (an update's data came at
// ~320 KB/s, C's TinyUSB ~450). In buffer DMA mode the ring's slots are the DMA targets: the
// endpoint is armed for one packet into the next free slot (one transfer at a time, so a short
// packet — or a full one — ends it and its data is at hand: a request / response protocol as
// CMSIS-DAP never waits for a transfer to fill up), the interrupt publishes the slot when the
// transfer completes (XFRC) and arms the next one at once, `read` takes packets from the ring (and
// arms it if it stopped on a full ring). Arming happens in a critical section: `read` may run on
// the other core than the interrupt.

/// Packets an OUT endpoint's ring holds.
const RING: usize = 8;
/// Largest packet the ring takes (full-speed bulk / interrupt); an OUT endpoint other than EP0
/// with larger packets cannot be allocated.
const RING_SLOT: usize = 64;
/// Endpoint indices with a ring (1..RING_EPS).
const RING_EPS: usize = 8;

#[repr(C, align(4))]
struct RingSlots([[u8; RING_SLOT]; RING]);

struct OutRing {
    buf: UnsafeCell<RingSlots>,
    len: [AtomicU16; RING],
    /// Packets taken by `read` / put in by the interrupt (wrapping counters).
    head: AtomicU32,
    tail: AtomicU32,
    /// The endpoint's max packet size; 0 = no ring for it.
    mps: AtomicU16,
    /// A transfer into slot `tail` is armed.
    armed: AtomicBool,
}

// SAFETY: a slot is written (by the DMA) only while it is free (tail - head < RING) and read by
// the endpoint's one reader only once published (tail advanced, Release / Acquire).
unsafe impl Sync for OutRing {}

impl OutRing {
    const fn new() -> Self {
        Self {
            buf: UnsafeCell::new(RingSlots([[0; RING_SLOT]; RING])),
            len: [const { AtomicU16::new(0) }; RING],
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            mps: AtomicU16::new(0),
            armed: AtomicBool::new(false),
        }
    }

    fn free(&self) -> u32 {
        RING as u32 - self.tail.load(Ordering::Acquire).wrapping_sub(self.head.load(Ordering::Acquire))
    }

    /// Empty, for an endpoint (re)configured with `mps`.
    fn reset(&self, mps: u16) {
        self.head.store(0, Ordering::Release);
        self.tail.store(0, Ordering::Release);
        self.armed.store(false, Ordering::Release);
        self.mps
            .store(if usize::from(mps) <= RING_SLOT { mps } else { 0 }, Ordering::Release);
    }

    fn slot_addr(&self, slot: usize) -> u32 {
        // SAFETY: only the address is taken
        unsafe { (*self.buf.get()).0[slot].as_ptr() as u32 }
    }
}

static OUT_RINGS: [OutRing; RING_EPS] = [const { OutRing::new() }; RING_EPS];

fn out_ring(ep: usize) -> Option<&'static OutRing> {
    (ep > 0 && ep < RING_EPS && OUT_RINGS[ep].mps.load(Ordering::Acquire) != 0).then(|| &OUT_RINGS[ep])
}

/// Arms OUT endpoint `ep` for one packet into its ring's next free slot, unless a transfer is
/// armed or the ring is full. Call in a critical section.
fn ring_arm(r: Otg, ep: usize, ring: &OutRing) {
    if ring.armed.load(Ordering::Acquire) || ring.free() == 0 {
        return;
    }
    let slot = ring.tail.load(Ordering::Relaxed) as usize % RING;
    let mps = u32::from(ring.mps.load(Ordering::Relaxed));
    r.doeptsiz(ep).write(|w| {
        w.set_xfrsiz(mps);
        w.set_pktcnt(1);
    });
    r.doepdma(ep).write_value(ring.slot_addr(slot));
    ring.armed.store(true, Ordering::Release);
    r.doepctl(ep).modify(|w| {
        w.set_epena(true);
        w.set_cnak(true);
    });
}

/// The armed transfer of OUT endpoint `ep` completed (XFRC): its packet is published in the ring.
/// Call in a critical section.
fn ring_done(r: Otg, ep: usize, ring: &OutRing) {
    if !ring.armed.load(Ordering::Acquire) {
        return;
    }
    let tsiz = r.doeptsiz(ep).read();
    if tsiz.pktcnt() != 0 {
        return; // no packet received (the endpoint was stopped)
    }
    let mps = u32::from(ring.mps.load(Ordering::Relaxed));
    let len = mps.saturating_sub(tsiz.xfrsiz());
    let tail = ring.tail.load(Ordering::Relaxed);
    ring.len[tail as usize % RING].store(len as u16, Ordering::Relaxed);
    ring.armed.store(false, Ordering::Release);
    ring.tail.store(tail.wrapping_add(1), Ordering::Release);
}

/// Indicates that EP0's OUT packet (`EP0_DATA`) is empty.
const EP_OUT_BUFFER_EMPTY: u16 = u16::MAX;

struct EpState {
    in_waker: AtomicWaker,
    out_waker: AtomicWaker,
    /// EP0: the length of the OUT packet received into `EP0_DATA`, [EP_OUT_BUFFER_EMPTY] if none.
    out_size: AtomicU16,
    // Written once during endpoint allocation (before Driver::start), read-only afterward.
    in_alloc: UnsafeCell<Option<EndpointData>>,
    out_alloc: UnsafeCell<Option<EndpointData>>,
}

// SAFETY: `in_alloc`/`out_alloc` are written
// only during endpoint allocation before the USB stack starts; afterward they are read-only.
unsafe impl Send for EpState {}
unsafe impl Sync for EpState {}

struct ControlPipeSetupState {
    /// Holds received SETUP packets. Available if [Ep0State::setup_ready] is true.
    setup_data: [AtomicU32; 2],
    setup_ready: AtomicBool,
}

#[derive(Debug, Clone, Copy)]
struct EndpointData {
    ep_type: EndpointType,
    max_packet_size: u16,
    fifo_size_words: u16,
}

/// Type-erased borrow of [`State`] passed to [`OtgInstance`], [`Driver`](crate::Driver), [`Bus`](crate::Bus),
/// and [`on_interrupt`].
///
/// Build from [`State::as_state`].
#[derive(Clone, Copy)]
pub struct State<'d> {
    cp_state: &'d ControlPipeSetupState,
    ep_states: &'d [EpState],
    bus_waker: &'d AtomicWaker,
}

impl State<'_> {
    /// Returns the number of device endpoints supported by this state.
    pub fn endpoint_count(&self) -> usize {
        self.ep_states.len()
    }
}

impl<'d> State<'d> {
    pub(crate) fn ep_alloc_get(&self, dir: Direction, index: usize) -> Option<&EndpointData> {
        unsafe {
            match dir {
                Direction::In => (*self.ep_states[index].in_alloc.get()).as_ref(),
                Direction::Out => (*self.ep_states[index].out_alloc.get()).as_ref(),
            }
        }
    }

    pub(crate) fn ep_fifo_size_in(&self) -> u16 {
        (0..self.endpoint_count())
            .filter_map(|i| self.ep_alloc_get(Direction::In, i))
            .map(|ep| ep.fifo_size_words)
            .sum()
    }

    pub(crate) fn ep_fifo_size_out(&self) -> u16 {
        (0..self.endpoint_count())
            .filter_map(|i| self.ep_alloc_get(Direction::Out, i))
            .map(|ep| ep.fifo_size_words)
            .sum()
    }

    pub(crate) fn ep_irq_mask_in(&self) -> u16 {
        (0..self.endpoint_count()).fold(0, |mask, i| {
            if self.ep_alloc_get(Direction::In, i).is_some() {
                mask | (1 << i)
            } else {
                mask
            }
        })
    }

    pub(crate) fn ep_irq_mask_out(&self) -> u16 {
        (0..self.endpoint_count()).fold(0, |mask, i| {
            if self.ep_alloc_get(Direction::Out, i).is_some() {
                mask | (1 << i)
            } else {
                mask
            }
        })
    }

    /// # Safety
    ///
    /// Call only from [`Driver::alloc_endpoint`](crate::Driver::alloc_endpoint) before [`embassy_usb_driver::Driver::start`].
    pub(crate) unsafe fn alloc_slot_write(&self, dir: Direction, index: usize, data: EndpointData) {
        match dir {
            Direction::In => *self.ep_states[index].in_alloc.get() = Some(data),
            Direction::Out => *self.ep_states[index].out_alloc.get() = Some(data),
        }
    }
}

/// Storage object for USB OTG driver state.
pub struct StateStorage<const EP_COUNT: usize> {
    cp_state: ControlPipeSetupState,
    ep_states: [EpState; EP_COUNT],
    bus_waker: AtomicWaker,
}

impl<const EP_COUNT: usize> StateStorage<EP_COUNT> {
    /// Create a new StateStorage.
    pub const fn new() -> Self {
        Self {
            cp_state: ControlPipeSetupState {
                setup_data: [const { AtomicU32::new(0) }; 2],
                setup_ready: AtomicBool::new(false),
            },
            ep_states: [const {
                EpState {
                    in_waker: AtomicWaker::new(),
                    out_waker: AtomicWaker::new(),
                    out_size: AtomicU16::new(EP_OUT_BUFFER_EMPTY),
                    in_alloc: UnsafeCell::new(None),
                    out_alloc: UnsafeCell::new(None),
                }
            }; EP_COUNT],
            bus_waker: AtomicWaker::new(),
        }
    }

    /// Borrow this [`StateStorage`] as a [`State`] for [`OtgInstance`] and the Synopsys [`Driver`](crate::Driver).
    pub fn as_state(&self) -> State<'_> {
        State {
            cp_state: &self.cp_state,
            ep_states: self.ep_states.as_slice(),
            bus_waker: &self.bus_waker,
        }
    }
}

/// USB driver config.
#[non_exhaustive]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Config {
    /// Enable VBUS detection.
    ///
    /// The USB spec requires USB devices monitor for USB cable plug/unplug and react accordingly.
    /// This is done by checking whether there is 5V on the VBUS pin or not.
    ///
    /// If your device is bus-powered (powers itself from the USB host via VBUS), then this is optional.
    /// (If there's no power in VBUS your device would be off anyway, so it's fine to always assume
    /// there's power in VBUS, i.e. the USB cable is always plugged in.)
    ///
    /// If your device is self-powered (i.e. it gets power from a source other than the USB cable, and
    /// therefore can stay powered through USB cable plug/unplug) then you MUST set this to true.
    ///
    /// If you set this to true, you must connect VBUS to PA9 for FS, PB13 for HS, possibly with a
    /// voltage divider. See ST application note AN4879 and the reference manual for more details.
    pub vbus_detection: bool,

    /// Enable transceiver delay.
    ///
    /// Some ULPI PHYs like the Microchip USB334x series require a delay between the ULPI register write that initiates
    /// the HS Chirp and the subsequent transmit command, otherwise the HS Chirp does not get executed and the deivce
    /// enumerates in FS mode. Some USB Link IP like those in the STM32H7 series support adding this delay to work with
    /// the affected PHYs.
    pub xcvrdly: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            vbus_detection: false,
            xcvrdly: false,
        }
    }
}

/// USB OTG driver.
pub struct Driver<'d> {
    config: Config,
    /// debug-mate-fw patch: what is left of the IN endpoints' DMA bounce buffers.
    dma_buffer: &'d mut [u8],
    instance: OtgInstance<'d>,
}

impl<'d> Driver<'d> {
    /// Initializes the USB OTG peripheral.
    ///
    /// # Arguments
    ///
    /// * `ep_out_buffer` - debug-mate-fw patch: the IN endpoints' DMA bounce buffers, in internal
    /// RAM (the core's DMA reaches neither flash nor PSRAM). Each IN endpoint takes its max packet
    /// size, or [`IN_XFER_BYTES`] for it if larger, rounded up to words, plus up to three bytes of
    /// alignment. Endpoint allocation will fail if it is too small. (The OUT endpoints' DMA
    /// targets are the driver's own: EP0's buffer and the OUT rings.)
    /// * `instance` - The USB OTG peripheral instance and its configuration.
    /// * `config` - The USB driver configuration.
    pub fn new(ep_out_buffer: &'d mut [u8], instance: OtgInstance<'d>, config: Config) -> Self {
        Self {
            config,
            dma_buffer: ep_out_buffer,
            instance,
        }
    }

    /// Returns the total amount of words (u32) allocated in dedicated FIFO.
    fn allocated_fifo_words(&self) -> u16 {
        let st = self.instance.state;
        self.instance.extra_rx_fifo_words + st.ep_fifo_size_out() + st.ep_fifo_size_in()
    }

    /// debug-mate-fw patch: takes `len` bytes, word-aligned, from the DMA buffer.
    fn take_dma(&mut self, len: usize) -> Option<&'d mut [u8]> {
        let buf = core::mem::take(&mut self.dma_buffer);
        let pad = buf.as_ptr().align_offset(4);
        if pad + len > buf.len() {
            self.dma_buffer = buf;
            return None;
        }
        let (taken, rest) = buf[pad..].split_at_mut(len);
        self.dma_buffer = rest;
        Some(taken)
    }

    /// Creates an [`Endpoint`] with the given parameters.
    fn alloc_endpoint<D: Dir>(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Endpoint<'d, D>, EndpointAllocError> {
        trace!(
            "allocating type={:?} mps={:?} interval_ms={}, dir={:?}",
            ep_type,
            max_packet_size,
            interval_ms,
            D::dir()
        );

        let dir = D::dir();
        let st = self.instance.state;
        let endpoint_count = st.endpoint_count();

        // Find endpoint slot
        let index = if let Some(addr) = ep_addr {
            // Use the specified endpoint address
            let requested_index = addr.index();
            if requested_index >= endpoint_count {
                return Err(EndpointAllocError);
            }
            if requested_index == 0 && ep_type != EndpointType::Control {
                return Err(EndpointAllocError); // EP0 is reserved for control
            }
            if st.ep_alloc_get(dir, requested_index).is_some() {
                return Err(EndpointAllocError); // Already allocated
            }
            requested_index
        } else {
            // Find any free endpoint slot
            let found = (0..endpoint_count).find(|&i| {
                if i == 0 && ep_type != EndpointType::Control {
                    // reserved for control pipe
                    false
                } else {
                    st.ep_alloc_get(dir, i).is_none()
                }
            });
            match found {
                Some(i) => i,
                None => {
                    error!("No free endpoints available");
                    return Err(EndpointAllocError);
                }
            }
        };

        let fifo_size_words = match D::dir() {
            Direction::Out => (max_packet_size + 3) / 4,
            // INEPTXFD requires minimum size of 16 words
            // debug-mate-fw patch: or the firmware's size for this IN endpoint (IN_FIFO_WORDS)
            Direction::In => u16::max(
                u16::max((max_packet_size + 3) / 4, 16),
                IN_FIFO_WORDS.get(index).map_or(0, |w| w.load(Ordering::Relaxed)),
            ),
        };

        if fifo_size_words + self.allocated_fifo_words() > self.instance.fifo_top_words() {
            error!("Not enough FIFO capacity");
            return Err(EndpointAllocError);
        }

        // debug-mate-fw patch: the DMA buffers. An OUT endpoint other than EP0 receives into its
        // ring (packets of up to `RING_SLOT`); an IN endpoint sends from its bounce buffer.
        let bounce: &'d mut [u8] = match D::dir() {
            Direction::Out => {
                let max = if index == 0 { 64 } else { RING_SLOT };
                if usize::from(max_packet_size) > max || (index != 0 && index >= RING_EPS) {
                    error!("OUT endpoint not supported in DMA mode");
                    return Err(EndpointAllocError);
                }
                &mut []
            }
            Direction::In => {
                let want = if index == 0 {
                    0
                } else {
                    IN_XFER_BYTES.get(index).map_or(0, |b| b.load(Ordering::Relaxed))
                };
                let len = usize::from(u16::max(want, max_packet_size)).next_multiple_of(4);
                match self.take_dma(len) {
                    Some(b) => b,
                    None => {
                        error!("Not enough endpoint DMA buffer capacity");
                        return Err(EndpointAllocError);
                    }
                }
            }
        };

        unsafe {
            st.alloc_slot_write(
                dir,
                index,
                EndpointData {
                    ep_type,
                    max_packet_size,
                    fifo_size_words,
                },
            );
        };

        trace!("  index={}", index);

        let ep_state = &self.instance.state.ep_states[index];

        Ok(Endpoint {
            _phantom: PhantomData,
            regs: self.instance.regs,
            state: ep_state,
            bounce,
            info: EndpointInfo {
                addr: EndpointAddress::from_parts(index, D::dir()),
                ep_type,
                max_packet_size,
                interval_ms,
            },
        })
    }
}

impl<'d> embassy_usb_driver::Driver<'d> for Driver<'d> {
    type EndpointOut = Endpoint<'d, Out>;
    type EndpointIn = Endpoint<'d, In>;
    type ControlPipe = ControlPipe<'d>;
    type Bus = Bus<'d>;

    fn alloc_endpoint_in(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointIn, EndpointAllocError> {
        self.alloc_endpoint(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn alloc_endpoint_out(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointOut, EndpointAllocError> {
        self.alloc_endpoint(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn start(mut self, control_max_packet_size: u16) -> (Self::Bus, Self::ControlPipe) {
        let ep_out = self
            .alloc_endpoint(EndpointType::Control, None, control_max_packet_size, 0)
            .unwrap();
        let ep_in = self
            .alloc_endpoint(EndpointType::Control, None, control_max_packet_size, 0)
            .unwrap();
        assert_eq!(ep_out.info.addr.index(), 0);
        assert_eq!(ep_in.info.addr.index(), 0);

        trace!("start");

        let regs = self.instance.regs;
        let setup_state = self.instance.state.cp_state;
        (
            Bus {
                config: self.config,
                inited: false,
                instance: self.instance,
            },
            ControlPipe {
                max_packet_size: control_max_packet_size,
                setup_state,
                ep_out,
                ep_in,
                regs,
            },
        )
    }
}

/// USB bus.
pub struct Bus<'d> {
    config: Config,
    instance: OtgInstance<'d>,
    inited: bool,
}

impl<'d> Bus<'d> {
    fn restore_irqs(&mut self) {
        self.instance.regs.gintmsk().write(|w| {
            w.set_usbrst(true);
            w.set_enumdnem(true);
            w.set_usbsuspm(true);
            w.set_wuim(true);
            w.set_iepint(true);
            w.set_oepint(true);
            // debug-mate-fw patch: no RXFLVL — in DMA mode the core empties the RX FIFO itself
            w.set_srqim(true);
            w.set_otgint(true);
        });
    }

    /// Returns the PHY type.
    pub fn phy_type(&self) -> PhyType {
        self.instance.phy_type
    }

    /// Applies a DWC2 core soft reset.
    pub fn core_soft_reset(&mut self) {
        let r = self.instance.regs;

        // Wait for AHB idle
        while !r.grstctl().read().ahbidl() {}

        r.grstctl().write(|w| {
            w.set_csrst(true);
        });

        // Wait until the reset done
        loop {
            let grstctl = r.grstctl().read();
            if !grstctl.csrst() || grstctl.csrstdone() {
                break;
            }
        }

        // On synchronous-reset cores, CSRSTDONE is W1C. Preserve it in the writeback so it gets cleared.
        r.grstctl().modify(|w| {
            w.set_csrst(false);
        });
    }

    /// Configures the PHY as a device.
    pub fn configure_as_device(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        // Read PHY data width from GHWCFG4:
        // 0 = 8-bit only, 1 = 16-bit only, 2 = software selectable (default to 8-bit)
        let hw_width = r.hwcfg4().read().utmi_phy_data_width();
        r.gusbcfg().write(|w| {
            // Force device mode
            w.set_fdmod(true);

            match phy_type {
                PhyType::InternalFullSpeed => {
                    // Select embedded FS PHY
                    w.set_physel(true);
                    w.set_ulpi_utmi_sel(false);
                    w.set_phyif(false);
                }
                PhyType::InternalHighSpeed => {
                    // Select UTMI+ PHY, determine data width from hardware
                    w.set_physel(false);
                    w.set_ulpi_utmi_sel(false);
                    w.set_phyif(hw_width == 1);
                    // Disable ULPI-specific settings
                    w.set_ulpievbusd(false);
                    w.set_ulpievbusi(false);
                    w.set_ulpifsls(false);
                    w.set_ulpicsm(false);
                }
                PhyType::ExternalFullSpeed | PhyType::ExternalHighSpeed => {
                    // Select ULPI external PHY, single data rate
                    w.set_physel(false);
                    w.set_ulpi_utmi_sel(true);
                    w.set_phyif(false);
                    w.set_ddr_sel(false);
                    // Disable external VBUS source
                    w.set_ulpievbusd(false);
                    w.set_ulpievbusi(false);
                    // Disable ULPI FS/LS mode
                    w.set_ulpifsls(false);
                    w.set_ulpicsm(false);
                }
            }
        });

        // Wait for device mode ready
        while r.gintsts().read().cmod() {}
    }

    /// Applies configuration specific to
    /// Core ID 0x0000_1100 and 0x0000_1200
    pub fn config_v1(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;
        assert!(phy_type != PhyType::InternalHighSpeed);

        r.gccfg_v1().modify(|w| {
            // Enable internal full-speed PHY, logic is inverted
            w.set_pwrdwn(phy_type.internal());
        });

        // F429-like chips have the GCCFG.NOVBUSSENS bit
        r.gccfg_v1().modify(|w| {
            w.set_novbussens(!self.config.vbus_detection);
            w.set_vbusasen(false);
            w.set_vbusbsen(self.config.vbus_detection);
            w.set_sofouten(false);
        });
    }

    /// Applies configuration specific to
    /// Core ID 0x0000_2000, 0x0000_2100, 0x0000_2300, 0x0000_3000 and 0x0000_3100
    pub fn config_v2v3(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        // F446-like chips have the GCCFG.VBDEN bit with the opposite meaning
        r.gccfg_v2().modify(|w| {
            // Enable internal full-speed PHY, logic is inverted
            w.set_pwrdwn(phy_type.internal() && !phy_type.high_speed());
            w.set_phyhsen(phy_type.internal() && phy_type.high_speed());
        });

        r.gccfg_v2().modify(|w| {
            w.set_vbden(self.config.vbus_detection);
        });

        // Force B-peripheral session
        r.gotgctl().modify(|w| {
            w.set_bvaloen(!self.config.vbus_detection);
            w.set_bvaloval(true);
        });
    }

    /// Applies configuration specific to
    /// Core ID 0x0000_5000
    pub fn config_v5(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        if phy_type == PhyType::InternalHighSpeed {
            r.gccfg_v3().modify(|w| {
                w.set_vbvaloven(!self.config.vbus_detection);
                w.set_vbvaloval(!self.config.vbus_detection);
                w.set_vbden(self.config.vbus_detection);
            });
        } else {
            r.gotgctl().modify(|w| {
                w.set_bvaloen(!self.config.vbus_detection);
                w.set_bvaloval(!self.config.vbus_detection);
            });
            r.gccfg_v3().modify(|w| {
                w.set_vbden(self.config.vbus_detection);
            });
        }
    }

    fn init(&mut self) {
        let r = self.instance.regs;
        let phy_type = self.instance.phy_type;

        // Soft disconnect.
        r.dctl().write(|w| w.set_sdis(true));

        // Set speed.
        r.dcfg().write(|w| {
            w.set_pfivl(vals::Pfivl::FRAME_INTERVAL_80);
            w.set_dspd(phy_type.to_dspd());
            if self.config.xcvrdly {
                w.set_xcvrdly(true);
            }
            // as TinyUSB: a non-ZLP in a control status stage is answered with a STALL and dropped
            // instead of landing in the RX FIFO
            w.set_nzlsohsk(true);
        });
        // as TinyUSB's `dwc2_core_init`: the maximum PHY timeout calibration
        r.gusbcfg().modify(|w| w.set_tocal(7));

        // Unmask transfer complete EP interrupt
        r.diepmsk().write(|w| {
            w.set_xfrcm(true);
        });

        // Unmask SETUP received EP interrupt
        r.doepmsk().write(|w| {
            w.set_stupm(true);
            // debug-mate-fw patch: transfer complete, the OUT rings are armed again from it (with
            // only STUP unmasked, a packet `read` took while the endpoint was still enabled left
            // it disabled with an empty ring: NAKs for good — CMSIS-DAP stopped mid-dump on HW)
            w.set_xfrcm(true);
        });

        // Unmask and clear core interrupts
        self.restore_irqs();
        r.gintsts().write_value(regs::Gintsts(0xFFFF_FFFF));

        // debug-mate-fw patch: buffer DMA mode (as TinyUSB's `dwc2_core_init` / `dfifo_device_init`).
        // The DMA address registers live at the top of the FIFO RAM (EPINFOBASE), which has to be
        // set before DMAEN.
        let top = self.instance.fifo_top_words();
        r.gdfifocfg().write_value((u32::from(top) << 16) | u32::from(top));

        // Unmask global interrupt
        r.gahbcfg().write(|w| {
            w.set_gint(true); // unmask global interrupt
            w.set_dmaen(true);
            w.set_hbstlen(0b0011); // INCR4 bursts
        });

        // Connect
        r.dctl().write(|w| w.set_sdis(false));
    }

    fn init_fifo(&mut self) {
        trace!("init_fifo");

        let regs = self.instance.regs;
        // ERRATA NOTE: Don't interrupt FIFOs being written to. The interrupt
        // handler COULD interrupt us here and do FIFO operations, so ensure
        // the interrupt does not occur.
        critical_section::with(|_| {
            // Configure RX fifo size. All endpoints share the same FIFO area.
            let st = self.instance.state;
            let rx_fifo_size_words = self.instance.extra_rx_fifo_words + st.ep_fifo_size_out();
            trace!("configuring rx fifo size={}", rx_fifo_size_words);

            regs.grxfsiz().modify(|w| w.set_rxfd(rx_fifo_size_words));

            // Configure TX (USB in direction) fifo size for each endpoint
            let mut fifo_top = rx_fifo_size_words;
            for i in 0..st.endpoint_count() {
                if let Some(ep) = st.ep_alloc_get(Direction::In, i) {
                    trace!(
                        "configuring tx fifo ep={}, offset={}, size={}",
                        i, fifo_top, ep.fifo_size_words
                    );

                    let dieptxf = if i == 0 { regs.dieptxf0() } else { regs.dieptxf(i - 1) };

                    dieptxf.write(|w| {
                        w.set_fd(ep.fifo_size_words);
                        w.set_sa(fifo_top);
                    });

                    fifo_top += ep.fifo_size_words;
                }
            }

            assert!(
                fifo_top <= self.instance.fifo_top_words(),
                "FIFO allocations exceeded maximum capacity"
            );
            // debug-mate-fw patch: the DMA address registers above the FIFOs
            let top = self.instance.fifo_top_words();
            regs.gdfifocfg().write_value((u32::from(top) << 16) | u32::from(top));

            // Flush fifos, separately
            regs.grstctl().write(|w| {
                w.set_txfflsh(true);
                w.set_txfnum(0x10);
            });
            while regs.grstctl().read().txfflsh() {}
            regs.grstctl().write(|w| {
                w.set_rxfflsh(true);
            });
            while regs.grstctl().read().rxfflsh() {}
        });
    }

    fn configure_endpoints(&mut self) {
        trace!("configure_endpoints");

        let regs = self.instance.regs;
        let st = self.instance.state;

        // Configure IN endpoints
        for index in 0..st.endpoint_count() {
            if let Some(ep) = st.ep_alloc_get(Direction::In, index) {
                critical_section::with(|_| {
                    regs.diepctl(index).write(|w| {
                        if index == 0 {
                            w.set_mpsiz(ep0_mpsiz(ep.max_packet_size));
                        } else {
                            w.set_mpsiz(ep.max_packet_size);
                            w.set_eptyp(to_eptyp(ep.ep_type));
                            w.set_sd0pid_sevnfrm(true);
                            w.set_txfnum(index as _);
                            w.set_snak(true);
                        }
                    });
                });
            }
        }

        // Configure OUT endpoints
        for index in 0..st.endpoint_count() {
            if let Some(ep) = st.ep_alloc_get(Direction::Out, index) {
                critical_section::with(|_| {
                    regs.doepctl(index).write(|w| {
                        if index == 0 {
                            w.set_mpsiz(ep0_mpsiz(ep.max_packet_size));
                        } else {
                            w.set_mpsiz(ep.max_packet_size);
                            w.set_eptyp(to_eptyp(ep.ep_type));
                            w.set_sd0pid_sevnfrm(true);
                        }
                    });

                    if index != 0 && index < RING_EPS {
                        OUT_RINGS[index].reset(ep.max_packet_size); // debug-mate-fw patch
                    }

                    if index == 0 {
                        // debug-mate-fw patch: EP0 OUT waits for SETUPs (DMA into the SETUP area)
                        EP0_ARMED.store(false, Ordering::Release);
                        st.ep_states[0].out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);
                        ep0_setup_prepare(regs, true);
                    }
                });
            }
        }

        // Enable IRQs for allocated endpoints
        regs.daintmsk().modify(|w| {
            w.set_iepm(st.ep_irq_mask_in());
            w.set_oepm(st.ep_irq_mask_out());
        });
    }

    fn disable_all_endpoints(&mut self) {
        let st = self.instance.state;
        for i in 0..st.endpoint_count() {
            self.endpoint_set_enabled(EndpointAddress::from_parts(i, Direction::In), false);
            self.endpoint_set_enabled(EndpointAddress::from_parts(i, Direction::Out), false);
        }
    }

    /// Initialize the device core once before polling for events.
    pub fn init_device(&mut self) {
        if !self.inited {
            self.init();
            self.inited = true;
        }
    }

    /// Deinitialize the device
    pub fn deinit_device(&mut self) {
        if self.inited {
            self.inited = false;
        }
    }
}

impl<'d> embassy_usb_driver::Bus for Bus<'d> {
    async fn poll(&mut self) -> Event {
        poll_fn(move |cx| {
            if !self.inited {
                self.init_device();
                // If no vbus detection, just return a single PowerDetected event at startup.
                if !self.config.vbus_detection {
                    return Poll::Ready(Event::PowerDetected);
                }
            }

            let regs = self.instance.regs;
            self.instance.state.bus_waker.register(cx.waker());

            let ints = regs.gintsts().read();

            if ints.srqint() {
                trace!("vbus detected");

                regs.gintsts().write(|w| w.set_srqint(true)); // clear
                self.restore_irqs();

                if self.config.vbus_detection {
                    return Poll::Ready(Event::PowerDetected);
                }
            }

            if ints.otgint() {
                let otgints = regs.gotgint().read();
                regs.gotgint().write_value(otgints); // clear all
                self.restore_irqs();

                if otgints.sedet() {
                    trace!("vbus removed");
                    if self.config.vbus_detection {
                        self.disable_all_endpoints();
                        return Poll::Ready(Event::PowerRemoved);
                    }
                }
            }

            if ints.usbrst() {
                trace!("reset");

                self.init_fifo();
                self.configure_endpoints();

                // Reset address
                critical_section::with(|_| {
                    regs.dcfg().modify(|w| {
                        w.set_dad(0);
                    });
                });

                regs.gintsts().write(|w| w.set_usbrst(true)); // clear
                self.restore_irqs();
            }

            if ints.enumdne() {
                trace!("enumdne");

                let speed = regs.dsts().read().enumspd();
                let trdt = (self.instance.calculate_trdt_fn)(speed);
                trace!("  speed={} trdt={}", speed.to_bits(), trdt);
                regs.gusbcfg().modify(|w| w.set_trdt(trdt));

                regs.gintsts().write(|w| w.set_enumdne(true)); // clear
                self.restore_irqs();

                return Poll::Ready(Event::Reset);
            }

            if ints.usbsusp() {
                trace!("suspend");
                regs.gintsts().write(|w| w.set_usbsusp(true)); // clear
                self.restore_irqs();
                return Poll::Ready(Event::Suspend);
            }

            if ints.wkupint() {
                trace!("resume");
                regs.gintsts().write(|w| w.set_wkupint(true)); // clear
                self.restore_irqs();
                return Poll::Ready(Event::Resume);
            }

            Poll::Pending
        })
        .await
    }

    fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        trace!("endpoint_set_stalled ep={:?} en={}", ep_addr, stalled);

        let regs = self.instance.regs;
        let st = &self.instance.state;

        assert!(
            ep_addr.index() < st.endpoint_count(),
            "endpoint_set_stalled index {} out of range",
            ep_addr.index()
        );

        match ep_addr.direction() {
            Direction::Out => {
                critical_section::with(|_| {
                    regs.doepctl(ep_addr.index()).modify(|w| {
                        w.set_stall(stalled);
                    });
                });

                st.ep_states[ep_addr.index()].out_waker.wake();
            }
            Direction::In => {
                critical_section::with(|_| {
                    regs.diepctl(ep_addr.index()).modify(|w| {
                        w.set_stall(stalled);
                    });
                });

                st.ep_states[ep_addr.index()].in_waker.wake();
            }
        }
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        assert!(
            ep_addr.index() < self.instance.state.endpoint_count(),
            "endpoint_is_stalled index {} out of range",
            ep_addr.index()
        );

        let regs = self.instance.regs;
        match ep_addr.direction() {
            Direction::Out => regs.doepctl(ep_addr.index()).read().stall(),
            Direction::In => regs.diepctl(ep_addr.index()).read().stall(),
        }
    }

    fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        trace!("endpoint_set_enabled ep={:?} en={}", ep_addr, enabled);

        assert!(
            ep_addr.index() < self.instance.state.endpoint_count(),
            "endpoint_set_enabled index {} out of range",
            ep_addr.index()
        );

        let regs = self.instance.regs;
        let st = self.instance.state;
        match ep_addr.direction() {
            Direction::Out => {
                critical_section::with(|_| {
                    // cancel transfer if active
                    if !enabled && regs.doepctl(ep_addr.index()).read().epena() {
                        regs.doepctl(ep_addr.index()).modify(|w| {
                            w.set_snak(true);
                            w.set_epdis(true);
                        })
                    }

                    regs.doepctl(ep_addr.index()).modify(|w| {
                        w.set_usbaep(enabled);
                    });

                    // When re-enabling a non-EP0 OUT endpoint, prime it to receive a packet.
                    // Without this, the endpoint stays idle after reconnect and silently drops data.
                    if enabled && ep_addr.index() != 0 {
                        if let Some(ep) = st.ep_alloc_get(Direction::Out, ep_addr.index()) {
                            let i = ep_addr.index();
                            if i < RING_EPS {
                                OUT_RINGS[i].reset(ep.max_packet_size); // debug-mate-fw patch
                            }
                            if let Some(ring) = out_ring(i) {
                                ring_arm(regs, i, ring);
                            }
                        }
                    }
                });

                // Wake `Endpoint::wait_enabled()`
                st.ep_states[ep_addr.index()].out_waker.wake();
            }
            Direction::In => {
                critical_section::with(|_| {
                    // cancel transfer if active
                    if !enabled && regs.diepctl(ep_addr.index()).read().epena() {
                        regs.diepctl(ep_addr.index()).modify(|w| {
                            w.set_snak(true); // set NAK
                            w.set_epdis(true);
                        })
                    }

                    regs.diepctl(ep_addr.index()).modify(|w| {
                        w.set_usbaep(enabled);
                        // Set NAK on enable so the endpoint NAKs IN tokens until the
                        // application queues a transfer. Clearing NAK prematurely causes
                        // the host to see unexpected empty packets.
                        if enabled {
                            w.set_snak(true);
                        }
                    });

                    // Flush tx fifo
                    regs.grstctl().write(|w| {
                        w.set_txfflsh(true);
                        w.set_txfnum(ep_addr.index() as _);
                    });
                    loop {
                        let x = regs.grstctl().read();
                        if !x.txfflsh() {
                            break;
                        }
                    }
                });

                // Wake `Endpoint::wait_enabled()`
                st.ep_states[ep_addr.index()].in_waker.wake();
            }
        }
    }

    async fn enable(&mut self) {
        trace!("enable");
        // TODO: enable the peripheral once enable/disable semantics are cleared up in embassy-usb
    }

    async fn disable(&mut self) {
        trace!("disable");

        // TODO: disable the peripheral once enable/disable semantics are cleared up in embassy-usb
        //Bus::disable(self);
    }

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        let r = self.instance.regs;

        // Re-enable PHY clock gated during suspend.
        // See RM0368 §22.8 "OTG low-power modes" (STPPCLK / GATEHCLK).
        r.pcgcctl().modify(|w| {
            w.set_stppclk(false);
            // GATEHCLK is only present on HS cores.
            if self.instance.phy_type.high_speed() {
                w.set_gatehclk(false);
            }
        });

        // Assert resume K-state on D+/D-.
        // USB 2.0 spec §7.1.7.7: TDRSMUP requires 1–15 ms of resume signaling.
        r.dctl().modify(|w| w.set_rwusig(true));
        embassy_time::Timer::after_millis(10).await;
        r.dctl().modify(|w| w.set_rwusig(false));

        Ok(())
    }
}

/// USB endpoint direction.
trait Dir {
    /// Returns the direction value.
    fn dir() -> Direction;
}

/// Marker type for the "IN" direction.
pub enum In {}
impl Dir for In {
    fn dir() -> Direction {
        Direction::In
    }
}

/// Marker type for the "OUT" direction.
pub enum Out {}
impl Dir for Out {
    fn dir() -> Direction {
        Direction::Out
    }
}

/// USB endpoint.
pub struct Endpoint<'d, D> {
    _phantom: PhantomData<D>,
    regs: Otg,
    info: EndpointInfo,
    state: &'d EpState,
    /// debug-mate-fw patch: an IN endpoint's DMA bounce buffer (word-aligned, internal RAM).
    bounce: &'d mut [u8],
}

impl<'d> embassy_usb_driver::Endpoint for Endpoint<'d, In> {
    fn info(&self) -> &EndpointInfo {
        &self.info
    }

    async fn wait_enabled(&mut self) {
        poll_fn(|cx| {
            let ep_index = self.info.addr.index();

            self.state.in_waker.register(cx.waker());

            if self.regs.diepctl(ep_index).read().usbaep() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

impl<'d> embassy_usb_driver::Endpoint for Endpoint<'d, Out> {
    fn info(&self) -> &EndpointInfo {
        &self.info
    }

    async fn wait_enabled(&mut self) {
        poll_fn(|cx| {
            let ep_index = self.info.addr.index();

            self.state.out_waker.register(cx.waker());

            if self.regs.doepctl(ep_index).read().usbaep() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

impl<'d> Endpoint<'d, Out> {
    /// debug-mate-fw patch: one EP0 OUT packet (a control data or status stage) by DMA; `more`:
    /// further data packets of the same stage follow.
    async fn ep0_read(&mut self, buf: &mut [u8], more: bool) -> Result<usize, EndpointError> {
        ep0_out_arm(self.regs, self.state, self.info.max_packet_size, more);
        poll_fn(|cx| {
            self.state.out_waker.register(cx.waker());
            let len = self.state.out_size.load(Ordering::Acquire);
            if len == EP_OUT_BUFFER_EMPTY {
                return Poll::Pending;
            }
            self.state.out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);
            let len = usize::from(len);
            if len > buf.len() {
                return Poll::Ready(Err(EndpointError::BufferOverflow));
            }
            // SAFETY: the packet's DMA is done (XFRC), EP0 OUT is not armed for data again before
            // this returns; `EP0_DATA + len` is inside the buffer (len <= 64)
            unsafe {
                let src = EP0_DMA.0.get().cast::<u8>().add(EP0_DATA);
                core::ptr::copy_nonoverlapping(src, buf.as_mut_ptr(), len);
            }
            trace!("read ep={:?} done len={}", self.info.addr, len);
            Poll::Ready(Ok(len))
        })
        .await
    }
}

impl<'d> embassy_usb_driver::EndpointOut for Endpoint<'d, Out> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        trace!("read start len={}", buf.len());

        let index = self.info.addr.index();
        if index == 0 {
            return self.ep0_read(buf, false).await;
        }
        poll_fn(|cx| {
            self.state.out_waker.register(cx.waker());

            let doepctl = self.regs.doepctl(index).read();
            trace!("read ep={:?}: doepctl {:08x}", self.info.addr, doepctl.0,);
            if !doepctl.usbaep() {
                trace!("read ep={:?} error disabled", self.info.addr);
                return Poll::Ready(Err(EndpointError::Disabled));
            }

            // debug-mate-fw patch: from the ring (every OUT endpoint other than EP0 has one)
            let Some(ring) = out_ring(index) else {
                return Poll::Ready(Err(EndpointError::Disabled));
            };
            let head = ring.head.load(Ordering::Relaxed);
            if head == ring.tail.load(Ordering::Acquire) {
                // nothing yet: make sure the endpoint takes packets (it stops on a full ring)
                critical_section::with(|_| ring_arm(self.regs, index, ring));
                return Poll::Pending;
            }
            let slot = head as usize % RING;
            let len = usize::from(ring.len[slot].load(Ordering::Relaxed));
            if len > buf.len() {
                return Poll::Ready(Err(EndpointError::BufferOverflow));
            }
            // SAFETY: published by the interrupt (tail past it), not reused before `head` moves
            let slots = unsafe { &*ring.buf.get() };
            buf[..len].copy_from_slice(&slots.0[slot][..len]);
            ring.head.store(head.wrapping_add(1), Ordering::Release);
            critical_section::with(|_| ring_arm(self.regs, index, ring));
            Poll::Ready(Ok(len))
        })
        .await
    }
}

/// debug-mate-fw patch: spins until `f` (bounded: an endpoint that never answers is not worth a
/// hang).
fn wait_for(f: impl Fn() -> bool) -> bool {
    for _ in 0..100_000 {
        if f() {
            return true;
        }
    }
    false
}

impl<'d> embassy_usb_driver::EndpointIn for Endpoint<'d, In> {
    /// debug-mate-fw patch: by DMA from the endpoint's bounce buffer. `buf` goes out as one
    /// transfer of several packets if it fits the bounce buffer, else in transfers of as many
    /// packets as fit; each starts once the previous one is done. The last one is left running:
    /// its data is the driver's (the bounce buffer), so dropping the next `write` while it waits
    /// for it leaves nothing half sent, and the caller can fill its buffer meanwhile. 0.4.0 sent
    /// one packet per transfer; behind a USB 2.0 hub the host then often took the next one only in
    /// the next frame (~64 KB/s for the UART bridge's 5 Mbaud stream).
    async fn write(&mut self, buf: &[u8]) -> Result<(), EndpointError> {
        trace!("write ep={:?} data={:?}", self.info.addr, Bytes(buf));

        let index = self.info.addr.index();
        let mps = usize::from(self.info.max_packet_size).max(1);
        // whole packets per transfer (the bounce buffer holds at least one)
        let chunk_max = (self.bounce.len() / mps).max(1) * mps;
        let mut rest = buf;
        loop {
            let n = rest.len().min(chunk_max);
            // Wait for the previous transfer to complete and check if endpoint is disabled
            poll_fn(|cx| {
                self.state.in_waker.register(cx.waker());

                let diepctl = self.regs.diepctl(index).read();
                if !diepctl.usbaep() {
                    trace!("write ep={:?} wait for prev: error disabled", self.info.addr);
                    Poll::Ready(Err(EndpointError::Disabled))
                } else if !diepctl.epena() {
                    Poll::Ready(Ok(()))
                } else {
                    Poll::Pending
                }
            })
            .await?;

            self.bounce[..n].copy_from_slice(&rest[..n]);
            let pktcnt = n.div_ceil(mps).max(1);
            let addr = self.bounce.as_ptr() as u32;
            critical_section::with(|_| {
                // Setup transfer size
                self.regs.dieptsiz(index).write(|w| {
                    w.set_mcnt(1);
                    w.set_pktcnt(pktcnt as _);
                    w.set_xfrsiz(n as _);
                });

                if self.info.ep_type == EndpointType::Isochronous {
                    // Isochronous endpoints must set the correct even/odd frame bit to
                    // correspond with the next frame's number.
                    let frame_number = self.regs.dsts().read().fnsof();
                    let frame_is_odd = frame_number & 0x01 == 1;

                    self.regs.diepctl(index).modify(|r| {
                        if frame_is_odd {
                            r.set_sd0pid_sevnfrm(true);
                        } else {
                            r.set_soddfrm_sd1pid(true);
                        }
                    });
                }

                self.regs.diepdma(index).write_value(addr);
                // Enable endpoint
                self.regs.diepctl(index).modify(|w| {
                    w.set_cnak(true);
                    w.set_epena(true);
                });
            });
            rest = &rest[n..];
            if rest.is_empty() {
                break;
            }
        }

        trace!("write done ep={:?}", self.info.addr);

        Ok(())
    }
}

/// debug-mate-fw patch: the largest single transfer (bytes) of IN endpoint `index`, if larger than
/// one packet — its DMA bounce buffer, taken from the driver's buffer; set before the driver
/// allocates the endpoints. A longer `write` goes out in several transfers.
pub static IN_XFER_BYTES: [AtomicU16; 8] = [const { AtomicU16::new(0) }; 8];

/// debug-mate-fw patch: the TX FIFO size (words) of IN endpoint `index`, if larger than one packet
/// — set before the driver allocates the endpoints. The core's DMA keeps a FIFO of several packets
/// filled ahead of the host's IN tokens.
pub static IN_FIFO_WORDS: [AtomicU16; 8] = [const { AtomicU16::new(0) }; 8];

/// debug-mate-fw patch: control-pipe progress for the firmware's USB stall watch —
/// `[SETUPs received (interrupt), SETUPs taken (control pipe), the pipe's current wait, bus events]`.
/// Waits: 0 none, 1 setup, 2 data_out, 3 data_in, 4 status, 5 accept.
pub static CONTROL_DEBUG: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];

/// debug-mate-fw patch: SETUPs kept in [`SETUP_LOG`].
pub const SETUP_LOG_LEN: usize = 4;
/// debug-mate-fw patch: the last [`SETUP_LOG_LEN`] SETUP packets as received (two words each, in
/// the order of [`SETUP_LOG_N`] modulo the length): which request a stalled pipe was in.
pub static SETUP_LOG: [AtomicU32; 2 * SETUP_LOG_LEN] = [const { AtomicU32::new(0) }; 2 * SETUP_LOG_LEN];
/// debug-mate-fw patch: SETUPs logged so far.
pub static SETUP_LOG_N: AtomicU32 = AtomicU32::new(0);

fn phase(p: u32) {
    CONTROL_DEBUG[2].store(p, Ordering::Relaxed);
}

/// debug-mate-fw patch (backport of 0.5.0's `abort_on_new_setup_or_reset`): runs `fut` unless a new
/// SETUP arrives first — then `Err(EndpointError::Disabled)`, and embassy-usb goes back to
/// `setup()`. In 0.4.0 a control transfer the host gave up on (it timed out while the device had
/// its interrupts off for a flash erase) left the pipe waiting in `data_out` / for the status stage
/// forever: every later SETUP only set `setup_ready`, EP0 was dead until a replug.
async fn unless_new_setup<T>(
    fut: impl core::future::Future<Output = T>,
    setup: &ControlPipeSetupState,
    ep0_out: &EpState,
) -> Result<T, EndpointError> {
    let mut fut = core::pin::pin!(fut);
    poll_fn(|cx| {
        // a SETUP wakes EP0 OUT's waker (`on_interrupt`, OEPINT STUP); checked first, so a stage
        // of the old transfer is not started after it (an IN packet queued for the new one)
        ep0_out.out_waker.register(cx.waker());
        if setup.setup_ready.load(Ordering::Acquire) {
            trace!("control: new SETUP, transfer aborted");
            return Poll::Ready(Err(EndpointError::Disabled));
        }
        if let Poll::Ready(v) = fut.as_mut().poll(cx) {
            return Poll::Ready(Ok(v));
        }
        Poll::Pending
    })
    .await
}

/// USB control pipe.
pub struct ControlPipe<'d> {
    max_packet_size: u16,
    regs: Otg,
    setup_state: &'d ControlPipeSetupState,
    ep_in: Endpoint<'d, In>,
    ep_out: Endpoint<'d, Out>,
}

impl<'d> embassy_usb_driver::ControlPipe for ControlPipe<'d> {
    fn max_packet_size(&self) -> usize {
        usize::from(self.max_packet_size)
    }

    async fn setup(&mut self) -> [u8; 8] {
        phase(1);
        poll_fn(|cx| {
            self.ep_out.state.out_waker.register(cx.waker());

            if self.setup_state.setup_ready.load(Ordering::Acquire) {
                let mut data = [0; 8];
                data[0..4].copy_from_slice(&self.setup_state.setup_data[0].load(Ordering::Relaxed).to_ne_bytes());
                data[4..8].copy_from_slice(&self.setup_state.setup_data[1].load(Ordering::Relaxed).to_ne_bytes());
                self.setup_state.setup_ready.store(false, Ordering::Release);
                CONTROL_DEBUG[1].fetch_add(1, Ordering::Relaxed);
                phase(0);

                // debug-mate-fw patch: EP0 OUT is set up by the interrupt (for the next SETUP when
                // there is no data stage) and by `data_out` / the status stage (for data)
                trace!("SETUP received: {:?}", Bytes(&data));
                Poll::Ready(data)
            } else {
                // (debug-mate-fw patch: EP0 OUT is not set up for SETUPs from here — a SETUP
                // already written by the DMA but not yet "done" would be lost: found on HW, a
                // request now and then unanswered right after the previous one)
                trace!("SETUP waiting");
                Poll::Pending
            }
        })
        .await
    }

    async fn data_out(&mut self, buf: &mut [u8], _first: bool, last: bool) -> Result<usize, EndpointError> {
        trace!("control: data_out");
        let (setup, ep0_out) = (self.setup_state, self.ep_out.state);
        phase(2);
        let len = unless_new_setup(self.ep_out.ep0_read(buf, !last), setup, ep0_out).await??;
        phase(0);
        trace!("control: data_out read: {:?}", Bytes(&buf[..len]));
        Ok(len)
    }

    async fn data_in(&mut self, data: &[u8], _first: bool, last: bool) -> Result<(), EndpointError> {
        trace!("control: data_in write: {:?}", Bytes(data));
        let (setup, ep0_out) = (self.setup_state, self.ep_out.state);
        phase(3);
        unless_new_setup(self.ep_in.write(data), setup, ep0_out).await??;
        phase(0);

        // wait for status response from host after sending the last packet
        if last {
            trace!("control: data_in waiting for status");
            phase(4);
            unless_new_setup(self.ep_out.ep0_read(&mut [], false), setup, ep0_out).await??;
            phase(0);
            trace!("control: complete");
        }

        Ok(())
    }

    async fn accept(&mut self) {
        trace!("control: accept");

        let (setup, ep0_out) = (self.setup_state, self.ep_out.state);
        phase(5);
        unless_new_setup(self.ep_in.write(&[]), setup, ep0_out).await.ok();
        phase(0);

        trace!("control: accept OK");
    }

    async fn reject(&mut self) {
        trace!("control: reject");

        // EP0 should not be controlled by `Bus` so this RMW does not need a critical section
        self.regs.diepctl(self.ep_in.info.addr.index()).modify(|w| {
            w.set_stall(true);
        });
        self.regs.doepctl(self.ep_out.info.addr.index()).modify(|w| {
            w.set_stall(true);
        });
        // debug-mate-fw patch (TinyUSB's `dcd_edpt_stall`): EP0 OUT waits for the next SETUP — a
        // rejected request with a data stage left it disabled
        critical_section::with(|_| {
            EP0_ARMED.store(false, Ordering::Release);
            ep0_setup_prepare(self.regs, false);
        });
    }

    async fn accept_set_address(&mut self, addr: u8) {
        trace!("setting addr: {}", addr);
        critical_section::with(|_| {
            self.regs.dcfg().modify(|w| {
                w.set_dad(addr);
            });
        });

        // synopsys driver requires accept to be sent after changing address
        self.accept().await
    }
}

/// Translates HAL [EndpointType] into PAC [vals::Eptyp]
fn to_eptyp(ep_type: EndpointType) -> vals::Eptyp {
    match ep_type {
        EndpointType::Control => vals::Eptyp::CONTROL,
        EndpointType::Isochronous => vals::Eptyp::ISOCHRONOUS,
        EndpointType::Bulk => vals::Eptyp::BULK,
        EndpointType::Interrupt => vals::Eptyp::INTERRUPT,
    }
}

/// Calculates MPSIZ value for EP0, which uses special values.
fn ep0_mpsiz(max_packet_size: u16) -> u16 {
    match max_packet_size {
        8 => 0b11,
        16 => 0b10,
        32 => 0b01,
        64 => 0b00,
        other => panic!("Unsupported EP0 size: {}", other),
    }
}

/// Hardware-dependent USB IP configuration.
#[derive(Copy, Clone)]
pub struct OtgInstance<'d> {
    /// The USB peripheral.
    pub regs: Otg,
    /// Shared driver/interrupt state from [`State::as_state`].
    pub state: State<'d>,
    /// FIFO depth in words.
    pub fifo_depth_words: u16,
    /// The PHY type.
    pub phy_type: PhyType,
    /// Extra RX FIFO words needed by some implementations.
    pub extra_rx_fifo_words: u16,
    /// Function to calculate TRDT value based on some internal clock speed.
    pub calculate_trdt_fn: fn(speed: vals::Dspd) -> u8,
}

impl OtgInstance<'_> {
    /// debug-mate-fw patch: the FIFO RAM below the DMA address registers (EPINFO: one word per
    /// endpoint and direction in buffer DMA mode, at the top of the RAM), words.
    fn fifo_top_words(&self) -> u16 {
        let ep_count = u16::from(self.regs.hwcfg2().read().num_dev_ep()) + 1;
        self.fifo_depth_words - 2 * ep_count
    }
}
