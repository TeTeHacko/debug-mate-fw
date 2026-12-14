//! Boot area update checks, commit plans and the commit executor — the Rust twin of
//! `tests/native/test_bootarea.cpp`, over the same vectors (`tests/vectors/bootarea`).
#![allow(
    clippy::many_single_char_names,
    clippy::items_after_statements,
    clippy::format_collect
)]
use dm_core::bootarea::{
    self as ba, BlRef, Cause, FlashOps, Info, MAX_PARTS, OpKind, Plan, Range, Table,
};
use dm_core::hash::{md5, sha256};
use dm_core::ota::{Error, Ota, State, Target};
use std::fs;

// ── a minimal JSON reader (the vectors file only) ──

#[derive(Debug, Clone)]
enum J {
    Null,
    Num(u64),
    Bool(bool),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    fn get(&self, k: &str) -> &J {
        match self {
            J::Obj(o) => o.iter().find(|(n, _)| n == k).map_or(&J::Null, |(_, v)| v),
            _ => &J::Null,
        }
    }
    fn has(&self, k: &str) -> bool {
        !matches!(self.get(k), J::Null)
    }
    fn s(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => panic!("not a string: {self:?}"),
        }
    }
    fn u(&self) -> u64 {
        match self {
            J::Num(n) => *n,
            J::Bool(b) => u64::from(*b),
            _ => panic!("not a number: {self:?}"),
        }
    }
    fn a(&self) -> &[J] {
        match self {
            J::Arr(a) => a,
            _ => panic!("not an array: {self:?}"),
        }
    }
}

struct P<'a>(&'a [u8], usize);

impl P<'_> {
    fn ws(&mut self) {
        while self.0[self.1].is_ascii_whitespace() {
            self.1 += 1;
        }
    }
    fn eat(&mut self, c: u8) {
        self.ws();
        assert_eq!(self.0[self.1], c, "at {}", self.1);
        self.1 += 1;
    }
    fn str(&mut self) -> String {
        self.eat(b'"');
        let st = self.1;
        while self.0[self.1] != b'"' {
            self.1 += 1;
        }
        self.1 += 1;
        String::from_utf8(self.0[st..self.1 - 1].to_vec()).unwrap()
    }
    fn val(&mut self) -> J {
        self.ws();
        match self.0[self.1] {
            b'{' => {
                self.1 += 1;
                let mut o = vec![];
                loop {
                    self.ws();
                    if self.0[self.1] == b'}' {
                        self.1 += 1;
                        return J::Obj(o);
                    }
                    if self.0[self.1] == b',' {
                        self.1 += 1;
                        continue;
                    }
                    let k = self.str();
                    self.eat(b':');
                    o.push((k, self.val()));
                }
            }
            b'[' => {
                self.1 += 1;
                let mut a = vec![];
                loop {
                    self.ws();
                    if self.0[self.1] == b']' {
                        self.1 += 1;
                        return J::Arr(a);
                    }
                    if self.0[self.1] == b',' {
                        self.1 += 1;
                        continue;
                    }
                    a.push(self.val());
                }
            }
            b'"' => J::Str(self.str()),
            b't' => {
                self.1 += 4;
                J::Bool(true)
            }
            b'f' => {
                self.1 += 5;
                J::Bool(false)
            }
            b'n' => {
                self.1 += 4;
                J::Null
            }
            _ => {
                let st = self.1;
                while self.0[self.1].is_ascii_digit() {
                    self.1 += 1;
                }
                J::Num(
                    std::str::from_utf8(&self.0[st..self.1])
                        .unwrap()
                        .parse()
                        .unwrap(),
                )
            }
        }
    }
}

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/vectors/bootarea/");

fn file(name: &str) -> Vec<u8> {
    fs::read(format!("{DIR}{name}")).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn vectors() -> J {
    let t = fs::read(format!("{DIR}vectors.json")).unwrap();
    P(&t, 0).val()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn cause_name(c: Cause) -> &'static str {
    c.name()
}

fn parse(name: &str) -> (Cause, Table) {
    let mut raw = file(name);
    raw.resize(0x1000.max(raw.len()), 0xFF);
    let mut t = Table::default();
    let c = ba::table_parse(&raw, &mut t);
    (c, t)
}

#[test]
fn hashes() {
    assert_eq!(
        hex(&sha256(b"abc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        hex(&sha256(b"")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    let l = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
    assert_eq!(
        hex(&sha256(l)),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );
    assert_eq!(hex(&md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
    assert_eq!(hex(&md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
    assert_eq!(hex(&md5(l)), "8215ef0796a20bcaaae116d3876c664a");
    // against the sha2 crate, over lengths around the block boundaries
    use sha2::Digest;
    let data: Vec<u8> = (0..300u32).map(|i| (i * 7 + 3) as u8).collect();
    for n in 0..data.len() {
        let want = sha2::Sha256::digest(&data[..n]);
        assert_eq!(
            sha256(&data[..n]).as_slice(),
            want.as_slice(),
            "sha256 of {n}"
        );
    }
}

#[test]
fn bootloaders() {
    let v = vectors();
    let r = v.get("ref");
    let r = BlRef {
        spi_mode: r.get("spi_mode").u() as u8,
        spi_speed_size: r.get("spi_speed_size").u() as u8,
        chip_rev: r.get("chip_rev").u() as u16,
    };
    for e in v.get("bootloaders").a() {
        let img = file(e.get("file").s());
        let (c, info) = ba::bl_check(&img, &r);
        assert_eq!(cause_name(c), e.get("err").s(), "{}", e.get("file").s());
        if e.has("length") {
            let f = e.get("file").s();
            assert_eq!(u64::from(info.length), e.get("length").u(), "{f} length");
            assert_eq!(u64::from(info.generation), e.get("generation").u(), "{f}");
            assert_eq!(hex(&info.sha256), e.get("sha256").s(), "{f} sha");
        }
    }
}

#[test]
fn tables() {
    let v = vectors();
    for e in v.get("tables").a() {
        let (c, t) = parse(e.get("file").s());
        assert_eq!(cause_name(c), e.get("err").s(), "{}", e.get("file").s());
        if e.has("n") {
            assert_eq!(t.n as u64, e.get("n").u(), "{} n", e.get("file").s());
            assert_eq!(hex(&t.md5), e.get("md5").s(), "{} md5", e.get("file").s());
        }
    }
    for e in v.get("compat").a() {
        let (c, cur) = parse(e.get("cur").s());
        assert_eq!(c, Cause::Ok);
        let (c, new) = parse(e.get("new").s());
        assert_eq!(c, Cause::Ok);
        let mut erase = [Range::default(); MAX_PARTS];
        let r = ba::table_compat(&cur, &new, e.get("need_storage").u() != 0, &mut erase);
        let name = match r {
            Ok(_) => "OK",
            Err(c) => c.name(),
        };
        assert_eq!(
            name,
            e.get("err").s(),
            "{} -> {}",
            e.get("cur").s(),
            e.get("new").s()
        );
        if let Ok(n) = r {
            let want = e.get("erase").a();
            assert_eq!(n, want.len(), "{} erases", e.get("new").s());
            for (i, w) in want.iter().enumerate() {
                assert_eq!(
                    (u64::from(erase[i].offset), u64::from(erase[i].size)),
                    (w.a()[0].u(), w.a()[1].u())
                );
            }
        }
    }
}

fn check_plan(p: &Plan, e: &J, what: &str) {
    let want = e.get("ops").a();
    assert_eq!(p.n, want.len(), "{what}: ops");
    for (i, (o, w)) in p.ops().iter().zip(want).enumerate() {
        let k = match o.kind {
            OpKind::Erase => "erase",
            OpKind::Write => "write",
            OpKind::Verify => "verify",
        };
        let w = w.a();
        assert_eq!(
            (k, u64::from(o.addr), u64::from(o.src), u64::from(o.len)),
            (w[0].s(), w[1].u(), w[2].u(), w[3].u()),
            "{what}: op {i}"
        );
    }
    assert_eq!(p.restart as u64, e.get("restart").u(), "{what}: restart");
    for k in 0..3 {
        assert_eq!(p.cut[k] as u64, e.get("cut").a()[k].u(), "{what}: cut {k}");
    }
}

#[test]
fn plans() {
    let v = vectors();
    for e in v.get("plans").get("bootloader").a() {
        let p = Plan::bootloader(e.get("length").u() as u32);
        check_plan(&p, e, "bootloader plan");
    }
    for e in v.get("plans").get("table").a() {
        let r: Vec<Range> = e
            .get("erase")
            .a()
            .iter()
            .map(|x| Range {
                offset: x.a()[0].u() as u32,
                size: x.a()[1].u() as u32,
            })
            .collect();
        check_plan(&Plan::table(&r), e, "table plan");
    }
}

// ── executing a plan on a simulated flash, with cuts ──

struct Sim {
    flash: Vec<u8>,
    staged: Vec<u8>,
    snap: Vec<u8>,
    cut_seen: bool,
    fail_verify: u32,
    last_write: u32,
    erased: usize,
}

impl Sim {
    fn new() -> Self {
        Self {
            flash: vec![0xFF; 0x80_0000],
            staged: vec![],
            snap: vec![],
            cut_seen: false,
            fail_verify: 0,
            last_write: 0,
            erased: 0,
        }
    }
}

impl FlashOps for Sim {
    fn erase(&mut self, a: u32, l: u32) -> bool {
        assert!(
            a.is_multiple_of(0x1000) && l.is_multiple_of(0x1000),
            "erase alignment {a:x} {l:x}"
        );
        self.flash[a as usize..(a + l) as usize].fill(0xFF);
        self.erased += 1;
        true
    }
    fn write(&mut self, a: u32, src: u32, l: u32) -> bool {
        for i in 0..l as usize {
            assert_eq!(
                self.flash[a as usize + i],
                0xFF,
                "write to a non-erased byte"
            );
            self.flash[a as usize + i] = self.staged[src as usize + i];
        }
        if self.fail_verify > 0 && a == 0x100 {
            self.flash[a as usize] ^= 1; // a bit that did not take
            self.fail_verify -= 1;
        }
        self.last_write = a;
        true
    }
    fn verify(&mut self, a: u32, src: u32, l: u32) -> bool {
        self.flash[a as usize..(a + l) as usize] == self.staged[src as usize..(src + l) as usize]
    }
    fn cut(&mut self) {
        self.snap = self.flash.clone();
        self.cut_seen = true;
    }
}

#[test]
fn bootloader_commit() {
    let (old, new) = (file("bl_gen1.bin"), file("bl_gen3.bin"));
    let r = BlRef {
        spi_mode: 2,
        spi_speed_size: 0x3F,
        chip_rev: 2,
    };
    assert_eq!(ba::bl_check(&new, &r).0, Cause::Ok, "new image");
    let p = Plan::bootloader(new.len() as u32);
    for cut in 0..=3 {
        let mut s = Sim::new();
        s.flash[..old.len()].copy_from_slice(&old);
        s.staged.clone_from(&new);
        assert_eq!(ba::run(&p, &mut s, cut), (true, 1), "cut {cut}: committed");
        assert_eq!(&s.flash[..new.len()], &new[..], "cut {cut}: the new image");
        if cut > 0 {
            assert!(s.cut_seen, "cut {cut} seen");
            // the ROM must reject the torn state: sector 0 is erased, so byte 0 is not 0xE9
            assert!(
                s.snap[..old.len()] != old[..] && s.snap[0] == 0xFF && s.snap[0x80] == 0xFF,
                "cut {cut}: the ROM rejects the torn state"
            );
        }
        assert_eq!(s.last_write, 0, "cut {cut}: the header is the last write");
    }
    // a bit that does not take on the first two tries: committed on the third
    let mut s = Sim::new();
    s.flash[..old.len()].copy_from_slice(&old);
    s.staged.clone_from(&new);
    s.fail_verify = 2;
    assert_eq!(ba::run(&p, &mut s, 0), (true, 3));
    assert_eq!(s.erased, 3 * 6, "every try erased the 6 sectors again");
    // three failures: the executor gives up
    let mut f = Sim::new();
    f.flash[..old.len()].copy_from_slice(&old);
    f.staged.clone_from(&new);
    f.fail_verify = 3;
    assert_eq!(ba::run(&p, &mut f, 0), (false, ba::TRIES));
}

#[test]
fn table_commit() {
    let (mut a, mut b) = (file("table_A.bin"), file("table_B.bin"));
    a.resize(0x1000, 0xFF);
    b.resize(0x1000, 0xFF);
    let (mut ta, mut tb) = (Table::default(), Table::default());
    assert_eq!(ba::table_parse(&a, &mut ta), Cause::Ok);
    assert_eq!(ba::table_parse(&b, &mut tb), Cause::Ok);
    let mut erase = [Range::default(); MAX_PARTS];
    let n = ba::table_compat(&ta, &tb, false, &mut erase).unwrap();
    assert_eq!(n, 2, "A -> B erases");
    let p = Plan::table(&erase[..n]);
    for cut in 0..=3 {
        let mut s = Sim::new();
        s.flash[0x8000..0x9000].copy_from_slice(&a);
        s.flash[0x72_0000..0x72_0000 + 0xE_0000].fill(0xAB); // the old storage
        s.staged.clone_from(&b);
        assert_eq!(ba::run(&p, &mut s, cut), (true, 1), "table cut {cut}");
        assert_eq!(
            &s.flash[0x8000..0x9000],
            &b[..],
            "table cut {cut}: B in flash"
        );
        assert!(
            s.flash[0x72_0000] == 0xFF && s.flash[0x7E_0000] == 0xFF,
            "storage and coredump erased"
        );
        assert_eq!(s.last_write, 0x8000, "the first entry is the last write");
        if cut > 0 {
            // at the cut the table is the old one, erased, or without its first entry: valid-old
            // or rejected, never a different layout that passes
            let mut t = Table::default();
            let c = ba::table_parse(&s.snap[0x8000..0x9000], &mut t);
            let is_old = s.snap[0x8000..0x9000] == a[..];
            assert!(
                is_old || c != Cause::Ok,
                "table cut {cut}: torn state accepted"
            );
            assert_eq!(cut == 1, is_old, "table cut {cut}: old={is_old}");
        }
    }
}

#[test]
fn ota_targets() {
    let mut o = Ota::new();
    assert!(o.begin_target(Target::Bootloader, 0x7000, 0));
    assert_eq!((o.state, o.target), (State::Busy, Target::Bootloader));
    assert_eq!(o.status_pack(false)[3], 1, "target in the status");
    o.begin_target(Target::Bootloader, 0x8001, 0);
    assert_eq!(
        (o.state, o.err),
        (State::Error, Error::Size),
        "bootloader over 0x8000"
    );
    o.begin_target(Target::Table, 0x1000, 0);
    assert_eq!(o.state, State::Busy, "table 0x1000");
    o.begin_target(Target::Table, 0x1001, 0x38_0000);
    assert_eq!(
        (o.state, o.err),
        (State::Error, Error::Size),
        "the app slot's size is ignored"
    );
    o.begin(1000, 0x38_0000);
    assert_eq!(
        (o.state, o.target),
        (State::Busy, Target::App),
        "an app begin resets the target"
    );
    o.fail(Error::Same, 0);
    assert_eq!((o.state, o.err), (State::Error, Error::Same));
    assert_eq!(Error::Commit as u8, 12);
    o.begin_target(Target::Table, 0x1000, 0);
    assert_eq!(
        (o.err, o.state),
        (Error::Ok, State::Busy),
        "a new begin starts over"
    );
    assert_eq!(Target::from_wire(2), Some(Target::Table));
    assert_eq!(Target::from_wire(3), None);
}

#[test]
fn info_layout() {
    let mut i = Info {
        generation: 2,
        flags: ba::INFO_DIRTY,
        bl_sha256: [0xAA; 32],
        bl_length: 22368,
        table_md5: [0xBB; 16],
        ..Info::default()
    };
    i.idf_ver[..6].copy_from_slice(b"v6.1.1");
    let o = i.pack();
    assert_eq!(o.len(), 92);
    assert!(o[0] == 2 && o[4] == 1 && o[5] == 0 && o[8] == b'v' && o[40] == 0xAA && o[71] == 0xAA);
    assert!(o[72] == 0x60 && o[73] == 0x57 && o[76] == 0xBB && o[91] == 0xBB);
    assert_eq!(
        (Cause::TFixed.rule(), Cause::TMd5.rule(), Cause::Ok.rule()),
        (2, 1, 0)
    );
}
