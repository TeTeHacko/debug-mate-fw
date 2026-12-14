#include "bootarea.h"

#include <string.h>

#include "dm_hash.h"
#include "esp_chip_info.h"
#include "esp_flash.h"
#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_private/esp_flash_internal.h"
#include "esp_system.h"
#include "soc/rtc_cntl_reg.h"
#include "soc/soc.h"

static const char *TAG = "bootarea";

static bool s_dirty;

static uint32_t stage_base(dm_ota_target_t t)
{
    return t == DM_OTA_T_TABLE ? DM_BA_STAGE_TABLE : DM_BA_STAGE_BL;
}

static uint32_t stage_cap(dm_ota_target_t t)
{
    return t == DM_OTA_T_TABLE ? DM_OTA_CAP_TABLE : DM_OTA_CAP_BOOTLOADER;
}

bool bootarea_dirty(void)
{
    return s_dirty;
}

esp_err_t bootarea_stage_begin(dm_ota_target_t t)
{
    return esp_flash_erase_region(esp_flash_default_chip, stage_base(t), stage_cap(t));
}

esp_err_t bootarea_stage_write(dm_ota_target_t t, uint32_t at, const void *data, uint32_t len)
{
    if (at + len > stage_cap(t)) {
        return ESP_ERR_INVALID_SIZE;
    }
    return esp_flash_write(esp_flash_default_chip, data, stage_base(t) + at, len);
}

/* ── what the checks need to know ── */

static bool ref_from_flash(dm_ba_bl_ref_t *ref)
{
    uint8_t h[24];
    if (esp_flash_read(esp_flash_default_chip, h, 0, sizeof h) != ESP_OK || h[0] != 0xE9) {
        return false;
    }
    esp_chip_info_t ci;
    esp_chip_info(&ci);
    ref->spi_mode = h[2];
    ref->spi_speed_size = h[3];
    ref->chip_rev = ci.revision;
    return true;
}

/* The bootloader at 0x0 as a buffer (PSRAM, caller frees); *len = its measured length, 0 if there is no
 * well-formed image. Returns NULL when out of memory / the read failed. */
static uint8_t *read_installed_bl(uint32_t *len)
{
    uint8_t *b = heap_caps_malloc(DM_BA_BL_MAX, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!b) {
        return NULL;
    }
    if (esp_flash_read(esp_flash_default_chip, b, 0, DM_BA_BL_MAX) != ESP_OK) {
        free(b);
        return NULL;
    }
    if (!dm_ba_bl_measure(b, DM_BA_BL_MAX, len)) {
        *len = 0;
    }
    return b;
}

/* ── the commit's flash ── */

typedef struct {
    const uint8_t *staged;
    uint32_t cut_hits;
} io_t;

static bool io_erase(void *c, uint32_t addr, uint32_t len)
{
    (void)c;
    esp_err_t e = esp_flash_erase_region(esp_flash_default_chip, addr, len);
    if (e != ESP_OK) {
        ESP_LOGE(TAG, "erase 0x%lx+0x%lx: %s", (unsigned long)addr, (unsigned long)len, esp_err_to_name(e));
    }
    return e == ESP_OK;
}

static bool io_write(void *c, uint32_t addr, uint32_t src, uint32_t len)
{
    io_t *io = c;
    esp_err_t e = esp_flash_write(esp_flash_default_chip, io->staged + src, addr, len);
    if (e != ESP_OK) {
        ESP_LOGE(TAG, "write 0x%lx+0x%lx: %s", (unsigned long)addr, (unsigned long)len, esp_err_to_name(e));
    }
    return e == ESP_OK;
}

static bool io_verify(void *c, uint32_t addr, uint32_t src, uint32_t len)
{
    io_t *io = c;
    uint8_t buf[256];
    for (uint32_t o = 0; o < len; o += sizeof buf) {
        uint32_t n = len - o < sizeof buf ? len - o : (uint32_t)sizeof buf;
        if (esp_flash_read(esp_flash_default_chip, buf, addr + o, n) != ESP_OK || memcmp(buf, io->staged + src + o, n) != 0) {
            ESP_LOGW(TAG, "read-back differs at 0x%lx", (unsigned long)(addr + o));
            return false;
        }
    }
    return true;
}

/* The cut_at test hook: the chip resets as a power cut resets the CPU (a system reset, nothing flushed). */
static void io_cut(void *c)
{
    (void)c;
    ESP_LOGW(TAG, "cut_at: resetting in the middle of the commit");
    /* A power cut clears the RTC domain too: the PHY back with the USB-Serial-JTAG (the OTG core's selection
     * would survive a plain system reset and leave nothing on the bus), no download-mode request. */
    CLEAR_PERI_REG_MASK(RTC_CNTL_USB_CONF_REG,
                        RTC_CNTL_SW_HW_USB_PHY_SEL | RTC_CNTL_SW_USB_PHY_SEL | RTC_CNTL_USB_PAD_ENABLE);
    REG_WRITE(RTC_CNTL_OPTION1_REG, 0);
    esp_restart(); /* the ROM variant did not take effect on HW: the app kept running with its USB deaf */
    for (;;) {
    }
}

static dm_ota_err_t commit(const dm_ba_plan_t *p, const uint8_t *staged, int cut_code, uint32_t *detail)
{
    io_t io = {.staged = staged};
    dm_ba_io_t dio = {.ctx = &io, .erase = io_erase, .write = io_write, .verify = io_verify, .cut = io_cut};
    esp_flash_set_dangerous_write_protection(esp_flash_default_chip, false); /* what esp_ota_* does for these types */
    s_dirty = true;
    int tries = 0;
    bool ok = dm_ba_run(p, &dio, cut_code, &tries);
    esp_flash_set_dangerous_write_protection(esp_flash_default_chip, true);
    ESP_LOGI(TAG, "commit %s after %d tries", ok ? "verified" : "FAILED", tries);
    if (!ok) {
        *detail = (uint32_t)tries;
        return DM_OTA_E_COMMIT;
    }
    s_dirty = false;
    return DM_OTA_OK;
}

static dm_ota_err_t commit_bootloader(uint32_t size, int cut_code, uint32_t *detail)
{
    dm_ota_err_t r = DM_OTA_E_BEGIN;
    uint8_t *stage = heap_caps_malloc(DM_BA_BL_MAX, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    uint32_t cur_len = 0;
    uint8_t *cur = NULL;
    if (!stage || !(cur = read_installed_bl(&cur_len))) {
        *detail = (uint32_t)ESP_ERR_NO_MEM;
        goto out;
    }
    if (esp_flash_read(esp_flash_default_chip, stage, stage_base(DM_OTA_T_BOOTLOADER), size) != ESP_OK) {
        *detail = (uint32_t)ESP_FAIL;
        r = DM_OTA_E_WRITE;
        goto out;
    }
    dm_ba_bl_ref_t ref;
    dm_ba_bl_info_t info;
    if (!ref_from_flash(&ref)) { /* a running Mate with no bootloader at 0x0 cannot happen; refuse to guess */
        *detail = (uint32_t)DM_BA_BL_MAGIC;
        r = DM_OTA_E_BADIMAGE;
        goto out;
    }
    dm_ba_err_t e = dm_ba_bl_check(stage, size, &ref, &info);
    if (e != DM_BA_OK) {
        ESP_LOGW(TAG, "bootloader refused: cause %d", (int)e);
        *detail = (uint32_t)e;
        r = DM_OTA_E_BADIMAGE;
        goto out;
    }
    uint8_t have[32];
    if (cur_len == size) {
        dm_sha256(cur, cur_len, have);
        if (memcmp(have, info.sha256, 32) == 0) {
            r = DM_OTA_E_SAME;
            goto out;
        }
    }
    dm_ba_plan_t *p = heap_caps_malloc(sizeof *p, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!p) {
        *detail = (uint32_t)ESP_ERR_NO_MEM;
        goto out;
    }
    dm_ba_plan_bootloader(size, p);
    ESP_LOGI(TAG, "bootloader generation %lu, %lu B: committing", (unsigned long)info.generation, (unsigned long)size);
    r = commit(p, stage, cut_code, detail);
    free(p);
out:
    free(stage);
    free(cur);
    return r;
}

static dm_ota_err_t commit_table(uint32_t size, int cut_code, uint32_t *detail)
{
    (void)size;
    dm_ota_err_t r = DM_OTA_E_BEGIN;
    uint8_t *stage = heap_caps_malloc(DM_BA_TABLE_SIZE, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    uint8_t *cur_raw = heap_caps_malloc(DM_BA_TABLE_SIZE, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    dm_ba_table_t *tabs = heap_caps_malloc(2 * sizeof(dm_ba_table_t), MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    dm_ba_plan_t *p = heap_caps_malloc(sizeof *p, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    uint8_t *bl = NULL;
    if (!stage || !cur_raw || !tabs || !p) {
        *detail = (uint32_t)ESP_ERR_NO_MEM;
        goto out;
    }
    dm_ba_table_t *cur = &tabs[0], *neu = &tabs[1];
    if (esp_flash_read(esp_flash_default_chip, stage, DM_BA_STAGE_TABLE, DM_BA_TABLE_SIZE) != ESP_OK ||
        esp_flash_read(esp_flash_default_chip, cur_raw, DM_BA_TABLE_ADDR, DM_BA_TABLE_SIZE) != ESP_OK) {
        *detail = (uint32_t)ESP_FAIL;
        r = DM_OTA_E_WRITE;
        goto out;
    }
    dm_ba_err_t e = dm_ba_table_parse(stage, DM_BA_TABLE_SIZE, neu);
    if (e != DM_BA_OK) {
        *detail = (uint32_t)e;
        r = DM_OTA_E_INCOMPAT;
        goto out;
    }
    e = dm_ba_table_parse(cur_raw, DM_BA_TABLE_SIZE, cur);
    if (e != DM_BA_OK) {
        *detail = (uint32_t)DM_BA_T_CURRENT;
        r = DM_OTA_E_INCOMPAT;
        goto out;
    }
    if (memcmp(cur->md5, neu->md5, 16) == 0) {
        r = DM_OTA_E_SAME;
        goto out;
    }
    /* the rescue hook (4.3) must be in the bootloader that runs next */
    uint32_t bl_len = 0;
    dm_ba_bl_ref_t ref;
    dm_ba_bl_info_t bi;
    bl = read_installed_bl(&bl_len);
    if (!bl || !bl_len || !ref_from_flash(&ref)) {
        *detail = (uint32_t)DM_BA_BL_SIZE;
        r = DM_OTA_E_NEEDBL;
        goto out;
    }
    e = dm_ba_bl_check(bl, bl_len, &ref, &bi);
    if (e != DM_BA_OK || bi.generation < DM_BA_MIN_GENERATION) {
        *detail = bi.generation;
        r = DM_OTA_E_NEEDBL;
        goto out;
    }
    dm_ba_range_t erase[DM_BA_MAX_PARTS];
    int n = 0;
    e = dm_ba_table_compat(cur, neu, false, erase, &n); /* the C firmware does not use `storage` */
    if (e != DM_BA_OK) {
        ESP_LOGW(TAG, "table refused: cause %d (rule %d)", (int)e, dm_ba_rule(e));
        *detail = (uint32_t)e;
        r = DM_OTA_E_INCOMPAT;
        goto out;
    }
    dm_ba_plan_table(erase, n, p);
    ESP_LOGI(TAG, "partition table: %d partitions to erase, committing", n);
    r = commit(p, stage, cut_code, detail);
out:
    free(stage);
    free(cur_raw);
    free(tabs);
    free(p);
    free(bl);
    return r;
}

dm_ota_err_t bootarea_commit(dm_ota_target_t t, uint32_t size, int cut_code, uint32_t *detail)
{
    *detail = 0;
    return t == DM_OTA_T_TABLE ? commit_table(size, cut_code, detail) : commit_bootloader(size, cut_code, detail);
}

size_t bootarea_info(uint8_t out[DM_BA_INFO_SIZE])
{
    dm_ba_info_t i;
    memset(&i, 0, sizeof i);
    i.flags = s_dirty ? DM_BA_INFO_DIRTY : 0;
    uint32_t len = 0;
    uint8_t *bl = read_installed_bl(&len);
    dm_ba_bl_ref_t ref;
    if (bl && len && ref_from_flash(&ref)) {
        dm_ba_bl_info_t bi;
        dm_ba_err_t e = dm_ba_bl_check(bl, len, &ref, &bi);
        if (e == DM_BA_OK || e == DM_BA_BL_GENERATION) {
            i.generation = bi.generation;
            memcpy(i.idf_ver, bi.idf_ver, sizeof i.idf_ver);
            memcpy(i.bl_sha256, bi.sha256, 32);
            i.bl_length = bi.length;
        }
    }
    free(bl);
    uint8_t *raw = heap_caps_malloc(DM_BA_TABLE_SIZE, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    dm_ba_table_t *t = heap_caps_malloc(sizeof *t, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (raw && t && esp_flash_read(esp_flash_default_chip, raw, DM_BA_TABLE_ADDR, DM_BA_TABLE_SIZE) == ESP_OK &&
        dm_ba_table_parse(raw, DM_BA_TABLE_SIZE, t) == DM_BA_OK) {
        memcpy(i.table_md5, t->md5, 16);
    }
    free(raw);
    free(t);
    dm_ba_info_pack(&i, out);
    return DM_BA_INFO_SIZE;
}
