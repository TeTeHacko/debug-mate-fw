//! A circular DMA receive ring for UHCI's UART RX (the bridge's RX path, `bridge.rs`).
//!
//! esp-hal's `DmaRxStreamBuf` keeps its descriptors in a *linear* chain that ends in NULL and has the
//! CPU re-append each consumed descriptor to the tail. With the UART's idle EOF on, every pause on
//! the line closes a descriptor however little it holds, so a bursty target (128-byte chunks with
//! pauses at 5 Mbaud) makes the GDMA run through descriptors faster than the CPU recycles them: it
//! reads the tail's NULL `next`, goes idle without any error flag, and the UART's FIFO overflows
//! (found on HW). Here the last descriptor links back to the first and the channel checks the owner
//! bit, so the DMA never reaches a NULL: it stops only at a descriptor the CPU has not given back
//! yet, which is a true overrun (the whole ring holds unread data) and raises the descriptor error /
//! empty flags the bridge already restarts on.
//!
//! The descriptors are small (128 B, 256 of them over 32 KB): an EOF closes a descriptor however
//! little it holds, and with a few large ones (512 B) every small transfer of a chatty target used
//! one up (found on HW). The consumer drains every closed descriptor on each turn.
//!
//! The CPU side only ever flips a *consumed* descriptor's owner bit back to DMA, in one write of the
//! flags word (length and EOF cleared with it); it never touches `next`, so there is no window in
//! which the chain is open.

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{Ordering, compiler_fence};

use esp_hal::dma::aligned::DmaAlignedMut;
use esp_hal::dma::{
    BurstConfig, DmaDescriptor, DmaDescriptorFlags, DmaRxBuffer, DmaRxStreamBuf, Preparation,
};

/// A ring of equal DMA descriptors over one buffer, linked in a circle.
pub struct CircRxBuf {
    desc: DmaAlignedMut<'static, [DmaDescriptor]>,
    burst: BurstConfig,
}

impl CircRxBuf {
    /// Takes the descriptors (and the buffer pieces they point to) of a stream buffer made by
    /// `dma_rx_stream_buffer!`; only the linking differs.
    pub fn new(buf: DmaRxStreamBuf) -> Self {
        let (desc, _buffer) = buf.split();
        Self {
            desc,
            burst: BurstConfig::default(),
        }
    }
}

// SAFETY: the descriptors and the buffers they point to are 'static and stay valid while the DMA
// uses them; `prepare` hands the DMA a self-contained, closed list.
unsafe impl DmaRxBuffer for CircRxBuf {
    type View = CircRxView;
    type Final = CircRxBuf;

    fn prepare(&mut self) -> Preparation {
        let n = self.desc.len();
        let first: *mut DmaDescriptor = self.desc.as_mut_ptr();
        for i in 0..n {
            // SAFETY: (i + 1) % n is inside the slice.
            let next = unsafe { first.add((i + 1) % n) };
            let d = &mut self.desc[i];
            d.next = next;
            d.reset_for_rx();
        }
        Preparation {
            start: first,
            accesses_psram: false,
            burst_transfer: self.burst,
            // The DMA stops at a descriptor the CPU still owns instead of overwriting it.
            check_owner: Some(true),
            auto_write_back: true,
        }
    }

    fn into_view(self) -> CircRxView {
        CircRxView {
            buf: self,
            idx: 0,
            off: 0,
        }
    }

    fn from_view(view: CircRxView) -> CircRxBuf {
        view.buf
    }
}

/// The CPU's side of the ring while the DMA runs: the oldest unread descriptor and how much of it
/// was read already.
pub struct CircRxView {
    buf: CircRxBuf,
    idx: usize,
    off: usize,
}

/// A descriptor's flags as the DMA left them (it writes them behind the CPU's back).
fn flags(d: &DmaDescriptor) -> DmaDescriptorFlags {
    // SAFETY: a plain aligned word of a live descriptor.
    unsafe { read_volatile(&raw const d.flags) }
}

impl CircRxView {
    /// Bytes the DMA has closed descriptors for and the CPU has not read yet.
    pub fn available_bytes(&mut self) -> usize {
        let n = self.buf.desc.len();
        let mut total = 0;
        for k in 0..n {
            let f = flags(&self.buf.desc[(self.idx + k) % n]);
            if f.owner() {
                break;
            }
            total += usize::from(f.length());
        }
        total - self.off
    }

    /// Copies what is available into `out` (up to its length) and gives each fully read
    /// descriptor back to the DMA. Returns the number of bytes.
    pub fn pop(&mut self, out: &mut [u8]) -> usize {
        let n = self.buf.desc.len();
        let mut got = 0;
        while got < out.len() {
            let d = &mut self.buf.desc[self.idx];
            let mut f = flags(d);
            if f.owner() {
                break; // the DMA is (or will be) filling it: nothing more to read
            }
            compiler_fence(Ordering::Acquire);
            let len = usize::from(f.length());
            let take = (len - self.off).min(out.len() - got);
            // SAFETY: the buffer pointer was set from a slice at least `size` bytes long, `len` is at
            // most that, and the CPU owns the descriptor, so the DMA is not writing to it.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    d.buffer.add(self.off),
                    out[got..].as_mut_ptr(),
                    take,
                );
            }
            got += take;
            self.off += take;
            if self.off < len {
                break; // `out` is full; the rest waits for the next pop
            }
            // Fully read: back to the DMA in one write, `next` untouched (the ring stays closed).
            f.set_length(0);
            f.set_suc_eof(false);
            f.set_owner(true);
            compiler_fence(Ordering::Release);
            // SAFETY: as in `flags`; the CPU owned the descriptor until this write.
            unsafe { write_volatile(&raw mut d.flags, f) };
            self.idx = (self.idx + 1) % n;
            self.off = 0;
        }
        got
    }
}
