//! Port of `tests/native/test_remote.cpp` (status layout for `tools/dmctl.py`
//! `"<BBBBIfffffIIII"`, sampler layout, baud decoding), plus a check of every request number
//! against `components/dm_core/include/dm_remote.h` and `tools/dmctl.py`'s constants.
use dm_proto::remote::{self, SamplerStatus, Status, req};

fn u32le(p: &[u8]) -> u32 {
    u32::from_le_bytes(p[..4].try_into().unwrap())
}

fn f32le(p: &[u8]) -> f32 {
    f32::from_bits(u32le(p))
}

#[test]
fn esp32s3_diag_reset_word_matches_esp_idf() {
    for (rom, wire) in [
        (0x01, 1),
        (0x03, 3),
        (0x05, 8),
        (0x07, 6),
        (0x08, 5),
        (0x09, 7),
        (0x0B, 7),
        (0x0C, 3),
        (0x0D, 7),
        (0x0F, 9),
        (0x10, 7),
        (0x11, 7),
        (0x12, 7),
        (0x13, 0),
        (0x14, 0),
        (0x15, 11),
        (0x16, 11),
        (0x17, 0),
        (0xFF, 0),
    ] {
        assert_eq!(
            remote::esp32s3_diag_reset_word(Some(rom)),
            [wire, 0, 0, 0],
            "ROM reset reason {rom:#04x}"
        );
    }
    assert_eq!(remote::esp32s3_diag_reset_word(None), [0; 4]);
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
        backlight: 65,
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
    assert!(
        b[44] == 65 && remote::STATUS_SIZE == 45,
        "backlight byte after the 44 B of the older reply"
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
        lcd_flushes: 321,
        lcd_pixels: 654_321,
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
    assert!(
        u32le(&b[36..]) == 321 && u32le(&b[40..]) == 654_321,
        "lcd counters"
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
        ("GET_VIEW", req::GET_VIEW),
        ("CLIENT", req::CLIENT),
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
fn view_and_prefs_commands() {
    use dm_proto::remote::{Command, VIEW_SIZE};
    let s = Command::GetView.spec().unwrap();
    assert_eq!(
        (s.request_type, s.request, s.value, s.index, s.length),
        (0xC0, req::GET_VIEW, 0, 0, VIEW_SIZE as u16)
    );
    // query: all keep, 8-byte reply
    let s = Command::Prefs {
        saver_minutes: None,
        back_leds: None,
        wake: false,
        rotation: None,
        boot_screen: None,
        wheel_inverted: None,
        uart_timestamps: None,
        disp_inside: None,
    }
    .spec()
    .unwrap();
    assert_eq!(
        (s.request, s.value, s.index, s.length),
        (req::PREFS, 0xFFFF, 0, 8)
    );
    // set the wheel inverted, runtime UI options, saver 5, boot last, rotation 180, wake
    let s = Command::Prefs {
        saver_minutes: Some(5),
        back_leds: Some(false),
        wake: true,
        rotation: Some(1),
        boot_screen: Some(3),
        wheel_inverted: Some(true),
        uart_timestamps: Some(true),
        disp_inside: Some(false),
    }
    .spec()
    .unwrap();
    assert_eq!(
        (s.value, s.index),
        (
            0x0005,
            1 | (2 << 1) | (2 << 4) | (1 << 6) | (2 << 8) | (4 << 12)
        )
    );
    assert_eq!(remote::prefs_wheel(s.index), Some(true));
    assert_eq!(remote::prefs_wheel_bits(Some(false)), 1 << 1);
    assert_eq!(remote::prefs_wheel_bits(None), 0);
    assert_eq!(remote::prefs_wheel(0), None);
    assert_eq!(remote::prefs_wheel(3 << 1), None);
    assert_eq!(remote::prefs_uart_ts(s.index), Some(true));
    assert_eq!(remote::prefs_uart_ts_bits(Some(false)), 1 << 4);
    assert_eq!(remote::prefs_uart_ts_bits(None), 0);
    assert_eq!(remote::prefs_uart_ts(3 << 4), None);
    assert_eq!(remote::prefs_disp_inside(s.index), Some(false));
    assert_eq!(remote::prefs_disp_inside_bits(Some(true)), 2 << 6);
    assert_eq!(remote::prefs_disp_inside_bits(None), 0);
    assert_eq!(remote::prefs_disp_inside(3 << 6), None);
}

#[test]
fn loopback_flags() {
    let mut s = Status::default();
    assert_eq!(s.loopback(), None, "old firmware: unknown, not off");
    s.flags = remote::STATUS_FLAG_LOOPBACK_KNOWN;
    assert_eq!(s.loopback(), Some(false));
    s.flags |= remote::STATUS_FLAG_LOOPBACK;
    assert_eq!(s.loopback(), Some(true));
    s.flags = remote::STATUS_FLAG_LOOPBACK;
    assert_eq!(s.loopback(), None, "the validity bit guards the state");
}

#[test]
fn client_hello() {
    use dm_proto::remote::{CLIENT_TIMEOUT_MS, CLIENT_VERSION, ClientKind, Command};
    let header = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../components/dm_core/include/dm_remote.h"
    ))
    .unwrap();
    // the kinds, the version and the timeout as the C header / dm_client.h have them
    for (name, kind) in [
        ("DM_CLIENT_NONE = 0", ClientKind::None),
        ("DM_CLIENT_ANDROID = 1", ClientKind::Android),
        ("DM_CLIENT_DMCTL = 2", ClientKind::Dmctl),
        ("DM_CLIENT_WEB = 3", ClientKind::Web),
        ("DM_CLIENT_TUI = 4", ClientKind::Tui),
    ] {
        assert!(header.contains(name), "{name}");
        let wire = name.rsplit(' ').next().unwrap().parse::<u16>().unwrap();
        assert_eq!(kind as u16, wire);
        assert_eq!(ClientKind::from_wire(wire), kind);
    }
    assert!(header.contains(&format!("#define DM_CLIENT_VERSION {CLIENT_VERSION} ")));
    let client_h = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../components/dm_core/include/dm_client.h"
    ))
    .unwrap();
    assert!(client_h.contains(&format!("DM_CLIENT_TIMEOUT_MS {CLIENT_TIMEOUT_MS}u")));
    assert_eq!(ClientKind::from_wire(5), ClientKind::None, "a future kind");
    assert_eq!(ClientKind::from_wire(0xFFFF), ClientKind::None);

    let s = Command::Client {
        kind: ClientKind::Android,
    }
    .spec()
    .unwrap();
    assert_eq!(
        (
            s.request_type,
            s.request,
            s.value,
            s.index,
            s.length,
            s.data
        ),
        (0x40, req::CLIENT, 1, 1, 0, &[][..])
    );
    let s = Command::Client {
        kind: ClientKind::None,
    }
    .spec()
    .unwrap();
    assert_eq!((s.request, s.value), (req::CLIENT, 0));
}
