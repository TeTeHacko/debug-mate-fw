//! Text rendering: bounding boxes, blending, clipping, alignment, and a PNG sample sheet.
#![allow(missing_docs, clippy::many_single_char_names)]

mod common;

use common::{BG, FG, buffer, ink_bbox, write_png};
use dm_ui::fonts::{MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_28, MONTSERRAT_48};
use dm_ui::text::{draw_text, draw_text_aligned};
use dm_ui::{Align, Canvas, Font, HEIGHT, Rect, WIDTH, rgb565};

fn all() -> [(&'static str, &'static Font); 4] {
    [
        ("14", &MONTSERRAT_14),
        ("20", &MONTSERRAT_20),
        ("28", &MONTSERRAT_28),
        ("48", &MONTSERRAT_48),
    ]
}

/// Ink may stick out of the advance box by the glyph overhang (a few px), never out of the line (descenders may overshoot it by a px or two).
fn assert_inside_line(f: &Font, text: &str, x: i32, y: i32) {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    let w = draw_text(&mut c, f, text, x, y, FG);
    assert_eq!(w, f.text_width(text));
    let b = ink_bbox(&c, BG).expect("ink");
    let slack = i32::from(f.line_height) / 8 + 2;
    assert!(b.x >= x - slack, "{text:?} left {b:?}");
    assert!(b.x + b.w <= x + w + slack, "{text:?} right {b:?}");
    assert!(b.y >= y, "{text:?} top {b:?}");
    assert!(
        b.y + b.h <= y + i32::from(f.line_height) + 2, // descenders may overshoot a px or two
        "{text:?} bottom {b:?}"
    );
}

#[test]
fn ink_stays_in_the_expected_box() {
    for (_, f) in all() {
        for text in ["12.34 mA", "µA ±0.5 °C", "Hjgpq_(", "·"] {
            assert_inside_line(f, text, 10, 20);
        }
    }
}

#[test]
fn space_draws_nothing_and_advances() {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    assert_eq!(
        draw_text(&mut c, &MONTSERRAT_28, "   ", 5, 5, FG),
        3 * MONTSERRAT_28.text_width(" ")
    );
    assert!(ink_bbox(&c, BG).is_none());
}

#[test]
fn full_alpha_pixels_have_the_exact_color_and_edges_blend() {
    let red = rgb565(255, 0, 0);
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    draw_text(&mut c, &MONTSERRAT_48, "I", 50, 50, red);
    let vals: Vec<u16> = c.pixels().iter().copied().filter(|&p| p != BG).collect();
    assert!(vals.contains(&red), "solid core");
    // Every blended value is a dark-to-full red: no green or blue leaks in.
    assert!(
        vals.iter().all(|p| p.trailing_zeros() >= 11),
        "pure red ramp"
    );
    assert!(vals.iter().any(|&p| p != red), "anti-aliased edge");
}

#[test]
fn blends_over_the_existing_background() {
    let bg = rgb565(0, 0, 255);
    let mut px = vec![bg; WIDTH * HEIGHT];
    let mut c = Canvas::screen(&mut px).unwrap();
    draw_text(&mut c, &MONTSERRAT_20, "Ag", 4, 4, FG);
    assert!(c.pixels().contains(&FG));
    // Outside the text the background is untouched.
    assert_eq!(c.get(WIDTH as i32 - 1, HEIGHT as i32 - 1), Some(bg));
    // Every pixel is bg, fg or a mix of the two: blue never decreases below the background's.
    assert!(c.pixels().iter().all(|p| p & 31 == 31));
}

#[test]
fn clips_to_the_canvas() {
    for (x, y) in [
        (-20, 5),
        (WIDTH as i32 - 15, 5),
        (5, -8),
        (5, HEIGHT as i32 - 8),
        (-500, -500),
        (1000, 1000),
    ] {
        let mut px = buffer();
        let mut c = Canvas::screen(&mut px).unwrap();
        draw_text(&mut c, &MONTSERRAT_28, "12.34 mA", x, y, FG); // must not panic
        let _ = ink_bbox(&c, BG);
    }
    // Partly off the left edge: the visible part equals the same text drawn in a wider canvas.
    let mut a = buffer();
    let mut ca = Canvas::screen(&mut a).unwrap();
    draw_text(&mut ca, &MONTSERRAT_28, "88", -10, 10, FG);
    let mut b = buffer();
    let mut cb = Canvas::screen(&mut b).unwrap();
    draw_text(&mut cb, &MONTSERRAT_28, "88", 30, 10, FG);
    for y in 0..HEIGHT as i32 {
        for x in 0..40 {
            assert_eq!(ca.get(x, y), cb.get(x + 40, y), "({x},{y})");
        }
    }
}

#[test]
fn clips_to_the_clip_rect() {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    let clip = Rect::new(30, 25, 40, 12);
    c.set_clip(Some(clip));
    draw_text(&mut c, &MONTSERRAT_28, "WWWWW", 20, 20, FG);
    let b = ink_bbox(&c, BG).expect("ink");
    assert_eq!(b.intersect(clip), b, "{b:?} inside {clip:?}");
    // A clip outside the canvas draws nothing; lifting it restores drawing.
    c.set_clip(Some(Rect::new(-50, -50, 40, 40)));
    draw_text(&mut c, &MONTSERRAT_28, "x", 0, 0, 0x1234);
    assert!(c.pixels().iter().all(|&p| p != 0x1234));
    c.set_clip(None);
    assert_eq!(c.clip(), c.bounds());
}

#[test]
fn alignment_in_a_box() {
    let area = Rect::new(20, 40, 200, 30);
    let f = &MONTSERRAT_20;
    let text = "12.34 mA";
    let w = f.text_width(text);
    let bbox = |align| {
        let mut px = buffer();
        let mut c = Canvas::screen(&mut px).unwrap();
        draw_text_aligned(&mut c, f, text, area, align, FG);
        ink_bbox(&c, BG).unwrap()
    };
    let (l, m, r) = (bbox(Align::Left), bbox(Align::Center), bbox(Align::Right));
    assert!(l.x >= area.x && l.x <= area.x + 3, "{l:?}");
    assert!(
        r.x + r.w <= area.x + area.w && r.x + r.w >= area.x + area.w - 3,
        "{r:?}"
    );
    let mid = m.x + m.w / 2;
    assert!((mid - (area.x + area.w / 2)).abs() <= 2, "{m:?}");
    // The same text only shifts: widths of the ink agree.
    assert_eq!(l.w, m.w);
    assert_eq!(m.w, r.w);
    assert_eq!(r.x - l.x, area.w - w);
}

#[test]
fn aligned_text_is_cut_at_the_box_and_the_clip_is_restored() {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    let area = Rect::new(50, 50, 30, 30);
    let before = c.clip();
    draw_text_aligned(&mut c, &MONTSERRAT_28, "WWWWWWWW", area, Align::Left, FG);
    let b = ink_bbox(&c, BG).unwrap();
    assert_eq!(b.intersect(area), b);
    assert_eq!(c.clip(), before);
}

/// Renders one sample line per font size to
/// `target/tmp/dm-ui-samples.png` (`$CARGO_TARGET_TMPDIR`, i.e. `<workspace>/target/tmp/`; not
/// committed) for looking at.
#[test]
fn render_sample_sheet() {
    let mut px = vec![rgb565(0, 0, 0); WIDTH * HEIGHT];
    let mut c = Canvas::screen(&mut px).unwrap();
    let mut y = 2;
    for (_, f) in all() {
        draw_text(
            &mut c,
            f,
            "12.34 mA µA ±0.5 °C",
            4,
            y,
            rgb565(255, 255, 255),
        );
        y += i32::from(f.line_height) + 2;
        draw_text(&mut c, f, "Hamburgefonstiv 0123", 4, y, rgb565(255, 200, 0));
        y += i32::from(f.line_height) + 2;
    }
    assert!(y < HEIGHT as i32 + 60);
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("dm-ui-samples.png");
    write_png(&path, c.pixels(), WIDTH, HEIGHT);
    assert!(path.metadata().unwrap().len() > 1000);
}
