/* tools/xiao-console: interactive test target for the Debug Mate on a XIAO nRF52840 — UART
 * console in both directions and known current patterns for the power meter.
 *
 * UART0 115200 8N1: TX = P1.11 (XIAO D6), RX = P1.12 (XIAO D7) — the Mate's XIAO target pins.
 * Prompt "xiao> ", characters are echoed, backspace works, a line ends with CR or LF.
 *
 * Power states (what the Mate should see):
 *   idle        CPU asleep (WFE), UART receiver on, woken by each received character
 *   busy <ms>   CPU running flat out
 *   sleep <ms>  UART off, CPU asleep, only RTC1 on LFRC running (lowest state that keeps RAM)
 *   pulse <on_ms> <off_ms> <count> [led]   busy (+ all LEDs) / sleep pattern with a known duty
 *   off         System OFF; any character from the Mate wakes it (reset, banner says so)
 *   led r|g|b|all on|off                   on-board RGB LED (active low, P0.26 / P0.30 / P0.06)
 * UART tests: burst <n> (n numbered lines), baud <rate> (switch the target's rate, try `dmctl baud auto`),
 * rxtest <n> (the other direction, see below), rxstat [clear] (receive diagnostics, see below),
 * clock xtal|rc (what the UART's baud generator runs from).
 * Display: disp [n] sends n (default 10) frames of a test picture in the Mate display protocol
 * (docs/DISPLAY.md; dispenc.h: 64x48, 8 colour bars over a binary frame counter) at the current baud,
 * about 3 frames per second at 115200 Bd; the Mate's display view shows them (dmctl view display).
 * Games: `games` (games.c) opens a menu on the Mate's display view — Tetris, Pong, Snake, Quit —
 * driven by the wheel (Keypad 4 / 6) and the short click (Enter); Ctrl-C or a UART command ends it.
 * The frames are the full 296x240 panel with the rounded-corner mask; 30 Hz, changed areas only.
 * Other: help, info, uptime, temp, echo <text>.
 * I2C bus exerciser: `i2c` turns D6 / D7 into an I2C master (TWIM0, SCL = D6, SDA = D7, 100 kHz,
 * internal pull-ups) for good — the UART is gone until a reset. Every 2 s it probes 0x08..0x77
 * (a 1-byte read) and reads what the known devices answer: SHT4x 0x44-0x46 (FD → 6 bytes),
 * AHT20 0x38 (AC 33 00 → 7), DS3231 0x68 (reg 0 → 7), BMP3xx / BMP280 / BME280 0x76-0x77 (chip id;
 * a BMP280: calibration, a forced measurement, its data), INA219 / INA226 0x40-0x4F (config,
 * shunt, bus), MAX17048 0x36 (VERSION, VCELL), anything else reg 0 → 2. Watch it with the Mate's I2C sniffer.
 * `i2cx`: the same with the lines crossed (SDA = D6, SCL = D7), like a board that wires its bus the
 * other way round — the Mate's sniffer has to find that out from the traffic.
 * `i2cs`: an I2C slave at 0x42 (D6 SCL, D7 SDA) with a few registers, for the Mate's master on the
 * XIAO port (dmctl i2c --xiao …).
 * `i2c [100|400] [long]`, `i2cx [100|400] [long]`: the bus speed in kHz (default 100); with `long` every
 * answering device is also read from register 0 with 1, 2, 7, 16 and 32 bytes (a device emulated by the
 * Mate answers any length; a read past what it has ready makes the Mate report "read past the answer").
 * `i2cs [stretch <us>]`: with `stretch` the slave holds SCL low <us> microseconds after each address
 * match before it answers (the TWIS suspends after the address; per byte the EasyDMA slave cannot stretch).
 * Registers: 0x00 = A5, 0x01 = reads so far, 0x10-0x1F read / write, 0x80-0xBF = 00, 01, 02 ... (a known
 * pattern for long reads, up to 64 bytes), the rest 00; the pointer auto-increments (wraps at 256).
 *
 * UART receive diagnostics (`rxstat`, `rxstat clear`): every byte the firmware takes from the UART (the
 * command line, the baud beacon, rxtest) goes into a ring of the last 64 with its ERRORSRC (bit 0 OVERRUN,
 * 1 PARITY, 2 FRAMING, 3 BREAK), the time the firmware read it and the time of the latest RXDRDY before it
 * (TIMER1 at 1 MHz, in us; RXDRDY -> PPI channel 0 -> TIMER1 CAPTURE[1], so when several bytes were
 * waiting in the 6-byte FIFO, the arrival is the newest byte's: arrival - read shows how late the
 * firmware was). The counters (bytes, overrun, parity, framing, break events) count since reset / clear.
 * Everything lives in one struct at the FIXED RAM address 0x2003E000 (link.ld, section .rxstat), so a
 * host can read it over SWD without the UART: `mdw 0x2003E000 200` (800 bytes), little-endian words:
 *   +0x00 magic 0x52585354, +0x04 layout version (1), +0x08 bytes received, +0x0C OVERRUN events,
 *   +0x10 PARITY, +0x14 FRAMING, +0x18 BREAK, +0x1C timer rate in MHz (1), then 64 entries of 12 bytes
 *   from +0x20: word read time (us), word arrival time (us), byte data, byte ERRORSRC, 2 bytes 0.
 *   The slot of the n-th received byte (n counted from 0) is n % 64; the last min(64, total) are valid.
 *   The timer runs only while the UART is on (where the UART already holds the HF clock): an idle
 *   current difference of the timer itself was not measured.
 *
 * `rxtest <n>` (the Mate -> target direction, counted here): the console prints "rxtest: ready" and then
 * expects n lines  `rx <i>/<n> 0123456789abcdefghijklmnopqrstuvwxyz <crc>`  (i from 1; <crc> = two lower-case
 * hex digits of the CRC-8, polynomial 0x07, init 0, over the text before the last space), without echo. It
 * ends after line n, or after 2 s without a byte (5 s before the first), and prints
 *   rxtest: <ok>/<n> lines, <bad> bad, <lost> lost, errors ovr=<X> frm=<Y>
 * (n up to 250: the bytes are stored while receiving and the lines checked afterwards, so nothing slows the
 * receiver down; bad = a line that does not parse, fails its CRC or is not newer than the last good one; lost = n - ok - bad;
 * the error counts are the run's own).
 *
 * `clock xtal|rc`: the UART's baud generator runs from HFCLK; by default the internal oscillator (HFINT,
 * +-1.5 %, enough for 115200 and for the fast rates that happen to line up), `clock xtal` starts the 32 MHz
 * crystal (HFXO) and keeps it on for every rate (more idle current); `info` says which one runs.
 *
 * `pwm <hz> [duty%] [d6|d7|both] [seconds]`: a square wave from the crystal (TIMER2 + PPI + GPIOTE, no CPU
 * once started; 16 MHz ticks, so 1 Hz .. 1 MHz, duty 1-99 %, default 50 %), on D6 (default), D7 or both (D7
 * delayed by a quarter period, so a logic analyzer sees the phase), for `seconds` (default 5, max 3600). D6 / D7
 * are the UART's pins: the UART is off while it runs and nothing can be typed, so it ends only by its duration
 * and the UART returns (prints "pwm done"). The pins are driven push-pull: use the Mate's passive IO levels.
 * The crystal is on for the run (and back to the `clock` setting after it).
 *
 * Bare metal, HFINT clock (±1.5 %) unless `clock xtal`, RTC1 at 32768 Hz on LFRC for time; an application at 0x27000
 * started by the UF2 bootloader (MBR + SoftDevice stay, the SoftDevice unused). It replaces the
 * target's firmware: back it up first. Build, UF2, install over SWD: tools/xiao-console/run.sh.
 * The banner carries "FW-ID: xiao-console <version>", which the Mate shows as the firmware.
 */
#include <stdint.h>

#include "dispenc.h"
#include "games.h"

#define REG(a) (*(volatile uint32_t *)(a))

/* UART0 (legacy, no DMA) */
#define UART0 0x40002000u
#define UART_STARTRX REG(UART0 + 0x000)
#define UART_STOPRX REG(UART0 + 0x004)
#define UART_STARTTX REG(UART0 + 0x008)
#define UART_STOPTX REG(UART0 + 0x00C)
#define UART_RXDRDY REG(UART0 + 0x108)
#define UART_ERRORSRC REG(UART0 + 0x480)
#define UART_TXDRDY REG(UART0 + 0x11C)
#define UART_INTENSET REG(UART0 + 0x304)
#define UART_ENABLE REG(UART0 + 0x500)
#define UART_PSEL_TXD REG(UART0 + 0x50C)
#define UART_PSEL_RXD REG(UART0 + 0x514)
#define UART_RXD REG(UART0 + 0x518)
#define UART_TXD REG(UART0 + 0x51C)
#define UART_BAUDRATE REG(UART0 + 0x524)
#define UART0_IRQ 2

/* GPIO */
#define P0_OUTSET REG(0x50000508)
#define P0_OUTCLR REG(0x5000050C)
#define P0_DIRSET REG(0x50000518)
#define P1_OUTSET REG(0x50000808)
#define P1_DIRSET REG(0x50000818)
#define P1_PIN_CNF(n) REG(0x50000A00 + 4 * (n))
#define TX_PIN 11 /* P1.11 = D6 */
#define RX_PIN 12 /* P1.12 = D7 */

/* Clock, power, RTC1, TEMP, FICR, NVIC/SCB */
#define CLOCK_HFCLKSTART REG(0x40000000)
#define CLOCK_HFCLKSTOP REG(0x40000004)
#define CLOCK_LFCLKSTART REG(0x40000008)
#define CLOCK_HFCLKSTARTED REG(0x40000100)
#define CLOCK_HFCLKSTAT REG(0x4000040C) /* bit 0: source (1 = HFXO), bit 16: running */
#define CLOCK_LFCLKSRC REG(0x40000518)
#define POWER_RESETREAS REG(0x40000400)
#define POWER_SYSTEMOFF REG(0x40000500)
#define RESETREAS_OFF (1u << 16) /* woken from System OFF by GPIO DETECT */
#define RTC1 0x40011000u
#define RTC1_START REG(RTC1 + 0x000)
#define RTC1_OVRFLW REG(RTC1 + 0x104)
#define RTC1_COMPARE0 REG(RTC1 + 0x140)
#define RTC1_INTENSET REG(RTC1 + 0x304)
#define RTC1_EVTENSET REG(RTC1 + 0x344)
#define RTC1_COUNTER REG(RTC1 + 0x504)
#define RTC1_PRESCALER REG(RTC1 + 0x508)
#define RTC1_CC0 REG(RTC1 + 0x540)
#define RTC1_IRQ 17
#define TEMP_START REG(0x4000C000)
#define TEMP_DATARDY REG(0x4000C100)
#define TEMP_VALUE (*(volatile int32_t *)0x4000C508)
#define FICR_DEVICEID0 REG(0x10000060)
#define FICR_DEVICEID1 REG(0x10000064)
#define SCB_SCR REG(0xE000ED10)
#define SCR_SEVONPEND (1u << 4)
#define NVIC_ICPR0 REG(0xE000E280)

/* TIMER1: 1 MHz time stamps for the UART diagnostics; TIMER2: the pwm command (16 MHz) */
#define TIMER1 0x40009000u
#define TIMER2 0x4000A000u
#define TMR(t, off) REG((t) + (off))
#define TMR_START 0x000
#define TMR_STOP 0x004
#define TMR_CLEAR 0x00C
#define TMR_CAPTURE(n) (0x040 + 4 * (n))
#define TMR_COMPARE(n) (0x140 + 4 * (n))
#define TMR_SHORTS 0x200
#define TMR_MODE 0x504
#define TMR_BITMODE 0x508
#define TMR_PRESCALER 0x510
#define TMR_CC(n) (0x540 + 4 * (n))

/* PPI and GPIOTE */
#define PPI_CHENSET REG(0x4001F504)
#define PPI_CHENCLR REG(0x4001F508)
#define PPI_EEP(n) REG(0x4001F510 + 8 * (n))
#define PPI_TEP(n) REG(0x4001F514 + 8 * (n))
#define GPIOTE 0x40006000u
#define GPIOTE_SET(n) REG(GPIOTE + 0x030 + 4 * (n))
#define GPIOTE_CLR(n) REG(GPIOTE + 0x060 + 4 * (n))
#define GPIOTE_CONFIG(n) REG(GPIOTE + 0x510 + 4 * (n))

/* TWIM0 (I2C master with EasyDMA) */
#define TWIM0 0x40003000u
#define TWIM_STARTRX REG(TWIM0 + 0x000)
#define TWIM_STARTTX REG(TWIM0 + 0x008)
#define TWIM_STOP REG(TWIM0 + 0x014)
#define TWIM_STOPPED REG(TWIM0 + 0x104)
#define TWIM_ERROR REG(TWIM0 + 0x124)
#define TWIM_LASTTX REG(TWIM0 + 0x160)
#define TWIM_LASTRX REG(TWIM0 + 0x15C)
#define TWIM_SHORTS REG(TWIM0 + 0x200)
#define TWIM_ERRORSRC REG(TWIM0 + 0x4C4)
#define TWIM_ENABLE REG(TWIM0 + 0x500)
#define TWIM_PSEL_SCL REG(TWIM0 + 0x508)
#define TWIM_PSEL_SDA REG(TWIM0 + 0x50C)
#define TWIM_FREQUENCY REG(TWIM0 + 0x524)
#define TWIM_RXD_PTR REG(TWIM0 + 0x534)
#define TWIM_RXD_MAXCNT REG(TWIM0 + 0x538)
#define TWIM_TXD_PTR REG(TWIM0 + 0x544)
#define TWIM_TXD_MAXCNT REG(TWIM0 + 0x548)
#define TWIM_ADDRESS REG(TWIM0 + 0x588)
#define SHORTS_LASTTX_STARTRX (1u << 7)
#define SHORTS_LASTTX_STOP (1u << 9)
#define SHORTS_LASTRX_STOP (1u << 12)

/* TWIS0: the same instance as an I2C slave (nRF52840 PS §6.32) */
#define TWIS_RESUME REG(TWIM0 + 0x020)
#define TWIS_PREPARERX REG(TWIM0 + 0x030)
#define TWIS_PREPARETX REG(TWIM0 + 0x034)
#define TWIS_STOPPED REG(TWIM0 + 0x104)
#define TWIS_ERROR REG(TWIM0 + 0x124)
#define TWIS_WRITE REG(TWIM0 + 0x164)
#define TWIS_READ REG(TWIM0 + 0x168)
#define TWIS_SHORTS REG(TWIM0 + 0x200) /* WRITE_SUSPEND bit 13, READ_SUSPEND bit 14 */
#define TWIS_ERRORSRC REG(TWIM0 + 0x4D0)
#define TWIS_ENABLE REG(TWIM0 + 0x500)
#define TWIS_PSEL_SCL REG(TWIM0 + 0x508)
#define TWIS_PSEL_SDA REG(TWIM0 + 0x50C)
#define TWIS_RXD_PTR REG(TWIM0 + 0x534)
#define TWIS_RXD_MAXCNT REG(TWIM0 + 0x538)
#define TWIS_RXD_AMOUNT REG(TWIM0 + 0x53C)
#define TWIS_TXD_PTR REG(TWIM0 + 0x544)
#define TWIS_TXD_MAXCNT REG(TWIM0 + 0x548)
#define TWIS_TXD_AMOUNT REG(TWIM0 + 0x54C)
#define TWIS_ADDRESS0 REG(TWIM0 + 0x588)
#define TWIS_CONFIG REG(TWIM0 + 0x594)
#define TWIS_ORC REG(TWIM0 + 0x5C0)
#define SLAVE_ADDR 0x42

static const struct {
    char name;
    uint32_t bit; /* port 0, active low */
} k_leds[] = {{'r', 1u << 26}, {'g', 1u << 30}, {'b', 1u << 6}};

static const struct {
    uint32_t baud, reg;
} k_rates[] = {{9600, 0x00275000},   {19200, 0x004EA000},  {38400, 0x009D5000},  {57600, 0x00EBF000},
               {115200, 0x01D7E000}, {230400, 0x03AFB000}, {460800, 0x075F7000}, {921600, 0x0EBEDFA4},
               {1000000, 0x10000000}};

/* ── time: RTC1 at 32768 Hz, 24-bit counter extended by counting overflows ── */

static uint32_t s_wraps;

static void wait_for_event(void)
{
    __asm volatile("wfe");
}

/* Service the RTC overflow (also a wake-up source, so it is never missed for long). */
static void rtc_service(void)
{
    if (RTC1_OVRFLW) {
        RTC1_OVRFLW = 0;
        (void)RTC1_OVRFLW;
        NVIC_ICPR0 = 1u << RTC1_IRQ;
        s_wraps++;
    }
}

static uint32_t now_ms(void)
{
    rtc_service();
    uint64_t ticks = ((uint64_t)s_wraps << 24) | RTC1_COUNTER;
    rtc_service(); /* an overflow between the two reads: take the wrapped value */
    ticks = ((uint64_t)s_wraps << 24) | RTC1_COUNTER;
    return (uint32_t)((ticks * 1000u) >> 15);
}

/* CPU asleep (WFE) until `ms` have passed; RTC compare and overflow wake it. */
static void sleep_ms(uint32_t ms)
{
    uint32_t end = now_ms() + ms;
    for (;;) {
        uint32_t left = end - now_ms();
        if ((int32_t)left <= 0) {
            return;
        }
        uint32_t ticks = left > 100000 ? 100000u * 32768u / 1000u : (left * 32768u + 999u) / 1000u;
        if (ticks < 3) {
            ticks = 3;
        }
        RTC1_COMPARE0 = 0;
        (void)RTC1_COMPARE0;
        NVIC_ICPR0 = 1u << RTC1_IRQ;
        RTC1_CC0 = (RTC1_COUNTER + ticks) & 0xFFFFFF;
        while (!RTC1_COMPARE0 && !RTC1_OVRFLW) {
            wait_for_event();
        }
        rtc_service();
    }
}

/* CPU running flat out for `ms`. */
static void busy_ms(uint32_t ms)
{
    uint32_t end = now_ms() + ms;
    volatile uint32_t sink = 0;
    while ((int32_t)(end - now_ms()) > 0) {
        for (int i = 0; i < 1000; i++) {
            sink += (uint32_t)i * 2654435761u;
        }
    }
}

/* ── UART ── */

static void putc_(char c)
{
    UART_TXDRDY = 0;
    UART_TXD = (uint8_t)c;
    while (!UART_TXDRDY) {
    }
}

static void puts_(const char *s)
{
    while (*s) {
        if (*s == '\n') {
            putc_('\r');
        }
        putc_(*s++);
    }
}

static void putu(uint32_t v)
{
    char b[11];
    int i = 10;
    b[i] = 0;
    do {
        b[--i] = (char)('0' + v % 10);
        v /= 10;
    } while (v);
    puts_(&b[i]);
}

static void puthex(uint32_t v)
{
    for (int s = 28; s >= 0; s -= 4) {
        putc_("0123456789abcdef"[(v >> s) & 15]);
    }
}

/* ── receive diagnostics (layout: see the header; read over SWD at the fixed address) ── */

#define RXS_MAGIC 0x52585354u /* "RXST" */
#define RXS_N 64

struct rxs_entry {
    uint32_t t_read, t_arrive; /* us (TIMER1) */
    uint8_t byte, err, pad[2];
};
struct rxstat {
    uint32_t magic, version, total, ovr, par, frm, brk, mhz;
    struct rxs_entry ring[RXS_N];
};
static volatile struct rxstat g_rx __attribute__((section(".rxstat")));

static void rxstat_clear(void)
{
    g_rx.total = g_rx.ovr = g_rx.par = g_rx.frm = g_rx.brk = 0;
    for (unsigned i = 0; i < RXS_N; i++) {
        g_rx.ring[i].t_read = g_rx.ring[i].t_arrive = 0;
        g_rx.ring[i].byte = g_rx.ring[i].err = 0;
    }
    g_rx.magic = RXS_MAGIC;
    g_rx.version = 1;
    g_rx.mhz = 1;
}

static uint32_t timer_us(void)
{
    TMR(TIMER1, TMR_CAPTURE(0)) = 1;
    return TMR(TIMER1, TMR_CC(0));
}

static void delay_us(uint32_t us)
{
    uint32_t t0 = timer_us();
    while (timer_us() - t0 < us) {
    }
}

static void timer1_on(void)
{
    TMR(TIMER1, TMR_MODE) = 0;
    TMR(TIMER1, TMR_BITMODE) = 3; /* 32 bit */
    TMR(TIMER1, TMR_PRESCALER) = 4; /* 16 MHz / 16 = 1 MHz */
    TMR(TIMER1, TMR_START) = 1;
}

/* One byte out of the UART, with its error flags, into the ring (the only place bytes are taken). */
static uint8_t uart_take(void)
{
    uint32_t t_read = timer_us();
    uint32_t t_arrive = TMR(TIMER1, TMR_CC(1));
    uint8_t c = (uint8_t)UART_RXD;
    uint32_t err = UART_ERRORSRC & 15u;
    UART_ERRORSRC = err; /* write 1 to clear */
    uint32_t n = g_rx.total;
    g_rx.ring[n % RXS_N].t_read = t_read;
    g_rx.ring[n % RXS_N].t_arrive = t_arrive;
    g_rx.ring[n % RXS_N].byte = c;
    g_rx.ring[n % RXS_N].err = (uint8_t)err;
    g_rx.total = n + 1;
    g_rx.ovr += err & 1u;
    g_rx.par += err >> 1 & 1u;
    g_rx.frm += err >> 2 & 1u;
    g_rx.brk += err >> 3 & 1u;
    return c;
}

static void uart_on(void)
{
    UART_ENABLE = 4;
    UART_STARTTX = 1;
    UART_STARTRX = 1;
    timer1_on(); /* the time stamps run only while the UART does (it holds the HF clock anyway) */
    PPI_EEP(0) = (uint32_t)&UART_RXDRDY;
    PPI_TEP(0) = (uint32_t)&TMR(TIMER1, TMR_CAPTURE(1));
    PPI_CHENSET = 1u << 0;
}

static void uart_off(void)
{
    PPI_CHENCLR = 1u << 0;
    TMR(TIMER1, TMR_STOP) = 1;
    UART_STOPRX = 1;
    UART_STOPTX = 1;
    UART_ENABLE = 0; /* TX pin falls back to the GPIO: output, high = idle line */
    UART_RXDRDY = 0;
    NVIC_ICPR0 = 1u << UART0_IRQ;
}

/* ── helpers ── */

static int streq(const char *a, const char *b)
{
    while (*a && *a == *b) {
        a++;
        b++;
    }
    return *a == *b;
}

static const char *word(const char *s, const char *w) /* s starts with word w → rest, else 0 */
{
    while (*w) {
        if (*s++ != *w++) {
            return 0;
        }
    }
    if (*s && *s != ' ') {
        return 0;
    }
    while (*s == ' ') {
        s++;
    }
    return s;
}

static int parse_u32(const char **s, uint32_t *out)
{
    const char *p = *s;
    uint32_t v = 0;
    if (*p < '0' || *p > '9') {
        return 0;
    }
    while (*p >= '0' && *p <= '9') {
        v = v * 10 + (uint32_t)(*p++ - '0');
    }
    while (*p == ' ') {
        p++;
    }
    *s = p;
    *out = v;
    return 1;
}

static void leds(uint32_t mask, int on)
{
    if (on) {
        P0_OUTCLR = mask;
    } else {
        P0_OUTSET = mask;
    }
}

#define LEDS_ALL ((1u << 26) | (1u << 30) | (1u << 6))

/* ── I2C bus exerciser ── */

/* Write w (wn may be 0 only together with rn > 0), then read rn bytes (repeated START). Returns 1 on
 * ACKs all the way, 0 on a NACK / error. */
static int twim_xfer(uint8_t addr, const uint8_t *w, uint32_t wn, uint8_t *r, uint32_t rn)
{
    static uint8_t txb[8], rxb[32]; /* EasyDMA needs RAM */
    for (uint32_t i = 0; i < wn && i < sizeof txb; i++) {
        txb[i] = w[i];
    }
    TWIM_ADDRESS = addr;
    TWIM_STOPPED = 0;
    TWIM_ERROR = 0;
    TWIM_ERRORSRC = 7;
    TWIM_TXD_PTR = (uint32_t)txb;
    TWIM_TXD_MAXCNT = wn;
    TWIM_RXD_PTR = (uint32_t)rxb;
    TWIM_RXD_MAXCNT = rn;
    if (wn && rn) {
        TWIM_SHORTS = SHORTS_LASTTX_STARTRX | SHORTS_LASTRX_STOP;
        TWIM_STARTTX = 1;
    } else if (wn) {
        TWIM_SHORTS = SHORTS_LASTTX_STOP;
        TWIM_STARTTX = 1;
    } else {
        TWIM_SHORTS = SHORTS_LASTRX_STOP;
        TWIM_STARTRX = 1;
    }
    uint32_t end = now_ms() + 20;
    while (!TWIM_STOPPED) {
        if (TWIM_ERROR) {
            TWIM_ERROR = 0;
            TWIM_STOP = 1; /* after an error the STOP is ours to send */
        }
        if ((int32_t)(end - now_ms()) <= 0) {
            TWIM_STOP = 1;
            break;
        }
    }
    int ok = TWIM_STOPPED && !(TWIM_ERRORSRC & 7);
    for (uint32_t i = 0; i < rn && i < sizeof rxb; i++) {
        r[i] = rxb[i];
    }
    return ok;
}

/* `i2cs`: an I2C slave at 0x42 on D6 SCL / D7 SDA for the Mate's I2C master on the XIAO port —
 * registers like a small sensor: a pointer write, then reads / writes auto-increment (wrapping at
 * 256); 0x00 = A5 (an id), 0x01 = reads so far, 0x10-0x1F read / write, 0x80-0xBF = 00, 01, 02 ...
 * (a known pattern for long reads), the rest reads 00. stretch_us: SCL is held low that long after each
 * address match (the TWIS is suspended there anyway until the CPU resumes it). */
static uint8_t s_regs[32];

static uint8_t reg_at(uint8_t p)
{
    if (p < sizeof s_regs) {
        return s_regs[p];
    }
    return p >= 0x80 && p < 0xC0 ? (uint8_t)(p - 0x80) : 0;
}

static void slave(uint32_t stretch_us)
{
    puts_("I2C slave at 0x42 on D6 SCL / D7 SDA (0x00 = A5, 0x01 = reads, 0x10-0x1F read / write, "
          "0x80-0xBF = 00 01 02 ...");
    if (stretch_us) {
        puts_(", SCL stretched ");
        putu(stretch_us);
        puts_(" us after the address");
    }
    puts_("); the UART stops now (reset to get it back)\n");
    uart_off();
    timer1_on(); /* delay_us() */
    UART_PSEL_TXD = 0xFFFFFFFFu;
    UART_PSEL_RXD = 0xFFFFFFFFu;
    P1_PIN_CNF(TX_PIN) = (3u << 2) | (6u << 8); /* input connected, pull-up, S0D1 (open drain) */
    P1_PIN_CNF(RX_PIN) = (3u << 2) | (6u << 8);
    static uint8_t rx[33], tx[64];
    volatile uint8_t *r = s_regs; /* .bss is not zeroed here; volatile: no memset() call either */
    for (unsigned i = 0; i < sizeof s_regs; i++) {
        r[i] = 0;
    }
    s_regs[0] = 0xA5;
    uint8_t ptr = 0;
    int rx_pending = 0, tx_pending = 0;
    TWIS_PSEL_SCL = 32 + TX_PIN;
    TWIS_PSEL_SDA = 32 + RX_PIN;
    TWIS_ADDRESS0 = SLAVE_ADDR;
    TWIS_CONFIG = 1;
    TWIS_ORC = 0xFF; /* read past the buffer */
    TWIS_SHORTS = (1u << 13) | (1u << 14);
    TWIS_RXD_PTR = (uint32_t)rx;
    TWIS_RXD_MAXCNT = sizeof rx;
    TWIS_TXD_PTR = (uint32_t)tx;
    TWIS_TXD_MAXCNT = sizeof tx;
    TWIS_ENABLE = 9;
    TWIS_PREPARERX = 1;
    for (;;) {
        if (TWIS_WRITE) { /* addressed for a write (suspended): the RX buffer is ready */
            TWIS_WRITE = 0;
            TWIS_PREPARERX = 1;
            rx_pending = 1;
            delay_us(stretch_us);
            TWIS_RESUME = 1;
        }
        int read = TWIS_READ != 0;
        int stopped = TWIS_STOPPED != 0;
        if (read || stopped) {
            if (rx_pending) { /* the pointer (+ data) of the write that ended here */
                uint32_t n = TWIS_RXD_AMOUNT;
                if (n) {
                    ptr = rx[0];
                    for (uint32_t k = 1; k < n; k++, ptr++) {
                        if (ptr >= 0x10 && ptr < sizeof s_regs) {
                            s_regs[ptr] = rx[k];
                        }
                    }
                }
                rx_pending = 0;
            }
            if (tx_pending && stopped) { /* the read that ended: the pointer moves on */
                ptr = (uint8_t)(ptr + TWIS_TXD_AMOUNT);
                tx_pending = 0;
            }
        }
        if (read) { /* addressed for a read (suspended): the answer from the pointer */
            TWIS_READ = 0;
            s_regs[1]++;
            for (unsigned k = 0; k < sizeof tx; k++) {
                tx[k] = reg_at((uint8_t)(ptr + k));
            }
            TWIS_PREPARETX = 1;
            tx_pending = 1;
            delay_us(stretch_us);
            TWIS_RESUME = 1;
        }
        if (stopped) {
            TWIS_STOPPED = 0;
            TWIS_PREPARERX = 1;
        }
        if (TWIS_ERROR) {
            TWIS_ERROR = 0;
            TWIS_ERRORSRC = TWIS_ERRORSRC; /* write-1-to-clear */
            TWIS_PREPARERX = 1;
        }
    }
}

static void exerciser(int crossed, uint32_t khz, int long_reads)
{
    puts_(crossed ? "I2C master on D6 SDA / D7 SCL (crossed), " : "I2C master on D6 SCL / D7 SDA, ");
    putu(khz);
    puts_(long_reads ? " kHz, long reads too; the UART stops now (reset to get it back)\n"
                     : " kHz; the UART stops now (reset to get it back)\n");
    uart_off();
    UART_PSEL_TXD = 0xFFFFFFFFu;
    UART_PSEL_RXD = 0xFFFFFFFFu;
    /* both pins: input connected, pull-up, standard 0 / disconnected 1 (open drain) */
    P1_PIN_CNF(TX_PIN) = (3u << 2) | (6u << 8);
    P1_PIN_CNF(RX_PIN) = (3u << 2) | (6u << 8);
    TWIM_PSEL_SCL = 32 + (crossed ? RX_PIN : TX_PIN);
    TWIM_PSEL_SDA = 32 + (crossed ? TX_PIN : RX_PIN);
    TWIM_FREQUENCY = khz == 400 ? 0x06400000u : 0x01980000u;
    TWIM_ENABLE = 6;
    uint8_t r[32];
    for (;;) {
        leds(1u << 30, 1); /* green while the bus is busy */
        for (uint8_t a = 0x08; a <= 0x77; a++) {
            if (!twim_xfer(a, 0, 0, r, 1)) {
                continue;
            }
            static const uint8_t sht[1] = {0xFD}, aht[3] = {0xAC, 0x33, 0x00}, reg0[1] = {0x00},
                                 reg8[1] = {0x08}, reg2[1] = {0x02}, regd0[1] = {0xD0};
            if (a >= 0x44 && a <= 0x46) {
                twim_xfer(a, sht, 1, 0, 0);
                busy_ms(10);
                twim_xfer(a, 0, 0, r, 6);
            } else if (a == 0x38) {
                twim_xfer(a, aht, 3, 0, 0);
                busy_ms(80);
                twim_xfer(a, 0, 0, r, 7);
            } else if (a == 0x68) {
                twim_xfer(a, reg0, 1, r, 7);
            } else if (a == 0x76 || a == 0x77) {
                twim_xfer(a, reg0, 1, r, 1);  /* BMP3xx chip id */
                twim_xfer(a, regd0, 1, r, 1); /* BMP280 / BME280 chip id */
                if (r[0] == 0x58 || r[0] == 0x60) { /* calibration, a forced measurement, its data */
                    static const uint8_t reg88[1] = {0x88}, forced[2] = {0xF4, 0x25}, regf7[1] = {0xF7};
                    twim_xfer(a, reg88, 1, r, 24);
                    twim_xfer(a, forced, 2, 0, 0);
                    busy_ms(10);
                    twim_xfer(a, regf7, 1, r, 6);
                }
            } else if (a == 0x36) {
                twim_xfer(a, reg8, 1, r, 2);
                twim_xfer(a, reg2, 1, r, 2);
            } else if (a >= 0x40 && a <= 0x4F) { /* INA219 / INA226: config, shunt, bus */
                static const uint8_t reg1[1] = {0x01};
                twim_xfer(a, reg0, 1, r, 2);
                twim_xfer(a, reg1, 1, r, 2);
                twim_xfer(a, reg2, 1, r, 2);
            } else {
                twim_xfer(a, reg0, 1, r, 2);
            }
            if (long_reads) { /* the same register with a range of lengths */
                static const uint8_t lens[] = {1, 2, 7, 16, 32};
                for (unsigned i = 0; i < sizeof lens; i++) {
                    twim_xfer(a, reg0, 1, r, lens[i]);
                }
            }
        }
        leds(1u << 30, 0);
        sleep_ms(2000);
    }
}

/* ── clock ── */

static int s_xtal; /* `clock xtal`: HFXO requested */

static void hfclk(int xtal)
{
    if (xtal) {
        CLOCK_HFCLKSTARTED = 0;
        CLOCK_HFCLKSTART = 1;
        uint32_t end = now_ms() + 100;
        while (!CLOCK_HFCLKSTARTED && (int32_t)(end - now_ms()) > 0) {
        }
    } else {
        CLOCK_HFCLKSTOP = 1; /* the UART's own request keeps HFINT running */
    }
    s_xtal = xtal;
}

/* ── rxtest: the Mate -> target direction ── */

static const char k_pat[] = "0123456789abcdefghijklmnopqrstuvwxyz";

static uint8_t crc8(const char *p, unsigned n) /* polynomial 0x07, init 0 */
{
    uint8_t crc = 0;
    while (n--) {
        crc ^= (uint8_t)*p++;
        for (int i = 0; i < 8; i++) {
            crc = (uint8_t)(crc & 0x80 ? crc << 1 ^ 0x07 : crc << 1);
        }
    }
    return crc;
}

static int hexval(char c)
{
    return c >= '0' && c <= '9' ? c - '0' : c >= 'a' && c <= 'f' ? c - 'a' + 10 : -1;
}

/* "rx <i>/<n> <pattern> <crc>": 1 and the index when it is a good line of an n-line test. */
static int rx_line(const char *s, uint32_t n, uint32_t *idx)
{
    const char *start = s;
    uint32_t i, m;
    if (s[0] != 'r' || s[1] != 'x' || s[2] != ' ') {
        return 0;
    }
    s += 3;
    if (!parse_u32(&s, &i) || s[-1] == ' ') { /* parse_u32 skips the spaces after the number: none allowed */
        return 0;
    }
    if (*s != '/') {
        return 0;
    }
    s++;
    const char *q = s;
    if (!parse_u32(&s, &m) || m != n || s == q || *(s - 1) != ' ') {
        return 0;
    }
    const char *pat = k_pat;
    while (*pat) {
        if (*s++ != *pat++) {
            return 0;
        }
    }
    unsigned len = (unsigned)(s - start);
    if (*s++ != ' ') {
        return 0;
    }
    int h = hexval(s[0]), l = hexval(s[1]);
    if (h < 0 || l < 0 || s[2] || (uint8_t)(h << 4 | l) != crc8(start, len)) {
        return 0;
    }
    *idx = i;
    return 1;
}

/* The receive loop only stores bytes (per-line work such as the CRC took longer than the 6-byte FIFO lasts
 * at 921600 Bd, every other line overran); the lines are checked after the last one. */
static uint8_t s_rxbuf[16384];

static void rxtest(uint32_t n)
{
    puts_("rxtest: ready, ");
    putu(n);
    puts_(" lines\n");
    uint32_t ovr0 = g_rx.ovr, frm0 = g_rx.frm, par0 = g_rx.par + g_rx.brk;
    uint32_t len = 0, lines = 0, spin = 0, seen = g_rx.total;
    uint32_t t_last = now_ms(), got = 0;
    for (;;) {
        if (UART_RXDRDY) {
            UART_RXDRDY = 0;
            NVIC_ICPR0 = 1u << UART0_IRQ;
            uint8_t c = uart_take();
            if (len < sizeof s_rxbuf) {
                s_rxbuf[len++] = c;
            }
            if (c == '\n' && ++lines >= n) {
                break;
            }
        } else if ((++spin & 0x3FFF) == 0) { /* idle: the timeout, no clock read per byte */
            if (g_rx.total != seen) {
                seen = g_rx.total;
                t_last = now_ms();
                got = 1;
            } else if ((int32_t)(now_ms() - t_last) > (got ? 2000 : 5000)) {
                break;
            }
        }
    }
    uint32_t ok = 0, bad = 0, last = 0;
    char buf[96];
    unsigned bl = 0;
    for (uint32_t k = 0; k < len; k++) {
        char c = (char)s_rxbuf[k];
        if (c == '\n') {
            buf[bl] = 0;
            uint32_t i = 0;
            if (bl) {
                if (rx_line(buf, n, &i) && i > last && i <= n) {
                    ok++;
                    last = i;
                } else {
                    bad++;
                }
            }
            bl = 0;
        } else if (c != '\r' && bl < sizeof buf - 1) {
            buf[bl++] = c;
        }
    }
    puts_("rxtest: ");
    putu(ok);
    putc_('/');
    putu(n);
    puts_(" lines, ");
    putu(bad);
    puts_(" bad, ");
    putu(n > ok + bad ? n - ok - bad : 0);
    puts_(" lost, errors ovr=");
    putu(g_rx.ovr - ovr0);
    puts_(" frm=");
    putu(g_rx.frm - frm0);
    puts_(" par/brk=");
    putu(g_rx.par + g_rx.brk - par0);
    puts_("\n");
}

static void rxstat_print(void)
{
    uint32_t total = g_rx.total, n = total < RXS_N ? total : RXS_N;
    puts_("rxstat: ");
    putu(total);
    puts_(" bytes, ovr=");
    putu(g_rx.ovr);
    puts_(" par=");
    putu(g_rx.par);
    puts_(" frm=");
    putu(g_rx.frm);
    puts_(" brk=");
    putu(g_rx.brk);
    puts_(" (last ");
    putu(n);
    puts_(", oldest first: byte err read_us arrive_us; at 0x2003E000)\n");
    for (uint32_t k = 0; k < n; k++) {
        uint32_t idx = total - n + k;
        volatile struct rxs_entry *e = &g_rx.ring[idx % RXS_N];
        putu(idx);
        putc_(' ');
        putc_("0123456789abcdef"[e->byte >> 4]);
        putc_("0123456789abcdef"[e->byte & 15]);
        putc_(' ');
        putu(e->err);
        putc_(' ');
        putu(e->t_read);
        putc_(' ');
        putu(e->t_arrive);
        puts_("\n");
    }
}

/* ── pwm: a square wave on D6 / D7 from the crystal, no CPU ── */

/* TIMER2 at 16 MHz counts to CC0 = the period and wraps (short). Events: CC0 = D6 high, CC1 = D6 low,
 * CC2 = D7 high (a quarter period later), CC3 = D7 low; PPI channels 1-4 turn them into GPIOTE SET / CLR
 * tasks on P1.11 / P1.12. The levels at count 0 are set as the configs' initial values. */
static void pwm_run(uint32_t hz, uint32_t duty, unsigned pins, uint32_t secs)
{
    uint32_t period = (16000000u + hz / 2) / hz;
    uint32_t high = (period * duty + 50) / 100;
    if (high < 1) {
        high = 1;
    }
    if (high > period - 1) {
        high = period - 1;
    }
    uint32_t q = period / 4;
    uint32_t fall7 = (q + high) % period;
    int init7 = q + high >= period; /* D7's high part runs over the period's start */
    if (!fall7) {
        fall7 = period;
    }
    int was_xtal = s_xtal;
    puts_("pwm: ");
    putu(hz);
    puts_(" Hz, ");
    putu(duty);
    puts_(" %, ");
    puts_(pins == 3 ? "D6 + D7 (D7 a quarter period later)" : pins == 2 ? "D7" : "D6");
    puts_(", ");
    putu(secs);
    puts_(" s; the UART is off meanwhile\n");
    sleep_ms(3); /* the last character out */
    uart_off();
    hfclk(1);
    TMR(TIMER2, TMR_MODE) = 0;
    TMR(TIMER2, TMR_BITMODE) = 3;
    TMR(TIMER2, TMR_PRESCALER) = 0; /* 16 MHz */
    TMR(TIMER2, TMR_SHORTS) = 1; /* COMPARE0 -> CLEAR */
    TMR(TIMER2, TMR_CC(0)) = period;
    TMR(TIMER2, TMR_CC(1)) = high;
    TMR(TIMER2, TMR_CC(2)) = q;
    TMR(TIMER2, TMR_CC(3)) = fall7;
    for (unsigned i = 0; i < 4; i++) {
        TMR(TIMER2, TMR_COMPARE(i)) = 0;
    }
    uint32_t chen = 0;
    if (pins & 1) {
        GPIOTE_CONFIG(0) = 3u | (TX_PIN << 8) | (1u << 13) | (1u << 20); /* task, P1.11, starts high */
        PPI_EEP(1) = (uint32_t)&TMR(TIMER2, TMR_COMPARE(0));
        PPI_TEP(1) = (uint32_t)&GPIOTE_SET(0);
        PPI_EEP(2) = (uint32_t)&TMR(TIMER2, TMR_COMPARE(1));
        PPI_TEP(2) = (uint32_t)&GPIOTE_CLR(0);
        chen |= 3u << 1;
    }
    if (pins & 2) {
        GPIOTE_CONFIG(1) = 3u | (RX_PIN << 8) | (1u << 13) | ((uint32_t)init7 << 20);
        PPI_EEP(3) = (uint32_t)&TMR(TIMER2, TMR_COMPARE(2));
        PPI_TEP(3) = (uint32_t)&GPIOTE_SET(1);
        PPI_EEP(4) = (uint32_t)&TMR(TIMER2, TMR_COMPARE(3));
        PPI_TEP(4) = (uint32_t)&GPIOTE_CLR(1);
        chen |= 3u << 3;
    }
    PPI_CHENSET = chen;
    TMR(TIMER2, TMR_CLEAR) = 1;
    TMR(TIMER2, TMR_START) = 1;
    sleep_ms(secs * 1000);
    TMR(TIMER2, TMR_STOP) = 1;
    PPI_CHENCLR = 0x1Eu;
    TMR(TIMER2, TMR_SHORTS) = 0;
    GPIOTE_CONFIG(0) = 0;
    GPIOTE_CONFIG(1) = 0;
    hfclk(was_xtal);
    P1_OUTSET = 1u << TX_PIN; /* back to the idle line, the UART's pins as in main() */
    P1_DIRSET = 1u << TX_PIN;
    P1_PIN_CNF(RX_PIN) = 3u << 2;
    uart_on();
    puts_("pwm done\n");
}

/* "<hz> [duty] [d6|d7|both] [seconds]" */
static void pwm_cmd(const char *a)
{
    uint32_t hz, duty = 50, secs = 5, v;
    unsigned pins = 1, nums = 0;
    int ok = parse_u32(&a, &hz) && hz >= 1 && hz <= 1000000;
    while (ok && *a) {
        const char *r;
        if ((r = word(a, "d6"))) {
            pins = 1;
            a = r;
        } else if ((r = word(a, "d7"))) {
            pins = 2;
            a = r;
        } else if ((r = word(a, "both"))) {
            pins = 3;
            a = r;
        } else if (nums < 2 && parse_u32(&a, &v)) {
            if (nums++ == 0) {
                duty = v;
            } else {
                secs = v;
            }
        } else {
            ok = 0;
        }
    }
    if (!ok || duty < 1 || duty > 99 || secs < 1 || secs > 3600) {
        puts_("usage: pwm <hz 1-1000000> [duty 1-99] [d6|d7|both] [seconds 1-3600, default 5]\n");
        return;
    }
    pwm_run(hz, duty, pins, secs);
}

/* ── display test picture ── */

static void disp_put(void *ctx, const uint8_t *p, uint32_t len)
{
    (void)ctx;
    for (uint32_t i = 0; i < len; i++) {
        putc_((char)p[i]); /* raw: no CR insertion */
    }
}

static void disp_run(uint32_t frames)
{
    static uint8_t buf[DISPENC_PACKET_MAX];
    puts_("disp ");
    putu(frames);
    puts_(" frames\n");
    for (uint32_t n = 0; n < frames; n++) {
        dispenc_frame((uint16_t)n, buf, disp_put, 0);
        sleep_ms(100);
    }
    puts_("disp done\n");
}

/* ── games (games.c): the Mate's display view draws the 128x96 frames and sends the keys back ── */

static games_t s_games;

/* Six UART FIFO bytes take 60 us at 1 Mbaud. Drain them independently of rendering and
 * packet encoding. Only this handler writes the head, and only the game loop writes the tail. */
#define GAMES_RX_RING 1024u
#define NVIC_ISER0 REG(0xE000E100)
#define NVIC_ICER0 REG(0xE000E180)
#define SCB_VTOR REG(0xE000ED08)
extern uint32_t _estack;
void reset_handler(void);
static void games_uart_irq(void);

__attribute__((section(".vectors"), used, aligned(256)))
static const void *const k_vectors[16 + UART0_IRQ + 1] = {
    [0] = &_estack,
    [1] = (void *)reset_handler,
    [16 + UART0_IRQ] = (void *)games_uart_irq,
};

static uint8_t s_games_rx[GAMES_RX_RING];
static uint32_t s_games_rx_head, s_games_rx_tail;

static void games_uart_irq(void)
{
    while (UART_RXDRDY) {
        UART_RXDRDY = 0;
        (void)UART_RXDRDY;
        uint8_t c = uart_take();
        uint32_t head = __atomic_load_n(&s_games_rx_head, __ATOMIC_RELAXED);
        uint32_t next = (head + 1u) % GAMES_RX_RING;
        if (next != __atomic_load_n(&s_games_rx_tail, __ATOMIC_ACQUIRE)) {
            s_games_rx[head] = c;
            __atomic_store_n(&s_games_rx_head, next, __ATOMIC_RELEASE);
        }
    }
}

static void games_read_input(games_t *g)
{
    uint32_t tail = __atomic_load_n(&s_games_rx_tail, __ATOMIC_RELAXED);
    uint32_t head = __atomic_load_n(&s_games_rx_head, __ATOMIC_ACQUIRE);
    while (tail != head) {
        uint8_t c = s_games_rx[tail];
        tail = (tail + 1u) % GAMES_RX_RING;
        __atomic_store_n(&s_games_rx_tail, tail, __ATOMIC_RELEASE);
        games_rx_byte(g, c);
    }
}

static void games_put(void *ctx, const uint8_t *p, uint32_t len)
{
    (void)ctx;
    for (uint32_t i = 0; i < len; i++) {
        UART_TXDRDY = 0;
        UART_TXD = p[i];
        while (!UART_TXDRDY) {}
    }
}

static void games_run(void)
{
    static uint8_t buf[DISPENC_PACKET_MAX];
    puts_("games: Tetris, Pong, Snake, Quit (Ctrl-C or a UART command ends)\n");
    games_init(&s_games, now_ms() | 1u);
    s_games.rx_poll = games_read_input;
    s_games_rx_head = s_games_rx_tail = 0;
    uint32_t old_vtor = SCB_VTOR;
    SCB_VTOR = (uint32_t)k_vectors;
    __asm__ volatile ("dsb; isb" ::: "memory");
    NVIC_ISER0 = 1u << UART0_IRQ;
    while (!games_done(&s_games)) {
        games_read_input(&s_games);
        if (games_done(&s_games)) {
            break;
        }
        games_tick(&s_games, now_ms());
        if (games_dirty(&s_games)) {
            games_draw(&s_games);
            games_read_input(&s_games);
            if (games_done(&s_games)) {
                break;
            }
            if (s_games.dirty) {
                games_draw(&s_games);
            }
            (void)games_send(&s_games, buf, games_put, 0);
        }
    }
    NVIC_ICER0 = 1u << UART0_IRQ;
    SCB_VTOR = old_vtor;
    __asm__ volatile ("dsb; isb" ::: "memory");
    puts_("games done\n");
}

/* ── commands ── */

static void help(void)
{
    puts_("power:  busy <ms> | sleep <ms> | pulse <on_ms> <off_ms> <count> [led] | off\n"
          "        led r|g|b|all on|off\n"
          "uart:   burst <n> | baud <rate> | echo <text> | clock xtal|rc\n"
          "        rxtest <n> (expects n lines rx <i>/<n> <pattern> <crc8> from the Mate, counts them)\n"
          "        rxstat [clear] (receive counters + the last 64 bytes with errors and times)\n"
          "pwm:    pwm <hz> [duty%] [d6|d7|both] [seconds] (square wave on D6 / D7, UART off meanwhile)\n"
          "disp:   disp [n] (n frames of a test picture in the Mate display protocol, default 10)\n"
          "info:   help | info | uptime | temp\n"
          "i2c:    i2c [100|400] [long] (D6 / D7 become an I2C master scanning + reading the bus every 2 s,\n"
          "        until reset; long = also reads of 1, 2, 7, 16, 32 bytes),\n"
          "        i2cx [100|400] [long] (the same with SDA on D6, SCL on D7: a bus wired the other way round)\n"
          "        i2cs [stretch <us>] (an I2C slave at 0x42 on D6 SCL / D7 SDA for the Mate's master, until reset)\n"
          "idle = CPU asleep with the UART receiver on\n");
}

/* "[100|400] [long]" → bus speed in kHz and the long-reads flag; 0 = not understood. */
static int i2c_args(const char *a, uint32_t *khz, uint32_t *long_reads)
{
    uint32_t v;
    const char *r;
    *khz = 100;
    *long_reads = 0;
    while (*a) {
        if ((r = word(a, "long"))) {
            *long_reads = 1;
            a = r;
        } else if (parse_u32(&a, &v) && (v == 100 || v == 400)) {
            *khz = v;
        } else {
            return 0;
        }
    }
    return 1;
}

static void cmd(char *line)
{
    const char *a;
    uint32_t x, y, z;
    while (*line == ' ') {
        line++;
    }
    if (!*line) {
        return;
    }
    if (streq(line, "help")) {
        help();
    } else if (streq(line, "info")) {
        puts_("XIAO test console, nRF52840, device id ");
        puthex(FICR_DEVICEID1);
        puthex(FICR_DEVICEID0);
        puts_(", UART on D6/D7, clock ");
        puts_(CLOCK_HFCLKSTAT & 1 ? "xtal (HFXO)\n" : "rc (HFINT)\n");
    } else if (streq(line, "uptime")) {
        uint32_t ms = now_ms();
        puts_("uptime ");
        putu(ms / 1000);
        putc_('.');
        putc_((char)('0' + ms / 100 % 10));
        putc_((char)('0' + ms / 10 % 10));
        putc_((char)('0' + ms % 10));
        puts_(" s\n");
    } else if (streq(line, "temp")) {
        TEMP_DATARDY = 0;
        TEMP_START = 1;
        while (!TEMP_DATARDY) {
        }
        int32_t q = TEMP_VALUE; /* 0.25 °C steps */
        puts_("die temperature ");
        if (q < 0) {
            putc_('-');
            q = -q;
        }
        putu((uint32_t)q / 4);
        putc_('.');
        putu((uint32_t)(q % 4) * 25);
        puts_(" C\n");
    } else if ((a = word(line, "led"))) {
        uint32_t mask = 0;
        if (word(a, "all")) {
            mask = LEDS_ALL;
            a = word(a, "all");
        } else {
            for (unsigned i = 0; i < 3; i++) {
                if (a[0] == k_leds[i].name && (a[1] == ' ' || !a[1])) {
                    mask = k_leds[i].bit;
                    a = word(a, (const char[]){k_leds[i].name, 0});
                }
            }
        }
        if (mask && (streq(a, "on") || streq(a, "off"))) {
            leds(mask, streq(a, "on"));
            puts_("ok\n");
        } else {
            puts_("usage: led r|g|b|all on|off\n");
        }
    } else if ((a = word(line, "busy")) && parse_u32(&a, &x)) {
        puts_("busy ");
        putu(x);
        puts_(" ms\n");
        busy_ms(x);
        puts_("done\n");
    } else if ((a = word(line, "sleep")) && parse_u32(&a, &x)) {
        puts_("sleeping ");
        putu(x);
        puts_(" ms (UART off)\n");
        uart_off();
        sleep_ms(x);
        uart_on();
        puts_("awake\n");
    } else if ((a = word(line, "pulse")) && parse_u32(&a, &x) && parse_u32(&a, &y) && parse_u32(&a, &z)) {
        int led = streq(a, "led");
        puts_("pulse: ");
        putu(x);
        puts_(" ms busy");
        puts_(led ? " + LEDs / " : " / ");
        putu(y);
        puts_(" ms sleep, x");
        putu(z);
        puts_(", duty ");
        putu(x + y ? (x * 1000 + (x + y) / 2) / (x + y) / 10 : 0);
        puts_(" %\n");
        uart_off();
        for (uint32_t i = 0; i < z; i++) {
            leds(LEDS_ALL, led);
            busy_ms(x);
            leds(LEDS_ALL, 0);
            sleep_ms(y);
        }
        uart_on();
        puts_("done\n");
    } else if (streq(line, "off")) {
        puts_("System OFF, send any character to wake\n");
        leds(LEDS_ALL, 0);
        uart_off();
        P1_PIN_CNF(RX_PIN) = (3u << 16) | (3u << 2); /* input, pull-up, SENSE low: a start bit wakes */
        POWER_SYSTEMOFF = 1;
        for (;;) {
            wait_for_event();
        }
    } else if ((a = word(line, "burst")) && parse_u32(&a, &x)) {
        for (uint32_t i = 1; i <= x; i++) {
            puts_("burst ");
            putu(i);
            putc_('/');
            putu(x);
            puts_(" 0123456789abcdefghijklmnopqrstuvwxyz\n");
        }
    } else if ((a = word(line, "baud")) && parse_u32(&a, &x)) {
        for (unsigned i = 0; i < sizeof k_rates / sizeof k_rates[0]; i++) {
            if (k_rates[i].baud == x) {
                puts_("switching to ");
                putu(x);
                puts_(" Bd\n");
                sleep_ms(20); /* let the line go out at the old rate */
                UART_BAUDRATE = k_rates[i].reg;
                /* Beacon at the new rate until a character arrives (max 15 s): gives the Mate's
                 * auto-baud traffic to measure. Garbage received at the old rate is dropped. */
                UART_RXDRDY = 0;
                for (int k = 0; k < 30; k++) {
                    puts_("now at ");
                    putu(x);
                    puts_(" Bd, press Enter\n");
                    uint32_t end = now_ms() + 500;
                    while (!UART_RXDRDY && (int32_t)(end - now_ms()) > 0) {
                        busy_ms(5);
                    }
                    if (UART_RXDRDY) {
                        UART_RXDRDY = 0;
                        (void)uart_take();
                        NVIC_ICPR0 = 1u << UART0_IRQ; /* else the next RX never wakes the idle WFE */
                        break;
                    }
                }
                return;
            }
        }
        puts_("rates: 9600 19200 38400 57600 115200 230400 460800 921600 1000000\n");
    } else if (streq(line, "disp")) {
        disp_run(10);
    } else if ((a = word(line, "disp")) && parse_u32(&a, &x) && x > 0 && x < 100000) {
        disp_run(x);
    } else if (streq(line, "games")) {
        games_run();
    } else if ((a = word(line, "i2c")) && i2c_args(a, &x, &y)) {
        exerciser(0, x, (int)y);
    } else if ((a = word(line, "i2cx")) && i2c_args(a, &x, &y)) {
        exerciser(1, x, (int)y);
    } else if ((a = word(line, "i2cs"))) {
        x = 0;
        const char *b = word(a, "stretch");
        if (*a && !(b && parse_u32(&b, &x) && !*b && x <= 1000000)) {
            puts_("usage: i2cs [stretch <us>]\n");
        } else {
            slave(x);
        }
    } else if ((a = word(line, "clock")) && (streq(a, "xtal") || streq(a, "rc"))) {
        hfclk(streq(a, "xtal"));
        puts_(streq(a, "xtal") ? "clock: xtal (HFXO)\n" : "clock: rc (HFINT)\n");
    } else if ((a = word(line, "rxtest")) && parse_u32(&a, &x) && !*a && x > 0 && x <= 250) {
        rxtest(x);
    } else if ((a = word(line, "rxstat")) && (!*a || streq(a, "clear"))) {
        if (*a) {
            rxstat_clear();
            puts_("rxstat cleared\n");
        } else {
            rxstat_print();
        }
    } else if ((a = word(line, "pwm"))) {
        pwm_cmd(a);
    } else if ((a = word(line, "echo"))) {
        puts_(a);
        puts_("\n");
    } else {
        puts_("unknown command '");
        puts_(line);
        puts_("', try help\n");
    }
}

#ifndef CONSOLE_VERSION
#define CONSOLE_VERSION "dev"
#endif
/* What the Mate reports for this board: printed in the banner, found in flash over SWD too. */
static const char k_fwid[] = "FW-ID: xiao-console " CONSOLE_VERSION;

#define NVIC_ICER1 REG(0xE000E184)

int main(void)
{
    /* Started by the bootloader: whatever interrupt it left enabled would be forwarded (MBR →
     * SoftDevice) to this image. The ordinary console uses SEVONPEND to wake WFE.
     * Only games enable a UART IRQ, with their own vector table. */
    NVIC_ICER0 = 0xFFFFFFFFu;
    NVIC_ICER1 = 0xFFFFFFFFu;
    s_wraps = 0; /* no C runtime start-up here: .bss is not zeroed */
    uint32_t reset_reason = POWER_RESETREAS;
    POWER_RESETREAS = reset_reason; /* write-1-to-clear */

    for (unsigned i = 0; i < 3; i++) {
        P0_OUTSET = k_leds[i].bit; /* off */
        P0_DIRSET = k_leds[i].bit;
    }
    CLOCK_LFCLKSRC = 0; /* LFRC */
    CLOCK_LFCLKSTART = 1;
    RTC1_PRESCALER = 0; /* 32768 Hz */
    RTC1_EVTENSET = (1u << 16) | (1u << 1); /* COMPARE0, OVRFLW */
    RTC1_INTENSET = (1u << 16) | (1u << 1); /* pending in the NVIC (not enabled) → WFE wake-up */
    RTC1_START = 1;
    SCB_SCR |= SCR_SEVONPEND;

    P1_OUTSET = 1u << TX_PIN; /* idle high also while the UART is off */
    P1_DIRSET = 1u << TX_PIN;
    P1_PIN_CNF(RX_PIN) = 3u << 2; /* input, pull-up */
    UART_PSEL_TXD = 32 + TX_PIN;
    UART_PSEL_RXD = 32 + RX_PIN;
    UART_BAUDRATE = 0x01D7E000; /* 115200 */
    UART_INTENSET = 1u << 2;    /* RXDRDY pending → WFE wake-up */
    rxstat_clear();
    uart_on();

    puts_(reset_reason & RESETREAS_OFF ? "\nXIAO woke from System OFF\n" : "\nXIAO test console\n");
    puts_(k_fwid);
    puts_("\n");
    puts_("type help\nxiao> ");
    char line[80];
    unsigned n = 0;
    for (;;) {
        while (!UART_RXDRDY) { /* idle: CPU asleep until a character (or an RTC overflow) arrives */
            wait_for_event();
            rtc_service();
        }
        UART_RXDRDY = 0;
        (void)UART_RXDRDY;
        NVIC_ICPR0 = 1u << UART0_IRQ;
        char c = (char)uart_take();
        if (c == '\r' || c == '\n') {
            if (c == '\n' && n == 0) {
                continue; /* LF after CR */
            }
            puts_("\n");
            line[n] = 0;
            cmd(line);
            n = 0;
            puts_("xiao> ");
        } else if (c == 8 || c == 127) {
            if (n) {
                n--;
                puts_("\b \b");
            }
        } else if (c >= 32 && c < 127 && n < sizeof line - 1) {
            line[n++] = c;
            putc_(c);
        }
    }
}

extern uint32_t _estack;
void reset_handler(void)
{
    main();
}
