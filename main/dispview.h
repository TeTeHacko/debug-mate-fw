#pragma once
/*
 * The port's display view: a board in the socket sends its picture over the UART in the Mate display
 * protocol (docs/DISPLAY.md, dm_display); the bridge task decodes it while the view is shown, the UI
 * task scales the last complete frame onto the screen. The PC keeps getting the same bytes (CDC).
 */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void dispview_init(void);                  /* buffers (PSRAM), before bridge_start() */
void dispview_set_active(bool on);         /* the view is shown: decode, and ask the board for a frame */
bool dispview_active(void);
void dispview_feed(const uint8_t *data, size_t n); /* the bridge task: bytes from the board */
/* The UI task: a new frame scaled to fit dst_w × dst_h (centred) into dst (row stride dst_w);
 * false = nothing new. */
bool dispview_render(uint16_t *dst, int dst_w, int dst_h, int corner_r);
bool dispview_have_frame(void);
void dispview_key_tap(uint8_t usage);      /* a USB HID key press + release to the board */
void dispview_wheel(uint8_t usage);        /* a wheel detent: hold Left / Right while the wheel turns */
void dispview_click(void);                 /* the button: the board's action key (Enter + Ctrl), 120 ms */
void dispview_wheel_tick(void);
void dispview_tick(void);                  /* the UI task, often: releases the held key when the wheel stops */
void dispview_status(char *out, size_t n); /* "320x200 · 18 fps" / "no frames at N Bd …" */
