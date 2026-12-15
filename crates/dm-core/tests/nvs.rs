//! Reading the C firmware's settings from its NVS partition.
//!
//! `data/c-nvs.bin` is made by ESP-IDF's own generator from `data/c-nvs.csv`:
//! `python -m esp_idf_nvs_partition_gen generate c-nvs.csv c-nvs.bin 0x6000` (IDF 6.1 env).
#![allow(missing_docs)]

use dm_core::nvs::{PAGE, get_i32};
use dm_core::settings::Settings;

const IMAGE: &[u8] = include_bytes!("data/c-nvs.bin");

#[test]
fn values_of_the_dm_namespace() {
    assert_eq!(get_i32(IMAGE, "dm", "baud"), Some(230_400));
    assert_eq!(get_i32(IMAGE, "dm", "bl"), Some(80));
    assert_eq!(get_i32(IMAGE, "dm", "corner_r"), Some(74));
    assert_eq!(
        get_i32(IMAGE, "other", "bl"),
        Some(10),
        "the same key in another namespace"
    );
    assert_eq!(get_i32(IMAGE, "dm", "name"), None, "a string, not an i32");
    assert_eq!(get_i32(IMAGE, "dm", "missing"), None);
    assert_eq!(get_i32(IMAGE, "nope", "bl"), None);
    assert_eq!(
        get_i32(IMAGE, "dm", "b"),
        None,
        "a prefix of a key is not the key"
    );
}

#[test]
fn settings_taken_over() {
    let s = Settings::from_c_nvs(IMAGE).expect("settings found");
    assert_eq!(
        s,
        Settings {
            grove: false,
            baud: 230_400,
            power_view: 2,
            backlight: 80,
            port_mode: 1,
            i2c_role: 1,
            pullups: true,
            corner_r: 74,
            ..Settings::default()
        }
    );
}

#[test]
fn an_empty_partition_has_nothing() {
    let blank = vec![0xFF; 6 * PAGE];
    assert_eq!(get_i32(&blank, "dm", "bl"), None);
    assert_eq!(Settings::from_c_nvs(&blank), None);
}

/// One page: header (state, seq, version 0xFE), the bitmap, the given entries in order.
fn page(seq: u32, entries: &[([u8; 32], u8)]) -> Vec<u8> {
    let mut p = vec![0xFF; PAGE];
    p[0..4].copy_from_slice(&0xFFFF_FFFEu32.to_le_bytes());
    p[4..8].copy_from_slice(&seq.to_le_bytes());
    p[8] = 0xFE;
    for (i, (e, state)) in entries.iter().enumerate() {
        let b = &mut p[32 + i / 4];
        *b = *b & !(0b11 << ((i % 4) * 2)) | state << ((i % 4) * 2);
        p[64 + i * 32..96 + i * 32].copy_from_slice(e);
    }
    p
}

fn entry(ns: u8, ty: u8, key: &str, data: &[u8]) -> [u8; 32] {
    let mut e = [0xFF; 32];
    e[0] = ns;
    e[1] = ty;
    e[2] = 1;
    e[8..24].fill(0);
    e[8..8 + key.len()].copy_from_slice(key.as_bytes());
    e[24..24 + data.len()].copy_from_slice(data);
    e
}

#[test]
fn the_newest_write_wins() {
    const W: u8 = 0b10;
    const ERASED: u8 = 0b00;
    let ns = entry(0, 0x01, "dm", &[1]);
    let bl = |v: i32| entry(1, 0x14, "bl", &v.to_le_bytes());
    // page 1 (seq 7) is written after page 0 (seq 3), stored first in the partition
    let mut nvs = page(7, &[(bl(60), W)]);
    nvs.extend(page(3, &[(ns, W), (bl(100), ERASED), (bl(90), W)]));
    assert_eq!(
        get_i32(&nvs, "dm", "bl"),
        Some(60),
        "the later page's value"
    );
    let nvs = page(3, &[(ns, W), (bl(100), W), (bl(40), ERASED)]);
    assert_eq!(
        get_i32(&nvs, "dm", "bl"),
        Some(100),
        "an erased entry is ignored"
    );
}

/// The C firmware's keys beyond the generated image: `saver`, `backleds`, `boot`, `lastpg` and `rot` (the display
/// rotation, an i32 of 0 / 1) are read from an NVS built here.
#[test]
fn the_c_firmwares_display_and_saver_keys() {
    const W: u8 = 0b10;
    let ns = entry(0, 0x01, "dm", &[1]);
    let key = |k: &str, v: i32| entry(1, 0x14, k, &v.to_le_bytes());
    let nvs = page(
        1,
        &[
            (ns, W),
            (key("saver", 30), W),
            (key("backleds", 0), W),
            (key("rot", 1), W),
            (key("boot", 3), W),
            (key("lastpg", 2), W),
        ],
    );
    let s = Settings::from_c_nvs(&nvs).expect("settings found");
    assert_eq!((s.saver_min, s.back_leds, s.rotation), (30, false, 1));
    assert_eq!((s.boot_screen, s.last_page), (3, 2));
    assert!(
        !s.wheel_invert,
        "an old NVS without winv keeps the current direction"
    );
    let inverted = page(1, &[(ns, W), (key("rot", 1), W), (key("winv", 1), W)]);
    assert!(Settings::from_c_nvs(&inverted).expect("found").wheel_invert);
    let only_rot = page(1, &[(ns, W), (key("rot", 1), W)]);
    let s = Settings::from_c_nvs(&only_rot).expect("a lone key is enough");
    assert_eq!(s.rotation, 1);
    assert_eq!(
        s.saver_min,
        Settings::default().saver_min,
        "the rest: defaults"
    );
}
