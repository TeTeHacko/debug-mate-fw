/*
 * LVGL's heap in PSRAM (LV_USE_CUSTOM_MALLOC). With the C library's malloc every LVGL object, style
 * and label text below CONFIG_SPIRAM_MALLOC_ALWAYSINTERNAL (16 KB) landed in the internal RAM, so
 * each new page ate the internal heap the USB and DMA paths need. The draw buffers are not
 * affected: esp_lvgl_port allocates them itself, DMA-capable and internal.
 */
#include "esp_heap_caps.h"
#include "lvgl.h"

#define LV_CAPS (MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT)

void lv_mem_init(void) {}

void lv_mem_deinit(void) {}

lv_mem_pool_t lv_mem_add_pool(void *mem, size_t bytes)
{
    LV_UNUSED(mem);
    LV_UNUSED(bytes);
    return NULL;
}

void lv_mem_remove_pool(lv_mem_pool_t pool)
{
    LV_UNUSED(pool);
}

void *lv_malloc_core(size_t size)
{
    void *p = heap_caps_malloc(size, LV_CAPS);
    return p ? p : malloc(size); /* PSRAM full: the default heap rather than a failed UI */
}

void *lv_realloc_core(void *p, size_t new_size)
{
    void *q = heap_caps_realloc(p, new_size, LV_CAPS);
    return q ? q : realloc(p, new_size);
}

void lv_free_core(void *p)
{
    free(p);
}

void lv_mem_monitor_core(lv_mem_monitor_t *mon_p)
{
    LV_UNUSED(mon_p);
}

lv_result_t lv_mem_test_core(void)
{
    return LV_RESULT_OK;
}
