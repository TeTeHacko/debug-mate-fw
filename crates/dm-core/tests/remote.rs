//! Port of `tests/native/test_remote.cpp` (status layout for `tools/dmctl.py`
//! `"<BBBBIfffffIIII"`, sampler layout, baud decoding), plus a check of every request number
//! against `components/dm_core/include/dm_remote.h` and `tools/dmctl.py`'s constants.
use dm_core::remote::{self, SamplerStatus, Status, req};

fn u32le(p: &[u8]) -> u32 {
    u32::from_le_bytes(p[..4].try_into().unwrap())
}

fn f32le(p: &[u8]) -> f32 {
    f32::from_bits(u32le(p))
}

#[test]
fn status_layout() {
    let s = Status {
        target: 1,
        range: 2,
        flags: remote::STATUS_FLAG_INA_OK | remote::STATUS_FLAG_USB_OPEN,
        baud: 921_600,
        voltage_v: 5.0,
        current_a: 0.00742,
        power_w: 0.0371,
        charge_ah: 1e-6,
        energy_wh: 5e-6,
        elapsed_s: 3600,
        uart_rx: 123_456,
        uart_tx: 42,
        uptime_ms: 0xDEAD_BEEF,
    };
    let b = s.pack();
    assert_eq!(b.len(), remote::STATUS_SIZE);
    assert!(
        b[0] == remote::REMOTE_VERSION && b[1] == 1 && b[2] == 2 && b[3] == 5,
        "header"
    );
    assert_eq!(u32le(&b[4..]), 921_600, "baud");
    assert!(
        f32le(&b[8..]) == 5.0 && f32le(&b[12..]) == 0.00742 && f32le(&b[16..]) == 0.0371,
        "U I P"
    );
    assert!(f32le(&b[20..]) == 1e-6 && f32le(&b[24..]) == 5e-6, "Ah Wh");
    assert!(
        u32le(&b[28..]) == 3600
            && u32le(&b[32..]) == 123_456
            && u32le(&b[36..]) == 42
            && u32le(&b[40..]) == 0xDEAD_BEEF,
        "u32 fields"
    );
}

#[test]
fn baud() {
    assert_eq!(
        remote::baud(0xC200, 0x0001),
        Some(115_200),
        "115200 = 0x1C200"
    );
    assert_eq!(remote::baud(0x1000, 0x000E), Some(921_600), "921600");
    assert_eq!(remote::baud(0, 0), None, "0 Bd");
    assert_eq!(remote::baud(0xFFFF, 0xFFFF), None, "garbage");
    assert_eq!(
        remote::baud(0x4B40, 0x004C),
        Some(5_000_000),
        "5 Mbd is the limit"
    );
    assert_eq!(remote::baud(0x4B41, 0x004C), None, "above 5 Mbd");
}

#[test]
fn sampler_layout() {
    let s = SamplerStatus {
        sample_rate: 5000,
        alert_rate: 4998,
        i2c_errors: 3,
        range_switches: 7,
        blanked: 14,
        win_min_a: 0.0071,
        win_max_a: 0.052,
        stream_frames: 123_456,
        stream_dropped: 9,
    };
    let b = s.pack();
    assert_eq!(b.len(), remote::SAMPLER_STATUS_SIZE);
    assert!(
        u32le(&b) == 5000
            && u32le(&b[4..]) == 4998
            && u32le(&b[8..]) == 3
            && u32le(&b[12..]) == 7
            && u32le(&b[16..]) == 14,
        "u32"
    );
    assert!(f32le(&b[20..]) == 0.0071 && f32le(&b[24..]) == 0.052, "f32");
    assert!(
        u32le(&b[28..]) == 123_456 && u32le(&b[32..]) == 9,
        "stream counters"
    );
}

/// Every `DM_REQ_X = 0xNN` of the C header must equal `req::X`.
#[test]
fn request_numbers_match_c_header() {
    let header = include_str!("../../../components/dm_core/include/dm_remote.h");
    let mut table: Vec<(&str, u8)> = vec![
        ("GET_STATUS", req::GET_STATUS),
        ("SET_TARGET", req::SET_TARGET),
        ("SET_BAUD", req::SET_BAUD),
        ("RESET_STATS", req::RESET_STATS),
        ("BOOTLOADER", req::BOOTLOADER),
        ("GET_MONITOR", req::GET_MONITOR),
        ("GET_VERSION", req::GET_VERSION),
        ("PATTERN", req::PATTERN),
        ("SET_CORNER", req::SET_CORNER),
        ("GET_CORNER", req::GET_CORNER),
        ("GET_SAMPLER", req::GET_SAMPLER),
        ("INA_READ", req::INA_READ),
        ("SET_VIEW", req::SET_VIEW),
        ("HEAP", req::HEAP),
        ("AUTOBAUD", req::AUTOBAUD),
        ("LOG", req::LOG),
        ("LOOPBACK", req::LOOPBACK),
        ("COMP", req::COMP),
        ("SCREENSHOT", req::SCREENSHOT),
        ("SCREEN_READ", req::SCREEN_READ),
        ("INPUT", req::INPUT),
        ("BACKLIGHT", req::BACKLIGHT),
        ("CHART", req::CHART),
        ("TARGET", req::TARGET),
        ("PORT_LIVE", req::PORT_LIVE),
        ("I2C", req::I2C),
        ("I2C_RESULT", req::I2C_RESULT),
        ("IO_OUT", req::IO_OUT),
        ("EMU", req::EMU),
        ("LA", req::LA),
        ("PULLUP", req::PULLUP),
        ("LA_READ", req::LA_READ),
        ("OTA", req::OTA),
        ("COREDUMP", req::COREDUMP),
        ("COREDUMP_READ", req::COREDUMP_READ),
        ("DARK", req::DARK),
        ("DIAG", req::DIAG),
        ("PORT", req::PORT),
        ("PINS", req::PINS),
        ("UART_TX", req::UART_TX),
        ("STATS", req::STATS),
        ("STREAM", req::STREAM),
    ];
    // PREFS: compared with the C header (it has been there since the screen saver settings)
    if header.contains("DM_REQ_PREFS") {
        table.push(("PREFS", req::PREFS));
    }
    let mut seen = 0;
    for line in header.lines() {
        let Some(rest) = line.trim_start().strip_prefix("DM_REQ_") else {
            continue;
        };
        let Some((name, tail)) = rest.split_once('=') else {
            continue;
        };
        let val = tail.trim().split(',').next().unwrap().trim();
        let val = u8::from_str_radix(val.trim_start_matches("0x"), 16).unwrap();
        let name = name.trim();
        let (_, ours) = table
            .iter()
            .find(|(n, _)| *n == name)
            .unwrap_or_else(|| panic!("{name} missing"));
        assert_eq!(*ours, val, "{name}");
        seen += 1;
    }
    assert_eq!(seen, table.len(), "same set of requests");
}

#[test]
fn emu_request_layout() {
    use dm_core::i2cemu::EmuKind;
    use dm_core::remote::{EMU_SIZE, emu};
    // dmctl: struct.pack("<BBI4f", kind, addr, t, *v)
    let mut d = vec![3u8, 0x76];
    d.extend_from_slice(&1_765_000_000u32.to_le_bytes());
    for v in [21.5f32, 1013.25, f32::NAN, 0.0] {
        d.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(d.len(), EMU_SIZE);
    let r = emu(&d).expect("parsed");
    assert_eq!(r.kind, EmuKind::from_raw(3));
    assert_eq!((r.addr, r.unix_s), (0x76, 1_765_000_000));
    assert_eq!(r.values[..2], [21.5, 1013.25]);
    assert!(r.values[2].is_nan());
    assert!(emu(&d[..21]).is_none(), "length");
    d[0] = 200;
    assert!(emu(&d).is_none(), "kind");
}
