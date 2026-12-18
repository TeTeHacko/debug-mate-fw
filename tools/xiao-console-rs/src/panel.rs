//! The XIAO test console's panel sequence: the shared pattern sequence (`dm-panel-patterns`, the same
//! crate the Mate runs) on the Mate display over the UART.
//!
//! A 296×240, 10-colour framebuffer sent in the Mate display protocol (`docs/DISPLAY.md`,
//! [`dm_core::display::dispenc`]): HELLO, PALETTE and a whole frame at the start / on `hello`,
//! then only the pixels that changed (the crate's change rectangles, inside them the changed span
//! of each row) plus FRAME, at 30 Hz while a pattern runs. Input comes back from the Mate's
//! display view as KEY packets: Keypad 4 (0x5C) / Keypad 6 (0x5E) are the wheel's detents (left /
//! right), Enter (0x28, together with Ctrl) or Space the short click, and a PC's arrows: Up / Down
//! in the menu, Left / Right in a pattern. A long press never comes here: the Mate keeps it (it
//! leaves its display view). Ctrl-C or any other UART text line ends the sequence.
//!
//! The module has no hardware access; `main.rs` provides the UART and the millisecond clock.

use dm_core::display::{cobs_decode, crc16, dispenc};
use dm_panel_patterns::{Canvas, DirtyRects, Input, PALETTE, Panel};

/// Framebuffer width: the full Mate panel.
pub const W: usize = dm_panel_patterns::WIDTH;
/// Framebuffer height: the full Mate panel.
pub const H: usize = dm_panel_patterns::HEIGHT;

/// The render cadence while a pattern runs (30 Hz).
const FRAME_MS: u32 = 33;
/// A changed span of a row goes on over this many unchanged pixels (one packet instead of two).
const SPAN_JOIN: usize = 2;

/// HID usages the sequence understands.
const KEY_ENTER: u8 = 0x28;
const KEY_SPACE: u8 = 0x2C;
const KEY_RIGHT: u8 = 0x4F;
const KEY_LEFT: u8 = 0x50;
const KEY_DOWN: u8 = 0x51;
const KEY_UP: u8 = 0x52;
const KEY_WHEEL_LEFT: u8 = 0x5C;
const KEY_WHEEL_RIGHT: u8 = 0x5E;

/// One panel session: the pattern sequence, the framebuffer, the receiver mirror and the UART
/// input parser.
pub struct Session {
    /// The frame currently drawn.
    pub fb: [u8; W * H],
    /// What the receiver shows (the diff base).
    pub shown: [u8; W * H],
    panel: Panel,
    quit: bool,
    /// The areas of [`Session::fb`] that differ from [`Session::shown`] after the last draw.
    changed: DirtyRects,
    /// A redraw (and a send) is due.
    pub dirty: bool,
    /// HELLO + PALETTE + a whole frame is due.
    pub full_pending: bool,
    /// The 30 Hz frame is due: send FRAME even if nothing changed.
    pub frame_due: bool,
    /// Frame counter for FRAME packets.
    pub frame_no: u16,
    /// Process queued UART input between packets and rows.
    rx_poll: Option<fn(&mut Self)>,
    have_time: bool,
    last_ms: u32,
    frame_acc: u32,
    // UART receive parser: a run between 0x00 delimiters
    rx: [u8; 32],
    rx_len: u8,
    rx_text: u8,
    rx_last_len: u8,
    rx_change_ms: u32,
}

impl Session {
    /// An empty session; call [`Session::init`] before use.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            fb: [0; W * H],
            shown: [0; W * H],
            panel: Panel::new(1),
            quit: false,
            changed: DirtyRects::new(),
            dirty: false,
            full_pending: false,
            frame_due: false,
            frame_no: 0,
            rx_poll: None,
            have_time: false,
            last_ms: 0,
            frame_acc: 0,
            rx: [0; 32],
            rx_len: 0,
            rx_text: 0,
            rx_last_len: 0,
            rx_change_ms: 0,
        }
    }

    /// Resets to the menu (best tallies cleared) with the patterns' RNG seeded.
    pub fn init(&mut self, seed: u32) {
        self.panel = Panel::new(seed);
        self.quit = false;
        self.changed.clear();
        self.dirty = true;
        self.full_pending = true;
        self.frame_due = false;
        self.frame_no = 0;
        self.have_time = false;
        self.last_ms = 0;
        self.frame_acc = 0;
        self.rx_len = 0;
        self.rx_text = 1;
        self.rx_last_len = 0;
        self.rx_change_ms = 0;
        self.rx_poll = None;
    }

    /// The pattern sequence (menu, active pattern, tallies).
    #[must_use]
    pub const fn panel(&self) -> &Panel {
        &self.panel
    }

    /// Sets the hook that processes queued UART input during frame transmission.
    pub fn set_rx_poll(&mut self, poll: Option<fn(&mut Self)>) {
        self.rx_poll = poll;
    }

    /// Asks for HELLO + PALETTE + the whole current frame (the receiver joined / resync).
    pub fn request_hello(&mut self) {
        self.full_pending = true;
        self.dirty = true;
    }

    /// Ends the sequence.
    pub fn quit(&mut self) {
        self.quit = true;
    }

    /// Whether the sequence has ended (Quit in the menu, Ctrl-C or a text line).
    #[must_use]
    pub fn done(&self) -> bool {
        self.quit || self.panel.done()
    }

    /// Whether a redraw and a send are due.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.dirty || self.full_pending
    }

    fn poll_input(&mut self) {
        if let Some(poll) = self.rx_poll {
            poll(self);
        }
    }

    /// An input for the pattern sequence (a wheel detent or the short click).
    pub fn input(&mut self, input: Input) {
        if self.done() {
            return;
        }
        self.panel.input(input);
        self.dirty = true;
    }

    /// A HID key from a KEY packet; only presses act (each wheel detent is a press).
    pub fn hid_key(&mut self, usage: u8, down: bool) {
        if !down {
            return;
        }
        let menu = self.panel.active().is_none();
        let input = match usage {
            KEY_WHEEL_LEFT => Input::WheelLeft,
            KEY_WHEEL_RIGHT => Input::WheelRight,
            KEY_ENTER | KEY_SPACE => Input::ShortPress,
            // the PC's arrows: Up / Down browse the menu (Up = previous), Left / Right steer
            KEY_UP if menu => Input::WheelLeft,
            KEY_DOWN if menu => Input::WheelRight,
            KEY_LEFT if !menu => Input::WheelLeft,
            KEY_RIGHT if !menu => Input::WheelRight,
            _ => return,
        };
        self.input(input);
    }

    fn rx_text_byte(b: u8) -> bool {
        b == b'\r' || b == b'\n' || b == b'\t' || (0x20..0x7F).contains(&b)
    }

    fn rx_process_run(&mut self) {
        let n0 = usize::from(self.rx_len);
        self.rx_len = 0;
        if n0 == 0 {
            return;
        }
        let text = self.rx[..n0].iter().all(|&b| Self::rx_text_byte(b));
        if text {
            let mut n = n0;
            while n > 0 && (self.rx[n - 1] == b'\r' || self.rx[n - 1] == b'\n') {
                n -= 1;
            }
            if n == 0 {
                return;
            }
            if n == 5 && &self.rx[..5] == b"hello" {
                self.request_hello();
            } else {
                self.quit();
            }
            return;
        }
        if n0 == 1 && self.rx[0] == 0x03 {
            self.quit(); // a raw Ctrl-C delimited by 0x00
            return;
        }
        let mut dec = [0u8; 32];
        let Some(m) = cobs_decode(&self.rx[..n0], &mut dec) else {
            return;
        };
        if m < 5 {
            return;
        }
        let crc = crc16(&dec[..m - 2], 0xFFFF);
        let got = u16::from(dec[m - 2]) | u16::from(dec[m - 1]) << 8;
        if crc != got {
            return;
        }
        if dec[0] == 0x10 && m == 5 {
            self.hid_key(dec[1], dec[2] != 0);
        }
    }

    /// One raw byte from the UART.
    pub fn rx_byte(&mut self, b: u8) {
        if b == 0 {
            if self.rx_len != 0 || self.rx_text == 0 {
                self.rx_process_run();
            }
            self.rx_len = 0;
            self.rx_text = 1;
            return;
        }
        if self.rx_len == 1 && self.rx[0] == 0x03 && Self::rx_text_byte(b) {
            // a raw Ctrl-C followed by text: it ends the sequence
            self.quit();
            self.rx_len = 0;
            self.rx_text = 1;
        } else if b == 0x03 && self.rx_len == 0 && self.rx_text != 0 {
            // could be a raw Ctrl-C or the COBS code byte of a packet starting with 0x03
            self.rx[0] = 0x03;
            self.rx_len = 1;
            self.rx_text = 0;
            return;
        }
        if (b == b'\r' || b == b'\n') && (self.rx_len == 0 || self.rx_text != 0) {
            if self.rx_len != 0 {
                self.rx_process_run();
            }
            self.rx_len = 0;
            self.rx_text = 1;
            return;
        }
        if usize::from(self.rx_len) < self.rx.len() {
            if self.rx_len == 0 {
                self.rx_text = u8::from(Self::rx_text_byte(b));
            } else if !Self::rx_text_byte(b) {
                self.rx_text = 0;
            }
            self.rx[usize::from(self.rx_len)] = b;
            self.rx_len += 1;
        } else {
            self.rx_text = 0;
        }
    }

    /// Advances time to `now_ms`.
    pub fn tick(&mut self, now_ms: u32) {
        let dt;
        if self.have_time {
            dt = now_ms.wrapping_sub(self.last_ms);
            self.last_ms = now_ms;
        } else {
            self.have_time = true;
            self.last_ms = now_ms;
            dt = 0;
        }
        // a lone raw Ctrl-C has no delimiter: take it after a short quiet time
        if self.rx_len != self.rx_last_len {
            self.rx_last_len = self.rx_len;
            self.rx_change_ms = now_ms;
        } else if self.rx_len == 1
            && self.rx[0] == 0x03
            && now_ms.wrapping_sub(self.rx_change_ms) >= 50
        {
            self.quit();
            self.rx_len = 0;
            self.rx_text = 1;
            self.rx_last_len = 0;
        }
        if self.done() || dt == 0 {
            return;
        }
        // the menu changes only with input; a running pattern (or its end overlay) every frame
        let running = self.panel.active().is_some();
        self.panel.input(Input::Tick(dt));
        if running {
            self.frame_acc += dt.min(500);
            while self.frame_acc >= FRAME_MS {
                self.frame_acc -= FRAME_MS;
                self.frame_due = true;
                self.dirty = true;
            }
        } else {
            self.frame_acc = 0;
        }
        if self.panel.active().is_some() != running {
            self.dirty = true; // a pattern ended back in the menu
        }
    }

    /// Renders the current state into [`Session::fb`] and finds what changed against what the
    /// receiver shows.
    pub fn draw(&mut self) {
        self.dirty = false; // cleared first: a key received during the send marks it again
        let Some(mut canvas) = Canvas::new(&mut self.fb, &self.shown) else {
            return;
        };
        self.panel.render(&mut canvas);
        self.changed = canvas.finish();
    }

    /// Sends HELLO/PALETTE/a whole frame when due, else only the changed spans of each changed
    /// area's rows and FRAME. Returns whether anything was sent. `buf` is
    /// [`dispenc::PACKET_MAX`] bytes of scratch.
    pub fn send(&mut self, buf: &mut [u8], mut put: impl FnMut(&[u8])) -> bool {
        let full = self.full_pending;
        let mut sent = full;
        if full {
            self.full_pending = false;
            self.frame_due = false;
            let n = dispenc::hello_pkt(W as u16, H as u16, 0, 0, buf);
            put(&buf[..n]);
            let n = dispenc::palette_pkt(0, &PALETTE, buf);
            put(&buf[..n]);
            // HELLO clears the receiver to index zero: everything not black is new
            self.shown.fill(0);
            self.changed = DirtyRects::diff(&self.shown, &self.fb);
        }
        let changed = self.changed;
        self.changed.clear();
        for r in changed.rects() {
            let (x0, x1) = (r.x as usize, r.right() as usize);
            for y in r.y as usize..r.bottom() as usize {
                self.poll_input();
                if self.done() {
                    return sent;
                }
                let row = y * W;
                let mut x = x0;
                while x < x1 {
                    if self.fb[row + x] == self.shown[row + x] {
                        x += 1;
                        continue;
                    }
                    let start = x;
                    let mut last = x;
                    let mut i = x + 1;
                    while i < x1 && i - last <= SPAN_JOIN {
                        if self.fb[row + i] != self.shown[row + i] {
                            last = i;
                        }
                        i += 1;
                    }
                    let span = row + start..row + last + 1;
                    let n = dispenc::pixels_pkt(span.start as u32, &self.fb[span.clone()], buf);
                    put(&buf[..n]);
                    self.shown[span.clone()].copy_from_slice(&self.fb[span]);
                    sent = true;
                    x = last + 1;
                }
            }
        }
        self.poll_input();
        if sent || self.frame_due {
            self.frame_due = false;
            let fr = self.frame_no;
            self.frame_no = fr.wrapping_add(1);
            let n = dispenc::frame_pkt(fr, buf);
            put(&buf[..n]);
            return true;
        }
        false
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use core::sync::atomic::{AtomicU32, Ordering};
    use dm_core::display::{Rx, RxEvent, Screen};
    use dm_panel_patterns::{Entry, PatternId};
    use std::boxed::Box;
    use std::vec;
    use std::vec::Vec;

    fn feed_key(g: &mut Session, usage: u8, down: bool) {
        let mut pkt = [0u8; 16];
        let n = dm_core::display::key(usage, down, &mut pkt).unwrap();
        for &b in &pkt[..n] {
            g.rx_byte(b);
        }
    }

    fn press(g: &mut Session, usage: u8) {
        feed_key(g, usage, true);
        feed_key(g, usage, false);
    }

    fn draw_send(g: &mut Session, wire: &mut Vec<u8>) -> bool {
        let mut buf = [0u8; dispenc::PACKET_MAX];
        g.draw();
        g.send(&mut buf, |p| wire.extend_from_slice(p))
    }

    /// A receiver: the Mate's decoder fed with the wire bytes; FRAME packets counted.
    struct Receiver {
        scr: Screen<Vec<u8>>,
        rx: Box<Rx>,
        frames: u32,
    }

    impl Receiver {
        fn new() -> Self {
            Self {
                scr: Screen::new(vec![0; W * H], vec![0; W * H]),
                rx: Box::new(Rx::new()),
                frames: 0,
            }
        }

        /// Feeds the wire bytes; true when the receiver then shows exactly `fb`.
        fn feed(&mut self, wire: &[u8], fb: &[u8]) -> bool {
            for &b in wire {
                if let RxEvent::Packet { ty, payload } = self.rx.byte(b)
                    && self.scr.apply(ty, payload, true)
                {
                    self.frames += 1;
                }
            }
            assert_eq!((self.scr.lost, self.scr.bad, self.rx.errors), (0, 0, 0));
            self.scr.shown() == fb
        }
    }

    #[test]
    fn menu_keys_wheel_and_pc_arrows() {
        let mut g = Session::new();
        g.init(0x1234_5678);
        assert_eq!(g.panel().selector().selected(), 0);
        press(&mut g, KEY_WHEEL_RIGHT);
        assert_eq!(g.panel().selector().selected(), 1);
        press(&mut g, KEY_UP);
        assert_eq!(g.panel().selector().selected(), 0, "Up = previous");
        press(&mut g, KEY_DOWN);
        press(&mut g, KEY_DOWN);
        assert_eq!(g.panel().selector().selected(), 2, "Down = next");
        press(&mut g, KEY_LEFT);
        press(&mut g, KEY_RIGHT);
        assert_eq!(
            g.panel().selector().selected(),
            2,
            "Left / Right do not browse"
        );
        press(&mut g, KEY_WHEEL_LEFT);
        press(&mut g, KEY_WHEEL_LEFT);
        press(&mut g, KEY_WHEEL_LEFT);
        assert_eq!(
            g.panel().selector().entry(),
            Entry::Exit,
            "wraps to the exit entry"
        );
        press(&mut g, KEY_ENTER);
        assert!(g.done(), "the exit entry ends the sequence");
    }

    #[test]
    fn keys_steer_a_pattern() {
        let mut g = Session::new();
        g.init(0x1234_5678);
        press(&mut g, KEY_SPACE);
        assert_eq!(g.panel().active(), Some(PatternId::Blocks));
        let mut wire = Vec::new();
        draw_send(&mut g, &mut wire);
        let before = g.fb;
        press(&mut g, KEY_UP);
        g.draw();
        assert_eq!(g.fb, before, "Up does nothing in a pattern");
        press(&mut g, KEY_LEFT);
        g.draw();
        assert_ne!(g.fb, before, "Left moves the piece");
        let moved = g.fb;
        press(&mut g, KEY_WHEEL_RIGHT);
        g.draw();
        assert_eq!(g.fb, before, "the wheel moves it back by a whole cell");
        assert_ne!(moved, before);
    }

    #[test]
    fn hello_full_frame_then_only_changes() {
        let mut g = Session::new();
        g.init(0x1234_5678);
        let mut wire = Vec::new();
        assert!(draw_send(&mut g, &mut wire));
        assert_eq!(g.frame_no, 1);
        let mut rcv = Receiver::new();
        assert!(rcv.feed(&wire, &g.fb));
        assert_eq!(rcv.frames, 1);
        let full = wire.len();
        assert!((40..40_000).contains(&full), "menu {full} B");

        // nothing changed: nothing sent
        wire.clear();
        assert!(!draw_send(&mut g, &mut wire));
        assert!(wire.is_empty());

        // a menu step: the two highlight bars only
        press(&mut g, KEY_WHEEL_RIGHT);
        wire.clear();
        assert!(draw_send(&mut g, &mut wire));
        assert!(
            wire.len() < full / 2,
            "menu step {} B of {full}",
            wire.len()
        );
        assert!(rcv.feed(&wire, &g.fb));

        // a pattern at 30 Hz: a frame marker per frame and small updates
        press(&mut g, KEY_ENTER);
        assert_eq!(g.panel().active(), Some(PatternId::Rally));
        wire.clear();
        draw_send(&mut g, &mut wire);
        assert!(rcv.feed(&wire, &g.fb));
        g.tick(1000);
        let frames = rcv.frames;
        for t in 1..=30 {
            g.tick(1000 + t * FRAME_MS);
            assert!(g.frame_due && g.dirty());
            wire.clear();
            assert!(draw_send(&mut g, &mut wire));
            assert!(wire.len() < 2000, "frame {t}: {} B", wire.len());
            assert!(rcv.feed(&wire, &g.fb));
        }
        assert_eq!(rcv.frames, frames + 30);

        // hello: HELLO + PALETTE + the whole picture again
        g.request_hello();
        wire.clear();
        draw_send(&mut g, &mut wire);
        let mut fresh = Receiver::new();
        assert!(fresh.feed(&wire, &g.fb));
    }

    #[test]
    fn rx_parser() {
        let mut g = Session::new();
        g.init(1);
        feed_key(&mut g, KEY_WHEEL_RIGHT, true);
        assert_eq!(g.panel().selector().selected(), 1);
        feed_key(&mut g, KEY_WHEEL_RIGHT, false);
        feed_key(&mut g, 0xE0, true);
        assert_eq!(
            g.panel().selector().selected(),
            1,
            "Ctrl alone does nothing"
        );
        feed_key(&mut g, KEY_ENTER, true);
        assert_eq!(g.panel().active(), Some(PatternId::Rally));
        g.full_pending = false;
        for &b in &[0, b'h', b'e', b'l', b'l', b'o', b'\r', b'\n', 0] {
            g.rx_byte(b);
        }
        assert!(g.full_pending, "hello asks for a full frame");
        assert!(!g.done());

        g.init(1);
        for &b in b"help\r\n" {
            g.rx_byte(b);
        }
        assert!(g.done(), "a text line ends the sequence");
        g.init(1);
        for &b in &[0x03u8, b'\r', b'\n'] {
            g.rx_byte(b);
        }
        assert!(g.done(), "Ctrl-C and a newline");
        g.init(1);
        g.rx_byte(0x03);
        assert!(!g.done());
        g.tick(0);
        g.tick(50);
        assert!(g.done(), "a lone Ctrl-C after a quiet time");

        g.init(1);
        let mut pkt = [0u8; 16];
        let n = dm_core::display::key(KEY_WHEEL_RIGHT, true, &mut pkt).unwrap();
        pkt[n / 2] ^= 0x55;
        for &b in &pkt[..n] {
            g.rx_byte(b);
        }
        assert_eq!(
            g.panel().selector().selected(),
            0,
            "a corrupted packet is dropped"
        );
    }

    static POLLS: AtomicU32 = AtomicU32::new(0);

    fn poll_count(_: &mut Session) {
        POLLS.fetch_add(1, Ordering::Relaxed);
    }

    #[test]
    fn input_is_serviced_while_sending() {
        POLLS.store(0, Ordering::Relaxed);
        let mut g = Session::new();
        g.init(1);
        g.set_rx_poll(Some(poll_count));
        g.draw();
        assert_eq!(POLLS.load(Ordering::Relaxed), 0, "draw has a stable state");
        let mut buf = [0u8; dispenc::PACKET_MAX];
        g.send(&mut buf, |_| {});
        assert!(POLLS.load(Ordering::Relaxed) > 0, "rx_poll during send");
    }

    #[test]
    fn the_menu_is_idle_without_input() {
        let mut g = Session::new();
        g.init(1);
        let mut wire = Vec::new();
        draw_send(&mut g, &mut wire);
        for t in 0..100 {
            g.tick(t * 10);
        }
        assert!(!g.dirty(), "no frames while the menu waits");
    }
}
