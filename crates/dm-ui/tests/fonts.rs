//! Glyph lookup, metrics against LVGL's built-in fonts, text widths.
#![allow(missing_docs)]

use dm_ui::Font;

/// One expected glyph: char, `adv_w`, `box_w`, `box_h`, `ofs_x`, `ofs_y`.
type Expect = (char, u16, u8, u8, i8, i8);
use dm_ui::fonts::{
    MONTSERRAT_14, MONTSERRAT_14_TABULAR, MONTSERRAT_20, MONTSERRAT_20_TABULAR, MONTSERRAT_28,
    MONTSERRAT_28_TABULAR, MONTSERRAT_48, MONTSERRAT_48_TABULAR,
};

const FONTS: [(u8, &Font); 4] = [
    (14, &MONTSERRAT_14),
    (20, &MONTSERRAT_20),
    (28, &MONTSERRAT_28),
    (48, &MONTSERRAT_48),
];

/// The same four with tabular digits ([`FONTS`] keeps the TTF's proportional ones).
const TABULAR: [(u8, &Font); 4] = [
    (14, &MONTSERRAT_14_TABULAR),
    (20, &MONTSERRAT_20_TABULAR),
    (28, &MONTSERRAT_28_TABULAR),
    (48, &MONTSERRAT_48_TABULAR),
];

#[test]
fn lookup_covers_ascii_and_extras() {
    for (size, f) in FONTS {
        for c in (0x20u8..=0x7E)
            .map(char::from)
            .chain(['°', '±', 'µ', '·', '…', '←', '→'])
        {
            let g = f.glyph(c).unwrap_or_else(|| panic!("missing {c:?}"));
            assert_eq!(u32::from(g.cp), c as u32);
        }
        // 14 px also has the PC status line's 13 LVGL symbols (`menu.rs` draw_pcbar)
        assert_eq!(f.glyphs.len(), 95 + 7 + if size == 14 { 13 } else { 0 });
        assert!(f.glyphs.windows(2).all(|w| w[0].cp < w[1].cp), "sorted");
        assert!(f.glyph('€').is_none());
        assert!(f.glyph('😀').is_none());
        assert_eq!(f.glyph_or_fallback('€'), f.glyph('?').unwrap());
        assert_eq!(f.glyph_or_fallback('😀'), f.glyph('?').unwrap());
    }
}

#[test]
fn line_metrics_match_lvgl() {
    let got: Vec<_> = FONTS
        .iter()
        .map(|(_, f)| (f.line_height, f.base_line))
        .collect();
    assert_eq!(got, [(16, 3), (22, 4), (30, 5), (52, 9)]);
}

/// `(char, adv_w, box_w, box_h, ofs_x, ofs_y)` read from LVGL's `lv_font_montserrat_<size>.c`;
/// `tools/gen_rust_fonts.py --compare-lvgl` checks every ASCII advance, these are a sample.
#[test]
fn glyph_metrics_match_lvgl_builtin() {
    let lvgl: [(u8, [Expect; 4]); 4] = [
        (
            14,
            [
                ('m', 237, 13, 8, 1, 0),
                ('1', 83, 4, 10, 0, 0),
                ('H', 182, 9, 10, 1, 0),
                ('W', 252, 16, 10, 0, 0),
            ],
        ),
        (
            20,
            [
                ('m', 338, 19, 11, 1, 0),
                ('1', 118, 6, 14, 0, 0),
                ('H', 260, 13, 14, 2, 0),
                ('W', 360, 22, 14, 0, 0),
            ],
        ),
        (
            28,
            [
                ('m', 474, 26, 15, 2, 0),
                ('1', 166, 8, 20, 0, 0),
                ('H', 364, 18, 20, 2, 0),
                ('W', 504, 31, 20, 0, 0),
            ],
        ),
        (
            48,
            [
                ('m', 812, 43, 26, 4, 0),
                ('1', 284, 13, 34, 0, 0),
                ('H', 624, 29, 34, 5, 0),
                ('W', 865, 52, 34, 1, 0),
            ],
        ),
    ];
    for (size, glyphs) in lvgl {
        let f = FONTS.iter().find(|(s, _)| *s == size).unwrap().1;
        for (c, adv, bw, bh, ox, oy) in glyphs {
            let g = f.glyph(c).unwrap();
            assert_eq!(
                (g.adv_w, g.box_w, g.box_h, g.ofs_x, g.ofs_y),
                (adv, bw, bh, ox, oy),
                "{size} {c:?}"
            );
        }
    }
}

#[test]
fn advances_round_like_lvgl() {
    let g = MONTSERRAT_14.glyph('1').unwrap(); // 83 / 16 = 5.19
    assert_eq!(g.advance(), 5);
    let g = MONTSERRAT_14.glyph('m').unwrap(); // 237 / 16 = 14.81
    assert_eq!(g.advance(), 15);
    let g = MONTSERRAT_14.glyph(' ').unwrap(); // 60 / 16 = 3.75
    assert_eq!(g.advance(), 4);
}

/// Widths computed from the built-in fonts' `adv_w` with `(adv_w + 8) >> 4` per glyph.
#[test]
fn text_widths() {
    let expected = [
        (14, [62, 37, 9]),
        (20, [89, 53, 13]),
        (28, [126, 74, 19]),
        (48, [215, 125, 32]),
    ];
    for (size, w) in expected {
        let f = FONTS.iter().find(|(s, _)| *s == size).unwrap().1;
        assert_eq!(f.text_width("12.34 mA"), w[0], "{size}");
        assert_eq!(f.text_width("Hello"), w[1], "{size}");
        assert_eq!(f.text_width("0"), w[2], "{size}");
        assert_eq!(f.text_width(""), 0);
    }
    // A missing character is measured as '?'.
    assert_eq!(MONTSERRAT_20.text_width("€"), MONTSERRAT_20.text_width("?"));
}

/// Every digit is laid out in one cell (the widest), its ink centred: a number keeps its width
/// whichever digits it holds, so nothing after it moves.
#[test]
fn digits_are_tabular() {
    for (size, f) in TABULAR {
        assert_ne!(f.tabular_adv_w, 0, "{size}");
        let cell = (i32::from(f.tabular_adv_w) + 8) >> 4;
        // the widest digit's own advance, and the whole line of ten
        let widest = (0..10)
            .map(|d| char::from(b'0' + d))
            .map(|c| f.glyph(c).unwrap().advance());
        assert_eq!(widest.max().unwrap(), cell, "{size}");
        // a digit's ink is centred in the cell: equal white space left and right (±1 px)
        for c in ['1', '7', '0'] {
            let g = f.glyph(c).unwrap();
            let left = f.advance_of(c, g).1;
            let right = cell - left - i32::from(g.box_w);
            assert!((left - right).abs() <= 1, "{size} {c}: {left} vs {right}");
        }
        // every digit occupies the cell, so same-length numbers have one width
        for (a, b) in [("111.1", "888.8"), ("4.928", "104.9"), ("-0.000", "-9.999")] {
            assert_eq!(f.text_width(a), f.text_width(b), "{size} {a} / {b}");
        }
        // a zero has to be visible ink (the tables are 4 bpp, blank glyphs have box_w 0)
        assert!(f.glyph('0').unwrap().box_w > 0, "{size}");
    }
}

#[test]
fn bitmap_is_in_range_and_blank_glyphs_are_empty() {
    for (_, f) in FONTS {
        for g in f.glyphs {
            let bytes = (u32::from(g.box_w) * u32::from(g.box_h)).div_ceil(2);
            assert!((g.offset + bytes) as usize <= f.bitmap.len(), "{:#x}", g.cp);
        }
        assert_eq!(f.glyph(' ').unwrap().box_w, 0);
        let g = f.glyph('0').unwrap();
        let ink: u32 = (0..u32::from(g.box_h))
            .flat_map(|y| (0..u32::from(g.box_w)).map(move |x| (x, y)))
            .map(|(x, y)| u32::from(f.alpha(g, x, y)))
            .sum();
        assert!(ink > 0);
        assert_eq!(f.alpha(g, 1000, 0), 0);
    }
}

/// The PC status line's symbols as LVGL's `lv_font_montserrat_14.c` has them (`LV_SYMBOL_USB`,
/// `EYE_OPEN`, `WARNING`, `EDIT`: the ones with an odd box or offset).
#[test]
fn pcbar_symbols_as_lvgl() {
    let want: [Expect; 4] = [
        ('\u{F287}', 280, 18, 12, 0, -1),
        ('\u{F06E}', 252, 16, 11, 0, 0),
        ('\u{F071}', 252, 17, 15, -1, -2),
        ('\u{F304}', 224, 15, 15, -1, -2),
    ];
    for (c, adv, bw, bh, ox, oy) in want {
        let g = MONTSERRAT_14
            .glyph(c)
            .unwrap_or_else(|| panic!("missing {c:?}"));
        assert_eq!(
            (g.adv_w, g.box_w, g.box_h, g.ofs_x, g.ofs_y),
            (adv, bw, bh, ox, oy),
            "{c:?}"
        );
    }
}
