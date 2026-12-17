//! The ST7789 display and its backlight — port of `main/display.c` without LVGL (the UI draws into a
//! [`Frame`] itself, phase 4).
//!
//! Panel (`main/board.h`): SPI2 at 40 MHz mode 0, SCLK = GPIO12, MOSI = GPIO11, CS = GPIO10 (the
//! SPI peripheral's hardware CS, asserted per transfer like `esp_lcd` does), DC = GPIO14, RST =
//! GPIO21, backlight = GPIO38 (active high, LEDC 20 kHz, 10 bit). 2.01" 240x320 RAM, landscape
//! 296x240 visible, x gap 12, BGR, inverted.
//!
//! Init order (what `display_init` ends up sending; `esp_lcd_panel_st7789`'s own table cannot be
//! read here, so the basic part follows the ST7789 datasheet): hardware reset (RST low 10 ms, then
//! 120 ms), SLPOUT (120 ms), COLMOD 0x55 (RGB565), the panel registers [`PANEL_REGS`] (NORON,
//! porch, VCOM, gamma and so on, exactly `k_panel_regs`), INVON, MADCTL 0x68 (MX, MV and BGR:
//! rotation 1; 0xA8 for the 180° setting, `dm_core::panel`), DISPON. The C code sets INVON and MADCTL after the register table too
//! (`invert_color`, `swap_xy`, `mirror`); the gap is only added to CASET in [`Display::flush`].
//!
//! DMA: the SPI is the async `SpiDma`; the executor keeps running during the ~28 ms a full frame
//! takes. The [`Frame`] (PSRAM) goes out through a bounce buffer in internal RAM, [`BOUNCE`] bytes
//! at a time: the SPI's DMA reading PSRAM directly lost the race for the PSRAM bus to the port
//! sampler's camera DMA (4 MB/s into PSRAM) — the TX FIFO ran dry mid-transfer and the panel got
//! coloured garbage lines (found on HW). Transfers of up to 64 bytes (commands, parameters) go out by the CPU.
//! No internal-RAM copy buffers are set up (`with_buffers`): a chunk needing a copy would fail with
//! `BufferTooSmall`, which only happens for memory the DMA cannot read (flash) — not used here.
//!
//! Pixels are stored in wire order (big-endian RGB565): dm-ui draws native-endian, `dm_ui::fb::to_wire_order` converts.

use embassy_time::{Duration, Timer};
use esp_hal::Async;
use esp_hal::dma::DmaError;
use esp_hal::gpio::{DriveMode, Level, Output, OutputConfig};
use esp_hal::ledc::channel::{self, ChannelHW, ChannelIFace};
use esp_hal::ledc::timer::{self, TimerIFace};
use esp_hal::ledc::{LSGlobalClkSource, Ledc, LowSpeed};
use esp_hal::peripherals::{DMA_CH1, GPIO10, GPIO11, GPIO12, GPIO14, GPIO21, GPIO38, LEDC, SPI2};
use esp_hal::spi::Mode;
use esp_hal::spi::master::{Config as SpiConfig, Spi, SpiDma};
use esp_hal::time::Rate;
use static_cell::StaticCell;

use dm_core::panel;
use dm_core::settings::{BACKLIGHT_MAX, BACKLIGHT_MIN, backlight_duty};

/// Visible width (landscape), pixels (`DISP_HRES`).
pub const WIDTH: usize = 296;
/// Visible height (landscape), pixels (`DISP_VRES`).
pub const HEIGHT: usize = 240;
// The MADCTL and the window's offset in the panel's RAM per rotation (0 = normal, 1 = 180°; the
// column gap `LCD_X_GAP` 12 and the row gap `LCD_Y_GAP` 0 at rotation 0) come from
// `dm_core::panel`, host-tested.
/// Backlight PWM: 10 bit at 20 kHz (inaudible).
const BL_MAX_DUTY: u32 = (1 << 10) - 1;

/// One panel command with its parameters (`lcd_cmd_t`).
struct Cmd(u8, &'static [u8]);

/// Stock `INIT_SEQUENCE_3` without SLPOUT / MADCTL / COLMOD / RAMCTRL / CASET / RASET (`k_panel_regs`).
const PANEL_REGS: [Cmd; 13] = [
    Cmd(0x13, &[]),                             // NORON
    Cmd(0xB6, &[0x0A, 0x82]),                   // display function control
    Cmd(0xB2, &[0x0C, 0x0C, 0x00, 0x33, 0x33]), // PORCTRL
    Cmd(0xB7, &[0x35]),                         // GCTRL: VGH/VGL
    Cmd(0xBB, &[0x28]),                         // VCOMS
    Cmd(0xC0, &[0x0C]),                         // LCMCTRL
    Cmd(0xC2, &[0x01, 0xFF]),                   // VDVVRHEN
    Cmd(0xC3, &[0x10]),                         // VRHS
    Cmd(0xC4, &[0x20]),                         // VDVSET
    Cmd(0xC6, &[0x0F]),                         // FRCTR2
    Cmd(0xD0, &[0xA4, 0xA1]),                   // PWCTRL1
    Cmd(
        0xE0,
        &[
            0xD0, 0x00, 0x02, 0x07, 0x0A, 0x28, 0x32, 0x44, 0x42, 0x06, 0x0E, 0x12, 0x14, 0x17,
        ],
    ),
    Cmd(
        0xE1,
        &[
            0xD0, 0x00, 0x02, 0x07, 0x0A, 0x28, 0x31, 0x54, 0x47, 0x0E, 0x1C, 0x17, 0x1B, 0x1E,
        ],
    ),
];

/// What can go wrong: a bus / DMA error, a bad rectangle or a failed LEDC set-up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The SPI or its DMA failed.
    Spi,
    /// The rectangle is empty or reaches outside the screen.
    Rect,
    /// The SPI configuration or the backlight timer / channel was rejected, or [`Display::new`]
    /// ran twice.
    Setup,
}

impl From<esp_hal::spi::Error> for Error {
    fn from(_: esp_hal::spi::Error) -> Self {
        Self::Spi
    }
}

impl From<DmaError> for Error {
    fn from(_: DmaError) -> Self {
        Self::Spi
    }
}

/// A rectangle in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    /// Left edge.
    pub x: u16,
    /// Top edge.
    pub y: u16,
    /// Width.
    pub w: u16,
    /// Height.
    pub h: u16,
}

impl Rect {
    fn valid(self) -> bool {
        self.w > 0
            && self.h > 0
            && usize::from(self.x) + usize::from(self.w) <= WIDTH
            && usize::from(self.y) + usize::from(self.h) <= HEIGHT
    }
}

/// The screen's pixels, `WIDTH` x `HEIGHT` row by row, in PSRAM (142 KB), values in wire order
/// (high byte first: dm-ui draws native-endian, `dm_ui::fb::to_wire_order` converts).
pub struct Frame {
    px: &'static mut [u16],
}

impl Frame {
    /// Takes the buffer from PSRAM (black); `None` when there is no PSRAM or it is used up.
    /// Take it once: PSRAM is never given back.
    #[must_use]
    pub fn new() -> Option<Self> {
        crate::psram::take(WIDTH * HEIGHT, 0u16).map(|px| Self { px })
    }

    /// All pixels, row-major.
    pub fn pixels_mut(&mut self) -> &mut [u16] {
        self.px
    }

    /// All pixels, row-major.
    pub fn pixels(&self) -> &[u16] {
        self.px
    }

    /// The bytes of `n` pixels from `at`, as sent on the wire.
    fn bytes(&self, at: usize, n: usize) -> &[u8] {
        let px = &self.px[at..at + n];
        // SAFETY: u16 has no padding and any byte is a valid u8; the length is twice the pixels'.
        unsafe { core::slice::from_raw_parts(px.as_ptr().cast::<u8>(), n * 2) }
    }
}

/// The pins and peripherals the display uses.
pub struct Hw {
    /// The SPI host (`LCD_HOST`).
    pub spi: SPI2<'static>,
    /// Its DMA channel (CH0 is the UART bridge's).
    pub dma: DMA_CH1<'static>,
    /// SCLK.
    pub sclk: GPIO12<'static>,
    /// MOSI.
    pub mosi: GPIO11<'static>,
    /// Chip select (hardware CS of the SPI).
    pub cs: GPIO10<'static>,
    /// Data / command.
    pub dc: GPIO14<'static>,
    /// Reset, active low.
    pub rst: GPIO21<'static>,
    /// Backlight, active high.
    pub bl: GPIO38<'static>,
    /// The LEDC (the backlight's timer 0 / channel 0).
    pub ledc: LEDC<'static>,
}

type BlTimer = timer::Timer<'static, LowSpeed>;
type BlChannel = channel::Channel<'static, LowSpeed>;

/// The ST7789 and its backlight. The panel stays dark until [`Self::init`] and [`Self::backlight`].
pub struct Display {
    spi: SpiDma<'static, Async>,
    dc: Output<'static>,
    rst: Output<'static>,
    bl: BlChannel,
    percent: u8,
    bl_on: bool,
    /// The screen saver dims the backlight to [`BACKLIGHT_MIN`] (the saved brightness is kept).
    dimmed: bool,
    /// 0 = normal, 1 = 180° (MADCTL, the window's gap).
    rotation: u8,
    bounce: &'static mut [u8; BOUNCE],
}

/// The internal-RAM bounce buffer: 8 KB = ~1.6 ms of SPI at 40 MHz per copy.
const BOUNCE: usize = 8 * 1024;

impl Display {
    /// Takes the hardware; the SPI is set up and the backlight is off (duty 0) at 20 kHz, 10 bit.
    /// Nothing is sent to the panel yet ([`Self::init`]). Callable once (the backlight timer is a
    /// static): the second call returns [`Error::Setup`].
    ///
    /// # Errors
    /// [`Error::Setup`] when the SPI or the LEDC rejects its configuration.
    pub fn new(hw: Hw) -> Result<Self, Error> {
        static TIMER: StaticCell<BlTimer> = StaticCell::new();

        let spi = Spi::new(
            hw.spi,
            SpiConfig::default()
                .with_frequency(Rate::from_mhz(40))
                .with_mode(Mode::_0),
        )
        .map_err(|_| Error::Setup)?
        .with_sck(hw.sclk)
        .with_mosi(hw.mosi)
        .with_cs(hw.cs)
        .with_dma(hw.dma)
        .into_async();

        let mut ledc = Ledc::new(hw.ledc);
        ledc.set_global_slow_clock(LSGlobalClkSource::APBClk);
        let timer = TIMER
            .try_init(ledc.timer::<LowSpeed>(timer::Number::Timer0))
            .ok_or(Error::Setup)?;
        timer
            .configure(timer::config::Config {
                duty: timer::config::Duty::Duty10Bit,
                clock_source: timer::LSClockSource::APBClk,
                frequency: Rate::from_khz(20),
            })
            .map_err(|_| Error::Setup)?;
        let mut bl = ledc.channel::<LowSpeed>(channel::Number::Channel0, hw.bl);
        bl.configure(channel::config::Config {
            timer: &*timer,
            duty_pct: 0,
            drive_mode: DriveMode::PushPull,
        })
        .map_err(|_| Error::Setup)?;

        let out = OutputConfig::default();
        Ok(Self {
            spi,
            dc: Output::new(hw.dc, Level::High, out),
            rst: Output::new(hw.rst, Level::High, out),
            bl,
            percent: BACKLIGHT_MAX,
            bl_on: false,
            dimmed: false,
            rotation: 0,
            bounce: {
                static BUF: static_cell::StaticCell<[u8; BOUNCE]> = static_cell::StaticCell::new();
                BUF.try_init([0; BOUNCE]).ok_or(Error::Setup)?
            },
        })
    }

    /// Resets and initialises the panel (order in the module docs). The screen shows whatever the
    /// RAM holds (garbage after power-up): flush a frame, then call [`Self::backlight`].
    ///
    /// # Errors
    /// [`Error::Spi`] on a bus failure.
    pub async fn init(&mut self) -> Result<(), Error> {
        self.rst.set_low();
        Timer::after(Duration::from_millis(10)).await;
        self.rst.set_high();
        Timer::after(Duration::from_millis(120)).await;

        self.cmd(0x11, &[]).await?; // SLPOUT
        Timer::after(Duration::from_millis(120)).await;
        self.cmd(0x3A, &[0x55]).await?; // COLMOD: 16 bit / pixel
        for c in &PANEL_REGS {
            self.cmd(c.0, c.1).await?;
        }
        self.cmd(0x21, &[]).await?; // INVON
        self.cmd(0x36, &[panel::madctl(self.rotation)]).await?;
        self.cmd(0x29, &[]).await?; // DISPON
        Timer::after(Duration::from_millis(20)).await;
        Ok(())
    }

    /// The rotation the panel is (or, before [`Self::init`], will be) in: 0 = normal, 1 = 180°.
    pub fn rotation(&self) -> u8 {
        self.rotation
    }

    /// Chooses the rotation for [`Self::init`] (the stored one, so the splash is already turned).
    pub fn preset_rotation(&mut self, rotation: u8) {
        self.rotation = rotation.min(1);
    }

    /// Turns the picture by 180° at once: the controller flips its address orders (MADCTL), the
    /// frame buffer and the UI stay as they are. The panel's RAM keeps its pixels, so the caller
    /// sends the whole frame next.
    ///
    /// # Errors
    /// [`Error::Spi`] on a bus failure.
    pub async fn set_rotation(&mut self, rotation: u8) -> Result<(), Error> {
        let rotation = rotation.min(1);
        if rotation != self.rotation {
            self.rotation = rotation;
            self.cmd(0x36, &[panel::madctl(rotation)]).await?;
        }
        Ok(())
    }

    async fn cmd(&mut self, cmd: u8, params: &[u8]) -> Result<(), Error> {
        // The SPI sends through GDMA, which cannot read the flash: constant parameters live in
        // .rodata there, so they go through a buffer on the stack (found on HW: init failed).
        let mut buf = [0u8; 16];
        let n = params.len().min(buf.len());
        buf[..n].copy_from_slice(&params[..n]);
        let op = [cmd]; // on the stack, not a promoted constant in flash
        self.dc.set_low();
        self.spi.write_async(&op).await?;
        if n > 0 {
            self.dc.set_high();
            self.spi.write_async(&buf[..n]).await?;
        }
        Ok(())
    }

    /// Sends `rect` of `frame` to the panel (CASET / RASET with the gap, RAMWR, pixels by DMA
    /// straight from PSRAM). A full-width rectangle goes as one transfer, a narrower one row by
    /// row.
    ///
    /// # Errors
    /// [`Error::Rect`] for an empty or off-screen rectangle, [`Error::Spi`] on a bus failure.
    pub async fn flush(&mut self, frame: &Frame, rect: Rect) -> Result<(), Error> {
        if !rect.valid() {
            return Err(Error::Rect);
        }
        let (x_gap, y_gap) = panel::gap(self.rotation);
        let x0 = rect.x + x_gap;
        let x1 = x0 + rect.w - 1;
        let y0 = rect.y + y_gap;
        let y1 = y0 + rect.h - 1;
        self.cmd(
            0x2A,
            &[(x0 >> 8) as u8, x0 as u8, (x1 >> 8) as u8, x1 as u8],
        )
        .await?;
        self.cmd(
            0x2B,
            &[(y0 >> 8) as u8, y0 as u8, (y1 >> 8) as u8, y1 as u8],
        )
        .await?;
        self.cmd(0x2C, &[]).await?; // RAMWR (through cmd: the byte must not come from flash)
        self.dc.set_high();

        let (x, y, w, h) = (
            usize::from(rect.x),
            usize::from(rect.y),
            usize::from(rect.w),
            usize::from(rect.h),
        );
        if w == WIDTH {
            self.send(frame.bytes(y * WIDTH, w * h)).await?;
        } else {
            let stride = w * 2;
            let rows_per_transfer = BOUNCE / stride;
            for first in (y..y + h).step_by(rows_per_transfer) {
                let count = rows_per_transfer.min(y + h - first);
                for (offset, out) in self.bounce[..count * stride]
                    .chunks_exact_mut(stride)
                    .enumerate()
                {
                    out.copy_from_slice(frame.bytes((first + offset) * WIDTH + x, w));
                }
                self.spi.write_async(&self.bounce[..count * stride]).await?;
            }
        }
        Ok(())
    }

    /// Pixel bytes from PSRAM out through the internal-RAM bounce buffer.
    async fn send(&mut self, bytes: &[u8]) -> Result<(), Error> {
        for c in bytes.chunks(BOUNCE) {
            self.bounce[..c.len()].copy_from_slice(c);
            self.spi.write_async(&self.bounce[..c.len()]).await?;
        }
        Ok(())
    }

    fn bl_apply(&self) {
        let duty = if self.bl_on {
            let percent = if self.dimmed {
                BACKLIGHT_MIN
            } else {
                self.percent
            };
            backlight_duty(u32::from(percent), BL_MAX_DUTY)
        } else {
            0
        };
        self.bl.set_duty_hw(duty);
    }

    /// Backlight brightness in %, clamped to the settings' minimum / maximum (`display_set_brightness`).
    pub fn set_brightness(&mut self, percent: u8) {
        self.percent = percent.clamp(BACKLIGHT_MIN, BACKLIGHT_MAX);
        self.bl_apply();
    }

    /// The brightness set, % (`display_get_brightness`).
    #[must_use]
    pub fn brightness(&self) -> u8 {
        self.percent
    }

    /// The screen saver: the backlight at the minimum while on, [`Self::brightness`] is unchanged.
    pub fn set_dimmed(&mut self, dimmed: bool) {
        self.dimmed = dimmed;
        self.bl_apply();
    }

    /// Switches the backlight on (at [`Self::brightness`]) or off (`display_backlight`).
    pub fn backlight(&mut self, on: bool) {
        self.bl_on = on;
        self.bl_apply();
    }
}
