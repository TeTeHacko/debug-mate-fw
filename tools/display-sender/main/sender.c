// SPDX-License-Identifier: Apache-2.0
/*
 * display-sender — a test sender of the Mate display protocol (docs/DISPLAY.md) for a XIAO
 * ESP32-S3: a 320×200 test picture to UART0 (D6 = GPIO43 TX, D7 = GPIO44 RX: the Mate's XIAO
 * port) and to its own USB serial port, keys back from both.
 *
 *   - mode "rows" (default): a still background, only the rows the box moved through;
 *   - mode "full": every frame is new (moving diagonal bands): measures the link;
 *   - mode "count": like full, but each frame is a pure function of a 32-bit frame counter f: row r
 *     is filled with (f*7 + r) % 254 + 2 (never 0 = black, so a lost row shows black on the Mate),
 *     the first 4 bytes of row 0 are f (little endian). A receiver can verify every row.
 * The arrows move the box, Space colours it. Text commands on either port (a line between
 * packets): "baud N" (UART0, the receiver then follows), "mode full|rows|count", "fps N" (0 = no
 * limit), "rate N" (cap everything written to UART0 at N bytes/s, token bucket; 0 = no cap).
 * The USB port carries the stream once its host has written anything to it. A text line from a
 * receiver ("hello": dmctl display sends it when it starts) brings the mode and a whole frame.
 * Once a second a text line (to both ports, between packets):
 *   sender: F fps, B B/s out, cap wait C ms, queue wait Q ms, usb lost U B, N Bd, mode M, rate R[, USB too]
 * B = bytes handed to the UART driver, C = time the rate cap held the sender back, Q = time a full UART
 * TX queue did (nothing is dropped: it waits), U = bytes the USB port did not take.
 * Change DEFAULT_BAUD below to boot at another rate.
 *
 *   tools/display-sender/run.sh [PORT]          # build + flash over the XIAO's USB
 *   dmctl display --port <its USB port>         # straight, no Mate
 *   dmctl display                               # in the Mate's socket, over D6 / D7
 */
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "dm_display.h"
#include "driver/uart.h"
#include "driver/usb_serial_jtag.h"
#include "esp_app_desc.h"
#include "esp_rom_sys.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#define W 320
#define H 200
#define ROWS 4 /* rows per PIXELS packet */
#define BOX_W 40
#define BOX_H 30
#define UART UART_NUM_0
#define DEFAULT_BAUD 921600 /* at boot; dmctl display / the Mate switch it with "baud N" */
#define RATE_CHUNK 128 /* bytes per write while a cap is on */

/* HID usages (docs/DISPLAY.md) */
#define K_RIGHT 0x4F
#define K_LEFT 0x50
#define K_DOWN 0x51
#define K_UP 0x52
#define K_SPACE 0x2C

static uint8_t s_fb[W * H];
static uint8_t s_out[DM_DISP_WIRE_MAX(ROWS * W + 8)];
static dm_disp_rx_t s_rx_uart, s_rx_usb;
static bool s_held[256];
static bool s_tap[256]; /* went down since the last frame: a press shorter than a frame still counts */
static uint32_t s_baud = DEFAULT_BAUD;
enum { MODE_ROWS, MODE_FULL, MODE_COUNT };
static int s_mode = MODE_ROWS; /* rows: a still picture (full, count: every pixel changes, for measuring) */
static int s_fps_cap;
static uint32_t s_rate; /* UART0 cap, bytes/s, 0 = none */
static int64_t s_due_ns; /* token bucket: when the UART may take the next byte */
static uint32_t s_count; /* mode count: the frame counter the picture is a function of */
/* counters of the second */
static uint32_t s_sent, s_usb_lost;
static int64_t s_cap_wait_us, s_queue_wait_us;
/* The USB port gets the stream once its host wrote something to it (a receiver that listens: dmctl
 * display sends an empty line when it opens the port), until a write stalls (nobody reads) */
static bool s_usb_on;

/* The cap: wait until the bucket has run dry for the chunk (sleep the whole ticks, spin the rest),
 * then charge it. At most 1 ms of idle credit, so a long pause is no burst. */
static void rate_wait(size_t n)
{
    int64_t t0 = esp_timer_get_time();
    for (;;) {
        int64_t late_us = t0 - s_due_ns / 1000; /* >= 0: due */
        if (late_us >= 0) {
            break;
        }
        int64_t left_us = -late_us;
        if (left_us > 2 * portTICK_PERIOD_MS * 1000) {
            vTaskDelay(pdMS_TO_TICKS(left_us / 1000) - 1);
        } else if (left_us > 20) {
            esp_rom_delay_us((uint32_t)left_us - 10);
        }
        t0 = esp_timer_get_time();
    }
    int64_t now_ns = t0 * 1000, floor_ns = now_ns - 1000000;
    if (s_due_ns < floor_ns) {
        s_due_ns = floor_ns;
    }
    s_due_ns += (int64_t)n * 1000000000 / s_rate;
}

static void uart_put(const uint8_t *p, size_t n)
{
    while (n > 0) {
        size_t k = (s_rate && n > RATE_CHUNK) ? RATE_CHUNK : n;
        if (s_rate) {
            int64_t w0 = esp_timer_get_time();
            rate_wait(k);
            s_cap_wait_us += esp_timer_get_time() - w0;
        }
        /* uart_write_bytes blocks while the TX queue is full: the time in it is the queue wait */
        int64_t q0 = esp_timer_get_time();
        uart_write_bytes(UART, p, k);
        s_queue_wait_us += esp_timer_get_time() - q0;
        p += k;
        n -= k;
    }
}

static void emit(const uint8_t *p, size_t n)
{
    uart_put(p, n);
    if (s_usb_on) {
        int w = usb_serial_jtag_write_bytes(p, n, pdMS_TO_TICKS(500));
        if (w < (int)n) {
            s_usb_lost += (uint32_t)(n - (w > 0 ? (size_t)w : 0));
            s_usb_on = false;
        }
    }
    s_sent += (uint32_t)n;
}

static void say(const char *fmt, ...)
{
    char line[160];
    va_list ap;
    va_start(ap, fmt);
    int n = vsnprintf(line, sizeof line, fmt, ap);
    va_end(ap);
    if (n > 0) {
        emit((const uint8_t *)line, (size_t)n < sizeof line ? (size_t)n : sizeof line - 1);
    }
}

static void send_mode(void)
{
    size_t n = dm_disp_hello(W, H, 4, 3, s_out, sizeof s_out);
    emit(s_out, n);
    uint8_t pal[1 + 256 * 3];
    pal[0] = 0;
    for (int i = 0; i < 256; i++) {
        /* 0 black, 1 white, the rest a hue wheel */
        int h = i * 6 * 256 / 256, seg = h / 256, f = h % 256;
        int r = 0, g = 0, b = 0;
        switch (seg) {
        case 0: r = 255, g = f; break;
        case 1: r = 255 - f, g = 255; break;
        case 2: g = 255, b = f; break;
        case 3: g = 255 - f, b = 255; break;
        case 4: r = f, b = 255; break;
        default: r = 255, b = 255 - f; break;
        }
        if (i < 2) r = g = b = i ? 255 : 0;
        pal[1 + 3 * i] = (uint8_t)r;
        pal[2 + 3 * i] = (uint8_t)g;
        pal[3 + 3 * i] = (uint8_t)b;
    }
    n = dm_disp_packet(DM_DISP_PALETTE, pal, sizeof pal, NULL, 0, s_out, sizeof s_out);
    emit(s_out, n);
}

static void send_rows(int y0, int y1)
{
    y0 = y0 < 0 ? 0 : y0;
    y1 = y1 > H ? H : y1;
    for (int y = y0; y < y1; y += ROWS) {
        int k = (y + ROWS <= y1) ? ROWS : y1 - y;
        size_t n = dm_disp_pixels((uint32_t)(y * W), s_fb + y * W, (size_t)(k * W), s_out, sizeof s_out);
        emit(s_out, n);
    }
}

static const char *const MODE_NAME[] = {"rows", "full", "count"};
static bool send_mode_now = true; /* a receiver joined: the mode and a whole frame at once */

static void command(const char *text, size_t len)
{
    send_mode_now = true; /* any line: a receiver talks to us ("hello" when it starts) */
    char line[64];
    size_t n = len < sizeof line - 1 ? len : sizeof line - 1;
    memcpy(line, text, n);
    line[n] = 0;
    char *p = line;
    while (*p == ' ' || *p == '\r' || *p == '\n') p++;
    if (strncmp(p, "baud ", 5) == 0) {
        long b = strtol(p + 5, NULL, 10);
        if (b >= 9600 && b <= 5000000) {
            say("sender: baud %ld\r\n", b);
            uart_wait_tx_done(UART, pdMS_TO_TICKS(500));
            s_baud = (uint32_t)b;
            uart_set_baudrate(UART, s_baud);
        }
    } else if (strncmp(p, "mode ", 5) == 0) {
        s_mode = strncmp(p + 5, "rows", 4) == 0 ? MODE_ROWS : strncmp(p + 5, "count", 5) == 0 ? MODE_COUNT : MODE_FULL;
        say("sender: mode %s\r\n", MODE_NAME[s_mode]);
    } else if (strncmp(p, "rate ", 5) == 0) {
        long r = strtol(p + 5, NULL, 10);
        s_rate = r > 0 ? (uint32_t)r : 0;
        say("sender: rate %lu B/s\r\n", (unsigned long)s_rate);
    } else if (strncmp(p, "fps ", 4) == 0) {
        s_fps_cap = atoi(p + 4);
        say("sender: fps limit %d\r\n", s_fps_cap);
    }
}

static void poll_input(dm_disp_rx_t *rx, bool usb)
{
    uint8_t buf[256];
    int n = usb ? usb_serial_jtag_read_bytes(buf, sizeof buf, 0) : uart_read_bytes(UART, buf, sizeof buf, 0);
    if (usb && n > 0 && !s_usb_on) {
        s_usb_on = true;
        send_mode_now = true;
    }
    for (int i = 0; i < n; i++) {
        dm_disp_rx_event_t e = dm_disp_rx_byte(rx, buf[i]);
        if (e == DM_DISP_RX_PACKET && rx->type == DM_DISP_KEY && rx->payload_len >= 2) {
            s_held[rx->payload[0]] = rx->payload[1] != 0;
            s_tap[rx->payload[0]] |= rx->payload[1] != 0;
        } else if (e == DM_DISP_RX_JUNK && !rx->binary) {
            command((const char *)rx->payload, rx->payload_len);
        }
    }
}

static void draw_background(uint32_t t)
{
    for (int y = 0; y < H; y++) {
        uint8_t *row = s_fb + y * W;
        for (int x = 0; x < W; x++) {
            row[x] = (uint8_t)(2 + ((uint32_t)(x + y) / 4 + t) % 254);
        }
    }
}

/* mode count: a pure function of f and the position (see the header) */
static void draw_count(uint32_t f)
{
    for (int y = 0; y < H; y++) {
        memset(s_fb + y * W, (int)((f * 7 + (uint32_t)y) % 254 + 2), W);
    }
    for (int i = 0; i < 4; i++) {
        s_fb[i] = (uint8_t)(f >> (8 * i));
    }
}

static void draw_box(int bx, int by, uint8_t colour)
{
    for (int y = by; y < by + BOX_H; y++) {
        memset(s_fb + y * W + bx, colour, BOX_W);
    }
}

void app_main(void)
{
    uart_config_t cfg = {
        .baud_rate = DEFAULT_BAUD,
        .data_bits = UART_DATA_8_BITS,
        .parity = UART_PARITY_DISABLE,
        .stop_bits = UART_STOP_BITS_1,
        .flow_ctrl = UART_HW_FLOWCTRL_DISABLE,
        .source_clk = UART_SCLK_DEFAULT,
    };
    ESP_ERROR_CHECK(uart_driver_install(UART, 4096, 32768, 0, NULL, 0));
    ESP_ERROR_CHECK(uart_param_config(UART, &cfg));
    ESP_ERROR_CHECK(uart_set_pin(UART, 43, 44, UART_PIN_NO_CHANGE, UART_PIN_NO_CHANGE));
    usb_serial_jtag_driver_config_t ucfg = {.tx_buffer_size = 16384, .rx_buffer_size = 1024};
    ESP_ERROR_CHECK(usb_serial_jtag_driver_install(&ucfg));
    dm_disp_rx_init(&s_rx_uart);
    dm_disp_rx_init(&s_rx_usb);

    say("\r\nFW-ID: display-sender %s\r\n", esp_app_get_description()->version);
    float x = 140, y = 80;
    int prev_x = -1, prev_y = -1;
    uint32_t frame = 0, t = 0, frames_s = 0;
    int64_t last = esp_timer_get_time(), second = last;
    int was_mode = -1;

    for (;;) {
        poll_input(&s_rx_uart, false);
        poll_input(&s_rx_usb, true);
        int64_t now = esp_timer_get_time();
        if (was_mode != s_mode || send_mode_now) {
            /* not periodically: a whole frame takes 0.7 s at 921600 Bd, the keys would wait */
            send_mode_now = false;
            send_mode();
            prev_x = -1; /* everything again */
        }
        float dt = (float)(now - last) / 1e6f;
        last = now;
        /* the arrows, or the Mate's wheel (Keypad 6 / Keypad 4) */
        x += 120 * dt * (float)((s_held[K_RIGHT] || s_held[0x5E]) - (s_held[K_LEFT] || s_held[0x5C]));
        y += 120 * dt * (float)(s_held[K_DOWN] - s_held[K_UP]);
        x = x < 0 ? 0 : x > W - BOX_W ? W - BOX_W : x;
        y = y < 0 ? 0 : y > H - BOX_H ? H - BOX_H : y;
        int bx = (int)x, by = (int)y;
        uint8_t colour = (s_held[K_SPACE] || s_tap[K_SPACE]) ? 1 : 0;
        memset(s_tap, 0, sizeof s_tap);
        bool sent = true;

        if (s_mode != MODE_ROWS || prev_x < 0 || was_mode != s_mode) {
            if (s_mode == MODE_COUNT) {
                draw_count(s_count++);
            } else {
                draw_background(s_mode == MODE_FULL ? t++ : 0);
                draw_box(bx, by, colour);
            }
            send_rows(0, H);
        } else if (bx != prev_x || by != prev_y || colour != s_fb[by * W + bx]) {
            draw_background(0);
            draw_box(bx, by, colour);
            send_rows(prev_y, prev_y + BOX_H);
            send_rows(by, by + BOX_H);
        } else {
            sent = false; /* nothing changed: no frame */
        }
        was_mode = s_mode;
        prev_x = bx;
        prev_y = by;
        if (sent) {
            size_t n = dm_disp_frame((uint16_t)++frame, s_out, sizeof s_out);
            emit(s_out, n);
            frames_s++;
        }

        if (now - second >= 1000000) {
            float s = (float)(now - second) / 1e6f;
            say("sender: %.1f fps, %lu B/s out, cap wait %ld ms, queue wait %ld ms, usb lost %lu B, %lu Bd, "
                "mode %s, rate %lu%s\r\n",
                (double)(frames_s / s), (unsigned long)((double)s_sent / (double)s), (long)(s_cap_wait_us / 1000),
                (long)(s_queue_wait_us / 1000), (unsigned long)s_usb_lost, (unsigned long)s_baud,
                MODE_NAME[s_mode], (unsigned long)s_rate, s_usb_on ? ", USB too" : "");
            frames_s = 0;
            s_sent = 0;
            s_usb_lost = 0;
            s_cap_wait_us = s_queue_wait_us = 0;
            second = now;
        }
        if (s_fps_cap > 0) {
            vTaskDelay(pdMS_TO_TICKS(1000 / s_fps_cap));
        } else {
            vTaskDelay(1); /* the idle task's watchdog */
        }
    }
}
