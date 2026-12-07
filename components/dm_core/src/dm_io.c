#include "dm_io.h"

static bool within(uint32_t v, uint32_t lo, uint32_t hi)
{
    return v >= lo && v <= hi;
}

bool dm_dht_decode(const dm_pulse_t *p, size_t n, double *t_c, double *rh, bool *dht11)
{
    /* the response: low ~80 µs, high ~80 µs */
    size_t i = 0;
    for (; i + 1 < n; i++) {
        if (p[i].level == 0 && within(p[i].us, 50, 110) && p[i + 1].level == 1 && within(p[i + 1].us, 50, 110)) {
            break;
        }
    }
    i += 2;
    if (i + 80 > n) {
        return false;
    }
    uint8_t b[5] = {0};
    for (int bit = 0; bit < 40; bit++, i += 2) {
        if (p[i].level != 0 || !within(p[i].us, 25, 90) || p[i + 1].level != 1 || !within(p[i + 1].us, 10, 95)) {
            return false;
        }
        b[bit / 8] = (uint8_t)(b[bit / 8] << 1 | (p[i + 1].us > 48));
    }
    if ((uint8_t)(b[0] + b[1] + b[2] + b[3]) != b[4]) {
        return false;
    }
    if (b[0] > 3) { /* DHT11: integral and decimal bytes */
        *dht11 = true;
        *rh = b[0] + b[1] / 10.0;
        *t_c = (b[2] & 0x7F) + (b[3] & 0x0F) / 10.0;
        if (b[3] & 0x80) {
            *t_c = -*t_c;
        }
    } else { /* DHT22 / AM2302: tenths, sign bit */
        *dht11 = false;
        *rh = (b[0] << 8 | b[1]) / 10.0;
        *t_c = ((b[2] & 0x7F) << 8 | b[3]) / 10.0;
        if (b[2] & 0x80) {
            *t_c = -*t_c;
        }
    }
    return *rh <= 100.0;
}

bool dm_ultrasonic_cm(const dm_pulse_t *p, size_t n, double *cm)
{
    for (size_t i = 1; i < n; i++) {
        if (p[i].level == 1 && p[i - 1].level == 0 && within(p[i].us, 100, 30000)) {
            *cm = p[i].us / 58.0;
            return true;
        }
    }
    return false;
}

double dm_io_freq(uint32_t rising, uint32_t window_us)
{
    return window_us ? rising * 1e6 / window_us : 0.0;
}
