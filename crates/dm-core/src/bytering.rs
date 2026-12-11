//! Index arithmetic of a single-producer / single-consumer byte ring over storage the caller owns
//! (the UART bridge's CDC queue lives in PSRAM; `dm-fw` adds the memory and the atomics).
//!
//! `head` (bytes ever written) and `tail` (bytes ever read) are free-running `u32` counters that
//! wrap at 2^32; only the producer advances `head` and only the consumer advances `tail`, so each
//! side can work from its own counter and a snapshot of the other. A position in the storage is
//! the counter modulo the capacity. Counters instead of wrapped indices tell a full ring from an
//! empty one without a spare slot.

/// Bytes queued: written and not read yet.
#[must_use]
pub fn len(head: u32, tail: u32) -> usize {
    head.wrapping_sub(tail) as usize
}

/// Bytes the producer can still write.
#[must_use]
pub fn free(head: u32, tail: u32, cap: usize) -> usize {
    cap - len(head, tail)
}

/// Where `n` bytes starting at counter `pos` land in the storage: `(offset, first, second)` — copy
/// `first` bytes at `offset`, then `second` bytes at offset 0 (the wrap).
#[must_use]
pub fn segments(pos: u32, n: usize, cap: usize) -> (usize, usize, usize) {
    let off = pos as usize % cap;
    let first = n.min(cap - off);
    (off, first, n - first)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model ring: the same arithmetic over a plain array, as `dm-fw` uses it over PSRAM.
    struct Ring<const N: usize> {
        mem: [u8; N],
        head: u32,
        tail: u32,
    }

    impl<const N: usize> Ring<N> {
        fn new(head: u32) -> Self {
            Ring {
                mem: [0; N],
                head,
                tail: head,
            }
        }
        fn write(&mut self, data: &[u8]) -> usize {
            let n = data.len().min(free(self.head, self.tail, N));
            let (off, a, b) = segments(self.head, n, N);
            self.mem[off..off + a].copy_from_slice(&data[..a]);
            self.mem[..b].copy_from_slice(&data[a..n]);
            self.head = self.head.wrapping_add(n as u32);
            n
        }
        fn read(&mut self, out: &mut [u8]) -> usize {
            let n = out.len().min(len(self.head, self.tail));
            let (off, a, b) = segments(self.tail, n, N);
            out[..a].copy_from_slice(&self.mem[off..off + a]);
            out[a..n].copy_from_slice(&self.mem[..b]);
            self.tail = self.tail.wrapping_add(n as u32);
            n
        }
    }

    #[test]
    fn empty_and_full_are_told_apart() {
        let mut r = Ring::<8>::new(0);
        assert_eq!(len(r.head, r.tail), 0);
        assert_eq!(r.write(&[1; 8]), 8);
        assert_eq!(len(r.head, r.tail), 8); // full: head - tail = cap, not 0
        assert_eq!(free(r.head, r.tail, 8), 0);
        assert_eq!(r.write(&[2]), 0);
        let mut out = [0; 8];
        assert_eq!(r.read(&mut out), 8);
        assert_eq!(len(r.head, r.tail), 0);
        assert_eq!(r.read(&mut out), 0);
    }

    #[test]
    fn partial_write_takes_what_fits() {
        let mut r = Ring::<8>::new(0);
        assert_eq!(r.write(&[1, 2, 3, 4, 5]), 5);
        assert_eq!(r.write(&[6, 7, 8, 9, 10]), 3);
        let mut out = [0; 3];
        assert_eq!(r.read(&mut out), 3);
        assert_eq!(out, [1, 2, 3]);
        assert_eq!(r.write(&[11, 12, 13, 14]), 3); // wraps, one call
        let mut all = [0; 8];
        assert_eq!(r.read(&mut all), 8);
        assert_eq!(all, [4, 5, 6, 7, 8, 11, 12, 13]);
    }

    #[test]
    fn wrap_in_one_write_and_one_read() {
        let mut r = Ring::<8>::new(0);
        r.write(&[0; 6]);
        r.read(&mut [0; 6]);
        assert_eq!(r.write(&[1, 2, 3, 4, 5]), 5); // 2 at the end, 3 at the start
        assert_eq!(segments(6, 5, 8), (6, 2, 3));
        let mut out = [0; 4]; // a short read stops mid-wrap
        assert_eq!(r.read(&mut out), 4);
        assert_eq!(out, [1, 2, 3, 4]);
        assert_eq!(r.read(&mut out), 1);
        assert_eq!(out[0], 5);
    }

    #[test]
    fn counters_wrap_at_u32() {
        let mut r = Ring::<8>::new(u32::MAX - 2);
        assert_eq!(r.write(&[1, 2, 3, 4, 5, 6]), 6);
        assert_eq!(len(r.head, r.tail), 6);
        let mut out = [0; 6];
        assert_eq!(r.read(&mut out), 6);
        assert_eq!(out, [1, 2, 3, 4, 5, 6]);
        assert_eq!(len(r.head, r.tail), 0);
    }

    #[test]
    fn long_run_keeps_the_order() {
        let mut r = Ring::<13>::new(7);
        let (mut next, mut expect) = (0u8, 0u8);
        for i in 0..1000usize {
            let data: [u8; 5] = core::array::from_fn(|k| next.wrapping_add(k as u8));
            let w = r.write(&data[..=(i % 5)]);
            next = next.wrapping_add(w as u8);
            let mut out = [0u8; 4];
            let k = r.read(&mut out[..=(i % 4)]);
            for b in &out[..k] {
                assert_eq!(*b, expect);
                expect = expect.wrapping_add(1);
            }
        }
    }
}
