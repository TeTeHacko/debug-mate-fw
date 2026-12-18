//! The pages against the C firmware's screenshots (`reference/*.png`, 592 x 480 = 2x): every
//! implemented page is rendered with a fixed model into a PNG under the cargo target's tmp dir
//! (`target/tmp/pages/<name>.png`, at 2x like the references) and compared region by region: the
//! bounding box of the lit pixels in each region must match the reference's within a few px.
//!
//! The power readouts and the menu's POWER tile are two-column number/unit rows now,
//! so they deliberately differ from the C screenshots: those regions are covered by
//! [`readout_columns_stable`] (nothing but the number itself moves) instead.
#![allow(missing_docs, clippy::many_single_char_names, clippy::cast_lossless)]

mod common;

use common::buffer;
use dm_core::chart::{COLS, Col};
use dm_core::current::Range;
use dm_core::pcbar::{PcAct, PcBar};
use dm_core::ui::{BOARD_VIEW_PINS, I2cRole, Page, PortMode, PortView, Ui};
use dm_ui::model::{Pattern, Splash};
use dm_ui::pages::power::{stats_hint, status_tag};
use dm_ui::pages::splash::TRACE_POINTS;
use dm_ui::{Canvas, HEIGHT, Model, Rect, WIDTH, render};
use std::path::{Path, PathBuf};

const THRESHOLD: u8 = 40;

fn out_dir() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("pages")
}

/// A grayscale (max channel) image of the reference, downscaled 2x by averaging.
fn load_reference(name: &str) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("reference")
        .join(name);
    let dec = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()));
    let mut reader = dec.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!(
        (info.width as usize, info.height as usize),
        (WIDTH * 2, HEIGHT * 2)
    );
    let ch = info.color_type.samples();
    let at = |x: usize, y: usize| -> u32 {
        let o = (y * WIDTH * 2 + x) * ch;
        u32::from(buf[o].max(buf[o + 1]).max(buf[o + 2]))
    };
    let mut out = vec![0u8; WIDTH * HEIGHT];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let s = at(2 * x, 2 * y)
                + at(2 * x + 1, 2 * y)
                + at(2 * x, 2 * y + 1)
                + at(2 * x + 1, 2 * y + 1);
            out[y * WIDTH + x] = (s / 4) as u8;
        }
    }
    out
}

fn gray(px: &[u16]) -> Vec<u8> {
    px.iter()
        .map(|&p| {
            let (r, g, b) = ((p >> 11) & 31, (p >> 5) & 63, p & 31);
            ((r << 3) | (r >> 2))
                .max((g << 2) | (g >> 4))
                .max((b << 3) | (b >> 2)) as u8
        })
        .collect()
}

/// The bounding box of the pixels brighter than `THRESHOLD` inside `region`.
fn bbox(img: &[u8], region: Rect) -> Option<Rect> {
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in region.y..region.y + region.h {
        for x in region.x..region.x + region.w {
            if img[y as usize * WIDTH + x as usize] > THRESHOLD {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    (x0 <= x1).then(|| Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// Renders, writes `<name>.png` (2x) and checks every region's ink box against the reference.
fn check(name: &str, reference: &str, ui: &Ui, model: &Model, regions: &[(&str, Rect)], tol: i32) {
    let mut px = buffer();
    {
        let mut canvas = Canvas::screen(&mut px).unwrap();
        render(ui, model, &mut canvas);
    }
    let mut big = vec![0u16; WIDTH * HEIGHT * 4];
    for y in 0..HEIGHT * 2 {
        for x in 0..WIDTH * 2 {
            big[y * WIDTH * 2 + x] = px[(y / 2) * WIDTH + x / 2];
        }
    }
    common::write_png(
        &out_dir().join(format!("{name}.png")),
        &big,
        WIDTH * 2,
        HEIGHT * 2,
    );

    let want = load_reference(reference);
    let got = gray(&px);
    for (label, region) in regions {
        let (a, b) = (bbox(&want, *region), bbox(&got, *region));
        match (a, b) {
            (None, None) => {}
            (Some(a), Some(b)) => {
                let d = [
                    (a.x, b.x),
                    (a.y, b.y),
                    (a.x + a.w, b.x + b.w),
                    (a.y + a.h, b.y + b.h),
                ];
                if std::env::var_os("PAGES_VERBOSE").is_some() {
                    eprintln!("{name}/{label}: reference {a:?}, rendered {b:?}");
                }
                assert!(
                    d.iter().all(|(p, q)| (p - q).abs() <= tol),
                    "{name}/{label}: reference ink {a:?}, rendered {b:?} (tolerance {tol})"
                );
            }
            _ => panic!("{name}/{label}: reference ink {a:?}, rendered {b:?}"),
        }
    }
}

fn r(x: i32, y: i32, w: i32, h: i32) -> Rect {
    Rect::new(x, y, w, h)
}

/// The values on the reference's screens (xiao-console on the X5, 5 V).
fn model() -> Model {
    let mut m = Model::new();
    m.disp_voltage_v = 5.020;
    m.disp_current_a = 3.508e-3;
    m.disp_power_w = 17.61e-3;
    m.current_a = 3.5e-3;
    m.range = Range::Mid;
    m.baud = 115_200;
    m.board_name = dm_core::target::FixedStr::from_bytes(b"nRF52840-QIAA");
    m.board_fw = dm_core::target::FixedStr::from_bytes(b"xiao-console v0.3.3");
    m.board_mem = dm_core::target::FixedStr::from_bytes(b"1024 KB flash, 256 KB RAM");
    // the reference screenshots (C before the status line) show the eye of a PC client: now the
    // screen activity (a screenshot), the same LVGL symbol
    m.pc = PcBar {
        acts: 1 << PcAct::Screen as u32,
        ..PcBar::default()
    };
    m.version = dm_core::target::FixedStr::from_bytes(b"v0.3.3");
    m
}

fn ui_xiao() -> Ui {
    Ui {
        grove: false,
        baud_idx: 5,
        ..Ui::new()
    }
}

#[test]
fn menu() {
    let regions = [
        ("uart tile", r(6, 8, 140, 140)),
        ("power tile", r(150, 8, 140, 140)),
        ("board bubble", r(18, 144, 260, 80)),
        ("uart title", r(32, 30, 100, 30)),
        ("uart info", r(32, 58, 100, 70)),
        ("power title", r(172, 30, 100, 30)),
        ("board name", r(40, 154, 220, 26)),
        ("board fw", r(40, 180, 220, 16)),
        ("board mem", r(40, 197, 220, 16)),
        ("icons", r(100, 222, 100, 18)),
    ];
    check("menu", "c-menu.png", &ui_xiao(), &model(), &regions, 2);
}

#[test]
fn menu_firmware_mark_stays_visible_during_uart_activity() {
    let top_margin = r(144, 0, 8, 16);
    let mut m = model();
    let mut idle = buffer();
    render(&ui_xiao(), &m, &mut Canvas::screen(&mut idle).unwrap());

    m.baud = 5_000_000;
    m.rx_active = true;
    m.tx_active = true;
    let mut busy = buffer();
    render(&ui_xiao(), &m, &mut Canvas::screen(&mut busy).unwrap());

    let mut visible = false;
    for y in top_margin.y..top_margin.y + top_margin.h {
        let start = y as usize * WIDTH + top_margin.x as usize;
        let row = start..start + top_margin.w as usize;
        assert_eq!(idle[row.clone()], busy[row.clone()]);
        visible |= busy[row].iter().any(|&pixel| pixel != 0);
    }
    assert!(visible);
}

#[test]
fn all_icons() {
    let mut m = model();
    m.pc = PcBar {
        cdc_open: true,
        acts: 1 << PcAct::Poll as u32,
        stream: true,
        swd: true,
        ..PcBar::default()
    };
    m.rx_active = true;
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&ui_xiao(), &m, &mut c);
    common::write_png(&out_dir().join("menu-icons.png"), c.pixels(), WIDTH, HEIGHT);
    let lit = |x0: i32, x1: i32| (224..236).any(|y| (x0..x1).any(|x| c.get(x, y) != Some(0)));
    // four icons, 16 px each, centered with two spaces between them
    assert!(lit(104, 120) && lit(176, 192) && !lit(96, 103) && !lit(193, 200));
}

/// The client's icon (`dm_client`) leads the PC status line, alone or before the pictograms, and
/// touches nothing but the line: the tiles, the board bubble and the top mark stay as they are.
#[test]
fn menu_client_icon() {
    use dm_core::client::{ICON_SIZE, Icon};
    let base = model();
    let mut plain = buffer();
    render(&ui_xiao(), &base, &mut Canvas::screen(&mut plain).unwrap());
    for (icon, ink, name) in [
        (Icon::Android, dm_ui::draw::COL_ACCENT, "android"),
        (Icon::Pc, dm_ui::draw::COL_POWER, "pc"),
    ] {
        for with_acts in [false, true] {
            let mut m = base.clone();
            m.client = Some(icon);
            if !with_acts {
                m.pc = PcBar::default();
            }
            let mut px = buffer();
            let mut c = Canvas::screen(&mut px).unwrap();
            render(&ui_xiao(), &m, &mut c);
            if with_acts {
                common::write_png(
                    &out_dir().join(format!("menu-client-{name}.png")),
                    c.pixels(),
                    WIDTH,
                    HEIGHT,
                );
            }
            // where the icon's colour is: one 14 x 14 box on the status line
            let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, 0, 0);
            for y in 0..HEIGHT as i32 {
                for x in 0..WIDTH as i32 {
                    if y >= 222 && c.get(x, y) == Some(ink) {
                        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                    }
                }
            }
            assert_eq!(
                (x1 - x0 + 1, y1 - y0 + 1),
                (
                    ICON_SIZE as i32,
                    ICON_SIZE as i32 - 2 * i32::from(icon == Icon::Pc)
                ),
                "{name} box"
            );
            assert!(y1 < HEIGHT as i32 - 1, "{name} above the bottom edge");
            // the exact picture
            let rows = icon.rows();
            let top = y0 - i32::from(rows[0].bytes().all(|b| b == b'.'));
            for (dy, row) in rows.iter().enumerate() {
                for (dx, b) in row.bytes().enumerate() {
                    let p = c.get(x0 + dx as i32, top + dy as i32);
                    assert_eq!(p == Some(ink), b == b'#', "{name} ({dx}, {dy})");
                }
            }
            // alone it is centred; before the pictograms it is the first thing on the line
            if with_acts {
                let first_other =
                    (0..x0).any(|x| (222..HEIGHT as i32).any(|y| c.get(x, y) != Some(0)));
                assert!(!first_other, "{name} leads the line");
                assert!(
                    (x1 + 1..WIDTH as i32)
                        .any(|x| (222..HEIGHT as i32).any(|y| { c.get(x, y) != Some(0) })),
                    "{name}: the pictograms follow"
                );
            } else {
                assert!(
                    (i32::midpoint(x0, x1) - WIDTH as i32 / 2).abs() <= 1,
                    "{name} centred"
                );
            }
            // nothing above the status line changed (tiles, bubble, the "r" mark)
            let above = 220 * WIDTH;
            if with_acts {
                assert_eq!(plain[..above], px[..above], "{name}: above the line");
            }
        }
    }
}

#[test]
fn power_views() {
    let m = model();
    for (view, file) in [(0, "c-u.png"), (1, "c-low.png")] {
        let mut m = m.clone();
        if view == 1 {
            // the values on c-low.png
            m.disp_voltage_v = 5.018;
            m.disp_current_a = 3.4913e-3;
            m.disp_power_w = 17.52e-3;
        } else {
            m.disp_voltage_v = 5.018;
            m.disp_current_a = 3.500e-3;
            m.disp_power_w = 17.57e-3;
        }
        let ui = Ui {
            page: Page::Power,
            power_view: view,
            ..ui_xiao()
        };
        let regions = [
            ("title", r(30, 0, 240, 24)),
            ("status", r(60, 212, 180, 24)),
        ];
        check(&format!("power{view}"), file, &ui, &m, &regions, 2);
    }
}

#[test]
fn power_stats() {
    let mut m = model();
    m.stats.started = true;
    m.stats.max_a = 4.790e-3;
    m.stats.charge_ah = 8.441e-6;
    m.stats.energy_wh = 42.35e-6;
    // I avg = charge / time = 3.504 mA over 8.67 s
    m.stats.start_us = 1_000_000;
    m.stats.last_us = 9_672_000;
    m.now_us = 9_672_000;
    m.disp_current_a = 3.502e-3;
    m.disp_voltage_v = 5.017;
    let ui = Ui {
        page: Page::Power,
        power_view: 2,
        ..ui_xiao()
    };
    let regions = [
        ("title", r(30, 0, 240, 24)),
        ("keys", r(40, 30, 50, 160)),
        ("values", r(90, 30, 170, 160)),
    ];
    // the status line and the hint are new (the window's RUN / STOP), tested below
    check("power2", "c-stats.png", &ui, &m, &regions, 2);
}

fn graph_model(tb: usize) -> Model {
    let mut m = model();
    m.disp_current_a = 3.517e-3;
    m.disp_voltage_v = 5.017;
    for k in 0..COLS {
        let wob = ((k * 7919) % 13) as f32 / 13.0;
        m.chart_cols[tb][k] = Col {
            min_a: 2.9e-3 + wob * 0.1e-3,
            max_a: 4.2e-3 + wob * 0.2e-3,
            mean_a: 3.5e-3 + (wob - 0.5) * 0.05e-3,
        };
    }
    m.chart_len[tb] = COLS;
    m
}

#[test]
fn power_graph() {
    // the 12 s time base is the reference of graph1
    let m = graph_model(1);
    let ui = Ui {
        page: Page::Power,
        power_view: 3,
        chart_tb: 1,
        ..ui_xiao()
    };
    let regions = [
        ("title", r(30, 0, 240, 22)),
        ("top label", r(28, 56, 100, 18)),
        ("plot", r(28, 76, 240, 110)),
        ("bottom label", r(28, 186, 100, 18)),
        ("status", r(60, 212, 180, 24)),
    ];
    check("power3", "c-graph1.png", &ui, &m, &regions, 2);
}

/// The ink of `region` in `ui` / `m` rendered to a fresh screen.
fn ink(ui: &Ui, m: &Model, region: Rect) -> Rect {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(ui, m, &mut c);
    common::ink_bbox_in(&c, region).unwrap_or_else(|| panic!("no ink in {region:?}"))
}

/// The right edge of the ink of `region` in `ui` / `m`.
fn ink_right(ui: &Ui, m: &Model, region: Rect) -> i32 {
    let b = ink(ui, m, region);
    b.x + b.w
}

/// A readout is two columns — the number right-aligned in its own column, its unit from
/// a fixed edge — so a value that changes moves nothing but the number itself.
#[test]
fn readout_columns_stable() {
    // currents in one decade (the unit stays "mA") that end in the same digit, so their last
    // glyph's ink has the same right bearing: "104.9", "8.849", "999.9" (7 glyphs in the low-power
    // view: "104.900", "8.849", "999.900")
    let currents = [104.9e-3, 8.849e-3, 999.9e-3];
    // per view: the number column, the unit column, the top of the current's row
    let views = [
        // U / I / P in 48 px: the current is the second row
        (0, r(0, 91, 164, 52), r(172, 91, 120, 52)),
        // low power in 28 px: the current in mA is the second row
        (1, r(9, 93, 148, 30), r(165, 93, 110, 30)),
        // the graph's header in 28 px: the current on the left
        (3, r(6, 26, 88, 22), r(98, 26, 60, 22)),
    ];
    for (view, num, unit) in views {
        let ui = Ui {
            page: Page::Power,
            power_view: view,
            ..ui_xiao()
        };
        let mut units = Vec::new();
        let mut rights = Vec::new();
        for a in currents {
            let mut m = model();
            m.disp_current_a = a;
            units.push(ink(&ui, &m, unit));
            rights.push(ink_right(&ui, &m, num));
        }
        assert!(
            units.windows(2).all(|w| w[0] == w[1]),
            "power{view}: the unit moved {units:?}"
        );
        // the number is right-aligned in its column: the ink ends at one x (±2 px: a digit is
        // centred in its cell, and the low-power row pads the decimals)
        assert!(
            rights.iter().all(|x| (x - rights[0]).abs() <= 2),
            "power{view}: the number's right edge moved {rights:?}"
        );
    }
}

/// The same for the menu's POWER tile (20 px rows inside the 110 px content of the box).
#[test]
fn menu_power_tile_stable() {
    let ui = ui_xiao();
    let cols = (r(159, 57 + 24, 69, 22), r(232, 57 + 24, 48, 22));
    let mut units = Vec::new();
    let mut rights = Vec::new();
    for a in [1.111e-3, 8.888e-3, 104.9e-3] {
        let mut m = model();
        m.disp_current_a = a;
        units.push(ink(&ui, &m, cols.1));
        rights.push(ink_right(&ui, &m, cols.0));
    }
    assert!(
        units.windows(2).all(|w| w[0] == w[1]),
        "the tile's unit moved {units:?}"
    );
    // the number's cells end at one x; its ink can end up to 6 px earlier, because a digit is
    // centred in its cell ("1" sits ~4 px left of a "9" at 20 px)
    assert!(
        rights.iter().all(|x| (x - rights[0]).abs() <= 6),
        "the tile's number right edge moved {rights:?}"
    );
}

#[test]
fn splash() {
    let mut m = model();
    // the reference: the C firmware v0.3.4-5-gfdb3f1f, "TTH" above the name
    m.version = dm_core::target::FixedStr::from_bytes(b"v0.3.4-5-gfdb3f1f");
    m.splash = Some(Splash {
        points: TRACE_POINTS,
    });
    check(
        "splash",
        "c-splash.png",
        &ui_xiao(),
        &m,
        &[
            ("trace", r(30, 20, 240, 80)),
            ("tth", r(100, 98, 100, 24)),
            ("name", r(60, 120, 180, 40)),
            ("functions", r(60, 162, 180, 20)),
            ("version", r(100, 190, 100, 30)),
        ],
        2,
    );
}

#[test]
fn pattern() {
    // no reference screenshot: it only has to draw something sensible
    let mut m = model();
    m.pattern = Some(Pattern {
        radius: 80,
        inset: 0,
    });
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&ui_xiao(), &m, &mut c);
    assert_eq!(c.get(0, 0), Some(0), "corner pixel stays black");
    assert_eq!(
        c.get(148, 0),
        Some(dm_ui::draw::COL_RED),
        "frame's top edge"
    );
    common::write_png(&out_dir().join("pattern.png"), &px, WIDTH, HEIGHT);
}

fn fixed<const N: usize>(s: &str) -> dm_core::target::FixedStr<N> {
    dm_core::target::FixedStr::from_bytes(s.as_bytes())
}

/// The X5 on the reference's board page: nRF52840-QIAA, probed.
fn board_model() -> Model {
    use dm_core::targetprobe::State;
    let mut m = model();
    let t = &mut m.target;
    t.state = State::Done;
    t.present = true;
    t.probe.swd = true;
    t.probe.idcode = 0x2BA0_1477;
    t.probe.cpuid = 0x410F_C241;
    t.probe.deviceid = [0x5D29_6153, 0x5BF3_6642];
    t.probe.chip = fixed("nRF52840-QIAA, 1024 KB flash, 256 KB RAM");
    t.probe.firmware = fixed("xiao-console v0.3.3");
    t.probe.bootloader = fixed("UF2 0.11.0-tth3");
    m
}

#[test]
fn board() {
    let ui = Ui {
        page: Page::Board,
        ..ui_xiao()
    };
    let regions = [
        ("title", r(30, 0, 240, 40)),
        ("keys", r(20, 40, 52, 160)),
        ("chip", r(72, 40, 210, 24)),
        ("values", r(72, 64, 210, 140)),
        ("status", r(40, 212, 220, 24)),
    ];
    check("board", "c-board.png", &ui, &board_model(), &regions, 2);
}

#[test]
fn board_states() {
    use dm_core::targetprobe::State;
    let ui = Ui {
        page: Page::Board,
        ..ui_xiao()
    };
    // no board: the one line in the middle, the status line says "click = probe"
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&ui, &model(), &mut c);
    common::write_png(&out_dir().join("board-none.png"), c.pixels(), WIDTH, HEIGHT);
    let ink =
        |c: &Canvas, y0: i32, y1: i32| (y0..y1).any(|y| (40..260).any(|x| c.get(x, y) != Some(0)));
    assert!(
        ink(&c, 110, 130) && !ink(&c, 50, 100),
        "only the title and the line in the middle"
    );
    // probing / busy change only the status line
    for (state, width) in [(State::Probing, 120), (State::Busy, 180)] {
        let mut m = board_model();
        m.target.state = state;
        let mut px = buffer();
        let mut c = Canvas::screen(&mut px).unwrap();
        render(&ui, &m, &mut c);
        let bb = common::ink_bbox_in(&c, r(0, 212, 296, 28)).unwrap();
        assert!(bb.w >= width, "{state:?}: status {bb:?}");
    }
}

fn pins_model() -> Model {
    use dm_core::nrfpins::{PINS, Pin};
    let mut m = model();
    let mut pins = [Pin::default(); PINS];
    for (d, p) in pins.iter_mut().enumerate() {
        p.d = d as u8;
        p.func = "GPIO";
        p.role = "off";
    }
    pins[6].role = "TX";
    pins[6].level = Some(true);
    pins[7].role = "RX";
    pins[7].level = Some(true);
    for d in [0, 1, 2, 3, 4, 5, 8, 9, 10] {
        pins[d].level = None;
    }
    m.pins = Some(pins);
    m
}

#[test]
fn pins() {
    let ui = Ui {
        page: Page::Board,
        board_view: BOARD_VIEW_PINS,
        ..ui_xiao()
    };
    let regions = [
        ("top roles", r(20, 56, 250, 20)),
        ("top levels", r(20, 76, 250, 16)),
        ("top names", r(20, 66, 250, 16)),
        ("outline", r(10, 76, 270, 70)),
        ("bottom names", r(20, 146, 250, 14)),
        ("bottom levels", r(20, 160, 250, 16)),
        ("bottom roles", r(20, 176, 250, 16)),
        ("status", r(40, 208, 220, 24)),
    ];
    check("pins", "c-pins.png", &ui, &pins_model(), &regions, 2);
}

/// The cell of pin `d`'s `line`, as the display shows it, drawn with `pins` (the pixels).
fn pin_px(m: &Model, rotation: u8) -> Vec<u16> {
    let ui = Ui {
        page: Page::Board,
        board_view: BOARD_VIEW_PINS,
        rotation,
        ..ui_xiao()
    };
    render_px(&ui, m)
}

fn patch(px: &[u16], c: Rect) -> Vec<u16> {
    (0..c.h)
        .flat_map(|y| (0..c.w).map(move |x| (x, y)))
        .map(|(x, y)| px[((c.y + y) * WIDTH as i32 + c.x + x) as usize])
        .collect()
}

#[test]
fn pins_first_frame_has_the_whole_arrangement() {
    use dm_ui::pages::board::{arranged, cell_rect, pin_slot, supply_field};
    // before the first SWD read: every pin's name is there, in the place it keeps, the values are
    // "-"; the read only changes the values (the level and role lines), nothing moves or goes
    let mut before = pins_model();
    before.pins = None;
    before.target = board_model().target; // probed, an nRF52840 on SWD, the pins not read yet
    let after = pins_model();
    for rotation in [0, 1] {
        let (a, b) = (pin_px(&before, rotation), pin_px(&after, rotation));
        common::write_png(
            &out_dir().join(format!("pins-before-r{rotation}.png")),
            &a,
            WIDTH,
            HEIGHT,
        );
        common::write_png(
            &out_dir().join(format!("pins-after-r{rotation}.png")),
            &b,
            WIDTH,
            HEIGHT,
        );
        for d in 0..11 {
            let name = arranged(cell_rect(pin_slot(d), 0), rotation == 1);
            assert!(
                patch(&a, name).iter().any(|&p| p != 0),
                "D{d}: the name is drawn before the first read"
            );
            assert_eq!(
                patch(&a, name),
                patch(&b, name),
                "D{d}: the name does not move"
            );
            // the value cells have ink before the read too (the placeholder), in the same box
            for line in 1..3 {
                let c = arranged(cell_rect(pin_slot(d), line), rotation == 1);
                assert!(
                    patch(&a, c).iter().any(|&p| p != 0),
                    "D{d} line {line}: placeholder"
                );
            }
        }
        // the outline, the USB connector, the label and the status line are the same
        for region in [r(10, 76, 270, 70), r(40, 208, 220, 24)] {
            assert_eq!(patch(&a, region), patch(&b, region));
        }
        // the supply field is the same in both: it does not depend on the pins
        let f = arranged(supply_field(), rotation == 1);
        assert_eq!(patch(&a, f), patch(&b, f));
    }
}

#[test]
fn pins_none_hint_only_after_the_probe() {
    use dm_core::targetprobe::State;
    use dm_ui::pages::board::pins_unreadable;
    let mut m = pins_model();
    m.pins = None;
    for state in [State::Idle, State::Probing, State::Busy] {
        m.target.state = state;
        assert!(
            !pins_unreadable(&m),
            "{state:?}: still waiting for the first read"
        );
    }
    m.target.state = State::Done;
    assert!(pins_unreadable(&m), "probed, nothing on SWD");
    m.target = board_model().target;
    assert!(
        !pins_unreadable(&m),
        "an nRF52840 on SWD: the read is coming"
    );
    m.target.probe.chip = fixed("ESP32-S3");
    assert!(pins_unreadable(&m), "another chip");
    m.pins = pins_model().pins;
    assert!(!pins_unreadable(&m), "pins read");
}

#[test]
fn pins_supply_field() {
    use dm_ui::pages::board::{arranged, cell_rect, supply_field};
    let f = supply_field();
    // three pin columns wide, the two lines above the pin names of the top row
    assert_eq!((f.x, f.w, f.h), (32, 3 * 34, 32));
    assert_eq!(f.y + f.h, cell_rect(7, 0).y, "ends where the names start");
    let m = pins_model();
    let (a, b) = (pin_px(&m, 0), pin_px(&m, 1));
    let (fa, fb) = (arranged(f, false), arranged(f, true));
    assert!(fb.y > 140, "turned: below the board {fb:?}");
    // the field turns with the pins, its text stays upright: the same picture, moved
    assert_eq!(patch(&a, fa), patch(&b, fb));
    // both lines have ink and sit inside the field
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    let ui = Ui {
        page: Page::Board,
        board_view: BOARD_VIEW_PINS,
        ..ui_xiao()
    };
    render(&ui, &m, &mut c);
    for line in 0..2 {
        let row = r(f.x, f.y + 16 * line, f.w, 16);
        assert!(common::ink_bbox_in(&c, row).is_some(), "line {line}");
    }
    // a changing value does not move the unit or the right edge of the number
    let mut m2 = pins_model();
    m2.disp_voltage_v = 4.992;
    m2.disp_current_a = 12.5e-6;
    let c2 = pin_px(&m2, 0);
    let unit_col = r(f.x + 68, f.y, 34, 32); // right of the number column
    assert!(patch(&c2, unit_col).iter().any(|&p| p != 0));
    // the field has the Power page's text: "5.020 V" / "3.508 mA" (4 digits, SI prefix)
    let power = |v: f64, u: &str| dm_ui::model::si(v, u);
    assert_eq!(power(5.020, "V").as_str(), "5.020 V");
    assert_eq!(power(3.508e-3, "A").as_str(), "3.508 mA");
    // no INA228 reading: "-" and nothing of the numbers
    let mut bad = pins_model();
    bad.ina_ok = false;
    let e = pin_px(&bad, 0);
    assert!(patch(&e, f) != patch(&a, f));
    let ink = patch(&e, f).iter().filter(|&&p| p != 0).count();
    assert!(ink > 0 && ink < patch(&a, f).iter().filter(|&&p| p != 0).count() / 2);
    common::write_png(&out_dir().join("pins-supply-bad.png"), &e, WIDTH, HEIGHT);
}

fn port_ui(mode: PortMode) -> Ui {
    Ui {
        page: Page::Port,
        port_mode: mode,
        port_view: PortView::Display,
        port_live: false,
        port_sel: 3,
        ..ui_xiao()
    }
}

/// The Settings list opened on row `sel`, scrolled to `top`.
fn settings_ui(sel: i32, top: usize, edit: bool) -> Ui {
    Ui {
        page: Page::Port,
        port_live: false,
        port_sel: sel,
        port_top: top,
        row_edit: edit,
        saver_min: 10,
        back_leds: true,
        ..ui_xiao()
    }
}

/// The list row of the first common row (Backlight): the port's rows come before it.
fn cs() -> usize {
    ui_xiao().common_start()
}

/// Which of the three visible rows (0..3) list row `sel` is drawn in: the list scrolls by itself
/// to keep the selected row in the middle.
fn slot(sel: usize) -> usize {
    sel - dm_core::ui::scroll_top(sel, ui_xiao().settings_rows().1)
}

type Change = &'static dyn Fn(&mut Ui);

fn render_px(ui: &Ui, m: &Model) -> Vec<u16> {
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(ui, m, &mut c);
    px
}

/// The colour of the left border of the `k`-th visible settings row (0..3).
fn frame_at(px: &[u16], k: usize) -> u16 {
    px[(56 + 48 * k + 20) * WIDTH + 21]
}

/// Pixels of colour `c` in the rows `y0..y1`.
fn count(px: &[u16], c: u16, (y0, y1): (usize, usize)) -> usize {
    (y0..y1)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .filter(|&(x, y)| px[y * WIDTH + x] == c)
        .count()
}

// The Settings page: the common rows first, a border on the selected row (white; the accent colour
// while its value is edited, then the value turns accent too), the hint changing with it.
#[test]
fn settings_page_common_rows() {
    let accent = dm_ui::draw::COL_ACCENT;
    let m = model();
    // rows are y 56..96, 104..144, 152..192; the first visible one is Backlight
    let c = cs();
    let browse = render_px(&settings_ui(c as i32, c, false), &m);
    common::write_png(&out_dir().join("settings.png"), &browse, WIDTH, HEIGHT);
    let k = slot(c);
    let band = (56 + 48 * k, 96 + 48 * k);
    assert_eq!(frame_at(&browse, k), 0xFFFF, "white border");
    assert_ne!(frame_at(&browse, (k + 1) % 3), 0xFFFF);
    assert_eq!(count(&browse, accent, band), 0);
    let edit = render_px(&settings_ui(c as i32, c, true), &m);
    common::write_png(&out_dir().join("settings-edit.png"), &edit, WIDTH, HEIGHT);
    assert_eq!(frame_at(&edit, k), accent, "accent border");
    assert!(count(&edit, accent, band) > 300 + 100, "border and value");
    // every common row's value shows: changing it changes the picture of the page showing the row
    let rows: [(usize, Change); 7] = [
        (0, &|u| u.backlight = 50),
        (1, &|u| u.saver_min = 0),
        (2, &|u| u.back_leds = false),
        (3, &|u| u.rotation = 1),
        (4, &|u| u.corner_r = 100),
        (5, &|u| u.boot_screen = 3),
        (6, &|u| u.wheel_invert = true),
    ];
    for (row, f) in rows {
        let row = c + row;
        let base = settings_ui(row as i32, 0, false);
        let mut changed = base.clone();
        f(&mut changed);
        let (a, b) = (render_px(&base, &m), render_px(&changed, &m));
        assert!(a != b, "row {row}'s value is drawn");
        assert_eq!(frame_at(&a, slot(row)), 0xFFFF, "row {row} selected");
    }
    // the third row's border when it is selected
    let third = render_px(&settings_ui(c as i32 + 2, 0, false), &m);
    assert_eq!(frame_at(&third, slot(c + 2)), 0xFFFF);
    assert_ne!(frame_at(&third, (slot(c + 2) + 1) % 3), 0xFFFF);
}

// The corner radius row: while its value is edited the calibration frame is drawn over the page
// (the red frame at the edge, the markers on the corners' arcs); it goes with the edit.
#[test]
fn settings_corner_row_shows_the_frame() {
    let m = model();
    let red = dm_ui::draw::COL_RED;
    let ui = |edit: bool, r: u8| Ui {
        corner_r: r,
        ..settings_ui(cs() as i32 + 4, 0, edit)
    };
    let browse = render_px(&ui(false, 80), &m);
    let edit = render_px(&ui(true, 80), &m);
    common::write_png(
        &out_dir().join("settings-corner-edit.png"),
        &edit,
        WIDTH,
        HEIGHT,
    );
    // the frame's straight top edge: red along the top at y 0..2 in the middle
    let at = |px: &[u16], x: usize, y: usize| px[y * WIDTH + x];
    assert_ne!(at(&browse, WIDTH / 2, 0), red, "no frame while browsing");
    assert_eq!(at(&edit, WIDTH / 2, 0), red, "frame while editing");
    assert_eq!(at(&edit, WIDTH / 2, HEIGHT - 1), red);
    assert_eq!(at(&edit, 0, HEIGHT / 2), red);
    // the row labels are still there
    assert_eq!(
        frame_at(&edit, slot(cs() + 4)),
        accent_of(&edit),
        "the row's own accent border"
    );
    // the radius is the edited value: another radius draws another frame
    assert!(render_px(&ui(true, 60), &m) != edit);
    // other rows' edits show no frame
    let other = render_px(&settings_ui(cs() as i32 + 1, cs(), true), &m);
    assert_ne!(at(&other, WIDTH / 2, 0), red);
}

fn accent_of(_: &[u16]) -> u16 {
    dm_ui::draw::COL_ACCENT
}

// The list scrolls by whole rows with the selected row always shown; the title and the hint stay
// put, and the port's rows follow the common ones.
#[test]
fn settings_page_scrolls() {
    let m = model();
    let top = render_px(&settings_ui(0, 0, false), &m);
    common::write_png(&out_dir().join("settings-top.png"), &top, WIDTH, HEIGHT);
    // UART list (13 rows): the last editable row (wheel) selected → rows 10, 11, 12 are shown
    let end_ui = settings_ui(11, 10, false);
    let end = render_px(&end_ui, &m);
    common::write_png(
        &out_dir().join("settings-scrolled.png"),
        &end,
        WIDTH,
        HEIGHT,
    );
    // the selected row is the middle one, About under it
    assert_eq!(frame_at(&end, 1), 0xFFFF);
    assert_ne!(frame_at(&end, 0), 0xFFFF);
    assert_ne!(frame_at(&end, 2), 0xFFFF);
    // the title and the hint rows are the same as on the first screen
    let band = |px: &[u16], y0: usize, y1: usize| px[y0 * WIDTH..y1 * WIDTH].to_vec();
    assert!(band(&top, 0, 50) == band(&end, 0, 50), "title stays");
    assert!(band(&top, 200, 240) == band(&end, 200, 240), "hint stays");
    assert!(band(&top, 56, 196) != band(&end, 56, 196), "rows moved");
    // a state without a scroll position still shows the selected row
    let lazy = render_px(&settings_ui(11, 0, false), &m);
    assert!(lazy == end);
    // the rows (not the title, not the hint) sit inside the visible area: the corner mask does
    // not touch them
    let masked = render_px(&end_ui, &{
        let mut m = model();
        m.corner_r = 80;
        m
    });
    let unmasked = render_px(&end_ui, &{
        let mut m = model();
        m.corner_r = 0;
        m
    });
    assert!(band(&masked, 52, 200) == band(&unmasked, 52, 200));
}

// The last row, About, is read only: selected, it opens over the rows into what runs on the Mate,
// inside the visible area; the version line under it says the same version.
#[test]
fn settings_about_row() {
    use dm_ui::pages::settings::version_tag;
    assert_eq!(
        version_tag("v0.6.0-rust.4-6-gd22e613-dirty"),
        "v0.6.0-rust.4"
    );
    assert_eq!(version_tag("v0.6.0-rust.4-6-gd22e613"), "v0.6.0-rust.4");
    assert_eq!(version_tag("v0.6.0-rust.4"), "v0.6.0-rust.4");
    assert_eq!(version_tag("v0.6.0-dirty"), "v0.6.0");
    assert_eq!(version_tag("d22e613"), "d22e613");
    let mut m = model();
    m.version = dm_core::target::FixedStr::from_bytes(b"v0.6.0-rust.4-6-gd22e613");
    m.build = dm_core::target::FixedStr::from_bytes(b"d22e613");
    m.serial = dm_core::target::FixedStr::from_bytes(b"A1B2C3D4E5F6");
    m.hal = dm_core::target::FixedStr::from_bytes(b"esp-hal 1.2.3");
    m.uptime_s = 93_784; // 1 d 02:03:04
    let last = ui_xiao().settings_rows().1 - 1;
    let about_ui = settings_ui(last as i32, 0, false);
    assert!(about_ui.about_selected());
    let about = render_px(&about_ui, &m);
    common::write_png(&out_dir().join("settings-about.png"), &about, WIDTH, HEIGHT);
    // one box over the three rows: its border runs down the left side of every slot
    for k in 0..3 {
        assert_eq!(frame_at(&about, k), 0xFFFF, "the box at slot {k}");
    }
    // the details change with the data: the uptime ticks
    m.uptime_s += 1;
    assert!(render_px(&about_ui, &m) != about, "the uptime is shown");
    // inside the visible area
    let masked = render_px(&about_ui, &{
        let mut m = m.clone();
        m.corner_r = 80;
        m
    });
    let unmasked = render_px(&about_ui, &{
        let mut m = m.clone();
        m.corner_r = 0;
        m
    });
    let band = |px: &[u16]| px[52 * WIDTH..200 * WIDTH].to_vec();
    assert!(band(&masked) == band(&unmasked));
    // the row one above shows the list again, About as the row under it with the release
    let wheel = render_px(&settings_ui(last as i32 - 1, 0, false), &m);
    assert_eq!(frame_at(&wheel, 1), 0xFFFF);
    assert_ne!(frame_at(&wheel, 2), 0xFFFF);
}

// The port rows by mode (labels and values), the baud row while it is edited, the display view's
// rows.
#[test]
fn settings_page_port_rows() {
    let accent = dm_ui::draw::COL_ACCENT;
    // the port's `Mode` row is the second one of the list
    let mode = render_px(&settings_ui(1, 0, false), &model());
    assert_eq!(frame_at(&mode, 1), 0xFFFF, "selected, second visible row");
    // baud: shown as in effect; while edited the draft, bracketed, in accent
    let base = Ui {
        baud_idx: 5,
        baud_cursor: 5,
        ..settings_ui(2, 0, false)
    };
    let mut m = model();
    m.baud = dm_core::leds::BAUD_RATES[5];
    let browse = render_px(&base, &m);
    let editing = Ui {
        row_edit: true,
        baud_cursor: 7,
        ..base.clone()
    };
    let e = render_px(&editing, &m);
    common::write_png(&out_dir().join("settings-baud.png"), &e, WIDTH, HEIGHT);
    assert_eq!(
        count(&browse, accent, (56, 200)),
        0,
        "no accent while browsing"
    );
    assert!(count(&e, accent, (56, 200)) > 300 + 100);
    let other = Ui {
        baud_cursor: 8,
        ..editing.clone()
    };
    assert!(render_px(&other, &m) != e, "the draft is what is shown");
    // the hint of an edited port row: apply / cancel, unlike a common row's
    let common_edit = render_px(
        &Ui {
            port_sel: cs() as i32,
            port_top: cs(),
            ..editing.clone()
        },
        &m,
    );
    assert!(
        e[205 * WIDTH..236 * WIDTH] != common_edit[205 * WIDTH..236 * WIDTH],
        "the port row's hint differs from a common row's"
    );
    // every mode's list draws, its last row selected and framed
    for (name, ui) in [
        (
            "uart-log",
            Ui {
                uart_ts: true,
                ..port_ui(PortMode::Uart)
            },
        ),
        (
            "io-xiao",
            Ui {
                grove: false,
                ..port_ui(PortMode::Io)
            },
        ),
        (
            "i2c-device",
            Ui {
                i2c_role: I2cRole::Device,
                i2c_emu: 3,
                ..port_ui(PortMode::I2c)
            },
        ),
    ] {
        let (_, n) = ui.settings_rows();
        let ui = Ui {
            port_view: PortView::Main,
            port_sel: n as i32 - 1,
            port_top: n - 3,
            ..ui
        };
        let px = render_px(&ui, &model());
        common::write_png(
            &out_dir().join(format!("settings-{name}.png")),
            &px,
            WIDTH,
            HEIGHT,
        );
        assert_eq!(frame_at(&px, 2), 0xFFFF, "{name}: selected frame");
    }
}

#[test]
fn port_display() {
    let ui = Ui {
        port_live: true,
        port_sel: -1,
        ..port_ui(PortMode::Uart)
    };
    let regions = [
        ("text", r(20, 90, 260, 70)),
        ("rest", r(0, 0, 296, 80)),
        ("below", r(0, 170, 296, 70)),
    ];
    check("port-display", "c-display.png", &ui, &model(), &regions, 2);

    // with a frame: scaled into the screen, "fill" keeps the aspect (320x240 -> 296 x 222)
    let (w, h) = (64usize, 48usize);
    let px: Vec<u16> = (0..w * h)
        .map(|i| if i % w < w / 2 { 0xF800 } else { 0x001F })
        .collect();
    let frame = dm_ui::pages::dispview::Rgb565Frame {
        px: &px,
        w: w as u16,
        h: h as u16,
        aspect: (0, 0),
    };
    let mut buf = buffer();
    let mut c = Canvas::screen(&mut buf).unwrap();
    let mut m = model();
    m.corner_r = 0;
    dm_ui::render_with_frame(&ui, &m, &mut c, Some(&frame));
    common::write_png(
        &out_dir().join("port-display-frame.png"),
        c.pixels(),
        WIDTH,
        HEIGHT,
    );
    assert_eq!(c.get(10, 120), Some(0xF800));
    assert_eq!(c.get(285, 120), Some(0x001F));
    assert_eq!(
        c.get(148, 5),
        Some(0),
        "letterbox above (296 x 222 centered)"
    );
    // inside the rounded corners the picture is smaller
    let ui = Ui {
        disp_inside: true,
        ..ui
    };
    let mut m = model();
    m.corner_r = 80;
    let mut buf = buffer();
    let mut c = Canvas::screen(&mut buf).unwrap();
    dm_ui::render_with_frame(&ui, &m, &mut c, Some(&frame));
    let bb = common::ink_bbox_in(&c, r(0, 0, 296, 240)).unwrap();
    assert!(bb.w < 296 && bb.h < 222 && bb.w > 100, "{bb:?}");
}

fn line(t_ms: u32, text: &str) -> dm_core::uartlog::Line {
    let mut l = dm_core::uartlog::Line::EMPTY;
    l.t_ms = t_ms;
    l.len = text.len() as u8;
    l.text[..text.len()].copy_from_slice(text.as_bytes());
    l
}

fn monitor_model() -> Model {
    let mut m = model();
    let texts = [
        "boot: ESP-IDF v6.1.1 2nd stage bootloader",
        "FW-ID: xiao-console 0.3.3",
        "> help",
        "commands: busy idle sleep i2c pins reset and a rather long tail that wraps around",
        "ok",
    ];
    for (i, t) in texts.iter().enumerate() {
        m.mon_lines[i] = line(1000 * (i as u32 + 1) + 7, t);
    }
    m.mon_len = texts.len();
    m.log_count = 40;
    m.rx_bytes = 1234;
    m.pc_open = true;
    m
}

#[test]
fn port_monitor() {
    let live = Ui {
        port_live: true,
        port_sel: -1,
        port_view: PortView::Main,
        ..ui_xiao()
    };
    let live = Ui {
        page: Page::Port,
        ..live
    };
    for (name, ui) in [
        ("monitor", live.clone()),
        (
            "monitor-ts",
            Ui {
                uart_ts: true,
                ..live.clone()
            },
        ),
        (
            "monitor-scroll",
            Ui {
                uart_scroll: 3,
                ..live.clone()
            },
        ),
    ] {
        let mut px = buffer();
        let mut c = Canvas::screen(&mut px).unwrap();
        render(&ui, &monitor_model(), &mut c);
        common::write_png(
            &out_dir().join(format!("port-{name}.png")),
            c.pixels(),
            WIDTH,
            HEIGHT,
        );
        // the text sits in its box (28, 50, 240 x 132), the newest line at the bottom
        let bb = common::ink_bbox_in(&c, r(0, 46, 296, 140)).unwrap();
        assert!(
            bb.x >= 28 && bb.x + bb.w <= 268 && bb.y >= 50 && bb.y + bb.h <= 182,
            "{name}: {bb:?}"
        );
        assert!(bb.y + bb.h >= 170, "{name}: bottom aligned {bb:?}");
    }
    // so many lines that the oldest are dropped whole
    let mut m = monitor_model();
    for i in 0..9 {
        m.mon_lines[i] = line(
            i as u32,
            "a line that is long enough to wrap onto a second row of the box",
        );
    }
    m.mon_len = 9;
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&live, &m, &mut c);
    common::write_png(
        &out_dir().join("port-monitor-full.png"),
        c.pixels(),
        WIDTH,
        HEIGHT,
    );
    let bb = common::ink_bbox_in(&c, r(0, 46, 296, 140)).unwrap();
    assert!(bb.y + bb.h <= 182 && bb.y >= 50, "{bb:?}");
    // nothing received
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&live, &model(), &mut c);
    assert!(
        common::ink_bbox_in(&c, r(0, 160, 296, 24)).is_some(),
        "(no data from target)"
    );
}

#[test]
fn port_live_and_logic() {
    // I2C / IO live text
    let ui = Ui {
        page: Page::Port,
        port_live: true,
        port_sel: -1,
        port_view: PortView::Main,
        port_mode: PortMode::Io,
        grove: true,
        ..ui_xiao()
    };
    let mut m = model();
    m.port_live = fixed("D6 / 1:  H  (3.3 V)\nD7 / 2:  L\nchanges: 12");
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&ui, &m, &mut c);
    common::write_png(
        &out_dir().join("port-io-live.png"),
        c.pixels(),
        WIDTH,
        HEIGHT,
    );
    let bb = common::ink_bbox_in(&c, r(20, 46, 260, 60)).unwrap();
    assert!((28..=30).contains(&bb.x), "text starts at x = 28: {bb:?}");

    // the logic analyzer: a clock on pin 1, data on pin 2
    let ui = Ui {
        port_view: PortView::Logic,
        port_mode: PortMode::I2c,
        i2c_role: I2cRole::Sniff,
        la_zoom: 1,
        ..ui
    };
    let mut m = model();
    m.la.have = true;
    for (x, col) in m.la.cols.iter_mut().enumerate() {
        let scl = if (x / 6) % 2 == 0 { 1 } else { 2 };
        let sda = if (x / 18) % 2 == 0 { 4 } else { 8 };
        *col = scl | sda;
    }
    m.la.trig_x = Some(49);
    m.la.tail = fixed("0x77 BMP280: data -> 25.6 C\n0x40 INA226: reg 0x02\n0x68 DS3231 write");
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&ui, &m, &mut c);
    common::write_png(&out_dir().join("port-logic.png"), c.pixels(), WIDTH, HEIGHT);
    assert_eq!(
        c.get(34 + 49, 46 + 20),
        Some(dm_ui::draw::COL_GRID),
        "trigger line"
    );
    assert_eq!(
        c.get(34 + 2, 46 + 8),
        Some(dm_ui::draw::COL_UART),
        "pin 1 high"
    );
    assert_eq!(
        c.get(34 + 8, 46 + 40),
        Some(dm_ui::draw::COL_UART),
        "pin 1 low"
    );
    assert_eq!(
        c.get(34 + 2, 46 + 58),
        Some(dm_ui::draw::COL_WARN),
        "pin 2 high"
    );
    assert!(
        common::ink_bbox_in(&c, r(30, 154, 250, 50)).is_some(),
        "the tail"
    );
    // the window of a capture
    let (first, span, tx) = dm_ui::pages::port::la_window(100_000, 50_000, 1);
    assert_eq!((first, span, tx), (49_200, 4000, Some(48)));
    assert_eq!(
        dm_ui::pages::port::la_window(1000, 10, 3),
        (0, 1000, Some(2))
    );
}

#[test]
fn logic_tail_newest_three_whole_lines() {
    use dm_ui::pages::port::logic_tail;
    // newest first: a UART line, a sniffed one split over two slots, an old one, a fourth too many
    let lines: [(u8, &[u8]); 5] = [
        (0, b"plain uart text that is longer than one display row"),
        (dm_core::uartlog::F_CONT, b"x hPa"),
        (0, b"0x77 R 6 B  = BMP280: data -> 1013.2"),
        (0, b"0x40 W 01  = INA226: config"),
        (0, b"never shown"),
    ];
    let t = logic_tail(|b| lines.get(b as usize).copied());
    assert_eq!(
        t.as_str(),
        "0x40 INA226: config\n0x77 BMP280: data -> 1013.2x hPa\nplain uart text that is longer th"
    );
}

// -- the Power page's HOLD and measured window --

/// The status line's band and the hint line's.
const STATUS_BAND: (usize, usize) = (212, 240);
const HINT_BAND: (usize, usize) = (192, 212);

fn band(px: &[u16], (y0, y1): (usize, usize)) -> Vec<u16> {
    px[y0 * WIDTH..y1 * WIDTH].to_vec()
}

fn power_ui(view: usize) -> Ui {
    Ui {
        page: Page::Power,
        power_view: view,
        ..ui_xiao()
    }
}

#[test]
fn power_hold_tag_in_the_status_line() {
    let accent = dm_ui::draw::COL_ACCENT;
    let m = model();
    for view in [0, 1] {
        let held_ui = Ui {
            power_hold: true,
            ..power_ui(view)
        };
        let live = render_px(&power_ui(view), &m);
        let held = render_px(&held_ui, &m);
        common::write_png(
            &out_dir().join(format!("power{view}-hold.png")),
            &held,
            WIDTH,
            HEIGHT,
        );
        assert_eq!(
            band(&live, (0, STATUS_BAND.0)),
            band(&held, (0, STATUS_BAND.0)),
            "view {view}: the values and the title are the model's, the tag only joins the status"
        );
        assert!(band(&live, STATUS_BAND) != band(&held, STATUS_BAND));
        assert_eq!(count(&live, accent, STATUS_BAND), 0, "no tag live");
        assert!(count(&held, accent, STATUS_BAND) > 20, "HOLD in the accent");
        // the status and the tag stay inside the visible area of the rounded corners
        let mut with_mask = m.clone();
        with_mask.corner_r = 80;
        let masked = render_px(&held_ui, &with_mask);
        assert!(band(&masked, STATUS_BAND) == band(&held, STATUS_BAND));
    }
    // the graph has no hold: a stray flag shows nothing
    let g = Ui {
        power_hold: true,
        ..power_ui(3)
    };
    assert_eq!(status_tag(&g), None);
    assert!(render_px(&g, &m) == render_px(&power_ui(3), &m));
}

#[test]
fn power_statistics_window_status_and_hint() {
    let accent = dm_ui::draw::COL_ACCENT;
    let mut m = model();
    m.stats.started = true;
    m.stats.last_us = 5_000_000;
    m.now_us = 5_000_000;
    let ui = |stopped: bool| Ui {
        stats_stopped: stopped,
        ..power_ui(2)
    };
    let run = render_px(&ui(false), &m);
    let stop = render_px(&ui(true), &m);
    common::write_png(&out_dir().join("power2-run.png"), &run, WIDTH, HEIGHT);
    common::write_png(&out_dir().join("power2-stop.png"), &stop, WIDTH, HEIGHT);
    assert_eq!(status_tag(&ui(false)), Some("RUN"));
    assert_eq!(status_tag(&ui(true)), Some("STOP"));
    assert_eq!(stats_hint(&ui(false), &m), "click = stop");
    assert_eq!(stats_hint(&ui(true), &m), "click = new");
    // nothing sampled yet: the first click starts it
    let mut empty = m.clone();
    empty.stats.started = false;
    assert_eq!(stats_hint(&ui(false), &empty), "click = start");
    // the table is the same, the tag and the hint differ
    assert!(band(&run, (0, HINT_BAND.0)) == band(&stop, (0, HINT_BAND.0)));
    assert!(band(&run, HINT_BAND) != band(&stop, HINT_BAND), "the hint");
    assert!(
        band(&run, STATUS_BAND) != band(&stop, STATUS_BAND),
        "the tag"
    );
    assert!(count(&run, accent, STATUS_BAND) > 10);
    assert!(count(&stop, accent, STATUS_BAND) > 10);
    // the hint and the tag are inside the visible area (the corner mask leaves them alone)
    let mut masked_m = m.clone();
    masked_m.corner_r = 80;
    let masked = render_px(&ui(true), &masked_m);
    assert!(band(&masked, (HINT_BAND.0, 240)) == band(&stop, (HINT_BAND.0, 240)));
    // the other views have no window tag
    assert_eq!(status_tag(&power_ui(0)), None);
    assert_eq!(status_tag(&power_ui(3)), None);
}

// -- the Settings page's version line and the scrolling --

#[test]
fn settings_version_line() {
    let mut m = model();
    m.version = fixed("v0.4.1-rust.9");
    let ui = settings_ui(cs() as i32, 0, false);
    let with = render_px(&ui, &m);
    common::write_png(
        &out_dir().join("settings-version.png"),
        &with,
        WIDTH,
        HEIGHT,
    );
    let mut none = m.clone();
    none.version = fixed("");
    let without = render_px(&ui, &none);
    // the ink the version adds: between the last row (ends 192) and the hint, centred
    let mut diff = buffer();
    let mut cv = Canvas::screen(&mut diff).unwrap();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let (a, b) = (with[y * WIDTH + x], without[y * WIDTH + x]);
            cv.set(x as i32, y as i32, if a == b { 0 } else { 0xFFFF });
        }
    }
    let ink = common::ink_bbox(&cv, 0).expect("the version is drawn");
    assert!(
        ink.y >= 192 && ink.y + ink.h <= 212,
        "{ink:?}: under the rows, above the hint"
    );
    assert!(
        (ink.x + ink.w / 2 - WIDTH as i32 / 2).abs() <= 2,
        "{ink:?}: centred"
    );
    // inside the visible area: the corner mask (80 px) does not touch it
    m.corner_r = 80;
    assert!(band(&render_px(&ui, &m), (192, 212)) == band(&with, (192, 212)));
    // dim, like the hint
    assert_eq!(
        count(&with, 0xFFFF, (192, 212)),
        0,
        "never the bright colour"
    );
}

#[test]
fn settings_selected_row_in_the_middle() {
    let m = model();
    // a long list: from the second row on the selected row is the middle one, down to the end
    for (sel, want_slot) in [
        (0, 0),
        (1, 1),
        (2, 1),
        (5, 1),
        (8, 1),
        (9, 1),
        (10, 1),
        (11, 1),
        (12, 2),
    ] {
        let px = render_px(&settings_ui(sel, 0, false), &m);
        assert_eq!(
            frame_at(&px, want_slot),
            0xFFFF,
            "row {sel} in slot {want_slot}"
        );
        assert_eq!(slot(sel as usize), want_slot);
    }
}

// -- the arrangements turn with the display's rotation --

#[test]
fn pins_arrangement_turns_with_the_rotation() {
    use dm_ui::pages::board::{arranged, cell_rect, pin_slot};
    // the mapping: an involution that keeps the rectangles, in the drawing's own box
    for slot in 0..14 {
        for line in 0..3 {
            let c = cell_rect(slot, line);
            let t = arranged(c, true);
            assert_eq!((t.w, t.h), (c.w, c.h));
            assert_eq!(arranged(t, true), c, "turning twice is nothing");
            assert_eq!(arranged(c, false), c);
        }
    }
    // D0 is the bottom row's first pin next to the USB connector: bottom left as drawn, top
    // right when the Mate stands the other way round
    let d0 = cell_rect(pin_slot(0), 0);
    let flipped = arranged(d0, true);
    assert!(d0.x < 60 && d0.y > 140, "{d0:?}");
    assert!(flipped.x > 200 && flipped.y < 80, "{flipped:?}");
    // a top row pin goes to the bottom row
    let d10 = cell_rect(pin_slot(10), 0);
    assert!(d10.y < 80 && arranged(d10, true).y > 140);
    // the pictures: the same box, the USB connector changes sides, the glyphs are upright (a
    // cell is the same picture, only moved)
    let m = pins_model();
    let ui = |rotation: u8| Ui {
        page: Page::Board,
        board_view: BOARD_VIEW_PINS,
        rotation,
        ..ui_xiao()
    };
    let (a, b) = (render_px(&ui(0), &m), render_px(&ui(1), &m));
    common::write_png(&out_dir().join("pins-rotated.png"), &b, WIDTH, HEIGHT);
    assert!(a != b);
    let patch = |px: &[u16], c: Rect| -> Vec<u16> {
        (0..c.h)
            .flat_map(|y| (0..c.w).map(move |x| (x, y)))
            .map(|(x, y)| px[((c.y + y) * WIDTH as i32 + c.x + x) as usize])
            .collect()
    };
    for slot in 0..14 {
        for line in 0..3 {
            if (7..10).contains(&slot) && line > 0 {
                continue; // the supply field's cells, tested on their own
            }
            let c = cell_rect(slot, line);
            assert!(
                patch(&a, c) == patch(&b, arranged(c, true)),
                "slot {slot} line {line}: the same text, only moved"
            );
        }
    }
    // the USB connector box (x 18..34 as drawn): on the left, then on the right
    let usb_left = |px: &[u16]| px[110 * WIDTH + 19] != 0;
    let usb_right = |px: &[u16]| px[110 * WIDTH + 268] != 0;
    assert!(usb_left(&a) && !usb_left(&b));
    assert!(usb_right(&b) && !usb_right(&a));
}

#[test]
fn rotation_leaves_the_other_views_alone() {
    // the views that draw no physical arrangement are the same with the display turned: the
    // menu, every Power view, the Board summary, the Port page's live views (the logic view's
    // two traces are signals in a list, not the connector's pins)
    let m = board_model();
    let mut uis = vec![Ui {
        page: Page::Menu,
        ..ui_xiao()
    }];
    uis.extend((0..4).map(power_ui));
    uis.push(Ui {
        page: Page::Board,
        ..ui_xiao()
    });
    for view in [PortView::Main, PortView::Log, PortView::Logic] {
        uis.push(Ui {
            page: Page::Port,
            port_live: true,
            port_view: view,
            ..ui_xiao()
        });
    }
    for ui in uis {
        let turned = Ui {
            rotation: 1,
            ..ui.clone()
        };
        assert!(
            render_px(&ui, &m) == render_px(&turned, &m),
            "{:?} view {} differs with the rotation",
            ui.page,
            ui.power_view
        );
    }
}
