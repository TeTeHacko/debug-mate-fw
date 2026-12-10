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
    Bus as _, Direction, EndpointAddress, EndpointAllocError, EndpointError, EndpointIn, EndpointInfo, EndpointOut,
    EndpointType, Event, Unsupported,
};

use crate::fmt::Bytes;

pub mod otg_v1;

#[cfg(feature = "host")]
pub mod host;

use otg_v1::{Otg, regs, vals};

/// Handle interrupts.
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
            w.set_rxflvlm(true);
        });
        state.bus_waker.wake();
    }

    // Handle RX
    while r.gintsts().read().rxflvl() {
        let status = r.grxstsp().read();
        trace!("=== status {:08x}", status.0);
        let ep_num = status.epnum() as usize;
        let len = status.bcnt() as usize;

        assert!(ep_num < ep_count);

        match status.pktstsd() {
            vals::Pktstsd::SETUP_DATA_RX => {
                trace!("SETUP_DATA_RX");
                assert!(len == 8, "invalid SETUP packet length={}", len);
                assert!(ep_num == 0, "invalid SETUP packet endpoint={}", ep_num);

                // flushing TX if something stuck in control endpoint
                if r.dieptsiz(ep_num).read().pktcnt() != 0 {
                    r.grstctl().modify(|w| {
                        w.set_txfnum(ep_num as _);
                        w.set_txfflsh(true);
                    });
                    while r.grstctl().read().txfflsh() {}
                }

                CONTROL_DEBUG[0].fetch_add(1, Ordering::Relaxed);
                // debug-mate-fw patch (as 0.5.0's setup handling): a new SETUP makes an unread EP0
                // OUT packet obsolete — drop it now, or this transfer's data stage, arriving next,
                // would be discarded as an overflow and `data_out` would return the stale packet
                // (an OTA begin with a garbage size) or wait forever (found on HW: interrupts
                // delayed by a flash erase let a status ZLP, a SETUP and its data queue up)
                state.ep_states[0].out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);
                let data = &state.cp_state.setup_data;
                data[0].store(r.fifo(0).read().data(), Ordering::Relaxed);
                data[1].store(r.fifo(0).read().data(), Ordering::Relaxed);
                // debug-mate-fw patch: the last SETUPs, for the firmware's USB stall record
                let k = SETUP_LOG_N.fetch_add(1, Ordering::Relaxed) as usize % SETUP_LOG_LEN;
                SETUP_LOG[2 * k].store(data[0].load(Ordering::Relaxed), Ordering::Relaxed);
                SETUP_LOG[2 * k + 1].store(data[1].load(Ordering::Relaxed), Ordering::Relaxed);
            }
            vals::Pktstsd::OUT_DATA_RX if out_ring(ep_num).is_some() => {
                // debug-mate-fw patch: into the endpoint's ring
                let ring = out_ring(ep_num).unwrap();
                let words = (len + 3) / 4;
                if ring.free() > 0 && len <= RING_SLOT {
                    let slot = ring.tail.load(Ordering::Relaxed) as usize % RING;
                    // SAFETY: a free slot, the reader does not touch it until `tail` moves past it
                    let slots = unsafe { &mut *ring.buf.get() };
                    for chunk in slots[slot].chunks_exact_mut(4).take(words) {
                        chunk.copy_from_slice(&r.fifo(0).read().0.to_ne_bytes());
                    }
                    ring.len[slot].store(len as u16, Ordering::Relaxed);
                    ring.tail.fetch_add(1, Ordering::Release);
                    state.ep_states[ep_num].out_waker.wake();
                } else {
                    // armed for no more than the free slots: does not happen
                    error!("ep_out ring overflow index={}", ep_num);
                    for _ in 0..words {
                        r.fifo(0).read().data();
                    }
                }
            }
            vals::Pktstsd::OUT_DATA_RX => {
                trace!("OUT_DATA_RX ep={} len={}", ep_num, len);

                if state.ep_states[ep_num].out_size.load(Ordering::Acquire) == EP_OUT_BUFFER_EMPTY {
                    // SAFETY: Buffer size is allocated to be equal to endpoint's maximum packet size
                    // We trust the peripheral to not exceed its configured MPSIZ
                    let buf =
                        unsafe { core::slice::from_raw_parts_mut(*state.ep_states[ep_num].out_buffer.get(), len) };

                    let mut chunks = buf.chunks_exact_mut(4);
                    for chunk in &mut chunks {
                        // RX FIFO is shared so always read from fifo(0)
                        let data = r.fifo(0).read().0;
                        chunk.copy_from_slice(&data.to_ne_bytes());
                    }
                    let rem = chunks.into_remainder();
                    if !rem.is_empty() {
                        let data = r.fifo(0).read().0;
                        rem.copy_from_slice(&data.to_ne_bytes()[0..rem.len()]);
                    }

                    state.ep_states[ep_num].out_size.store(len as u16, Ordering::Release);
                    state.ep_states[ep_num].out_waker.wake();
                } else {
                    error!("ep_out buffer overflow index={}", ep_num);

                    // discard FIFO data
                    let len_words = (len + 3) / 4;
                    for _ in 0..len_words {
                        r.fifo(0).read().data();
                    }
                }
            }
            vals::Pktstsd::OUT_DATA_DONE => {
                trace!("OUT_DATA_DONE ep={}", ep_num);
            }
            vals::Pktstsd::SETUP_DATA_DONE => {
                trace!("SETUP_DATA_DONE ep={}", ep_num);
            }
            x => trace!("unknown PKTSTS: {}", x.to_bits()),
        }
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

                // TXFE is cleared in DIEPEMPMSK
                if ep_ints.txfe() {
                    critical_section::with(|_| {
                        r.diepempmsk().modify(|w| {
                            w.set_ineptxfem(w.ineptxfem() & !(1 << ep_num));
                        });
                    });
                }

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

                if ep_ints.stup() {
                    state.cp_state.setup_ready.store(true, Ordering::Release);
                }
                // debug-mate-fw patch: the next packets go straight into the ring's free slots
                if ep_ints.xfrc()
                    && let Some(ring) = out_ring(ep_num)
                {
                    critical_section::with(|_| ring_arm(r, ep_num, ring));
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
// ~320 KB/s, C's TinyUSB ~450). Now the endpoint is armed for as many packets as the ring has free
// slots; the interrupt moves each packet from the RX FIFO into the ring and arms it again when the
// transfer completes, `read` takes packets from the ring (and arms it if it stopped on a full ring).
// Arming happens in a critical section: `read` may run on the other core than the interrupt.

/// Packets an OUT endpoint's ring holds.
const RING: usize = 8;
/// Largest packet the ring takes (full-speed bulk / interrupt); larger endpoints keep 0.4.0's path.
const RING_SLOT: usize = 64;
/// Endpoint indices with a ring (1..RING_EPS).
const RING_EPS: usize = 8;

struct OutRing {
    buf: UnsafeCell<[[u8; RING_SLOT]; RING]>,
    len: [AtomicU16; RING],
    /// Packets taken by `read` / put in by the interrupt (wrapping counters).
    head: AtomicU32,
    tail: AtomicU32,
    /// The endpoint's max packet size; 0 = no ring for it.
    mps: AtomicU16,
}

// SAFETY: a slot is written by the interrupt only while it is free (tail - head < RING) and read
// by the endpoint's one reader only once published (tail advanced, Release / Acquire).
unsafe impl Sync for OutRing {}

impl OutRing {
    const fn new() -> Self {
        Self {
            buf: UnsafeCell::new([[0; RING_SLOT]; RING]),
            len: [const { AtomicU16::new(0) }; RING],
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            mps: AtomicU16::new(0),
        }
    }

    fn free(&self) -> u32 {
        RING as u32 - self.tail.load(Ordering::Acquire).wrapping_sub(self.head.load(Ordering::Acquire))
    }

    /// Empty, for an endpoint (re)configured with `mps` (no ring when it does not fit).
    fn reset(&self, mps: u16) {
        self.head.store(0, Ordering::Release);
        self.tail.store(0, Ordering::Release);
        self.mps
            .store(if usize::from(mps) <= RING_SLOT { mps } else { 0 }, Ordering::Release);
    }
}

static OUT_RINGS: [OutRing; RING_EPS] = [const { OutRing::new() }; RING_EPS];

fn out_ring(ep: usize) -> Option<&'static OutRing> {
    (ep > 0 && ep < RING_EPS && OUT_RINGS[ep].mps.load(Ordering::Acquire) != 0).then(|| &OUT_RINGS[ep])
}

/// Arms OUT endpoint `ep` for as many packets as its ring has room for, unless it is armed or the
/// ring is full. Call in a critical section.
fn ring_arm(r: Otg, ep: usize, ring: &OutRing) {
    if r.doepctl(ep).read().epena() {
        return;
    }
    let free = ring.free();
    if free == 0 {
        return;
    }
    let mps = u32::from(ring.mps.load(Ordering::Relaxed));
    r.doeptsiz(ep).modify(|w| {
        w.set_xfrsiz(free * mps);
        w.set_pktcnt(free as u16);
    });
    r.doepctl(ep).modify(|w| {
        w.set_epena(true);
        w.set_cnak(true);
    });
}

/// Indicates that [State::ep_out_buffers] is empty.
const EP_OUT_BUFFER_EMPTY: u16 = u16::MAX;

struct EpState {
    in_waker: AtomicWaker,
    out_waker: AtomicWaker,
    /// RX FIFO is shared so extra buffers are needed to dequeue all data without waiting on each endpoint.
    /// Buffers are ready when associated [State::ep_out_size] != [EP_OUT_BUFFER_EMPTY].
    out_buffer: UnsafeCell<*mut u8>,
    out_size: AtomicU16,
    // Written once during endpoint allocation (before Driver::start), read-only afterward.
    in_alloc: UnsafeCell<Option<EndpointData>>,
    out_alloc: UnsafeCell<Option<EndpointData>>,
}

// SAFETY: `out_buffer` access is synchronized via `out_size`. `in_alloc`/`out_alloc` are written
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
                    out_buffer: UnsafeCell::new(0 as _),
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
    ep_out_buffer: &'d mut [u8],
    ep_out_buffer_offset: usize,
    instance: OtgInstance<'d>,
}

impl<'d> Driver<'d> {
    /// Initializes the USB OTG peripheral.
    ///
    /// # Arguments
    ///
    /// * `ep_out_buffer` - An internal buffer used to temporarily store received packets.
    /// Must be large enough to fit all OUT endpoint max packet sizes.
    /// Endpoint allocation will fail if it is too small.
    /// * `instance` - The USB OTG peripheral instance and its configuration.
    /// * `config` - The USB driver configuration.
    pub fn new(ep_out_buffer: &'d mut [u8], instance: OtgInstance<'d>, config: Config) -> Self {
        Self {
            config,
            ep_out_buffer,
            ep_out_buffer_offset: 0,
            instance,
        }
    }

    /// Returns the total amount of words (u32) allocated in dedicated FIFO.
    fn allocated_fifo_words(&self) -> u16 {
        let st = self.instance.state;
        self.instance.extra_rx_fifo_words + st.ep_fifo_size_out() + st.ep_fifo_size_in()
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

        if D::dir() == Direction::Out {
            if self.ep_out_buffer_offset + max_packet_size as usize > self.ep_out_buffer.len() {
                error!("Not enough endpoint out buffer capacity");
                return Err(EndpointAllocError);
            }
        };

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

        if fifo_size_words + self.allocated_fifo_words() > self.instance.fifo_depth_words {
            error!("Not enough FIFO capacity");
            return Err(EndpointAllocError);
        }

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
        if D::dir() == Direction::Out {
            // Buffer capacity check was done above, now allocation cannot fail
            unsafe {
                *ep_state.out_buffer.get() = self.ep_out_buffer.as_mut_ptr().offset(self.ep_out_buffer_offset as _);
            }
            self.ep_out_buffer_offset += max_packet_size as usize;
        }

        Ok(Endpoint {
            _phantom: PhantomData,
            regs: self.instance.regs,
            state: ep_state,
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
            w.set_rxflvlm(true);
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
        });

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

        // Unmask global interrupt
        r.gahbcfg().write(|w| {
            w.set_gint(true); // unmask global interrupt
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
                fifo_top <= self.instance.fifo_depth_words,
                "FIFO allocations exceeded maximum capacity"
            );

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

                    regs.doeptsiz(index).modify(|w| {
                        w.set_xfrsiz(ep.max_packet_size as _);
                        if index == 0 {
                            w.set_rxdpid_stupcnt(3);
                        } else {
                            w.set_pktcnt(1);
                        }
                    });
                    if index != 0 && index < RING_EPS {
                        OUT_RINGS[index].reset(ep.max_packet_size); // debug-mate-fw patch
                    }

                    if index == 0 {
                        regs.doepctl(index).modify(|w| {
                            w.set_epena(true);
                            w.set_cnak(true);
                        });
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
                            } else {
                                regs.doeptsiz(i).modify(|w| {
                                    w.set_xfrsiz(ep.max_packet_size as _);
                                    w.set_pktcnt(1);
                                });
                                regs.doepctl(i).modify(|w| {
                                    w.set_cnak(true);
                                    w.set_epena(true);
                                });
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

impl<'d> embassy_usb_driver::EndpointOut for Endpoint<'d, Out> {
    async fn read(&mut self, buf: &mut [u8]) -> Result<usize, EndpointError> {
        trace!("read start len={}", buf.len());

        poll_fn(|cx| {
            let index = self.info.addr.index();
            self.state.out_waker.register(cx.waker());

            let doepctl = self.regs.doepctl(index).read();
            trace!("read ep={:?}: doepctl {:08x}", self.info.addr, doepctl.0,);
            if !doepctl.usbaep() {
                trace!("read ep={:?} error disabled", self.info.addr);
                return Poll::Ready(Err(EndpointError::Disabled));
            }

            // debug-mate-fw patch: from the ring
            if let Some(ring) = out_ring(index) {
                let head = ring.head.load(Ordering::Relaxed);
                if head == ring.tail.load(Ordering::Acquire) {
                    // nothing yet: make sure the endpoint takes packets (an arm can only be
                    // missed while it was still enabled; then the transfer's end arms it)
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
                buf[..len].copy_from_slice(&slots[slot][..len]);
                ring.head.store(head.wrapping_add(1), Ordering::Release);
                critical_section::with(|_| ring_arm(self.regs, index, ring));
                return Poll::Ready(Ok(len));
            }

            let len = self.state.out_size.load(Ordering::Acquire);
            if len != EP_OUT_BUFFER_EMPTY {
                trace!("read ep={:?} done len={}", self.info.addr, len);

                if len as usize > buf.len() {
                    return Poll::Ready(Err(EndpointError::BufferOverflow));
                }

                // SAFETY: exclusive access ensured by `out_size` atomic variable
                let data = unsafe { core::slice::from_raw_parts(*self.state.out_buffer.get(), len as usize) };
                buf[..len as usize].copy_from_slice(data);

                // Release buffer
                self.state.out_size.store(EP_OUT_BUFFER_EMPTY, Ordering::Release);

                critical_section::with(|_| {
                    // Receive 1 packet
                    self.regs.doeptsiz(index).modify(|w| {
                        w.set_xfrsiz(self.info.max_packet_size as _);
                        w.set_pktcnt(1);
                    });

                    if self.info.ep_type == EndpointType::Isochronous {
                        // Isochronous endpoints must set the correct even/odd frame bit to
                        // correspond with the next frame's number.
                        let frame_number = self.regs.dsts().read().fnsof();
                        let frame_is_odd = frame_number & 0x01 == 1;

                        self.regs.doepctl(index).modify(|r| {
                            if frame_is_odd {
                                r.set_sd0pid_sevnfrm(true);
                            } else {
                                r.set_soddfrm(true);
                            }
                        });
                    }

                    // Clear NAK to indicate we are ready to receive more data
                    // debug-mate-fw patch (from 0.5.0): and re-enable — the core clears EPENA after
                    // each transfer and NAKs everything until it is set again
                    self.regs.doepctl(index).modify(|w| {
                        w.set_epena(true);
                        w.set_cnak(true);
                    });
                });

                Poll::Ready(Ok(len as usize))
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

/// debug-mate-fw patch: the longest streamed IN transfer, packets (DIEPTSIZ.PKTCNT has 10 bits).
const STREAM_MAX_PACKETS: usize = 1023;

/// debug-mate-fw patch (0.5.0's `InXferGuard`): stops a streamed IN transfer that is dropped
/// before all its packets are in the FIFO — EPENA would stay set and the endpoint never send again.
struct InXferGuard<'a> {
    regs: Otg,
    index: usize,
    in_waker: &'a AtomicWaker,
    active: bool,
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

impl Drop for InXferGuard<'_> {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let ctl = self.regs.diepctl(self.index);
        let int = self.regs.diepint(self.index);
        let txfnum = ctl.read().txfnum();
        critical_section::with(|_| {
            if ctl.read().epena() {
                // NAK first, then disable (else EPENA stays set)
                ctl.modify(|w| w.set_snak(true));
                wait_for(|| int.read().inepne());
                ctl.modify(|w| {
                    w.set_snak(true);
                    w.set_epdis(true);
                });
                wait_for(|| int.read().epdisd());
                int.write(|w| w.set_epdisd(true));
            }
            // the part of the transfer already in the FIFO
            self.regs.grstctl().write(|w| {
                w.set_txfflsh(true);
                w.set_txfnum(txfnum);
            });
            wait_for(|| !self.regs.grstctl().read().txfflsh());
        });
        self.in_waker.wake();
    }
}

impl<'d> Endpoint<'d, In> {
    /// debug-mate-fw patch: `buf` as one transfer, written into the FIFO packet by packet as room
    /// frees up (the TX FIFO empty interrupt wakes it).
    async fn write_streamed(&mut self, buf: &[u8], mps: usize) -> Result<(), EndpointError> {
        let index = self.info.addr.index();
        poll_fn(|cx| {
            self.state.in_waker.register(cx.waker());
            let diepctl = self.regs.diepctl(index).read();
            if !diepctl.usbaep() {
                Poll::Ready(Err(EndpointError::Disabled))
            } else if !diepctl.epena() {
                Poll::Ready(Ok(()))
            } else {
                Poll::Pending
            }
        })
        .await?;
        critical_section::with(|_| {
            self.regs.dieptsiz(index).write(|w| {
                w.set_mcnt(1);
                w.set_pktcnt(buf.len().div_ceil(mps) as _);
                w.set_xfrsiz(buf.len() as _);
            });
            self.regs.diepctl(index).modify(|w| {
                w.set_cnak(true);
                w.set_epena(true);
            });
        });
        let mut guard = InXferGuard {
            regs: self.regs,
            index,
            in_waker: &self.state.in_waker,
            active: true,
        };
        for packet in buf.chunks(mps) {
            let words = (packet.len() + 3) / 4;
            poll_fn(|cx| {
                self.state.in_waker.register(cx.waker());
                if !self.regs.diepctl(index).read().usbaep() {
                    return Poll::Ready(Err(EndpointError::Disabled));
                }
                if usize::from(self.regs.dtxfsts(index).read().ineptfsav()) >= words {
                    return Poll::Ready(Ok(()));
                }
                critical_section::with(|_| {
                    self.regs.diepempmsk().modify(|w| {
                        w.set_ineptxfem(w.ineptxfem() | (1 << index));
                    });
                });
                Poll::Pending
            })
            .await?;
            // ERRATA: no FIFO access may interrupt the write (see `write`)
            critical_section::with(|_| {
                let fifo = self.regs.fifo(index);
                let mut chunks = packet.chunks_exact(4);
                for chunk in &mut chunks {
                    fifo.write_value(regs::Fifo(u32::from_ne_bytes(chunk.try_into().unwrap())));
                }
                let rem = chunks.remainder();
                if !rem.is_empty() {
                    let mut tmp = [0u8; 4];
                    tmp[..rem.len()].copy_from_slice(rem);
                    fifo.write_value(regs::Fifo(u32::from_ne_bytes(tmp)));
                }
            });
        }
        // the core sends what is now in the FIFO and clears EPENA itself
        guard.active = false;
        Ok(())
    }
}

impl<'d> embassy_usb_driver::EndpointIn for Endpoint<'d, In> {
    async fn write(&mut self, buf: &[u8]) -> Result<(), EndpointError> {
        trace!("write ep={:?} data={:?}", self.info.addr, Bytes(buf));

        let index = self.info.addr.index();
        let mps = self.info.max_packet_size as usize;
        // debug-mate-fw patch: a bulk / interrupt endpoint takes up to its whole TX FIFO as one
        // transfer of several packets (0.4.0: one packet per transfer). The core sends them back
        // to back; one at a time, each waited for the task to see the last one done, and behind
        // a hub the host (its TT) then often asked again only in the next frame: ~64 B/ms. The
        // whole transfer goes into the (by then empty) FIFO at once below, so the write still
        // never awaits with the endpoint enabled: dropping it (a timeout) leaves nothing half sent.
        let max = if index != 0 && self.info.ep_type != EndpointType::Isochronous {
            usize::from(self.regs.dieptxf(index - 1).read().fd()) * 4
        } else {
            mps
        };
        if buf.len() > max.max(mps) {
            // debug-mate-fw patch: longer than the FIFO, on an endpoint the firmware gave a FIFO of
            // several packets: one transfer, the FIFO refilled while it goes out (as 0.5.0's
            // `write_transfer`), so the host finds the next packet ready.
            if max > mps && buf.len() <= STREAM_MAX_PACKETS * mps {
                return self.write_streamed(buf, mps).await;
            }
            return Err(EndpointError::BufferOverflow);
        }
        let pktcnt = buf.len().div_ceil(mps).max(1);
        // Wait for previous transfer to complete and check if endpoint is disabled
        poll_fn(|cx| {
            self.state.in_waker.register(cx.waker());

            let diepctl = self.regs.diepctl(index).read();
            let dtxfsts = self.regs.dtxfsts(index).read();
            trace!(
                "write ep={:?}: diepctl {:08x} ftxfsts {:08x}",
                self.info.addr, diepctl.0, dtxfsts.0
            );
            if !diepctl.usbaep() {
                trace!("write ep={:?} wait for prev: error disabled", self.info.addr);
                Poll::Ready(Err(EndpointError::Disabled))
            } else if !diepctl.epena() {
                trace!("write ep={:?} wait for prev: ready", self.info.addr);
                Poll::Ready(Ok(()))
            } else {
                trace!("write ep={:?} wait for prev: pending", self.info.addr);
                Poll::Pending
            }
        })
        .await?;

        if buf.len() > 0 {
            poll_fn(|cx| {
                self.state.in_waker.register(cx.waker());

                let size_words = (buf.len() + 3) / 4;

                let fifo_space = self.regs.dtxfsts(index).read().ineptfsav() as usize;
                if size_words > fifo_space {
                    // Not enough space in fifo, enable tx fifo empty interrupt
                    critical_section::with(|_| {
                        self.regs.diepempmsk().modify(|w| {
                            w.set_ineptxfem(w.ineptxfem() | (1 << index));
                        });
                    });

                    trace!("tx fifo for ep={} full, waiting for txfe", index);

                    Poll::Pending
                } else {
                    trace!("write ep={:?} wait for fifo: ready", self.info.addr);
                    Poll::Ready(())
                }
            })
            .await
        }

        // ERRATA: Transmit data FIFO is corrupted when a write sequence to the FIFO is interrupted with
        // accesses to certain OTG_FS registers.
        //
        // Prevent the interrupt (which might poke FIFOs) from executing while copying data to FIFOs.
        critical_section::with(|_| {
            // Setup transfer size
            self.regs.dieptsiz(index).write(|w| {
                w.set_mcnt(1);
                w.set_pktcnt(pktcnt as _);
                w.set_xfrsiz(buf.len() as _);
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

            // Enable endpoint
            self.regs.diepctl(index).modify(|w| {
                w.set_cnak(true);
                w.set_epena(true);
            });

            // Write data to FIFO
            let fifo = self.regs.fifo(index);
            let mut chunks = buf.chunks_exact(4);
            for chunk in &mut chunks {
                let val = u32::from_ne_bytes(chunk.try_into().unwrap());
                fifo.write_value(regs::Fifo(val));
            }
            // Write any last chunk
            let rem = chunks.remainder();
            if !rem.is_empty() {
                let mut tmp = [0u8; 4];
                tmp[0..rem.len()].copy_from_slice(rem);
                let tmp = u32::from_ne_bytes(tmp);
                fifo.write_value(regs::Fifo(tmp));
            }
        });

        trace!("write done ep={:?}", self.info.addr);

        Ok(())
    }
}

/// debug-mate-fw patch: the TX FIFO size (words) of IN endpoint `index`, if larger than one packet
/// — set before the driver allocates the endpoints. A bulk IN endpoint with room for several
/// packets takes a `write` of up to its FIFO as one transfer (see `EndpointIn::write`).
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
        if let Poll::Ready(v) = fut.as_mut().poll(cx) {
            return Poll::Ready(Ok(v));
        }
        // a SETUP wakes EP0 OUT's waker (`on_interrupt`, OEPINT STUP)
        ep0_out.out_waker.register(cx.waker());
        if setup.setup_ready.load(Ordering::Acquire) {
            trace!("control: new SETUP, transfer aborted");
            return Poll::Ready(Err(EndpointError::Disabled));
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

                // EP0 should not be controlled by `Bus` so this RMW does not need a critical section
                // debug-mate-fw patch (from 0.5.0): arm EP0 OUT completely — the core clears EPENA
                // after a transfer, and with EP0 OUT disabled the next SETUP raised no STUP: the
                // pipe waited here forever (found on HW, stall record: EPENA 0, SETUPs not taken).
                self.regs.doeptsiz(self.ep_out.info.addr.index()).modify(|w| {
                    w.set_rxdpid_stupcnt(3);
                    w.set_pktcnt(1);
                    w.set_xfrsiz(u32::from(self.max_packet_size));
                });

                // Clear NAK to indicate we are ready to receive more data
                self.regs.doepctl(self.ep_out.info.addr.index()).modify(|w| {
                    w.set_epena(true);
                    w.set_cnak(true);
                });

                trace!("SETUP received: {:?}", Bytes(&data));
                Poll::Ready(data)
            } else {
                trace!("SETUP waiting");
                Poll::Pending
            }
        })
        .await
    }

    async fn data_out(&mut self, buf: &mut [u8], _first: bool, _last: bool) -> Result<usize, EndpointError> {
        trace!("control: data_out");
        let (setup, ep0_out) = (self.setup_state, self.ep_out.state);
        phase(2);
        let len = unless_new_setup(self.ep_out.read(buf), setup, ep0_out).await??;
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
            unless_new_setup(self.ep_out.read(&mut []), setup, ep0_out).await??;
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
