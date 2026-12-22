#include "dm_target.h"

#include <stdio.h>
#include <string.h>

const char *dm_target_core_name(uint32_t cpuid)
{
    if ((cpuid >> 24) != 0x41) { /* implementer: ARM */
        return NULL;
    }
    switch ((cpuid >> 4) & 0xFFF) { /* PARTNO */
    case 0xC20:
        return "Cortex-M0";
    case 0xC60:
        return "Cortex-M0+";
    case 0xC23:
        return "Cortex-M3";
    case 0xC24:
        return "Cortex-M4";
    case 0xC27:
        return "Cortex-M7";
    case 0xD20:
        return "Cortex-M23";
    case 0xD21:
        return "Cortex-M33";
    default:
        return NULL;
    }
}

bool dm_target_nrf52_name(uint32_t part, uint32_t variant, uint32_t package, uint32_t ram_kb, uint32_t flash_kb,
                          char *out, size_t cap)
{
    if ((part >> 8) != 0x528 || cap == 0 ||
        (flash_kb != 192 && flash_kb != 256 && flash_kb != 512 && flash_kb != 1024)) {
        return false;
    }
    /* VARIANT holds 4 ASCII characters, e.g. 0x41414430 = "AAD0"; the package code (QI, CK, …)
     * and the first two variant characters make the ordering code: nRF52840-QIAA. */
    const char *pkg = package == 0x2004 ? "QI" : package == 0x2005 ? "CK" : package == 0x2000 ? "QF" : "";
    char v[3] = {(char)(variant >> 24), (char)(variant >> 16), 0};
    bool printable = v[0] >= 'A' && v[0] <= 'Z' && v[1] >= 'A' && v[1] <= 'Z';
    snprintf(out, cap, "nRF%05lX%s%s%s, %lu KB flash, %lu KB RAM", (unsigned long)part, *pkg ? "-" : "", pkg,
             (*pkg && printable) ? v : "", (unsigned long)flash_kb, (unsigned long)ram_kb);
    return true;
}

void dm_verscan_init(dm_verscan_t *v)
{
    memset(v, 0, sizeof *v);
}

static bool is_hex(char c)
{
    return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f');
}

static bool is_digit(char c)
{
    return c >= '0' && c <= '9';
}

/* Length of "v<d+>.<d+>.<d+>-tth<7 hex>[+]" at s (n available), 0 if none; -1 if it may continue
 * past the end (needs more data). */
static int match_tth(const char *s, size_t n)
{
    size_t i = 0;
    if (i >= n) {
        return -1;
    }
    if (s[i++] != 'v') {
        return 0;
    }
    for (int part = 0; part < 3; part++) {
        size_t start = i;
        while (i < n && is_digit(s[i])) {
            i++;
        }
        if (i == n) {
            return -1;
        }
        if (i == start || i - start > 4) {
            return 0;
        }
        if (part < 2) {
            if (s[i++] != '.') {
                return 0;
            }
        }
    }
    static const char tag[] = "-tth";
    for (size_t k = 0; k < 4; k++, i++) {
        if (i == n) {
            return -1;
        }
        if (s[i] != tag[k]) {
            return 0;
        }
    }
    for (int k = 0; k < 7; k++, i++) {
        if (i == n) {
            return -1;
        }
        if (!is_hex(s[i])) {
            return 0;
        }
    }
    if (i == n) {
        return -1;
    }
    if (s[i] == '+') {
        i++;
    }
    return (int)i;
}

static bool is_ver_char(char c)
{
    return is_digit(c) || (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '.' || c == '-' || c == '+' ||
           c == '_';
}

/* "UF2 Bootloader <version>" at s: the version's start offset and length in *len; 0 if none, -1 if
 * it may continue past the end (needs more data). */
static int match_uf2(const char *s, size_t n, size_t *len)
{
    static const char key[] = "UF2 Bootloader ";
    size_t kl = sizeof key - 1, i = 0;
    for (; i < kl; i++) {
        if (i == n) {
            return -1;
        }
        if (s[i] != key[i]) {
            return 0;
        }
    }
    while (i < n && is_ver_char(s[i])) {
        i++;
    }
    if (i == n) {
        return -1;
    }
    *len = i - kl;
    return *len && is_digit(s[kl]) && *len <= DM_VERSCAN_MAX - 4 ? (int)kl : 0;
}

/* "FW-ID: <name> <version>" at s: like match_uf2 (printable characters up to a NUL / CR / LF). */
static int match_fwid(const char *s, size_t n, size_t *len)
{
    static const char key[] = "FW-ID: ";
    size_t kl = sizeof key - 1, i = 0;
    for (; i < kl; i++) {
        if (i == n) {
            return -1;
        }
        if (s[i] != key[i]) {
            return 0;
        }
    }
    while (i < n && s[i] >= 0x20 && s[i] < 0x7F) {
        i++;
    }
    if (i == n) {
        return -1;
    }
    if (s[i] != 0 && s[i] != '\r' && s[i] != '\n') {
        return 0;
    }
    *len = i - kl;
    return *len && *len <= DM_VERSCAN_FWID ? (int)kl : 0;
}

static void scan(dm_verscan_t *v, const char *s, size_t n)
{
    static const char mc[] = "MeshCore";
    for (size_t i = 0; i < n; i++) {
        size_t bl;
        int at;
        if (!v->bootloader[0] && s[i] == 'U' && (at = match_uf2(s + i, n - i, &bl)) > 0) {
            snprintf(v->bootloader, sizeof v->bootloader, "UF2 %.*s", (int)bl, s + i + at);
        }
        if (!v->fwid[0] && s[i] == 'F' && (at = match_fwid(s + i, n - i, &bl)) > 0) {
            snprintf(v->fwid, sizeof v->fwid, "%.*s", (int)bl, s + i + at);
        }
        if (!v->meshcore && n - i >= sizeof mc - 1 && memcmp(s + i, mc, sizeof mc - 1) == 0) {
            v->meshcore = true;
        }
        if (!v->version[0] && s[i] == 'v' && (i == 0 || !is_digit(s[i - 1]))) {
            int m = match_tth(s + i, n - i);
            if (m > 0 && (size_t)m <= DM_VERSCAN_MAX) {
                memcpy(v->version, s + i, (size_t)m);
                v->version[m] = 0;
            }
        }
    }
}

void dm_verscan_feed(dm_verscan_t *v, const uint8_t *data, size_t n)
{
    /* Scan tail + data together, so a string split between two chunks is still found; the part of
     * the tail that was already fully scanned cannot produce a new match start except near its
     * end, which is why only the last DM_VERSCAN_TAIL - 1 bytes are kept. */
    char buf[DM_VERSCAN_TAIL + 256];
    while (n > 0) {
        size_t take = n < 256 ? n : 256;
        memcpy(buf, v->tail, v->tail_len);
        memcpy(buf + v->tail_len, data, take);
        size_t len = v->tail_len + take;
        scan(v, buf, len);
        size_t keep = len < DM_VERSCAN_TAIL - 1 ? len : DM_VERSCAN_TAIL - 1;
        memcpy(v->tail, buf + len - keep, keep);
        v->tail_len = keep;
        data += take;
        n -= take;
    }
}

void dm_verscan_result(const dm_verscan_t *v, char *out, size_t cap)
{
    if (cap == 0) {
        return;
    }
    if (v->fwid[0]) {
        snprintf(out, cap, "%s", v->fwid);
    } else if (v->version[0]) {
        snprintf(out, cap, "MeshCore %s", v->version);
    } else {
        snprintf(out, cap, "%s", v->meshcore ? "MeshCore" : "");
    }
}

/* Copy the token after `key` (up to a space / end) into out. */
static bool token_after(const char *line, size_t len, const char *key, char *out, size_t cap)
{
    size_t kl = strlen(key);
    for (size_t i = 0; i + kl <= len; i++) {
        if (memcmp(line + i, key, kl) == 0) {
            size_t s = i + kl, e = s;
            while (e < len && line[e] != ' ' && line[e] != '\r' && line[e] != '\n') {
                e++;
            }
            if (e == s) {
                return false;
            }
            size_t n = e - s < cap - 1 ? e - s : cap - 1;
            memcpy(out, line + s, n);
            out[n] = 0;
            return true;
        }
    }
    return false;
}

bool dm_target_uart_line(const char *line, size_t len, dm_target_uart_t *out)
{
    char tok[32];
    /* ESP ROM: "ESP-ROM:esp32s3-20210327" → "ESP32-S3" */
    if (token_after(line, len, "ESP-ROM:", tok, sizeof tok)) {
        char *dash = strchr(tok, '-');
        if (dash) {
            *dash = 0;
        }
        char chip[24] = "ESP32";
        const char *suffix = tok + 5; /* after "esp32" */
        if (strncmp(tok, "esp32", 5) == 0 && *suffix) {
            snprintf(chip, sizeof chip, "ESP32-%c%.8s", suffix[0] >= 'a' && suffix[0] <= 'z' ? suffix[0] - 32 : suffix[0],
                     suffix + 1);
        }
        if (strcmp(out->chip, chip) != 0) {
            snprintf(out->chip, sizeof out->chip, "%s", chip);
            return true;
        }
        return false;
    }
    /* ESP-IDF bootloader: "I (27) boot: ESP-IDF v6.1.1 2nd stage bootloader" */
    if (token_after(line, len, "boot: ESP-IDF ", tok, sizeof tok)) {
        char bl[32];
        snprintf(bl, sizeof bl, "ESP-IDF %.23s", tok);
        if (strcmp(out->bootloader, bl) != 0) {
            snprintf(out->bootloader, sizeof out->bootloader, "%s", bl);
            return true;
        }
        return false;
    }
    /* A firmware announcing itself for the Mate: "FW-ID: <name> <version>" (rest of the line). */
    for (size_t i = 0; i + 7 <= len; i++) {
        if (memcmp(line + i, "FW-ID: ", 7) == 0) {
            size_t s = i + 7, e = len;
            while (e > s && (line[e - 1] == '\r' || line[e - 1] == ' ')) {
                e--;
            }
            char fw[48];
            size_t n = e - s < sizeof fw - 1 ? e - s : sizeof fw - 1;
            memcpy(fw, line + s, n);
            fw[n] = 0;
            if (n && strcmp(out->firmware, fw) != 0) {
                memcpy(out->firmware, fw, n + 1);
                return true;
            }
            return false;
        }
    }
    /* ESP-IDF's "App version: <v>" (when the console is on this UART). */
    if (token_after(line, len, "App version: ", tok, sizeof tok)) {
        char fw[48];
        snprintf(fw, sizeof fw, "app %.31s", tok);
        if (strcmp(out->firmware, fw) != 0) {
            snprintf(out->firmware, sizeof out->firmware, "%s", fw);
            return true;
        }
    }
    return false;
}

void dm_target_short(const char *swd_chip, const char *uart_chip, bool present, char *out, size_t cap)
{
    if (cap == 0) {
        return;
    }
    if (swd_chip && swd_chip[0]) {
        /* up to the first ',' — and for nRF parts without the package code ("-QIAA") */
        size_t n = strcspn(swd_chip, strncmp(swd_chip, "nRF", 3) == 0 ? ",-" : ",");
        n = n < cap - 1 ? n : cap - 1;
        memcpy(out, swd_chip, n);
        out[n] = 0;
    } else if (uart_chip && uart_chip[0]) {
        snprintf(out, cap, "%s", uart_chip);
    } else {
        snprintf(out, cap, "%s", present ? "board" : "");
    }
}

static const char *first(const char *a, const char *b)
{
    return a && a[0] ? a : b && b[0] ? b : "";
}

int dm_target_rows(const dm_target_desc_t *d, dm_target_row_t rows[DM_TARGET_ROWS])
{
    int n = 0;
#define ROW(l, ...)                                                                                              \
    do {                                                                                                         \
        rows[n].label = (l);                                                                                     \
        snprintf(rows[n].value, sizeof rows[n].value, __VA_ARGS__);                                              \
        n++;                                                                                                     \
    } while (0)
    const char *chip = first(d->chip, NULL);
    size_t cn = strcspn(chip, ",");
    if (cn) {
        ROW("chip", "%.*s", (int)cn, chip);
    } else if (d->uart_chip && d->uart_chip[0]) {
        ROW("chip", "%s", d->uart_chip);
    } else if (d->present) {
        ROW("chip", "%s", "unknown");
    } else {
        return 0;
    }
    const char *core = d->cpuid ? dm_target_core_name(d->cpuid) : NULL;
    if (core) {
        ROW("core", "%s", core);
    }
    if (chip[cn] == ',') {
        const char *m = chip + cn + 1;
        ROW("MEM", "%s", m + (*m == ' '));
    }
    const char *fw = first(d->firmware, d->uart_firmware);
    if (fw[0]) {
        ROW("FW", "%s", fw);
    }
    const char *bl = first(d->bootloader, d->uart_bootloader);
    if (bl[0]) {
        ROW("BL", "%s", bl);
    }
    if (d->swd) {
        ROW("SWD", "%08lX", (unsigned long)d->idcode);
    } else if (d->probed && d->present) {
        ROW("SWD", "%s", "no answer");
    }
    if (d->deviceid[0] || d->deviceid[1]) {
        ROW("ID", "%08lX%08lX", (unsigned long)d->deviceid[1], (unsigned long)d->deviceid[0]);
    }
#undef ROW
    return n;
}

uint32_t dm_target_nrf52_app(uint32_t word0, uint32_t sd_magic, uint32_t sd_size)
{
    if (word0 != 0x20000400u || sd_magic != 0x51B1E5DBu) {
        return 0;
    }
    return sd_size >= 0x1000u && sd_size < 0x100000u ? sd_size : 0;
}

bool dm_target_pins_unreadable(bool have_pins, bool probed, bool swd, const char *chip)
{
    return !have_pins && probed && !(swd && chip && strncmp(chip, "nRF52840", 8) == 0);
}
