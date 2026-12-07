/* tools/uart-src: nRF52840 UART test source for auto-baud checks — XIAO D6 (P1.11) TX.
 * Cycles 9600 → 115200 → 921600 Bd, ~10 s each, sending "baud <rate> line <n>" lines.
 * Bare metal, no clock setup (HFINT, ±1.5 % — well inside the ±6 % auto-baud snap).
 * Overwrites the target's firmware (back it up first). Build + flash:
 *   TC=~/.platformio/packages/toolchain-gccarmnoneeabi/bin
 *   $TC/arm-none-eabi-gcc -mcpu=cortex-m4 -mthumb -Os -nostdlib -nostartfiles -T tools/uart-src/link.ld \
 *     -o uart_src.elf tools/uart-src/uart_src.c
 *   openocd … -f target/nordic/nrf52.cfg -c "program uart_src.elf verify reset exit"
 *   tools/dmctl.py target xiao && tools/dmctl.py baud auto
 * Verified 2026-12-06: 9600 → 9685, 115200 → 116 980, 921600 (nRF ≈ 941 k) → 949 700 Bd measured, all snapped. */
#include <stdint.h>

#define REG(a) (*(volatile uint32_t *)(a))
#define UART0 0x40002000u
#define TASKS_STARTTX REG(UART0 + 0x008)
#define EVENTS_TXDRDY REG(UART0 + 0x11C)
#define ENABLE REG(UART0 + 0x500)
#define PSEL_TXD REG(UART0 + 0x50C)
#define TXD REG(UART0 + 0x51C)
#define BAUDRATE REG(UART0 + 0x524)
#define P1_DIRSET REG(0x50000818)
#define P1_OUTSET REG(0x50000808)
#define TX_PIN 11 /* P1.11 = XIAO D6 */

static const struct {
    uint32_t baud, reg;
} k_rates[] = {{9600, 0x00275000}, {115200, 0x01D7E000}, {921600, 0x0EBEDFA4}};

static void putc_(char c)
{
    EVENTS_TXDRDY = 0;
    TXD = (uint8_t)c;
    while (!EVENTS_TXDRDY) {
    }
}

static void puts_(const char *s)
{
    while (*s) {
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

static void delay(uint32_t n)
{
    for (volatile uint32_t i = 0; i < n; i++) {
    }
}

int main(void)
{
    P1_OUTSET = 1u << TX_PIN; /* idle high */
    P1_DIRSET = 1u << TX_PIN;
    PSEL_TXD = 32 + TX_PIN;
    ENABLE = 4;
    TASKS_STARTTX = 1;
    for (uint32_t n = 0;; n++) {
        for (unsigned r = 0; r < sizeof k_rates / sizeof k_rates[0]; r++) {
            BAUDRATE = k_rates[r].reg;
            for (int k = 0; k < 40; k++) { /* ~10 s per rate */
                puts_("baud ");
                putu(k_rates[r].baud);
                puts_(" line ");
                putu(n * 1000 + (uint32_t)k);
                puts_(" The quick brown fox jumps over the lazy dog\r\n");
                delay(1600000); /* ~250 ms */
            }
        }
    }
}

extern uint32_t _estack;
void reset_handler(void)
{
    main();
}
__attribute__((section(".vectors"), used)) static const void *const k_vectors[2] = {&_estack, (void *)reset_handler};
