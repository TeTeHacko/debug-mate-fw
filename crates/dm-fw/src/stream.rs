//! Sample stream — the Rust counterpart of `main/stream.c`.
//!
//! The sampler packs every sample into fixed 512 B frames (`dm_core::stream`) and submits them
//! here; a task feeds them to the stream interface's bulk IN `0x84` as 8 full-speed packets. A
//! queue of [`QUEUE`] frames (~260 ms at 5 kS/s) absorbs host scheduling jitter; when the host does
//! not read, frames are dropped on the device and the host sees a gap in `seq`. Streaming is off
//! until the host enables it (`STREAM`).

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use dm_core::stream::FRAME_SIZE;
use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
use embassy_sync::channel::Channel;
use embassy_usb::driver::EndpointIn;

use crate::usb::EpIn;

const QUEUE: usize = 32;
/// Full-speed bulk packet.
const PACKET: usize = 64;

static FRAMES_Q: Channel<CriticalSectionRawMutex, [u8; FRAME_SIZE], QUEUE> = Channel::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static SESSION: AtomicU8 = AtomicU8::new(0);
static SENT: AtomicU32 = AtomicU32::new(0);
static DROPPED: AtomicU32 = AtomicU32::new(0);

/// Turns streaming on (a new session: the sampler restarts its packer) or off; returns the session.
pub fn enable(on: bool) -> u8 {
    if on {
        SESSION.fetch_add(1, Ordering::Relaxed);
        FRAMES_Q.clear();
    }
    ENABLED.store(on, Ordering::Relaxed);
    SESSION.load(Ordering::Relaxed)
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
pub fn submit(frame: &[u8; FRAME_SIZE]) {
    if FRAMES_Q.try_send(*frame).is_err() {
        DROPPED.fetch_add(1, Ordering::Relaxed);
    }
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
        let frame = FRAMES_Q.receive().await;
        if !enabled() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        let mut ok = true;
        for p in frame.chunks(PACKET) {
            // Waits while the host does not read; an error = not configured / bus reset.
            if ep.write(p).await.is_err() {
                ok = false;
                break;
            }
        }
        let counter = if ok { &SENT } else { &DROPPED };
        counter.fetch_add(1, Ordering::Relaxed);
    }
}
