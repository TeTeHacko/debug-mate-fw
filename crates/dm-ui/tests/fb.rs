//! Canvas basics: bounds, clip, blending, wire order.
#![allow(missing_docs)]

use dm_ui::fb::to_wire_order;
use dm_ui::{Canvas, Rect, rgb565};

#[test]
fn needs_an_exactly_sized_buffer() {
    let mut a = [0u16; 10];
    assert!(Canvas::screen(&mut a).is_none());
    assert!(Canvas::new(&mut a, 5, 2).is_some());
    assert!(Canvas::new(&mut a, 5, 3).is_none());
}

#[test]
fn set_get_blend_and_fill() {
    let mut px = [0u16; 16];
    let mut c = Canvas::new(&mut px, 4, 4).unwrap();
    c.set(1, 1, 7);
    c.set(-1, 0, 9);
    c.set(4, 0, 9);
    assert_eq!(c.get(1, 1), Some(7));
    assert_eq!(c.get(4, 0), None);
    c.blend(2, 2, 0xFFFF, 0);
    assert_eq!(c.get(2, 2), Some(0));
    c.blend(2, 2, 0xFFFF, 15);
    assert_eq!(c.get(2, 2), Some(0xFFFF));
    c.set(3, 3, 0);
    c.blend(3, 3, 0xFFFF, 8); // about half
    let v = c.get(3, 3).unwrap();
    assert!((14..=17).contains(&((v >> 11) & 31)), "{v:#x}");
    assert!((29..=34).contains(&((v >> 5) & 63)), "{v:#x}");
    c.set_clip(Some(Rect::new(0, 0, 2, 1)));
    c.fill(5);
    assert_eq!(c.pixels().iter().filter(|&&p| p == 5).count(), 2);
    c.set_clip(None);
    c.fill_rect(Rect::new(-5, -1, 100, 3), 6);
    assert_eq!(c.pixels().iter().filter(|&&p| p == 6).count(), 8);
}

#[test]
fn rgb565_is_native_and_wire_order_swaps_bytes() {
    assert_eq!(rgb565(255, 0, 0), 0xF800);
    assert_eq!(rgb565(0, 255, 0), 0x07E0);
    assert_eq!(rgb565(0, 0, 255), 0x001F);
    let mut px = [0xF800u16, 0x1234];
    to_wire_order(&mut px);
    assert_eq!(px[0].to_ne_bytes(), [0xF8, 0x00]);
    assert_eq!(px[1].to_ne_bytes(), [0x12, 0x34]);
    to_wire_order(&mut px);
    assert_eq!(px, [0xF800, 0x1234]);
}
