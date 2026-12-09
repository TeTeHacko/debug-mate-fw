//! Bit-banged I2C master against a simulated device — the Rust twin of `test_bus()` in
//! `tests/native/test_i2c.cpp`.
use dm_core::swi2c::{I2cStatus, Pins, STRETCH_MAX, recover, xfer};

// A simulated I2C device on open-drain lines.
#[derive(PartialEq, Clone, Copy)]
enum St {
    Idle,
    Addr,
    Write,
    Read,
}

#[allow(clippy::struct_excessive_bools)] // the simulator mirrors the C struct
struct Sim {
    mscl: bool,
    msda: bool,        // master releases the line
    ssda: bool,        // device releases SDA
    hold_scl: bool,    // device holds SCL low forever (stuck)
    stretch: i32,      // get_scl() polls the device still holds SCL after a release
    stretch_each: i32, // stretch armed at every 9th clock (after ACK)
    addr: u8,
    present: bool,
    st: St,
    bit: i32,
    rbit: i32,
    sh: u8,
    cur: u8,
    ack_phase: bool,
    just_addressed: bool,
    m_ack: bool,
    written: Vec<u8>,
    to_read: Vec<u8>,
    rd: usize,
    starts: i32,
    stops: i32,
}

impl Sim {
    fn new() -> Self {
        Self {
            mscl: true,
            msda: true,
            ssda: true,
            hold_scl: false,
            stretch: 0,
            stretch_each: 0,
            addr: 0x44,
            present: true,
            st: St::Idle,
            bit: 0,
            rbit: 0,
            sh: 0,
            cur: 0,
            ack_phase: false,
            just_addressed: false,
            m_ack: false,
            written: vec![],
            to_read: vec![],
            rd: 0,
            starts: 0,
            stops: 0,
        }
    }

    fn scl(&self) -> bool {
        self.mscl && !self.hold_scl && self.stretch == 0
    }

    fn sda(&self) -> bool {
        self.msda && self.ssda
    }

    fn drive_bit(&mut self) {
        self.ssda = (self.cur >> (7 - self.rbit)) & 1 != 0;
    }

    fn change(&mut self, new_mscl: bool, new_msda: bool) {
        let (os, od) = (self.scl(), self.sda());
        self.mscl = new_mscl;
        self.msda = new_msda;
        let (ns, nd) = (self.scl(), self.sda());
        if os && ns && od && !nd {
            // START
            self.st = St::Addr;
            self.bit = 0;
            self.sh = 0;
            self.ack_phase = false;
            self.ssda = true;
            self.starts += 1;
            return;
        }
        if os && ns && !od && nd {
            // STOP
            self.st = St::Idle;
            self.ssda = true;
            self.stops += 1;
            return;
        }
        if !os && ns {
            // rising
            if self.ack_phase {
                if self.st == St::Read {
                    self.m_ack = !self.sda();
                }
            } else if self.st == St::Addr || self.st == St::Write {
                self.sh = self.sh << 1 | u8::from(self.sda());
                self.bit += 1;
            }
            return;
        }
        if os && !ns {
            // falling
            if self.ack_phase {
                self.ack_phase = false;
                self.ssda = true;
                if self.stretch_each != 0 {
                    self.stretch = self.stretch_each;
                }
                if self.st == St::Read {
                    if self.just_addressed || self.m_ack {
                        self.cur = if self.rd < self.to_read.len() {
                            self.rd += 1;
                            self.to_read[self.rd - 1]
                        } else {
                            0xFF
                        };
                        self.rbit = 0;
                        self.drive_bit();
                        self.rbit = 1;
                    } else {
                        self.st = St::Idle;
                    }
                    self.just_addressed = false;
                }
                return;
            }
            if self.st == St::Read {
                if self.rbit < 8 {
                    self.drive_bit();
                    self.rbit += 1;
                } else {
                    self.ssda = true; // the master's ACK / NACK
                    self.ack_phase = true;
                }
                return;
            }
            if (self.st == St::Addr || self.st == St::Write) && self.bit == 8 {
                if self.st == St::Addr {
                    if (self.sh >> 1) == self.addr && self.present {
                        self.st = if self.sh & 1 != 0 {
                            St::Read
                        } else {
                            St::Write
                        };
                        self.just_addressed = self.st == St::Read;
                        self.ssda = false;
                    } else {
                        self.st = St::Idle;
                        self.bit = 0;
                        return;
                    }
                } else {
                    self.written.push(self.sh);
                    self.ssda = false;
                }
                self.ack_phase = true;
                self.bit = 0;
                self.sh = 0;
            }
        }
    }
}

struct Bus {
    sim: Sim,
}

impl Pins for Bus {
    fn set_scl(&mut self, h: bool) {
        let d = self.sim.msda;
        self.sim.change(h, d);
    }
    fn set_sda(&mut self, h: bool) {
        let c = self.sim.mscl;
        self.sim.change(c, h);
    }
    fn get_scl(&mut self) -> bool {
        if self.sim.mscl && self.sim.stretch > 0 {
            self.sim.stretch -= 1;
            return false;
        }
        self.sim.scl()
    }
    fn get_sda(&mut self) -> bool {
        self.sim.sda()
    }
    fn half(&mut self) {}
}

fn bus() -> Bus {
    Bus { sim: Sim::new() }
}

#[test]
fn bus_transfers() {
    let mut b = bus();
    assert_eq!(
        xfer(&mut b, 0x44, &[], &mut []),
        I2cStatus::Ok,
        "probe present"
    );
    assert_eq!(
        xfer(&mut b, 0x45, &[], &mut []),
        I2cStatus::NackAddr,
        "probe absent"
    );
    assert!(
        b.sim.starts == 2 && b.sim.stops == 2 && b.sim.sda() && b.sim.scl(),
        "start/stop, bus idle after"
    );

    // write 2 bytes, repeated START, read 6
    let mut b = bus();
    b.sim.to_read = vec![0x66, 0x66, 0x93, 0x80, 0x00, 0xA2];
    let mut r = [0u8; 6];
    assert_eq!(
        xfer(&mut b, 0x44, &[0x24, 0x00], &mut r),
        I2cStatus::Ok,
        "write + read"
    );
    assert_eq!(b.sim.written, vec![0x24, 0x00], "written");
    assert_eq!(r.as_slice(), b.sim.to_read.as_slice(), "read");
    assert!(
        b.sim.starts == 2 && b.sim.rd == 6,
        "repeated start, 6 bytes"
    );

    // direct read (no write phase) with clock stretching after every byte
    let mut b = bus();
    b.sim.to_read = vec![0x1C, 0x80];
    b.sim.stretch_each = 50;
    let mut r2 = [0u8; 2];
    assert!(
        xfer(&mut b, 0x44, &[], &mut r2) == I2cStatus::Ok && r2 == [0x1C, 0x80],
        "read with stretching: {r2:x?}"
    );
    assert!(
        b.sim.written.is_empty() && b.sim.starts == 1,
        "no write phase"
    );

    // stretching beyond the limit
    let mut b = bus();
    b.sim.stretch_each = STRETCH_MAX as i32 + 10;
    assert_eq!(
        xfer(&mut b, 0x44, &[1], &mut []),
        I2cStatus::Stretch,
        "stretch timeout"
    );

    // stuck SDA: a device mid-read holding a 0 -> recovery clocks it out
    let mut b = bus();
    b.sim.st = St::Read;
    b.sim.cur = 0x00;
    b.sim.rbit = 3;
    b.sim.ssda = false;
    assert_eq!(
        xfer(&mut b, 0x44, &[], &mut []),
        I2cStatus::BusStuck,
        "xfer refuses a stuck bus"
    );
    let rec = recover(&mut b);
    assert!(
        rec.status == I2cStatus::Ok && rec.sda_low && !rec.scl_low,
        "recovered"
    );
    assert!(
        b.sim.sda() && b.sim.scl() && b.sim.st == St::Idle,
        "idle after recovery"
    );
    assert_eq!(
        xfer(&mut b, 0x44, &[], &mut []),
        I2cStatus::Ok,
        "usable again"
    );

    // SCL held low: nothing to do
    let mut b = bus();
    b.sim.hold_scl = true;
    let rec = recover(&mut b);
    assert!(
        rec.status == I2cStatus::BusStuck && rec.scl_low,
        "SCL stuck"
    );
}

#[test]
fn status_names() {
    // the strings of `dm_i2c_status_name[]`, indexed by the C status values
    let names = [
        "ok",
        "no ACK",
        "data NACK",
        "bus stuck",
        "clock stretch timeout",
    ];
    let all = [
        I2cStatus::Ok,
        I2cStatus::NackAddr,
        I2cStatus::NackData,
        I2cStatus::BusStuck,
        I2cStatus::Stretch,
    ];
    for (i, s) in all.iter().enumerate() {
        assert_eq!(*s as usize, i);
        assert_eq!(s.name(), names[i]);
    }
}
