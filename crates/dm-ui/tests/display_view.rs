//! `display_view`: the display view is on screen only on the Port page (as C's `display_view()`).
#![allow(missing_docs)]

use dm_core::ui::{Page, PortMode, PortView, Ui};
use dm_ui::pages::port::display_view;

#[test]
fn display_band_uses_the_union_of_its_changed_columns() {
    use dm_ui::fb::changed_columns;

    let prev = [0; 18];
    let mut cur = prev;
    assert!(changed_columns(&prev, &cur, 6).is_empty());
    cur[4] = 1;
    cur[7] = 2;
    cur[17] = 3;
    assert_eq!(changed_columns(&prev, &cur, 6), 1..6);
}

#[test]
fn native_indexed_frame_uses_the_shown_palette_and_honors_the_clip() {
    use dm_core::display::{FRAME, HELLO, PIXELS, Screen};
    use dm_ui::fb::{Canvas, Rect};
    use dm_ui::pages::dispview::draw_frame;

    let mut screen = Screen::new([0; 8], [0; 8]);
    screen.apply(HELLO, &[4, 0, 2, 0, 0], true);
    screen.apply(PIXELS, &[0, 0, 0, 0, 0, 0, 1, 0, 1, 1, 0, 1, 0], true);
    screen.pal[0] = 0xf800;
    screen.pal[1] = 0x07e0;
    screen.apply(FRAME, &[0, 0], true);
    screen.pal[1] = 0x001f;

    let mut pixels = [0; 8];
    let mut canvas = Canvas::new(&mut pixels, 4, 2).unwrap();
    assert_eq!(draw_frame(&mut canvas, &screen, 0), (4, 2));
    assert_eq!(
        canvas.pixels(),
        &[
            0xf800, 0x07e0, 0xf800, 0x07e0, 0x07e0, 0xf800, 0x07e0, 0xf800
        ]
    );

    canvas.pixels_mut().fill(0);
    canvas.set_clip(Some(Rect::new(1, 0, 2, 2)));
    draw_frame(&mut canvas, &screen, 0);
    assert_eq!(
        canvas.pixels(),
        &[0, 0x07e0, 0xf800, 0, 0, 0xf800, 0x07e0, 0]
    );
}

#[test]
fn only_on_the_port_page() {
    let mut ui = Ui::new();
    ui.page = Page::Port;
    ui.port_live = true;
    ui.port_view = PortView::Display;
    ui.port_mode = PortMode::Uart;
    assert!(display_view(&ui));
    // `dmctl view menu` / `view u` change the page and leave the port's view as it was
    for page in [Page::Menu, Page::Power, Page::Board] {
        ui.page = page;
        assert!(!display_view(&ui), "{page:?}");
    }
}
