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
 * UART tests: burst <n> (n numbered lines), baud <rate> (switch the target's rate, try `dmctl baud auto`).
 * Display: disp [n] sends n (default 10) frames of a test picture in the Mate display protocol
 * (docs/DISPLAY.md; dispenc.h: 64x48, 8 colour bars over a binary frame counter) at the current baud,
 * about 3 frames per second at 115200 Bd; the Mate's display view shows them (dmctl view display).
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
 *
 * Bare metal, HFINT clock (±1.5 %), RTC1 at 32768 Hz on LFRC for time; an application at 0x27000
 * started by the UF2 bootloader (MBR + SoftDevice stay, the SoftDevice unused). It replaces the
 * target's firmware: back it up first. Build, UF2, install over SWD: tools/xiao-console/run.sh.
 * The banner carries "FW-ID: xiao-console <version>", which the Mate shows as the firmware.
 */
#include <stdint.h>

#include "dispenc.h"

#define REG(a) (*(volatile uint32_t *)(a))

/* UART0 (legacy, no DMA) */
#define UART0 0x40002000u
#define UART_STARTRX REG(UART0 + 0x000)
#define UART_STOPRX REG(UART0 + 0x004)
#define UART_STARTTX REG(UART0 + 0x008)
#define UART_STOPTX REG(UART0 + 0x00C)
#define UART_RXDRDY REG(UART0 + 0x108)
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
#define CLOCK_LFCLKSTART REG(0x40000008)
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

static void uart_on(void)
{
    UART_ENABLE = 4;
    UART_STARTTX = 1;
    UART_STARTRX = 1;
}

static void uart_off(void)
{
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
 * 32); 0x00 = A5 (an id), 0x01 = reads so far, 0x10-0x1F read / write, the rest reads 00. */
static void slave(void)
{
    puts_("I2C slave at 0x42 on D6 SCL / D7 SDA (0x00 = A5, 0x01 = reads, 0x10-0x1F read / write); "
          "the UART stops now (reset to get it back)\n");
    uart_off();
    UART_PSEL_TXD = 0xFFFFFFFFu;
    UART_PSEL_RXD = 0xFFFFFFFFu;
    P1_PIN_CNF(TX_PIN) = (3u << 2) | (6u << 8); /* input connected, pull-up, S0D1 (open drain) */
    P1_PIN_CNF(RX_PIN) = (3u << 2) | (6u << 8);
    static uint8_t regs[32], rx[33], tx[32];
    volatile uint8_t *r = regs; /* .bss is not zeroed here; volatile: no memset() call either */
    for (unsigned i = 0; i < sizeof regs; i++) {
        r[i] = 0;
    }
    regs[0] = 0xA5;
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
            TWIS_RESUME = 1;
        }
        int read = TWIS_READ != 0;
        int stopped = TWIS_STOPPED != 0;
        if (read || stopped) {
            if (rx_pending) { /* the pointer (+ data) of the write that ended here */
                uint32_t n = TWIS_RXD_AMOUNT;
                if (n) {
                    ptr = rx[0] & 31;
                    for (uint32_t k = 1; k < n; k++, ptr = (ptr + 1) & 31) {
                        if (ptr >= 0x10) {
                            regs[ptr] = rx[k];
                        }
                    }
                }
                rx_pending = 0;
            }
            if (tx_pending && stopped) { /* the read that ended: the pointer moves on */
                ptr = (uint8_t)((ptr + TWIS_TXD_AMOUNT) & 31);
                tx_pending = 0;
            }
        }
        if (read) { /* addressed for a read (suspended): the answer from the pointer */
            TWIS_READ = 0;
            regs[1]++;
            for (unsigned k = 0; k < sizeof tx; k++) {
                tx[k] = regs[(ptr + k) & 31];
            }
            TWIS_PREPARETX = 1;
            tx_pending = 1;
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

static void exerciser(int crossed)
{
    puts_(crossed ? "I2C master on D6 SDA / D7 SCL (crossed), 100 kHz; the UART stops now (reset to get it back)\n"
                  : "I2C master on D6 SCL / D7 SDA, 100 kHz; the UART stops now (reset to get it back)\n");
    uart_off();
    UART_PSEL_TXD = 0xFFFFFFFFu;
    UART_PSEL_RXD = 0xFFFFFFFFu;
    /* both pins: input connected, pull-up, standard 0 / disconnected 1 (open drain) */
    P1_PIN_CNF(TX_PIN) = (3u << 2) | (6u << 8);
    P1_PIN_CNF(RX_PIN) = (3u << 2) | (6u << 8);
    TWIM_PSEL_SCL = 32 + (crossed ? RX_PIN : TX_PIN);
    TWIM_PSEL_SDA = 32 + (crossed ? TX_PIN : RX_PIN);
    TWIM_FREQUENCY = 0x01980000; /* 100 kHz */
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
        }
        leds(1u << 30, 0);
        sleep_ms(2000);
    }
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

/* ── commands ── */

static void help(void)
{
    puts_("power:  busy <ms> | sleep <ms> | pulse <on_ms> <off_ms> <count> [led] | off\n"
          "        led r|g|b|all on|off\n"
          "uart:   burst <n> | baud <rate> | echo <text>\n"
          "disp:   disp [n] (n frames of a test picture in the Mate display protocol, default 10)\n"
          "info:   help | info | uptime | temp\n"
          "i2c:    i2c (D6 / D7 become an I2C master scanning + reading the bus every 2 s, until reset),\n"
          "        i2cx (the same with SDA on D6, SCL on D7: a bus wired the other way round)\n"
          "        i2cs (an I2C slave at 0x42 on D6 SCL / D7 SDA for the Mate's master, until reset)\n"
          "idle = CPU asleep with the UART receiver on\n");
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
        puts_(", UART on D6/D7\n");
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
                        (void)UART_RXD;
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
    } else if (streq(line, "i2c")) {
        exerciser(0);
    } else if (streq(line, "i2cx")) {
        exerciser(1);
    } else if (streq(line, "i2cs")) {
        slave();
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

#define NVIC_ICER0 REG(0xE000E180)
#define NVIC_ICER1 REG(0xE000E184)

int main(void)
{
    /* Started by the bootloader: whatever interrupt it left enabled would be forwarded (MBR →
     * SoftDevice) to this image's two-entry vector table. Nothing here uses interrupts (events
     * with SEVONPEND wake the WFE), so all of them off. */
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
        char c = (char)UART_RXD;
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
__attribute__((section(".vectors"), used)) static const void *const k_vectors[2] = {&_estack, (void *)reset_handler};
