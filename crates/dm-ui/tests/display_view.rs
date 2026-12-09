//! `display_view`: the display view is on screen only on the Port page (as C's `display_view()`).
#![allow(missing_docs)]

use dm_core::ui::{Page, PortMode, PortView, Ui};
use dm_ui::pages::port::display_view;

#[test]
fn only_on_the_port_page() {
    let mut ui = Ui::new();
    ui.page = Page::Port;
    ui.port_live = true;
    ui.port_view = PortView::Display;
    ui.port_mode = PortMode::Uart;
    assert!(display_view(&ui));
    // `dmctl view menu` / `view u` change the page and leave the port's view as it was
    for page in [Page::Menu, Page::Power, Page::Baud, Page::Board] {
        ui.page = page;
        assert!(!display_view(&ui), "{page:?}");
    }
}
