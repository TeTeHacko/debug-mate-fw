//! `changed_rows`: the bands of rows the UI resends to the display.
#![allow(missing_docs)]

use dm_ui::fb::changed_rows;

fn frame(w: usize, h: usize) -> Vec<u16> {
    vec![0; w * h]
}

#[test]
fn nothing_changed() {
    let (a, b) = (frame(4, 10), frame(4, 10));
    let mut out = [(0, 0); 4];
    assert_eq!(changed_rows(&a, &b, 4, 2, &mut out), 0);
}

#[test]
fn bands_merge_within_the_gap() {
    let a = frame(4, 20);
    let mut b = a.clone();
    for y in [2, 3, 5, 12, 19] {
        b[y * 4 + 1] = 7;
    }
    let mut out = [(0, 0); 4];
    let n = changed_rows(&a, &b, 4, 3, &mut out);
    // 2-3 and 5 are 2 rows apart (< 3): one band; 12 and 19 apart
    assert_eq!(&out[..n], &[(2, 6), (12, 13), (19, 20)]);
}

#[test]
fn the_last_band_takes_the_rest_when_out_is_full() {
    let a = frame(2, 30);
    let mut b = a.clone();
    for y in [1, 10, 20, 29] {
        b[y * 2] = 1;
    }
    let mut out = [(0, 0); 2];
    let n = changed_rows(&a, &b, 2, 1, &mut out);
    assert_eq!(&out[..n], &[(1, 2), (10, 30)]);
}
