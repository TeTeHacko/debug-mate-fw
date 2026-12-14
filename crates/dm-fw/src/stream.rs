//! Sample stream — the Rust counterpart of `main/stream.c`.
//!
//! The sampler packs every sample into fixed 512 B frames (`dm_core::stream`) and submits them
//! here; a task feeds each to the stream interface's bulk IN `0x84` as one transfer of 8
//! full-speed packets (the endpoint's DMA bounce buffer holds a frame, `usb.rs`). A
//! queue of [`QUEUE`] frames (~260 ms at 5 kS/s) absorbs host scheduling jitter; when the host does
//! not read, frames are dropped on the device and the host sees a gap in `seq`. Streaming is off
//! until the host enables it (`STREAM`).

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

pub use dm_core::stream::FRAME_SIZE;
use embassy_futures::select::{Either, select};
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_sync::signal::Signal;
use embassy_usb::driver::EndpointIn;

use crate::usb::EpIn;

const QUEUE: usize = 32;

static FRAMES_Q: Channel<CriticalSectionRawMutex, (u8, [u8; FRAME_SIZE]), QUEUE> = Channel::new();
static CHANGED: Signal<CriticalSectionRawMutex, ()> = Signal::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static SESSION: AtomicU8 = AtomicU8::new(0);
static SENT: AtomicU32 = AtomicU32::new(0);
static DROPPED: AtomicU32 = AtomicU32::new(0);

/// Turns streaming on (a new session: the sampler restarts its packer) or off; returns the session.
pub fn enable(on: bool) -> u8 {
    critical_section::with(|_| {
        if on {
            SESSION.fetch_add(1, Ordering::Relaxed);
        }
        ENABLED.store(on, Ordering::Relaxed);
        FRAMES_Q.clear();
        CHANGED.signal(());
        session()
    })
}

/// The host wants samples.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The current session number.
pub fn session() -> u8 {
    SESSION.load(Ordering::Relaxed)
}

/// Queues a finished frame; dropped when the queue is full (the host is not reading).
pub fn submit(id: u8, frame: &[u8; FRAME_SIZE]) {
    critical_section::with(|_| {
        if enabled() && id == session() && FRAMES_Q.try_send((id, *frame)).is_err() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    });
}

/// Frames sent and dropped, total.
pub fn counters() -> (u32, u32) {
    (
        SENT.load(Ordering::Relaxed),
        DROPPED.load(Ordering::Relaxed),
    )
}

/// Feeds queued frames to bulk IN `0x84`.
#[embassy_executor::task]
pub async fn task(mut ep: EpIn) -> ! {
    loop {
        let (id, frame) = FRAMES_Q.receive().await;
        // Drop the write if the host stops or replaces the stream while USB is waiting for the
        // previous transfer. Only the frame already armed on the endpoint can still go out.
        let stopped = async {
            while enabled() && id == session() {
                CHANGED.wait().await;
            }
        };
        if let Either::Second(result) = select(stopped, ep.write(&frame)).await {
            let counter = if result.is_ok() { &SENT } else { &DROPPED };
            counter.fetch_add(1, Ordering::Relaxed);
        }
    }
}
