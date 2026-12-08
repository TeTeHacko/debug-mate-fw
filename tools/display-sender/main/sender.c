// SPDX-License-Identifier: Apache-2.0
/*
 * display-sender — a test sender of the Mate display protocol (docs/DISPLAY.md) for a XIAO
 * ESP32-S3: a 320×200 test picture to UART0 (D6 = GPIO43 TX, D7 = GPIO44 RX: the Mate's XIAO
 * port) and to its own USB serial port, keys back from both.
 *
 *   - mode "rows" (default): a still background, only the rows the box moved through;
 *   - mode "full": every frame is new (moving diagonal bands): measures the link.
 * The arrows move the box, Space colours it. Text commands on either port (a line between
 * packets): "baud N" (UART0, the receiver then follows), "mode full|rows", "fps N" (0 = no limit).
 * The USB port carries the stream once its host has written anything to it. A text line from a
 * receiver ("hello": dmctl display sends it when it starts) brings the mode and a whole frame.
 * Once a second a text line with the sender's frame rate and byte rate.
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
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#define W 320
#define H 200
#define ROWS 4 /* rows per PIXELS packet */
#define BOX_W 40
#define BOX_H 30
#define UART UART_NUM_0
#define DEFAULT_BAUD 921600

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
static bool s_full; /* rows: a still picture (full is for measuring: it changes every pixel) */
static int s_fps_cap;
static uint32_t s_sent;
/* The USB port gets the stream once its host wrote something to it (a receiver that listens: dmctl
 * display sends an empty line when it opens the port), until a write stalls (nobody reads) */
static bool s_usb_on;

static void emit(const uint8_t *p, size_t n)
{
    uart_write_bytes(UART, p, n);
    if (s_usb_on && usb_serial_jtag_write_bytes(p, n, pdMS_TO_TICKS(500)) < (int)n) {
        s_usb_on = false;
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
        s_full = strncmp(p + 5, "rows", 4) != 0;
        say("sender: mode %s\r\n", s_full ? "full" : "rows");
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
    bool was_full = !s_full;

    for (;;) {
        poll_input(&s_rx_uart, false);
        poll_input(&s_rx_usb, true);
        int64_t now = esp_timer_get_time();
        if (was_full != s_full || send_mode_now) {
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

        if (s_full || prev_x < 0 || was_full != s_full) {
            draw_background(s_full ? t++ : 0);
            draw_box(bx, by, colour);
            send_rows(0, H);
        } else if (bx != prev_x || by != prev_y || colour != s_fb[by * W + bx]) {
            draw_background(0);
            draw_box(bx, by, colour);
            send_rows(prev_y, prev_y + BOX_H);
            send_rows(by, by + BOX_H);
        } else {
            sent = false; /* nothing changed: no frame */
        }
        was_full = s_full;
        prev_x = bx;
        prev_y = by;
        if (sent) {
            size_t n = dm_disp_frame((uint16_t)++frame, s_out, sizeof s_out);
            emit(s_out, n);
            frames_s++;
        }

        if (now - second >= 1000000) {
            float s = (float)(now - second) / 1e6f;
            say("sender: %.1f fps, %.1f KiB/s, %lu Bd, mode %s%s\r\n", (double)(frames_s / s),
                (double)(s_sent / s / 1024), (unsigned long)s_baud, s_full ? "full" : "rows",
                s_usb_on ? ", USB too" : "");
            frames_s = 0;
            s_sent = 0;
            second = now;
        }
        if (s_fps_cap > 0) {
            vTaskDelay(pdMS_TO_TICKS(1000 / s_fps_cap));
        } else {
            vTaskDelay(1); /* the idle task's watchdog */
        }
    }
}
