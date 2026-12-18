//! XIAO Debug Mate firmware in Rust: USB composite, INA228 sampler, sample stream, OTA, UART
//! bridge, settings, CMSIS-DAP. Core 0 runs everything but the DAP, which has core 1 to itself.
//!
//! The C firmware (`main/`) stays the reference until this one passes `tools/bench_test.py`.
#![no_std]
#![no_main]

mod bootarea;
mod bridge;
mod calib;
mod cdcring;
mod crash;
mod dap;
mod display;
mod dispview;
mod emu;
mod flash;
mod ina228;
mod ina_irq;
mod input;
mod leds;
mod mem;
mod ota;
mod panelseq;
mod port;
mod power;
mod psram;
mod rxring;
mod settings;
mod sniff;
mod stream;
mod target;
mod ui;
mod usb;
mod usbwatch;

use embassy_executor::Spawner;
use embassy_time::{Duration, Timer};
use esp_hal::clock::CpuClock;
use esp_hal::gpio::{Input, InputConfig, Pull};
use esp_hal::peripherals::TIMG1;
use esp_hal::system::Stack;
use esp_hal::timer::timg::{MwdtStage, MwdtStageAction, TimerGroup, Wdt};
use esp_storage::FlashStorage;
use static_cell::{ConstStaticCell, StaticCell};

// The app descriptor the ESP-IDF 2nd-stage bootloader reads and OTA checks: the project name must be
// the C firmware's (`main/ota.c` accepts only an image with the running one's name).
esp_bootloader_esp_idf::esp_app_desc!(
    env!("DM_FW_VERSION"),
    "debug-mate-fw",
    esp_bootloader_esp_idf::BUILD_TIME,
    esp_bootloader_esp_idf::BUILD_DATE,
    esp_bootloader_esp_idf::ESP_IDF_COMPATIBLE_VERSION,
    esp_bootloader_esp_idf::MMU_PAGE_SIZE,
    0,
    u16::MAX,
    esp_bootloader_esp_idf::SECURE_VERSION
);

#[esp_rtos::main]
async fn main(spawner: Spawner) -> ! {
    let mut p = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    mem::paint();
    let timg0 = TimerGroup::new(p.TIMG0);
    esp_rtos::start(timg0.timer0, p.FROM_CPU_INTR0);

    // Watchdog first: a hang (not only a crash) must reset the chip, so that the bootloader rolls
    // a freshly updated, still unconfirmed image back (OTA rollback works on resets).
    let mut wdt = TimerGroup::new(p.TIMG1).wdt;
    wdt.set_timeout(
        MwdtStage::Stage0,
        esp_hal::time::Duration::from_secs(WDT_SECS),
    );
    wdt.set_stage_action(MwdtStage::Stage0, MwdtStageAction::ResetSystem);
    wdt.enable();
    spawner.spawn(watchdog_task(wdt).expect("spawned once"));

    // The factory calibration first: calib::load reads the EEPROM through I2C0 (read-only); I2C0
    // then becomes the emulated device's slave (emu, on the bridge pins).
    let calib = calib::load(p.I2C0.reborrow(), p.GPIO1, p.GPIO2).ok();

    psram::init(p.PSRAM);
    let mut fs = FlashStorage::new(p.FLASH);
    crash::load(&mut fs);
    let ba_bufs = ota::load(&mut fs);
    flash::init(fs);
    spawner.spawn(crash::task().expect("spawned once"));
    spawner.spawn(crash::crash_test_task().expect("spawned once"));
    let stored = flash::with(|f| settings::load(f)).await;
    ui::set_wheel_inverted(stored.wheel_invert);

    let usb = esp_hal::usb::otg::Usb::new_fs(p.USB_FS, p.GPIO20, p.GPIO19);
    let (cdc, dap_ep, stream_ep) = usb::start(spawner, usb, env!("DM_FW_VERSION"));
    spawner.spawn(stream::task(stream_ep.inp).expect("spawned once"));
    let (cdc_tx, cdc_rx) = cdc.split();
    let cdc_tx = bridge::CdcTx(cdc_tx);
    // CMSIS-DAP on core 1: SWD bit-banging overlaps the USB transfers on core 0 (C measured
    // ~140 KiB/s split vs ~55 on one core; one executor here gave 85). The port sampler there too:
    // decoding 4 MS/s takes ~40 % of a core, and on core 0 next to the UI, the power sampler and USB
    // it fell a whole ring behind every second or so (found on HW).
    let swd = dap::Pins::new(p.GPIO39, p.GPIO40, p.GPIO47);
    let ota_ep = stream_ep.out;
    let sampler = sniff::Hw {
        lcd_cam: p.LCD_CAM,
        dma: p.DMA_CH2,
        pclk: p.GPIO46,
        vsync: p.GPIO45,
    };
    // The power sampler's hardware (only a bad I2C configuration fails here, a constant: then there
    // is nothing to measure with); it runs on core 1 (below).
    let power_hw = ina228::Ina228::new(p.I2C1, p.GPIO4, p.GPIO3)
        .ok()
        .map(|ina| power::Hw {
            ina,
            alert: Input::new(p.GPIO6, InputConfig::default().with_pull(Pull::Up)),
            mos1: Input::new(p.GPIO16, InputConfig::default()),
            mos2: Input::new(p.GPIO15, InputConfig::default()),
        });
    dispview::init();
    let sniff_buffers = sniff::buffers();
    let app_stack = APP_STACK.take();
    let app_stack_lo = app_stack.mem.as_ptr() as usize;
    let sampler_swi = p.FROM_CPU_INTR2;
    flash::core1_launching();
    esp_rtos::start_second_core(p.CPU_CTRL, p.FROM_CPU_INTR1, app_stack, move || {
        static EXECUTOR: StaticCell<esp_rtos::embassy::Executor> = StaticCell::new();
        static SAMPLER: StaticCell<esp_rtos::embassy::InterruptExecutor<2>> = StaticCell::new();
        mem::paint_core1(app_stack_lo);
        // The power sampler (and the update's receiver, below) preempt this core's other tasks
        // (C: high-priority tasks): it has to take each INA228 conversion within ~200 µs, and
        // between the sniffer's or DAP's yields it missed some (4.1k instead of 5k S/s at worst
        // while sniffing, found on HW). Started here, so its software interrupt is core 1's.
        let prio_spawner = SAMPLER
            .init(esp_rtos::embassy::InterruptExecutor::new(sampler_swi))
            .start(esp_hal::interrupt::Priority::Priority1);
        EXECUTOR
            .init(esp_rtos::embassy::Executor::new())
            .run(|core1| {
                core1.spawn(flash::core1_task().expect("spawned once"));
                dap::start(core1, swd, dap_ep, usb::serial(), env!("DM_FW_VERSION"));
                core1.spawn(sniff::task(sampler, sniff_buffers).expect("spawned once"));
                // Decoding on core 0 delayed the UI between SPI DMA transfers. Keep it
                // on core 1's thread executor so the interrupt-driven sampler can preempt it.
                core1.spawn(dispview::task().expect("spawned once"));
                // The update's receiver at the same priority: the USB driver holds one packet
                // per OUT endpoint and takes the next only once this task has read it, so every
                // 64 bytes waited for it to be polled (~270 KB/s between the other tasks).
                prio_spawner.spawn(ota::rx_task(ota_ep).expect("spawned once"));
                // The bridge's target → host stream too (up to 5 Mbaud): between core 0's tasks it
                // went out at ~100 KB/s.
                // The power sampler on this core (as C's sampler task on core 1): USB and the UI
                // on core 0 never wait for it; its I2C reads are async (the CPU free meanwhile).
                if let Some(hw) = power_hw {
                    power::start(prio_spawner, hw, calib);
                } else {
                    // nothing to measure with (a constant misconfiguration): not a reason to
                    // roll a new firmware back, the previous one has the same hardware
                    ota::healthy(dm_core::health::SAMPLER);
                }
            });
    });
    // The bridge's target → host stream (up to 5 Mbaud) preempts core 0's other tasks: between
    // the RX task's turns (the display view decoding the same stream) it went out at ~100 KB/s.
    // It only moves bytes from a pipe to the endpoint and always awaits. (On core 1's interrupt
    // executor it never ran — found on HW, cause not found.)
    // The bridge's RX task too (`bridge::start`): it drains the UART's DMA ring.
    let fast = {
        static CDC_EXEC: StaticCell<esp_rtos::embassy::InterruptExecutor<3>> = StaticCell::new();
        let fast = CDC_EXEC
            .init(esp_rtos::embassy::InterruptExecutor::new(p.FROM_CPU_INTR3))
            .start(esp_hal::interrupt::Priority::Priority1);
        fast.spawn(bridge::cdc_task(cdc_tx).expect("spawned once"));
        fast
    };
    spawner.spawn(ota::task(esp_hal::sha::Sha::new(p.SHA), ba_bufs).expect("spawned once"));
    spawner.spawn(ota::health_task().expect("spawned once"));
    spawner.spawn(usbwatch::task().expect("spawned once"));
    let uart = bridge::Hw {
        uart: p.UART1,
        uhci: p.UHCI0,
        dma: p.DMA_CH0,
        tx: p.GPIO43,
        rx: p.GPIO44,
        mux: p.GPIO48,
        rmt: p.RMT,
    };
    // and RMT channel 6 on its RX pin for the port's DHT / ultrasonic captures
    let io_rmt = bridge::start(spawner, fast, uart, cdc_rx, stored.baud, stored.grove);
    spawner.spawn(settings::task(stored).expect("spawned once"));
    let lcd = display::Hw {
        spi: p.SPI2,
        dma: p.DMA_CH1,
        sclk: p.GPIO12,
        mosi: p.GPIO11,
        cs: p.GPIO10,
        dc: p.GPIO14,
        rst: p.GPIO21,
        bl: p.GPIO38,
        ledc: p.LEDC,
    };
    match display::Display::new(lcd) {
        Ok(d) => {
            let leds = leds::Leds::new(p.GPIO9, p.GPIO7, p.GPIO8);
            spawner.spawn(ui::task(d, leds, stored, env!("DM_FW_VERSION")).expect("spawned once"));
        }
        Err(e) => ui::failed(1, e),
    }
    // PCNT: units 1 / 2 the port's edge counters.
    let pcnt = esp_hal::pcnt::Pcnt::new(p.PCNT);
    let inputs = input::Hw::new(p.GPIO18, p.GPIO17, p.GPIO0);
    spawner.spawn(
        port::task(port::Counters::new(pcnt.unit1, pcnt.unit2), io_rmt).expect("spawned once"),
    );
    // A display draw can occupy the thread executor for several wheel samples.
    // Sample on the same core's interrupt executor, alongside the UART tasks.
    fast.spawn(input::task(inputs).expect("spawned once"));
    target::start(spawner);
    spawner.spawn(emu::task(p.I2C0).expect("spawned once"));

    loop {
        Timer::after(Duration::from_secs(1)).await;
    }
}

/// Core 1's stack (the DAP and the port sampler's executor; the sampler's decoders call deep).
static APP_STACK: ConstStaticCell<Stack<32768>> = ConstStaticCell::new(Stack::new());

/// Longest time the executor may be stuck (the slowest legitimate step: an OTA image check,
/// ~1 MB read and hashed in one flash lock, well under a second).
const WDT_SECS: u64 = 5;

/// Feeds the watchdog while the executor runs.
#[embassy_executor::task]
async fn watchdog_task(mut wdt: Wdt<TIMG1<'static>>) -> ! {
    loop {
        wdt.feed();
        Timer::after(Duration::from_secs(1)).await;
    }
}

/// There is no console (the USB PHY belongs to the OTG composite): a panic leaves a crash record
/// in the `coredump` partition (`dmctl coredump`) and resets the chip.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    crash::record_panic(info, env!("DM_FW_VERSION"));
    usb::restart()
}
