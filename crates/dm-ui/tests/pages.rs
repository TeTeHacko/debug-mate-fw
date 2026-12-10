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
use dm_core::ui::{BOARD_VIEW_PINS, I2cRole, IoType, Page, PortMode, PortView, Ui};
use dm_ui::model::{Pattern, Splash};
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
        ("status", r(60, 212, 180, 24)),
    ];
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
    // no SWD: the power labels stay, the explanation appears
    let mut m = pins_model();
    m.pins = None;
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&ui, &m, &mut c);
    common::write_png(&out_dir().join("pins-none.png"), c.pixels(), WIDTH, HEIGHT);
    assert!(common::ink_bbox_in(&c, r(40, 108, 220, 24)).is_some());
}

#[test]
fn baud() {
    let ui = Ui {
        page: Page::Baud,
        baud_cursor: 5,
        ..ui_xiao()
    };
    let mut px = buffer();
    let mut c = Canvas::screen(&mut px).unwrap();
    render(&ui, &model(), &mut c);
    common::write_png(&out_dir().join("baud.png"), c.pixels(), WIDTH, HEIGHT);
    // 48 px cursor value centered, a 20 px neighbour 52 px above and below, the hint at the bottom
    let cur = common::ink_bbox_in(&c, r(0, 90, 296, 60)).unwrap();
    assert!(
        (cur.x + cur.w / 2 - 148).abs() <= 3 && cur.h > 30,
        "{cur:?}"
    );
    assert!(common::ink_bbox_in(&c, r(0, 50, 296, 30)).is_some());
    assert!(common::ink_bbox_in(&c, r(0, 150, 296, 40)).is_some());
    assert!(common::ink_bbox_in(&c, r(0, 215, 296, 25)).is_some());
    // the ends of the list have one neighbour only
    for (cursor, empty) in [
        (0, r(0, 50, 296, 30)),
        (dm_core::leds::BAUD_COUNT - 1, r(0, 160, 296, 40)),
    ] {
        let ui = Ui {
            baud_cursor: cursor,
            ..ui
        };
        let mut px = buffer();
        let mut c = Canvas::screen(&mut px).unwrap();
        render(&ui, &model(), &mut c);
        assert!(common::ink_bbox_in(&c, empty).is_none(), "cursor {cursor}");
    }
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

#[test]
fn port_settings() {
    // UART, display view, "Fit" selected: the reference
    let regions = [
        ("title", r(30, 0, 240, 40)),
        ("row 0", r(24, 38, 248, 38)),
        ("row 1", r(24, 72, 248, 38)),
        ("row 2", r(24, 106, 248, 38)),
        ("row 3", r(24, 140, 248, 38)),
        ("row 4", r(24, 174, 248, 40)),
        ("hint", r(40, 214, 220, 24)),
    ];
    check(
        "port-settings",
        "c-port-settings.png",
        &port_ui(PortMode::Uart),
        &model(),
        &regions,
        2,
    );
}

#[test]
fn port_settings_modes() {
    // every mode's rows draw: their number and the selected one's frame
    for (name, ui, rows) in [
        (
            "uart-log",
            Ui {
                port_view: PortView::Main,
                uart_ts: true,
                port_sel: 1,
                ..port_ui(PortMode::Uart)
            },
            5,
        ),
        (
            "io-xiao",
            Ui {
                port_view: PortView::Main,
                port_sel: 0,
                ..port_ui(PortMode::Io)
            },
            3,
        ),
        (
            "io-grove",
            Ui {
                grove: true,
                port_view: PortView::Main,
                io_type: IoType::Dht,
                port_sel: 2,
                ..port_ui(PortMode::Io)
            },
            4,
        ),
        (
            "i2c-device",
            Ui {
                i2c_role: I2cRole::Device,
                i2c_emu: 3,
                port_view: PortView::Log,
                port_sel: 3,
                ..port_ui(PortMode::I2c)
            },
            5,
        ),
    ] {
        let mut px = buffer();
        let mut c = Canvas::screen(&mut px).unwrap();
        render(&ui, &model(), &mut c);
        common::write_png(
            &out_dir().join(format!("port-settings-{name}.png")),
            c.pixels(),
            WIDTH,
            HEIGHT,
        );
        // each row is a bordered box: its border is lit on a column inside the box's left edge
        let lit = (0..6)
            .filter(|i| c.get(40, 42 + 34 * i + 16) != Some(0))
            .count();
        assert_eq!(lit, rows, "{name}");
        let sel = ui.port_sel;
        assert_eq!(
            c.get(31, 42 + 34 * sel + 16),
            Some(dm_ui::draw::COL_ACCENT),
            "{name}: selected frame"
        );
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
