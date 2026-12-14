//! `EMU` OUT data (the rest of the remote protocol is tested in `dm-proto`).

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
