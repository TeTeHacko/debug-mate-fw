//! The fast paths of `rounded_rect` and `corner_mask` (rows filled at once, the coverage computed
//! only near the edges) draw exactly what the per-pixel originals drew: those are kept here as
//! the reference and both run over many shapes, borders, fills, clips and radii.
#![allow(
    missing_docs,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::many_single_char_names
)]

use dm_ui::draw::{Border, COL_BG, corner_mask, rounded_rect};
use dm_ui::fb::mix8;
use dm_ui::{Canvas, HEIGHT, Rect, WIDTH};

fn coverage(px: i32, py: i32, r: Rect, radius: i32) -> u8 {
    if r.w <= 0 || r.h <= 0 {
        return 0;
    }
    let rad = radius.clamp(0, r.w.min(r.h) / 2) as f32;
    let x = (px as f32 + 0.5 - (r.x as f32 + r.w as f32 / 2.0)).abs();
    let y = (py as f32 + 0.5 - (r.y as f32 + r.h as f32 / 2.0)).abs();
    let qx = x - (r.w as f32 / 2.0 - rad);
    let qy = y - (r.h as f32 / 2.0 - rad);
    let d = if qx > 0.0 && qy > 0.0 {
        libm::sqrtf(qx * qx + qy * qy)
    } else {
        qx.max(qy)
    } - rad;
    let c = (0.5 - d).clamp(0.0, 1.0);
    (c * 255.0 + 0.5) as u8
}

fn rounded_rect_ref(
    c: &mut Canvas,
    r: Rect,
    radius: i32,
    fill: Option<u16>,
    border: Option<Border>,
) {
    let vis = r.intersect(c.clip());
    let bw = border.map_or(0, |b| b.width);
    let inner = Rect::new(r.x + bw, r.y + bw, r.w - 2 * bw, r.h - 2 * bw);
    let inner_r = (radius - bw).max(0);
    for y in vis.y..vis.y + vis.h {
        for x in vis.x..vis.x + vis.w {
            let outer = coverage(x, y, r, radius);
            if outer == 0 {
                continue;
            }
            let inn = if border.is_some() {
                coverage(x, y, inner, inner_r)
            } else {
                255
            };
            match (fill, border) {
                (Some(f), Some(b)) => c.blend8(x, y, mix8(b.color, f, inn), outer),
                (Some(f), None) => c.blend8(x, y, f, outer),
                (None, Some(b)) => {
                    let a = u32::from(outer) * u32::from(255 - inn) / 255;
                    c.blend8(x, y, b.color, a as u8);
                }
                (None, None) => {}
            }
        }
    }
}

fn corner_mask_ref(c: &mut Canvas, radius: i32) {
    let b = c.bounds();
    let r = radius.clamp(0, b.w.min(b.h) / 2);
    for (cx, cy) in [(0, 0), (b.w - r, 0), (0, b.h - r), (b.w - r, b.h - r)] {
        for y in cy..cy + r {
            for x in cx..cx + r {
                let cv = coverage(x, y, b, r);
                if cv < 255 {
                    c.blend8(x, y, COL_BG, 255 - cv);
                }
            }
        }
    }
}

/// A screen of varied pixels, so that blending shows.
fn background() -> Vec<u16> {
    (0..WIDTH * HEIGHT)
        .map(|i| (i as u32).wrapping_mul(2_654_435_761) as u16)
        .collect()
}

struct Rng(u32);
impl Rng {
    fn next(&mut self, n: i32) -> i32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 % n as u32) as i32
    }
}

#[test]
fn rounded_rect_as_per_pixel() {
    let mut rng = Rng(0x1234_5678);
    for _ in 0..5000 {
        let r = Rect::new(
            rng.next(320) - 20,
            rng.next(260) - 20,
            rng.next(300),
            rng.next(250),
        );
        let radius = rng.next(90);
        let fill = (rng.next(3) > 0).then(|| rng.next(0x10000) as u16);
        let border = (rng.next(2) == 0).then(|| Border {
            color: rng.next(0x10000) as u16,
            width: rng.next(25),
        });
        let clip = (rng.next(3) == 0)
            .then(|| Rect::new(rng.next(200), rng.next(200), rng.next(200), rng.next(200)));
        let (mut a, mut b) = (background(), background());
        let mut ca = Canvas::screen(&mut a).unwrap();
        let mut cb = Canvas::screen(&mut b).unwrap();
        ca.set_clip(clip);
        cb.set_clip(clip);
        rounded_rect(&mut ca, r, radius, fill, border);
        rounded_rect_ref(&mut cb, r, radius, fill, border);
        assert!(
            a == b,
            "{r:?} radius {radius} fill {fill:?} border {border:?} clip {clip:?}"
        );
    }
}

#[test]
fn corner_mask_as_per_pixel() {
    for radius in [0, 1, 2, 3, 5, 8, 13, 20, 40, 79, 80, 81, 119, 120, 200] {
        let (mut a, mut b) = (background(), background());
        corner_mask(&mut Canvas::screen(&mut a).unwrap(), radius);
        corner_mask_ref(&mut Canvas::screen(&mut b).unwrap(), radius);
        assert!(a == b, "radius {radius}");
    }
}
