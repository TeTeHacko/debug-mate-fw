//! The README's screenshots drawn by the firmware's UI code on the host, from the data a real Mate
//! showed (`tools/screens.py capture` on branch main took the screenshots and the data, `tools/screens.py
//! rust` wrote `data.rs`). Every release renders them, so the README always shows the latest UI.
//!
//! ```text
//! cargo run -p dm-ui --example screens -- OUT_DIR     # OUT_DIR/<name>.png at 2× (592×480), like dmctl screenshot
//! ```
#![allow(
    missing_docs,
    clippy::cast_possible_truncation,
    clippy::unreadable_literal,
    clippy::too_many_lines,
    clippy::field_reassign_with_default,
    clippy::many_single_char_names
)]

mod data;

use std::path::Path;

use dm_core::uartlog::{LINE_MAX, Line};
use dm_core::ui::{Page, Ui};
use dm_ui::Model;
use dm_ui::{Canvas, HEIGHT, WIDTH, render};

/// A scrollback line (`data.rs`): its time, flags and text.
fn line(t_ms: u32, flags: u8, text: &str) -> Line {
    let mut l = Line::EMPTY;
    let b = text.as_bytes();
    let n = b.len().min(LINE_MAX);
    l.text[..n].copy_from_slice(&b[..n]);
    l.len = n as u8;
    l.t_ms = t_ms;
    l.flags = flags;
    l
}

/// The display's RGB565 at 2×, nearest neighbour (`dmctl screenshot`).
fn write_png(path: &Path, px: &[u16]) {
    let (w, h) = (WIDTH * 2, HEIGHT * 2);
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            let p = px[(y / 2) * WIDTH + x / 2];
            let (r, g, b) = (p >> 11 & 0x1F, p >> 5 & 0x3F, p & 0x1F);
            // the same expansion as tools/screens.py (and dmctl): v * 255 / max
            rgb.extend([
                (u32::from(r) * 255 / 31) as u8,
                (u32::from(g) * 255 / 63) as u8,
                (u32::from(b) * 255 / 31) as u8,
            ]);
        }
    }
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(&rgb))
        .expect("write png");
}

/// Screens the real Mate's capture data does not cover: the state is
/// made here, not generated.
fn extra_screens() -> Vec<(&'static str, Ui, Box<Model>)> {
    // the UART on the XIAO port: the six common rows, then port, mode, baud, timestamps, view
    let list = |sel: i32, top: usize, edit: bool, baud_cursor: usize| Ui {
        page: Page::Port,
        port_live: false,
        port_sel: sel,
        port_top: top,
        row_edit: edit,
        grove: false,
        saver_min: 10,
        back_leds: true,
        baud_idx: 5,
        baud_cursor,
        ..Ui::new()
    };
    let model = || {
        let mut m = Box::new(Model::new());
        m.baud = 115_200;
        m.corner_r = 80;
        m
    };
    vec![
        ("menu-new", Ui::new(), model()),
        ("settings", list(0, 0, false, 5), model()),
        ("settings-edit", list(1, 0, true, 5), model()),
        ("settings-corner", list(4, 2, true, 5), model()),
        ("settings-boot", list(5, 3, false, 5), model()),
        ("settings-ports", list(10, 8, false, 5), model()),
        ("settings-baud", list(8, 6, true, 7), model()),
    ]
}

fn main() {
    let out = std::env::args().nth(1).expect("usage: screens OUT_DIR");
    std::fs::create_dir_all(&out).expect("out dir");
    let mut px = vec![0u16; WIDTH * HEIGHT];
    for (name, ui, model) in data::screens().into_iter().chain(extra_screens()) {
        px.fill(0);
        let mut c = Canvas::screen(&mut px).expect("screen buffer");
        render(&ui, &model, &mut c);
        write_png(&Path::new(&out).join(format!("{name}.png")), c.pixels());
        println!("{out}/{name}.png");
    }
}
