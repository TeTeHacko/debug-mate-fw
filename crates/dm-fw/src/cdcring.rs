//! The CDC output queue: a single-producer / single-consumer byte ring over a PSRAM slice (taken
//! once at start), replacing a 32 KB embassy `Pipe` whose array sat in internal RAM and ate the
//! core 0 main stack's room. The traffic is CPU-only (the RX task copies in, the CDC task copies
//! out to the USB FIFO, at most ~500 KB/s), so PSRAM speed is no concern; the DMA ring stays in
//! internal RAM. The index logic is `dm_core::bytering`.
//!
//! Producer: the RX task. Consumer: the CDC task (both on core 0's interrupt executor; the display
//! view's decoder queue: the RX task, the decoder task on the thread executor). `head` is stored
//! only by the producer and `tail` only by the consumer (`clear` is the consumer's); data is
//! published with Release and observed with Acquire. The consumer's waker sits
//! in an [`AtomicWaker`] (a critical section inside), registered *before* the emptiness check in
//! `read`, so a write between the check and the sleep still wakes it.

use core::future::poll_fn;
use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use core::task::Poll;

use dm_core::bytering::{free, len, segments};
use embassy_sync::waitqueue::AtomicWaker;

pub struct CdcRing {
    mem: AtomicPtr<u8>,
    cap: AtomicU32,
    head: AtomicU32,
    tail: AtomicU32,
    waker: AtomicWaker,
}

impl CdcRing {
    pub const fn new() -> Self {
        CdcRing {
            mem: AtomicPtr::new(ptr::null_mut()),
            cap: AtomicU32::new(0),
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            waker: AtomicWaker::new(),
        }
    }

    /// Gives the ring its storage; before this every write takes nothing.
    pub fn init(&self, mem: &'static mut [u8]) {
        self.cap.store(mem.len() as u32, Ordering::Relaxed);
        self.mem.store(mem.as_mut_ptr(), Ordering::Release);
    }

    fn cap(&self) -> usize {
        self.cap.load(Ordering::Relaxed) as usize
    }

    /// Bytes queued.
    pub fn len(&self) -> usize {
        len(
            self.head.load(Ordering::Acquire),
            self.tail.load(Ordering::Acquire),
        )
    }

    /// Writes as much of `data` as fits (wrap included) and returns how many bytes it took.
    /// Producer side only.
    pub fn try_write(&self, data: &[u8]) -> usize {
        let mem = self.mem.load(Ordering::Acquire);
        if mem.is_null() {
            return 0;
        }
        let cap = self.cap();
        let head = self.head.load(Ordering::Relaxed); // ours
        let tail = self.tail.load(Ordering::Acquire);
        let n = data.len().min(free(head, tail, cap));
        if n == 0 {
            return 0;
        }
        let (off, a, b) = segments(head, n, cap);
        // SAFETY: [off, off + a) and [0, b) lie inside the storage and are the free part: the
        // consumer reads only below `head`, which is published after the copy.
        unsafe {
            ptr::copy_nonoverlapping(data.as_ptr(), mem.add(off), a);
            ptr::copy_nonoverlapping(data.as_ptr().add(a), mem, b);
        }
        self.head
            .store(head.wrapping_add(n as u32), Ordering::Release);
        self.waker.wake();
        n
    }

    /// Waits for data and moves up to `buf.len()` bytes out. Consumer side only. Cancel-safe: the
    /// bytes are taken only in the poll that returns them.
    pub async fn read(&self, buf: &mut [u8]) -> usize {
        if buf.is_empty() {
            return 0;
        }
        poll_fn(|cx| {
            self.waker.register(cx.waker());
            let n = self.take(buf);
            if n > 0 { Poll::Ready(n) } else { Poll::Pending }
        })
        .await
    }

    fn take(&self, buf: &mut [u8]) -> usize {
        let mem = self.mem.load(Ordering::Acquire);
        let tail = self.tail.load(Ordering::Relaxed); // ours
        let head = self.head.load(Ordering::Acquire);
        let n = buf.len().min(len(head, tail));
        if mem.is_null() || n == 0 {
            return 0;
        }
        let (off, a, b) = segments(tail, n, self.cap());
        // SAFETY: [off, off + a) and [0, b) are inside the storage and below `head` (written and
        // published); the producer does not touch them until `tail` moves past.
        unsafe {
            ptr::copy_nonoverlapping(mem.add(off), buf.as_mut_ptr(), a);
            ptr::copy_nonoverlapping(mem, buf.as_mut_ptr().add(a), b);
        }
        self.tail
            .store(tail.wrapping_add(n as u32), Ordering::Release);
        n
    }

    /// Drops everything queued. Consumer side only (it moves `tail`).
    pub fn clear(&self) {
        self.tail
            .store(self.head.load(Ordering::Acquire), Ordering::Release);
    }
}
