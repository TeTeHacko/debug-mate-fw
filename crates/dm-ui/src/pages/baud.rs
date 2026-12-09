//! The baud rate selection (`build_baud`, the `DM_PAGE_BAUD` case of `render_page`): the cursor's
//! rate large in the middle, its neighbours above and below, a hint at the bottom.

use crate::draw::{Anchor, COL_ACCENT, COL_BG, COL_DIM, SCREEN, draw_label};
use crate::fb::Canvas;
use crate::fonts::{MONTSERRAT_14, MONTSERRAT_20, MONTSERRAT_48};
use crate::text::Align;
use core::fmt::Write;
use dm_core::leds::BAUD_RATES;
use dm_core::target::FixedStr;
use dm_core::ui::Ui;

/// Draws the baud page for `ui.baud_cursor`.
pub fn draw(ui: &Ui, canvas: &mut Canvas) {
    canvas.fill(COL_BG);
    let c = ui.baud_cursor.min(BAUD_RATES.len() - 1);
    let mut label = |text: &str, font, anchor, dy, color| {
        draw_label(
            canvas,
            font,
            text,
            SCREEN,
            anchor,
            (0, dy),
            Align::Center,
            color,
        );
    };
    label("Baud rate", &MONTSERRAT_20, Anchor::TopMid, 16, COL_DIM);
    let mut s: FixedStr<12> = FixedStr::new();
    let _ = write!(s, "{}", BAUD_RATES[c]);
    label(s.as_str(), &MONTSERRAT_48, Anchor::Center, 0, COL_ACCENT);
    if c > 0 {
        let mut p: FixedStr<12> = FixedStr::new();
        let _ = write!(p, "{}", BAUD_RATES[c - 1]);
        label(p.as_str(), &MONTSERRAT_20, Anchor::Center, -52, COL_DIM);
    }
    if c + 1 < BAUD_RATES.len() {
        let mut n: FixedStr<12> = FixedStr::new();
        let _ = write!(n, "{}", BAUD_RATES[c + 1]);
        label(n.as_str(), &MONTSERRAT_20, Anchor::Center, 52, COL_DIM);
    }
    label(
        "click = apply, hold = cancel",
        &MONTSERRAT_14,
        Anchor::BottomMid,
        -8,
        COL_DIM,
    );
}
