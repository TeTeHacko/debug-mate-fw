//! Who talks to the Mate over USB (`dm_client`): the client's hello (`CLIENT`, `dm_proto::remote`)
//! and its heartbeat, and the icon the menu's PC status line shows for it while the last hello is
//! younger than [`CLIENT_TIMEOUT_MS`]. The icons are the 14 x 14 one-bit pictures of C's
//! `dm_client.c` (the same rows, checked by a test).

use crate::remote::{CLIENT_TIMEOUT_MS, ClientKind};

/// What the status line draws (`dm_client_icon_t`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    /// The Android app.
    Android,
    /// A PC: `dmctl`, `dmctl web`, `dmctl tui`.
    Pc,
}

impl Icon {
    /// The icon of a client kind; none for [`ClientKind::None`] (`dm_client_icon`).
    #[must_use]
    pub const fn of(kind: ClientKind) -> Option<Self> {
        match kind {
            ClientKind::None => None,
            ClientKind::Android => Some(Self::Android),
            ClientKind::Dmctl | ClientKind::Web | ClientKind::Tui => Some(Self::Pc),
        }
    }

    /// Its rows, `#` = ink, `.` = background (`dm_client_icon_rows`).
    #[must_use]
    pub const fn rows(self) -> &'static [&'static str; ICON_SIZE] {
        match self {
            Self::Android => &ANDROID,
            Self::Pc => &PC,
        }
    }
}

/// Width and height of an icon, px (`DM_CLIENT_ICON_SIZE`).
pub const ICON_SIZE: usize = 14;

/// The Android robot: antennae, the dome with two eyes, the body with arms and legs.
const ANDROID: [&str; ICON_SIZE] = [
    "..#........#..",
    "...#......#...",
    "....######....",
    "..##########..",
    ".###.####.###.",
    ".###.####.###.",
    ".############.",
    "..............",
    "#.##########.#",
    "#.##########.#",
    "#.##########.#",
    "..##########..",
    "...##....##...",
    "...##....##...",
];

/// A PC monitor with a prompt on its screen, on a stand.
const PC: [&str; ICON_SIZE] = [
    "##############",
    "#............#",
    "#.#..........#",
    "#..#.........#",
    "#...#........#",
    "#..#.........#",
    "#.#..####....#",
    "#............#",
    "##############",
    "......##......",
    "......##......",
    "...########...",
    "..............",
    "..............",
];

/// The last hello (`dm_client_t`).
#[derive(Clone, Copy, Debug)]
pub struct Client {
    kind: ClientKind,
    version: u8,
    seen_ms: u32,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    /// No hello yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            kind: ClientKind::None,
            version: 0,
            seen_ms: 0,
        }
    }

    /// A `CLIENT` request at `now_ms` (`dm_client_hello`): wValue the kind (an unknown one is
    /// none), wIndex's low byte the hello version.
    pub fn hello(&mut self, w_value: u16, w_index: u16, now_ms: u32) {
        self.kind = ClientKind::from_wire(w_value);
        self.version = w_index as u8;
        self.seen_ms = now_ms;
    }

    /// The client's hello version.
    #[must_use]
    pub const fn version(&self) -> u8 {
        self.version
    }

    /// The kind of a client heard from within [`CLIENT_TIMEOUT_MS`] (the clock may wrap), else
    /// [`ClientKind::None`] (`dm_client_current`).
    #[must_use]
    pub fn current(&self, now_ms: u32) -> ClientKind {
        if now_ms.wrapping_sub(self.seen_ms) >= CLIENT_TIMEOUT_MS {
            ClientKind::None
        } else {
            self.kind
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::CLIENT_HEARTBEAT_MS;

    #[test]
    fn hello_heartbeat_timeout() {
        let mut c = Client::new();
        assert_eq!(c.current(0), ClientKind::None);
        assert_eq!(c.current(100_000), ClientKind::None);
        c.hello(1, 1, 1000);
        assert_eq!(c.version(), 1);
        assert_eq!(c.current(1000), ClientKind::Android);
        assert_eq!(c.current(1000 + CLIENT_TIMEOUT_MS - 1), ClientKind::Android);
        assert_eq!(c.current(1000 + CLIENT_TIMEOUT_MS), ClientKind::None);
        let mut t = 2000;
        while t < 20_000 {
            c.hello(3, 1, t);
            assert_eq!(c.current(t + CLIENT_HEARTBEAT_MS - 1), ClientKind::Web);
            t += CLIENT_HEARTBEAT_MS;
        }
        c.hello(2, 1, 30_000);
        assert_eq!(c.current(30_001), ClientKind::Dmctl);
        c.hello(0, 1, 30_002);
        assert_eq!(c.current(30_003), ClientKind::None, "cleared");
        c.hello(77, 0x0102, 40_000);
        assert_eq!(c.current(40_001), ClientKind::None, "unknown kind");
        assert_eq!(c.version(), 2, "the low byte");
        c.hello(4, 1, 0xFFFF_FF00);
        assert_eq!(c.current(0x100), ClientKind::Tui, "across the wrap");
        assert_eq!(
            c.current(0xFFFF_FF00u32.wrapping_add(CLIENT_TIMEOUT_MS)),
            ClientKind::None
        );
    }

    #[test]
    fn icons() {
        assert_eq!(Icon::of(ClientKind::None), None);
        assert_eq!(Icon::of(ClientKind::Android), Some(Icon::Android));
        for k in [ClientKind::Dmctl, ClientKind::Web, ClientKind::Tui] {
            assert_eq!(Icon::of(k), Some(Icon::Pc));
        }
    }
}
