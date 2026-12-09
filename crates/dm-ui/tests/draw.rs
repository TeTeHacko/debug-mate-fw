//! The drawing primitives and formatting helpers.
#![allow(missing_docs)]

mod common;

use common::buffer;
use dm_ui::draw::{
    Anchor, Border, COL_FG, COL_RED, SCREEN, corner_mask, hline, label_size, line_aa, place,
    rounded_rect,
};
use dm_ui::fonts::MONTSERRAT_20;
use dm_ui::model::{g4, si};
use dm_ui::{Canvas, Rect};

const A: u16 = 0xF800;
const B: u16 = 0x001F;

#[test]
fn rounded_rect_fill_border_and_corners() {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    let r = Rect::new(20, 20, 100, 60);
    rounded_rect(&mut c, r, 20, Some(B), Some(Border { color: A, width: 3 }));
    // the straight border, the inside, outside untouched
    assert_eq!(c.get(70, 20), Some(A));
    assert_eq!(c.get(70, 22), Some(A));
    assert_eq!(c.get(70, 23), Some(B));
    assert_eq!(c.get(20, 50), Some(A));
    assert_eq!(c.get(70, 50), Some(B));
    assert_eq!(c.get(70, 19), Some(0));
    assert_eq!(c.get(120, 50), Some(0));
    // the corner pixel is outside the arc, the arc itself is antialiased
    assert_eq!(c.get(20, 20), Some(0));
    let arc = c.get(26, 25).unwrap();
    assert!(arc != 0 && arc != A && arc != B, "{arc:#x}");
}

#[test]
fn rounded_rect_without_fill_leaves_the_inside() {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    c.fill_rect(Rect::new(0, 0, 296, 240), B);
    rounded_rect(
        &mut c,
        Rect::new(10, 10, 50, 50),
        0,
        None,
        Some(Border { color: A, width: 2 }),
    );
    assert_eq!(c.get(10, 10), Some(A));
    assert_eq!(c.get(11, 59), Some(A));
    assert_eq!(c.get(12, 12), Some(B));
    assert_eq!(c.get(35, 35), Some(B));
}

#[test]
fn corner_mask_blackens_only_the_corners() {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    c.fill(COL_FG);
    corner_mask(&mut c, 80);
    for (x, y) in [(0, 0), (295, 0), (0, 239), (295, 239), (5, 5)] {
        assert_eq!(c.get(x, y), Some(0), "({x}, {y})");
    }
    for (x, y) in [(148, 0), (0, 120), (80, 80), (148, 120), (295, 120)] {
        assert_eq!(c.get(x, y), Some(COL_FG), "({x}, {y})");
    }
    // on the arc 80 px from the corner's center at 45 degrees: about (80 - 56.6, 80 - 56.6)
    let arc = c.get(23, 23).unwrap();
    assert!(arc != 0 && arc != COL_FG);
}

#[test]
fn lines() {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    line_aa(&mut c, (10.0, 20.5), (50.0, 20.5), 3.0, COL_RED);
    assert_eq!(c.get(30, 20), Some(COL_RED));
    assert_eq!(c.get(30, 19), Some(COL_RED));
    assert_eq!(c.get(30, 21), Some(COL_RED));
    assert_eq!(c.get(30, 23), Some(0));
    assert!(c.get(8, 20).unwrap() != 0, "round cap");
    hline(&mut c, 0, 100, 296, A);
    assert_eq!(c.get(295, 100), Some(A));
}

#[test]
fn placement_is_lvgls() {
    let p = Rect::new(10, 20, 100, 50);
    assert_eq!(place(p, Anchor::TopMid, 31, 10, 0, -2), (10 + 50 - 15, 18));
    assert_eq!(
        place(p, Anchor::Center, 31, 11, 1, 4),
        (10 + 50 - 15 + 1, 20 + 25 - 5 + 4)
    );
    assert_eq!(
        place(p, Anchor::BottomMid, 30, 16, 0, -8),
        (45, 20 + 50 - 16 - 8)
    );
    assert_eq!(place(SCREEN, Anchor::TopRight, 20, 10, 0, 0), (276, 0));
}

#[test]
fn label_extent() {
    let (w, h) = label_size(&MONTSERRAT_20, "ab\nabcd\n");
    assert_eq!(h, 3 * 22);
    assert_eq!(w, MONTSERRAT_20.text_width("abcd"));
}

#[test]
fn number_formats_follow_c() {
    assert_eq!(si(5.020, "V").as_str(), "5.020 V");
    assert_eq!(si(3.508e-3, "A").as_str(), "3.508 mA");
    assert_eq!(si(17.61e-3, "W").as_str(), "17.61 mW");
    assert_eq!(si(0.0, "A").as_str(), "0.000 A");
    assert_eq!(g4(2.4).as_str(), "2.4");
    assert_eq!(g4(12.0).as_str(), "12");
    assert_eq!(g4(60.0).as_str(), "60");
    assert_eq!(g4(300.0).as_str(), "300");
    assert_eq!(g4(0.12345).as_str(), "0.1235");
}
