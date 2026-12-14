/*
 * dm_bootarea — update of the boot area (the 2nd-stage bootloader at flash 0x0 and the partition table at
 * 0x8000) through the running firmware: pure logic, host-tested over the shared vectors
 * (tests/vectors/bootarea). The firmware (main/ota.c) stages what the host sends, calls the checks here on
 * the copy read back from flash, then runs a commit plan. docs/design/bootloader-ota.md has the reasoning;
 * the section numbers below refer to it. tools/dmbootarea.py (Python) implements the same checks.
 */
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define DM_BA_BL_MAX 0x8000u     /* the bootloader at 0x0 ends where the table starts */
#define DM_BA_TABLE_ADDR 0x8000u
#define DM_BA_TABLE_SIZE 0x1000u /* one sector; entries live in its first 0xC00 bytes */
#define DM_BA_SECTOR 0x1000u
#define DM_BA_FLASH_SIZE 0x800000u
#define DM_BA_STAGE_START 0x12000u /* unallocated gap between phy_init and ota_0 (6.1) */
#define DM_BA_STAGE_TABLE 0x17000u
#define DM_BA_STAGE_BL 0x18000u
#define DM_BA_STAGE_END 0x20000u
#define DM_BA_MIN_GENERATION 2u /* the rescue hook (4.3) came with generation 2 */

/* Why a check said no. The table causes map to the rules of 5.1 with dm_ba_rule(). */
typedef enum {
    DM_BA_OK = 0,
    /* bootloader image (4.2) */
    DM_BA_BL_SIZE,       /* empty, truncated, larger than 0x8000, or its length is not what its segments say */
    DM_BA_BL_MAGIC,      /* not 0xE9 */
    DM_BA_BL_CHIP,       /* another chip, or a revision range that does not cover this chip */
    DM_BA_BL_FLASHMODE,  /* SPI mode / size / frequency differ from the running bootloader's */
    DM_BA_BL_SEGMENT,    /* a segment outside the bootloader's IRAM / DRAM, or too many */
    DM_BA_BL_CHECKSUM,   /* the 8-bit checksum is wrong */
    DM_BA_BL_NOHASH,     /* no appended SHA-256 */
    DM_BA_BL_SHA,        /* the appended SHA-256 is wrong (the ROM would still boot it, E4) */
    DM_BA_BL_NODESC,     /* no esp_bootloader_desc_t at the start of the first segment */
    DM_BA_BL_GENERATION, /* generation below DM_BA_MIN_GENERATION */
    /* partition table, rule 1 */
    DM_BA_T_FORMAT,   /* magic, end marker, first record empty, too long */
    DM_BA_T_NOMD5,    /* no MD5 record */
    DM_BA_T_MD5,      /* the MD5 record does not match */
    DM_BA_T_RANGE,    /* outside the flash, or an empty partition */
    DM_BA_T_ALIGN,    /* not 4 KB aligned (apps 64 KB) */
    DM_BA_T_OVERLAP,  /* two partitions overlap */
    DM_BA_T_LABEL,    /* an empty or duplicate label */
    /* rules 2–4, against the table in flash */
    DM_BA_T_FIXED,    /* rule 2: nvs / otadata / phy_init / ota_0 / ota_1 missing or different */
    DM_BA_T_RESERVED, /* rule 3: a partition overlaps the boot area or the staging area */
    DM_BA_T_COREDUMP, /* rule 4: more than one coredump partition */
    DM_BA_T_STORAGE,  /* rule 4: no storage partition and the firmware needs one */
    DM_BA_T_CURRENT,  /* the table in flash is not valid (nothing to compare with) */
    DM_BA_E_COUNT,
} dm_ba_err_t;

/* 5.1: the rule (1–4) a table cause belongs to; 0 for no cause or a bootloader cause. */
int dm_ba_rule(dm_ba_err_t e);

/* ── bootloader image ── */

typedef struct {
    uint8_t spi_mode;       /* header byte 2 */
    uint8_t spi_speed_size; /* header byte 3 */
    uint16_t chip_rev;      /* this chip's revision, major * 100 + minor */
} dm_ba_bl_ref_t;

typedef struct {
    uint32_t length;     /* the image's own length, the appended hash included */
    uint32_t generation; /* esp_bootloader_desc_t.version */
    char idf_ver[33];
    uint8_t sha256[32]; /* of the whole image (length bytes) */
} dm_ba_bl_info_t;

/* The length of the image that starts at `img` (header + segments + checksum + the appended hash), from
 * its structure only; false when it does not hold together within `avail` bytes. */
bool dm_ba_bl_measure(const uint8_t *img, uint32_t avail, uint32_t *length);

/* 4.2. `info` is filled whenever the image has a readable structure (even when a later check fails).
 * The generation is checked last: DM_BA_BL_GENERATION means "a valid image, but older than the minimum",
 * which is what the image at 0x0 can be (every release before the rescue hook) — only a new image must not. */
dm_ba_err_t dm_ba_bl_check(const uint8_t *img, uint32_t len, const dm_ba_bl_ref_t *ref, dm_ba_bl_info_t *info);

/* ── partition table ── */

#define DM_BA_MAX_PARTS 95

typedef struct {
    uint8_t type, subtype;
    uint32_t offset, size, flags;
    char label[17];
} dm_ba_part_t;

typedef struct {
    dm_ba_part_t part[DM_BA_MAX_PARTS];
    int n;
    uint8_t md5[16]; /* the table's MD5 record */
} dm_ba_table_t;

/* Rule 1 on `len` bytes (at most 0xC00 are read). */
dm_ba_err_t dm_ba_table_parse(const uint8_t *raw, uint32_t len, dm_ba_table_t *t);

typedef struct {
    uint32_t offset, size;
} dm_ba_range_t;

/* Rules 2–4 of `neu` against `cur` (both parsed). `need_storage`: the running firmware needs the `storage`
 * partition (Rust). Fills `erase` (room for DM_BA_MAX_PARTS) with the partitions of `neu` whose
 * (type, subtype, offset, size) is new or different — they are erased by the update (5.1). */
dm_ba_err_t dm_ba_table_compat(const dm_ba_table_t *cur, const dm_ba_table_t *neu, bool need_storage,
                               dm_ba_range_t erase[DM_BA_MAX_PARTS], int *n_erase);

/* ── commit plans (5.3, 6.3) ── */

typedef enum {
    DM_BA_OP_ERASE,  /* erase [addr, addr + len): whole sectors */
    DM_BA_OP_WRITE,  /* program flash[addr…] with staged[src…], len bytes */
    DM_BA_OP_VERIFY, /* flash[addr…] must equal staged[src…], len bytes */
} dm_ba_op_kind_t;

typedef struct {
    uint8_t kind;
    uint32_t addr, src, len;
} dm_ba_op_t;

#define DM_BA_MAX_OPS 112
#define DM_BA_TRIES 3

typedef struct {
    dm_ba_op_t op[DM_BA_MAX_OPS];
    int n;
    int restart; /* a failed verify starts over at this op (the first erase of the boot area itself) */
    /* the cut_at test hook (6.2): 1..3 → the number of ops completed when the chip is reset:
     * [0] after the first erase, [1] in the middle, [2] right before the last write (header / first entry) */
    int cut[3];
} dm_ba_plan_t;

/* Bootloader of `len` bytes: erase sector 0, erase + write sectors 1…n−1, write bytes 0x100…, the header
 * (0x00–0xFF) last, verify. src = addr. */
void dm_ba_plan_bootloader(uint32_t len, dm_ba_plan_t *p);
/* Table (staged as one 0x1000 sector, 0xFF-padded): erase the changed partitions, erase 0x8000, write bytes
 * 0x20…, the first entry (0x00–0x1F) last, verify. src = addr − 0x8000. A retry starts at the erase of 0x8000. */
void dm_ba_plan_table(const dm_ba_range_t *erase, int n_erase, dm_ba_plan_t *p);

/* The flash, as the executor sees it. Each returns false on an I/O error (it counts as a failed try). */
typedef struct {
    void *ctx;
    bool (*erase)(void *ctx, uint32_t addr, uint32_t len);
    bool (*write)(void *ctx, uint32_t addr, uint32_t src, uint32_t len);
    bool (*verify)(void *ctx, uint32_t addr, uint32_t src, uint32_t len);
    void (*cut)(void *ctx); /* the test hook: resets the chip; the executor goes on if it returns (host tests) */
    /* progress: called before every op with its index (the firmware keeps the OTA watchdog quiet) */
    void (*step)(void *ctx, int i);
} dm_ba_io_t;

/* Runs the plan: ops in order; a failed op or verify restarts at p->restart, DM_BA_TRIES times in all.
 * cut_code 1..3 (0 = none) resets through io->cut() in the first try. true = committed and verified. */
bool dm_ba_run(const dm_ba_plan_t *p, const dm_ba_io_t *io, int cut_code, int *tries_used);

/* ── info (IN wValue 5) ── */

#define DM_BA_INFO_SIZE 92 /* "<IB3x32s32sI16s" */
#define DM_BA_INFO_DIRTY 1

typedef struct {
    uint32_t generation;
    uint8_t flags;
    char idf_ver[32];
    uint8_t bl_sha256[32];
    uint32_t bl_length; /* 0 = no valid image at 0x0 */
    uint8_t table_md5[16]; /* all zero = the table at 0x8000 is not valid */
} dm_ba_info_t;

void dm_ba_info_pack(const dm_ba_info_t *i, uint8_t out[DM_BA_INFO_SIZE]);

#ifdef __cplusplus
}
#endif
