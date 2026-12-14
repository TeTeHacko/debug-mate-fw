#include "dm_bootarea.h"

#include <string.h>

#include "dm_hash.h"

#define BL_HDR 24u
#define BL_CHIP_ESP32S3 9u
/* The bootloader's IRAM / DRAM on the ESP32-S3 (its link addresses: 0x403c8700…, 0x3fce3440…). */
#define BL_IRAM_LO 0x403C0000u
#define BL_IRAM_HI 0x403E0000u
#define BL_DRAM_LO 0x3FCE0000u
#define BL_DRAM_HI 0x3FD00000u
#define BL_DESC_MAGIC 0x50u
#define BL_DESC_SIZE 80u

#define TABLE_MAX_LEN 0xC00u
#define ENTRY 32u
#define PART_MAGIC 0x50AAu
#define MD5_MAGIC 0xEBEBu
#define PTYPE_APP 0x00
#define PTYPE_DATA 0x01
#define PSUB_COREDUMP 0x03

static uint32_t rd32(const uint8_t *p)
{
    return (uint32_t)p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24;
}

static uint16_t rd16(const uint8_t *p)
{
    return (uint16_t)(p[0] | p[1] << 8);
}

int dm_ba_rule(dm_ba_err_t e)
{
    switch (e) {
    case DM_BA_T_FORMAT:
    case DM_BA_T_NOMD5:
    case DM_BA_T_MD5:
    case DM_BA_T_RANGE:
    case DM_BA_T_ALIGN:
    case DM_BA_T_OVERLAP:
    case DM_BA_T_LABEL:
        return 1;
    case DM_BA_T_FIXED:
        return 2;
    case DM_BA_T_RESERVED:
        return 3;
    case DM_BA_T_COREDUMP:
    case DM_BA_T_STORAGE:
        return 4;
    default:
        return 0;
    }
}

/* ── bootloader image ── */

bool dm_ba_bl_measure(const uint8_t *img, uint32_t avail, uint32_t *length)
{
    if (avail < BL_HDR || img[0] != 0xE9 || img[1] == 0 || img[1] > 16) {
        return false;
    }
    uint32_t off = BL_HDR;
    for (unsigned i = 0; i < img[1]; i++) {
        if (off + 8 > avail) {
            return false;
        }
        uint32_t len = rd32(img + off + 4);
        if (len > DM_BA_BL_MAX || off + 8 + len > avail) {
            return false;
        }
        off += 8 + len;
    }
    uint32_t end = (off + 16) & ~15u; /* the checksum is the last byte of a 16-byte block */
    if (img[23] == 1) {
        end += 32;
    }
    if (end > avail || end > DM_BA_BL_MAX) {
        return false;
    }
    *length = end;
    return true;
}

static bool in_range(uint32_t addr, uint32_t len, uint32_t lo, uint32_t hi)
{
    return addr >= lo && addr <= hi && len <= hi - addr;
}

dm_ba_err_t dm_ba_bl_check(const uint8_t *img, uint32_t len, const dm_ba_bl_ref_t *ref, dm_ba_bl_info_t *info)
{
    memset(info, 0, sizeof *info);
    if (len < BL_HDR || len > DM_BA_BL_MAX) {
        return DM_BA_BL_SIZE;
    }
    if (img[0] != 0xE9) {
        return DM_BA_BL_MAGIC;
    }
    if (rd16(img + 12) != BL_CHIP_ESP32S3 || ref->chip_rev < rd16(img + 15) || ref->chip_rev > rd16(img + 17)) {
        return DM_BA_BL_CHIP;
    }
    if (img[2] != ref->spi_mode || img[3] != ref->spi_speed_size) {
        return DM_BA_BL_FLASHMODE;
    }
    uint32_t total;
    if (!dm_ba_bl_measure(img, len, &total) || total != len) {
        return DM_BA_BL_SIZE;
    }
    /* segments */
    uint32_t off = BL_HDR;
    uint8_t sum = 0xEF;
    uint32_t first_data = 0, first_len = 0;
    dm_ba_err_t bad = DM_BA_OK;
    uint32_t entry = rd32(img + 4);
    if (!in_range(entry, 0, BL_IRAM_LO, BL_IRAM_HI)) {
        bad = DM_BA_BL_SEGMENT;
    }
    for (unsigned i = 0; i < img[1]; i++) {
        uint32_t addr = rd32(img + off), l = rd32(img + off + 4);
        if (!in_range(addr, l, BL_IRAM_LO, BL_IRAM_HI) && !in_range(addr, l, BL_DRAM_LO, BL_DRAM_HI)) {
            bad = DM_BA_BL_SEGMENT;
        }
        if (i == 0) {
            first_data = off + 8;
            first_len = l;
        }
        for (uint32_t k = 0; k < l; k++) {
            sum ^= img[off + 8 + k];
        }
        off += 8 + l;
    }
    uint32_t padded = (off + 16) & ~15u;
    /* the structure is readable: report what we found */
    info->length = len;
    dm_sha256(img, len, info->sha256);
    if (first_len >= BL_DESC_SIZE && img[first_data] == BL_DESC_MAGIC) {
        info->generation = rd32(img + first_data + 4);
        memcpy(info->idf_ver, img + first_data + 8, 32);
        info->idf_ver[32] = 0;
    }
    if (bad) {
        return bad;
    }
    if (img[padded - 1] != sum) {
        return DM_BA_BL_CHECKSUM;
    }
    if (img[23] != 1) {
        return DM_BA_BL_NOHASH;
    }
    uint8_t h[32];
    dm_sha256(img, padded, h);
    if (memcmp(h, img + padded, 32) != 0) {
        return DM_BA_BL_SHA;
    }
    if (!(first_len >= BL_DESC_SIZE && img[first_data] == BL_DESC_MAGIC)) {
        return DM_BA_BL_NODESC;
    }
    return info->generation < DM_BA_MIN_GENERATION ? DM_BA_BL_GENERATION : DM_BA_OK;
}

/* ── partition table ── */

static bool label_eq(const dm_ba_part_t *p, const char *l)
{
    return strcmp(p->label, l) == 0;
}

static bool overlap(uint32_t a, uint32_t asz, uint32_t b, uint32_t bsz)
{
    return a < b + bsz && b < a + asz;
}

dm_ba_err_t dm_ba_table_parse(const uint8_t *raw, uint32_t len, dm_ba_table_t *t)
{
    memset(t, 0, sizeof *t);
    uint32_t max = (len < TABLE_MAX_LEN ? len : TABLE_MAX_LEN) / ENTRY;
    bool md5_found = false, ended = false;
    uint32_t md5_at = 0;
    for (uint32_t i = 0; i < max && !ended; i++) {
        const uint8_t *e = raw + i * ENTRY;
        uint16_t magic = rd16(e);
        if (md5_found) { /* nothing but the end marker may follow the MD5 record */
            if (magic == 0xFFFF && e[2] == 0xFF && e[3] == 0xFF) {
                ended = true;
                break;
            }
            return DM_BA_T_FORMAT;
        }
        if (magic == PART_MAGIC) {
            if (t->n >= DM_BA_MAX_PARTS) {
                return DM_BA_T_FORMAT;
            }
            dm_ba_part_t *p = &t->part[t->n++];
            p->type = e[2];
            p->subtype = e[3];
            p->offset = rd32(e + 4);
            p->size = rd32(e + 8);
            memcpy(p->label, e + 12, 16);
            p->label[16] = 0;
            p->flags = rd32(e + 28);
        } else if (magic == MD5_MAGIC) {
            md5_found = true;
            md5_at = i;
            memcpy(t->md5, e + 16, 16);
        } else if (i != 0 && magic == 0xFFFF && e[2] == 0xFF && e[3] == 0xFF) {
            ended = true;
        } else {
            return DM_BA_T_FORMAT;
        }
    }
    if (!ended) {
        return DM_BA_T_FORMAT;
    }
    if (!md5_found) {
        return DM_BA_T_NOMD5;
    }
    uint8_t d[16];
    dm_md5(raw, md5_at * ENTRY, d);
    if (memcmp(d, t->md5, 16) != 0) {
        return DM_BA_T_MD5;
    }
    for (int i = 0; i < t->n; i++) {
        const dm_ba_part_t *p = &t->part[i];
        if (p->size == 0 || p->offset > DM_BA_FLASH_SIZE || p->size > DM_BA_FLASH_SIZE - p->offset) {
            return DM_BA_T_RANGE;
        }
    }
    for (int i = 0; i < t->n; i++) {
        const dm_ba_part_t *p = &t->part[i];
        uint32_t align = p->type == PTYPE_APP ? 0x10000u : 0x1000u;
        if (p->offset % align || p->size % 0x1000u) {
            return DM_BA_T_ALIGN;
        }
    }
    for (int i = 0; i < t->n; i++) {
        for (int j = i + 1; j < t->n; j++) {
            if (overlap(t->part[i].offset, t->part[i].size, t->part[j].offset, t->part[j].size)) {
                return DM_BA_T_OVERLAP;
            }
        }
    }
    for (int i = 0; i < t->n; i++) {
        if (t->part[i].label[0] == 0) {
            return DM_BA_T_LABEL;
        }
        for (int j = i + 1; j < t->n; j++) {
            if (strcmp(t->part[i].label, t->part[j].label) == 0) {
                return DM_BA_T_LABEL;
            }
        }
    }
    return DM_BA_OK;
}

static const dm_ba_part_t *find(const dm_ba_table_t *t, const char *label)
{
    for (int i = 0; i < t->n; i++) {
        if (label_eq(&t->part[i], label)) {
            return &t->part[i];
        }
    }
    return NULL;
}

static bool same_geometry(const dm_ba_part_t *a, const dm_ba_part_t *b)
{
    return a->type == b->type && a->subtype == b->subtype && a->offset == b->offset && a->size == b->size;
}

dm_ba_err_t dm_ba_table_compat(const dm_ba_table_t *cur, const dm_ba_table_t *neu, bool need_storage,
                               dm_ba_range_t erase[DM_BA_MAX_PARTS], int *n_erase)
{
    static const char *const fixed[] = {"nvs", "otadata", "phy_init", "ota_0", "ota_1"};
    *n_erase = 0;
    for (unsigned i = 0; i < sizeof fixed / sizeof fixed[0]; i++) {
        const dm_ba_part_t *a = find(cur, fixed[i]), *b = find(neu, fixed[i]);
        if (!a || !b || !same_geometry(a, b) || a->flags != b->flags) {
            return DM_BA_T_FIXED;
        }
    }
    for (int i = 0; i < neu->n; i++) {
        const dm_ba_part_t *p = &neu->part[i];
        if (overlap(p->offset, p->size, 0, 0x9000) ||
            overlap(p->offset, p->size, DM_BA_STAGE_START, DM_BA_STAGE_END - DM_BA_STAGE_START)) {
            return DM_BA_T_RESERVED;
        }
    }
    int coredumps = 0;
    for (int i = 0; i < neu->n; i++) {
        coredumps += neu->part[i].type == PTYPE_DATA && neu->part[i].subtype == PSUB_COREDUMP;
    }
    if (coredumps > 1) {
        return DM_BA_T_COREDUMP;
    }
    const dm_ba_part_t *st = find(neu, "storage");
    if (need_storage && (!st || st->type != PTYPE_DATA)) {
        return DM_BA_T_STORAGE;
    }
    for (int i = 0; i < neu->n; i++) {
        bool known = false;
        for (int j = 0; j < cur->n && !known; j++) {
            known = same_geometry(&neu->part[i], &cur->part[j]);
        }
        if (!known) {
            erase[*n_erase].offset = neu->part[i].offset;
            erase[*n_erase].size = neu->part[i].size;
            (*n_erase)++;
        }
    }
    return DM_BA_OK;
}

/* ── plans ── */

static void add(dm_ba_plan_t *p, dm_ba_op_kind_t k, uint32_t addr, uint32_t src, uint32_t len)
{
    dm_ba_op_t *o = &p->op[p->n++];
    o->kind = (uint8_t)k;
    o->addr = addr;
    o->src = src;
    o->len = len;
}

void dm_ba_plan_bootloader(uint32_t len, dm_ba_plan_t *p)
{
    memset(p, 0, sizeof *p);
    uint32_t sectors = (len + DM_BA_SECTOR - 1) / DM_BA_SECTOR;
    add(p, DM_BA_OP_ERASE, 0, 0, DM_BA_SECTOR); /* from here the ROM rejects 0x0 */
    for (uint32_t k = 1; k < sectors; k++) {
        uint32_t at = k * DM_BA_SECTOR, l = len - at < DM_BA_SECTOR ? len - at : DM_BA_SECTOR;
        add(p, DM_BA_OP_ERASE, at, at, DM_BA_SECTOR);
        add(p, DM_BA_OP_WRITE, at, at, l);
    }
    uint32_t first = len < DM_BA_SECTOR ? len : DM_BA_SECTOR;
    if (first > 0x100) {
        add(p, DM_BA_OP_WRITE, 0x100, 0x100, first - 0x100);
    }
    p->cut[2] = p->n;
    add(p, DM_BA_OP_WRITE, 0, 0, first < 0x100 ? first : 0x100); /* the header page: last */
    add(p, DM_BA_OP_VERIFY, 0, 0, len);
    p->restart = 0;
    p->cut[0] = 1;
    p->cut[1] = 1 + (int)(sectors > 1 ? sectors - 1 : 0);
    if (p->cut[1] > p->cut[2]) {
        p->cut[1] = p->cut[2];
    }
}

void dm_ba_plan_table(const dm_ba_range_t *erase, int n_erase, dm_ba_plan_t *p)
{
    memset(p, 0, sizeof *p);
    for (int i = 0; i < n_erase; i++) {
        add(p, DM_BA_OP_ERASE, erase[i].offset, 0, erase[i].size);
    }
    p->restart = p->n;
    p->cut[0] = p->n;
    add(p, DM_BA_OP_ERASE, DM_BA_TABLE_ADDR, 0, DM_BA_TABLE_SIZE); /* from here the rescue hook takes over */
    p->cut[1] = p->n;
    add(p, DM_BA_OP_WRITE, DM_BA_TABLE_ADDR + ENTRY, ENTRY, DM_BA_TABLE_SIZE - ENTRY);
    p->cut[2] = p->n;
    add(p, DM_BA_OP_WRITE, DM_BA_TABLE_ADDR, 0, ENTRY); /* the first entry: last */
    add(p, DM_BA_OP_VERIFY, DM_BA_TABLE_ADDR, 0, DM_BA_TABLE_SIZE);
}

bool dm_ba_run(const dm_ba_plan_t *p, const dm_ba_io_t *io, int cut_code, int *tries_used)
{
    int start = 0, tries = 0;
    for (;;) {
        bool ok = true;
        for (int i = start; i < p->n && ok; i++) {
            if (cut_code >= 1 && cut_code <= 3 && tries == 0 && i == p->cut[cut_code - 1] && io->cut) {
                cut_code = 0;
                io->cut(io->ctx);
            }
            if (io->step) {
                io->step(io->ctx, i);
            }
            const dm_ba_op_t *o = &p->op[i];
            switch (o->kind) {
            case DM_BA_OP_ERASE:
                ok = io->erase(io->ctx, o->addr, o->len);
                break;
            case DM_BA_OP_WRITE:
                ok = io->write(io->ctx, o->addr, o->src, o->len);
                break;
            default:
                ok = io->verify(io->ctx, o->addr, o->src, o->len);
                break;
            }
        }
        tries++;
        if (ok) {
            break;
        }
        if (tries >= DM_BA_TRIES) {
            if (tries_used) {
                *tries_used = tries;
            }
            return false;
        }
        start = p->restart;
    }
    if (tries_used) {
        *tries_used = tries;
    }
    return true;
}

/* ── info ── */

void dm_ba_info_pack(const dm_ba_info_t *i, uint8_t out[DM_BA_INFO_SIZE])
{
    memset(out, 0, DM_BA_INFO_SIZE);
    for (int k = 0; k < 4; k++) {
        out[k] = (uint8_t)(i->generation >> (8 * k));
        out[4 + 4 + 32 + 32 + k] = (uint8_t)(i->bl_length >> (8 * k));
    }
    out[4] = i->flags;
    memcpy(out + 8, i->idf_ver, 32);
    memcpy(out + 40, i->bl_sha256, 32);
    memcpy(out + 76, i->table_md5, 16);
}
