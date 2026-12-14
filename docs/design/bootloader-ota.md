# Boot area update over USB: bootloader and partition table (`dmctl update --bootloader`) — design

Status: implemented (C: this tree; Rust: branch `rust`). Written 2026-12-14 after experiments on the bench
Mate (section 2); revised the same day with the owner's decisions (section 9). Implementation tasks
are in section 8, the questions still open in section 10.

## 1. Goal and scope

Today the 2nd-stage bootloader at flash `0x0` and the partition table at `0x8000` change only over
the ROM download mode (`tools/flash.sh`, or the C release zip flashed by hand). OTA (`dmctl update`)
and the Rust pre-releases carry only the app image, so a bootloader fix such as the USB-Serial-JTAG
detach (`bootloader_components/usj_detach`) or a new partition (the `coredump` partition, v0.3.0)
reaches a Mate only when someone reflashes it by hand.

Wanted (owner's decisions, section 9):

* `dmctl update --bootloader` updates the **boot area** — the bootloader and the partition table —
  **through the running firmware**, in C and in Rust, before Rust becomes the main firmware;
* the same command with `--via-rom` does it over the ROM download mode (no firmware support needed,
  and the repair path); both are built together;
* only on explicit request: a plain `dmctl update` never touches the boot area (it only prints a
  hint when the Mate's boot area differs from the release's);
* release assets that make the "flash the C zip first" step in release notes unnecessary;
* `docs/RELEASING.md`.

Out of scope: secure boot / flash encryption (not enabled on the Mate, not planned); moving
`nvs`, `otadata`, `phy_init` or the app slots (section 5.2: refused, a ROM reinstall only).

## 2. Facts established on the hardware (2026-12-14)

Bench Mate running the Rust build `v0.5.0-rust.1-25`, ESP-IDF v6.1.1 bootloader with `usj_detach`
(`version 1`, 0x56d0 = 22 224 B, 6 sectors, appended SHA-256 present). Full flash and the
bootloader were backed up first (outside the repo) and restored at the end (read back, same SHA-256).

| # | Experiment | Result |
|---|---|---|
| E1 | eFuse summary | `DIS_DOWNLOAD_MODE`, `DIS_USB_SERIAL_JTAG`, `DIS_USB_SERIAL_JTAG_DOWNLOAD_MODE`, `DIS_FORCE_DOWNLOAD`, `SECURE_BOOT_EN`, `SPI_BOOT_CRYPT_CNT` all off: the ROM download mode over USB is not fused away. |
| E2 | Bootloader with one byte changed (checksum and SHA-256 invalid) written to `0x0`, reset | ROM rejects it and resets every ~3 s; the **USB-Serial-JTAG enumerates after each reset** (our `usj_detach` never runs). `esptool --before default-reset` connects **without the BOOT button** and can write the flash. |
| E3 | Sector `0x0` erased (header `0xFF`), reset | Same as E2: boot loop, USJ visible, esptool connects without BOOT. |
| E4 | Two XOR-neutral bit flips (checksum **valid**, appended SHA-256 **invalid**) | **The ROM boots it.** With secure boot off the ESP32-S3 ROM checks only the 8-bit checksum of the 2nd-stage bootloader, not the appended SHA-256. |
| E5 | Free flash between `phy_init` (ends `0x12000`) and `ota_0` (`0x20000`) | Unallocated in `main`, `rust` and `wifi` partition tables (56 KB). Holds leftovers of the stock image (not erased), nothing uses it. |

From the ESP-IDF v6.1.1 sources (not tried on HW, it would need the BOOT button to recover):

* The bootloader runs `bootloader_before_init` (our `usj_detach`: the PHY to the OTG core, the USJ
  leaves the bus) **before** it reads the partition table. A missing or invalid table, or one with
  no bootable app, ends in `bootloader_reset()` — a reset loop **with the USJ off the bus**: with
  today's bootloader a torn partition table write means **BOOT + replug**. Section 4.3 fixes that.
* `esp_partition_table_verify` accepts a table **without** the MD5 record (it stops at the first
  `0xFFFF` entry; only "the first record cannot be empty" is enforced). A table torn after a few
  complete entries can therefore be accepted as a shorter valid table.

Consequences:

* A torn bootloader write is **recoverable without hands** as long as the ROM rejects the result
  (E2, E3).
* Because of E4, a torn bootloader whose 8-bit checksum happens to match (≈ 1/256 of torn states
  that keep a valid header) **would be executed**. If its first sectors (with `usj_detach`) are
  intact, it takes the USJ off the bus and crashes → **BOOT needed**. The write order in 6.3 makes
  this practically unreachable: the header goes in last.
* A *valid but broken* bootloader (passes the checksum, but hangs or never starts the app) stays a
  BOOT case — **accepted by the owner** (section 9). Guarded by process: only release bootloaders
  that passed the bench.
* The ESP32-S3 ROM has **no recovery bootloader** (`CONFIG_BOOTLOADER_RECOVERY_*` exists only for
  chips whose ROM supports it, e.g. C5/C61).
* BOOT + replug is always the last resort (GPIO0 is the Mate's BOOT button, nothing fused).

## 3. Partition tables in the field

| Name | Releases | Layout differences |
|---|---|---|
| **A** | v0.1.0, v0.2.0 (and the `wifi` branch) | `storage` `0x720000` size `0xe0000`, no `coredump` |
| **B** | v0.3.0 … v0.5.1, every `-rust.N` | `storage` `0x720000` size `0xc0000`, `coredump` `0x7e0000` size `0x20000` |

Both share, byte for byte: `nvs 0x9000/0x6000`, `otadata 0xf000/0x2000`, `phy_init 0x11000/0x1000`,
`ota_0 0x20000/0x380000`, `ota_1 0x3a0000/0x380000`. Who uses what:

* `nvs` — the C firmware's settings (incl. the calibrated corner radius). The Rust firmware does not
  touch it.
* `storage` (data/fat) — unused by C; **the Rust firmware's settings** (`sequential-storage` map
  over the whole partition, `crates/dm-fw/src/settings.rs` on `rust`).
* `coredump` — the C firmware's last crash (`dmctl coredump`).
* `otadata` + both app slots — the running image and the rollback image.

The only change needed today is A → B (Mates installed from v0.1.0 / v0.2.0 that then updated over
USB keep table A: no `coredump`, `dmctl coredump` says so).

## 4. Bootloader

### 4.1 One bootloader, identity, generations

* One bootloader for both firmwares: the ESP-IDF bootloader built from this tree
  (`bootloader_components/`, `sdkconfig.defaults*`); the Rust firmware already boots under it.
* **Reproducible**: `CONFIG_BOOTLOADER_COMPILE_TIME_DATE=n` (otherwise every build differs in
  `esp_bootloader_desc_t.date_time` and "update only when it differs" would rewrite `0x0` on every
  release). A local build and the CI container build must be byte-identical (paths in assert
  strings could still differ; if so, `CONFIG_COMPILER_HIDE_PATHS_MACROS`).
* **Generation** = `CONFIG_BOOTLOADER_PROJECT_VER` (`version` in `esp_bootloader_desc_t`), bumped
  **by hand** (owner's decision) whenever the bootloader's sources or config change. Every bootloader
  released so far reports `1` (with or without `usj_detach`). Generation **2** = `usj_detach` +
  the rescue hook (4.3) + reproducible build. Shown to the user; a lower generation is refused
  without `--force`.
* "Differs" is decided by the **SHA-256 of the image bytes** (its own length, appended hash
  included), not by the generation.

### 4.2 What the firmware accepts as a bootloader

Checked on the staged copy, read back from flash: magic `0xE9`; chip id 9 (ESP32-S3) and a chip
revision range covering this chip; SPI mode / flash size / frequency (header bytes 2–3) **equal to
the running bootloader's**; every segment's load address inside the bootloader's IRAM/DRAM; length
≤ `0x8000`; valid checksum **and** valid appended SHA-256 (the ROM does not check it, E4, so we do);
`esp_bootloader_desc_t` magic `0x50` with `version ≥ 2`.

### 4.3 The rescue hook (new in generation 2)

`bootloader_components/usj_detach` gets a `bootloader_after_init` hook (flash is readable there,
the table is not read yet): read `0x8000`, run `esp_partition_table_verify`, and require an MD5
record, `otadata` and at least one app partition. If that fails: give the PHY back to the USJ
(clear `RTC_CNTL_SW_HW_USB_PHY_SEL | RTC_CNTL_SW_USB_PHY_SEL`), set `RTC_CNTL_FORCE_DOWNLOAD_BOOT`
and reset the system — the chip comes up in **ROM download mode** on the USJ, without hands,
without re-enumerating every few seconds (the same mechanism as the app's 1200 bps touch,
`main/bridge.c`). Torn partition table writes then become as recoverable as torn bootloader writes.

The hook only reads; it never decides between apps (that stays the IDF bootloader's job).

## 5. Partition table

### 5.1 What changes are allowed (the compatibility rule)

A new table is accepted only if, against the table **in flash now**:

1. it is valid: `0x50AA` entries, an MD5 record that matches, the end marker, ≤ 95 entries,
   every partition inside 8 MB, 4 KB aligned (apps 64 KB), no overlaps, unique labels;
2. `nvs`, `otadata`, `phy_init`, `ota_0`, `ota_1` are present with **identical** label, type,
   subtype, offset, size and flags;
3. no partition overlaps `0x0–0x8FFF` (bootloader, table) or the staging area `0x12000–0x1FFFF`
   (6.1);
4. there is exactly one `coredump` partition or none, and every data partition the running firmware
   needs (`storage` for Rust) is present.

Everything else — data partitions added, removed, resized or moved in the space outside rule 2 — is
allowed. Every partition whose (type, subtype, offset, size) is new or different is **erased** by
the update (5.3), because its old content does not belong to the new geometry:

| A → B | effect |
|---|---|
| `storage` 0xe0000 → 0xc0000 | erased. C: nothing lost (unused). **Rust: its settings are lost** unless saved first (question 10.1). |
| `coredump` new | erased (an empty coredump partition = "no crash"). |
| `nvs`, `otadata`, apps | untouched: C settings, the running and the rollback image survive. |

**Moving the app slots, `otadata` or `nvs`** (rule 2) is refused by the firmware and by `dmctl`. The
running app executes from its slot and `otadata` points at slots by index: a table that moved them
would boot garbage or nothing (→ BOOT), and NVS would lose the C settings. Such a layout change is a
ROM reinstall (`debug-mate-fw-<tag>-merged.bin`), documented as such; no release is planned to need
it (question 10.3).

### 5.2 Why the running app is not disturbed

The app reads the table once at start and caches it; after the commit it **reboots at once**
(nothing may use the changed partitions in between: the commit runs under the flash lock, and the
erased partitions are not written by anyone until the reboot — C: the coredump is written only on a
panic, which also ends in a reset; Rust: settings saves are held off with the flash lock).

### 5.3 Commit order

1. erase every new/changed data partition of the **new** table (old table still in place: a reset
   here boots the old layout, which sees an erased `storage`/`coredump` and copes — an empty map /
   no crash);
2. erase sector `0x8000` — from here the table is invalid, the rescue hook (4.3) sends a reset to
   the ROM download mode;
3. write bytes `0x20–0xFFF` (entries 2…n, MD5 record, end) and read back;
4. write bytes `0x00–0x1F` (entry 1) **last** — any torn state before this has an empty first
   record, which `esp_partition_table_verify` rejects (a torn table can otherwise pass as a shorter
   valid one, section 2);
5. read `0x8000–0x8FFF` back, compare with the staged copy; a mismatch → start over at step 2, up
   to 3 times, then `E_COMMIT` and stay up (the 1200 bps touch still works) — no reboot;
6. `DONE`, reboot.

### 5.4 Order against the bootloader

**Bootloader first, then the table**, each a complete update with its own reboot and check:

* the table update needs generation ≥ 2 **at `0x0`** (the one that will run at the next boot) —
  without the rescue hook a torn table is a BOOT case; the firmware refuses with `E_NEEDBL` and
  `dmctl` does the bootloader first;
* the new tables only use types every bootloader knows (app/data); nothing in the table needs a
  newer bootloader, and a generation-2 bootloader boots table A as well as B — so the bootloader
  can always go first, never the other way round.

## 6. The update in the firmware (C and Rust alike)

### 6.1 Staging area

The unallocated gap (E5), the same addresses in C and Rust: `0x17000–0x17FFF` the partition table,
`0x18000–0x1FFFF` the bootloader. Not added to `partitions.csv` as entries (a `bootloader`/
`partition_table` type entry might trip older bootloaders and the Rust partition parser), only a
comment there and rule 5.1.3 keep it free. C registers it at runtime
(`esp_partition_register_external`), Rust writes through `esp-storage`.

### 6.2 USB protocol (EP0 vendor request `DM_REQ_OTA`, data over bulk OUT `0x04` as today)

New `wValue`s; old firmware STALLs them, so `dmctl` can say "this firmware cannot do it: use
`--via-rom` or update the app first":

| Request | Meaning |
|---|---|
| OUT `wValue 4`, data `"<IBxxxI"` size, target (1 = bootloader, 2 = partition table), cut_at | begin a boot area update; `size` ≤ `0x8000` / `0x1000`. `cut_at` ≠ 0 only with `wIndex 0xC0DE` (test hook, 7.2), refused otherwise |
| IN `wValue 5` | boot area info: `"<IB3x32s32sI16s"` bootloader generation, flags (bit0 dirty), IDF version, SHA-256 and length of the bootloader at `0x0` (length 0 = no valid image), MD5 of the table at `0x8000` (all zero = invalid) |
| IN `wValue 0/2/3` | status / finish / abort — unchanged, shared with the app update |

The chunked transfer, the two buffers and the `dm_ota` state machine stay; `dm_ota` gets a target
(`APP`/`BOOTLOADER`/`TABLE`), its capacity and new errors: `E_SAME` (equal to what is installed —
success for the host), `E_BADIMAGE` (sub-code in `esp_err`), `E_INCOMPAT` (table refused by 5.1,
sub-code = the rule), `E_NEEDBL` (table update with a generation < 2 at `0x0`), `E_COMMIT` (readback
still wrong after retries: dirty, do not reset). `DONE` = written, verified, rebooting in 1 s.

### 6.3 Procedure

1. **Stage** the received data in its staging area (erase first).
2. **Verify** the staged copy, read back from flash: bootloader 4.2; table 5.1 against the table in
   flash (C: `esp_ota_end` on the registered staging partition does `esp_image_verify` for the
   bootloader; the rest is `dm_core`; Rust: `dm_core::appimage` in a bootloader mode + the table
   checker).
3. **Compare** with what is installed; equal → `E_SAME`, nothing written.
4. **Commit** under the flash lock (Rust: core 1 parked, as for OTA), the health-check restart and
   the OTA inactivity timeout held off:
   * bootloader: erase sector 0 (from here the ROM rejects `0x0`), erase + write + read back sectors
     1…n−1, write sector 0's bytes `0x100–0xFFF`, then bytes `0x000–0x0FF` (the header) **last**,
     read everything back and compare the SHA-256;
   * table: 5.3.
   Writes below `0x9000` in C need `esp_flash_set_dangerous_write_protection(…, false)` (what
   `esp_ota_*` does internally for these partition types), restored right after. ESP-IDF's
   `esp_partition_copy` / `finalize_with_copy` are **not** used: they write sequentially, header
   first. Mismatch → start over at the first erase, up to 3 times, then `E_COMMIT`, no reboot.
5. **Done**: `DONE`, settings flushed, reboot after 1 s.

## 7. Host side and testing

### 7.1 `tools/dmctl.py`

`dmctl update --bootloader [--check] [--force] [--via-rom] [--only bootloader|table] [SOURCE]`

* SOURCE: a release zip (`bootloader/bootloader.bin`, `partition_table/partition-table.bin`), or
  nothing = the latest release's `debug-mate-fw-bootloader-<tag>.bin` and
  `debug-mate-fw-partition-table-<tag>.bin` (falling back to the zip's for older releases),
  checked against `SHA256SUMS`; a tag like `update`.
* Flow: info → bootloader (if it differs) → wait for the Mate → info shows it → table (if it
  differs) → wait → info shows it. The same checks as the firmware (4.2, 5.1) run on the host first
  (Python), against the table the Mate reports — the shared test vectors (8, T2) keep the C, Rust
  and Python checkers in step.
* Before a table change that erases `storage` while Rust runs: the question 10.1 decides (save and
  restore the settings, or a warning + `--force`).
* `--via-rom`: 1200 bps touch → esptool (pinned PEP 723 dependency, as `romreset.py`) reads
  `0x0–0x8FFF`, does the same checks, writes in the same order (bootloader header last; erases the
  changed partitions, then the table, its first entry last) → `tools/romreset.py` → check.
* **Self-repair**: the Mate does not come back but its ROM USJ port shows up (torn bootloader: boot
  loop; torn table: the rescue hook's download mode), or the status says `E_COMMIT` → finish the
  write over the ROM and check again. Catch the port on its first appearance (a boot-looping chip
  re-enumerates every ~3 s, the kind of churn that has wedged a USB 2.0 hub's port). Only if that
  fails: hold BOOT, replug, `dmctl update --bootloader --via-rom`.
* `dmctl version` / `diag` show the bootloader generation + short SHA-256 and the table (A / B /
  unknown, by MD5) and whether they match the latest release; plain `dmctl update` prints a hint.
* `dmctl coredump`'s "no coredump partition" message points at `dmctl update --bootloader`.

### 7.2 Testing

**Host tests (CI):** `tests/native`, `crates/dm-core/tests` (on `rust`) and
`tests/tools/test_dmctl.py`, all three over one set of vectors (`tests/vectors/bootarea/`):
bootloader images (good, truncated, wrong chip, other flash mode/size, bad checksum, valid checksum
with bad SHA-256 = E4, no desc, generation 1, > `0x8000`); tables (A → B, B → A, B → B = same,
moved `ota_1`, resized `nvs`, overlap, partition in the staging area, bad MD5, missing MD5, empty
first entry, no `storage`); commit plans (operation order, header / first entry last, the erase
list, retry restarts at the first erase); the `dm_ota` targets and errors.

**Bench part `bootarea`** (`tools/bench_test.py`, under the lease; saves `0x0–0x8FFF` over the
ROM first and restores it if anything fails; refuses to run the table steps when `0x0` holds a
generation < 2 — it installs generation 2 over the ROM first):

1. info equals the build's bootloader and table (or reports they differ);
2. bootloader: same image → `E_SAME`, nothing written; an alternate valid image (the same build,
   generation +1, built by the bench into a temp dir) → reboots, info shows it; back;
3. table: B → A → B; after each, C settings (NVS: backlight, corner radius) unchanged, `dmctl
   coredump` reports "no partition" on A and "none" on B, the app and the rollback image still boot
   (the `ota` and `rollback` parts after it);
4. **interrupted commits** — the `cut_at` test hook resets the chip (RTC watchdog system reset, what
   a power cut is for the CPU) at: bootloader — after the erase of sector 0, in the middle of
   sectors 1…n−1, before the header page; table — after erasing the changed partitions, after
   erasing `0x8000`, before the first entry. Each time the Mate must come back either booting (the
   old layout) or as the ROM USJ (never "nothing on USB"), `dmctl update --bootloader` must finish
   without hands, and the Mate must boot with the new boot area;
5. the rescue hook directly: an invalid table written over the ROM → reset → the ROM download
   mode appears within 2 s and stays (no re-enumeration loop) → restored.

No hub with switchable port power (owner): a real VBUS cut is not tested. A cut in the middle of an
erase or a page program is covered by the order (the header / first entry is the last single
program; anything earlier leaves `0x0` or `0x8000` rejected). Keep cut cycles few (6 per run): each
is several re-enumerations through the hub.

**Manual, once per firmware (C and Rust):** from v0.5.1's bootloader (generation 1) and table A
(a Mate restored from a v0.2.0 install over the ROM): `dmctl update --bootloader` → generation 2 +
table B; `journalctl -k` shows no "USB JTAG/serial debug unit" before the app after a reset.

## 8. Implementation tasks

For one Sonnet worker, **in this order**. T1–T7 on one branch off `main`
(`feat/boot-area-update`), commits per task referencing issue 83, host tests green after each task;
T8 on a branch off `rust` once T1–T7 are merged to `main` and `main` is merged into `rust` (the Rust
firmware lives only there). HW steps under `dmctl lock`, after `dmctl board --json` / `status`
(the socket's board is not touched by any of this, but the lease is shared), with `0x0–0x8FFF`
saved over the ROM first.

**T1 — Bootloader generation 2** (`sdkconfig.defaults`, `bootloader_components/usj_detach`, pr-check)
Context: 4.1, 4.3. Do: `CONFIG_BOOTLOADER_COMPILE_TIME_DATE=n`, `CONFIG_BOOTLOADER_PROJECT_VER=2`
(comment: bump by hand with every bootloader change); the `bootloader_after_init` rescue hook; a
pr-check step that fails when two builds of the bootloader differ. HW: install it with
`tools/flash.sh`; write an invalid table over the ROM, reset → ROM download mode within 2 s, stable;
restore. Done: byte-identical bootloader from a local and a container build, `image-info` shows
version 2, the HW check passed.

**T2 — Checks, plans and vectors in `dm_core`** (C, host tests only)
Context: 4.2, 5.1, 5.3, 6.3. Do: `dm_bootarea.h/.c`: bootloader image check, partition table parser
and compatibility rule (returning the rule that failed and the list of partitions to erase),
commit plans for both targets as lists of operations (header / first entry last, retry rule);
`dm_ota` targets, capacities, errors; the vectors in `tests/vectors/bootarea/` (binary images and
tables + a JSON of expected results) generated by a script from this tree's builds and from the
A/B CSVs. Done: the host tests of 7.2 pass.

**T3 — C firmware** (`main/ota.c`, `main/remote.c`, `dm_remote.h`, `partitions.csv` comment)
Context: 6. Do: requests `wValue 4/5`, staging, verify, compare, commit per the T2 plans, `E_NEEDBL`,
the `cut_at` hook behind `wIndex 0xC0DE`, reboot after `DONE`. HW: bootloader to an alternate image
and back, `E_SAME`; table B → A → B with esptool doing the checks by hand. Done: those HW steps pass
on the bench Mate.

**T4 — dmctl** (`tools/dmctl.py`, `tests/tools/test_dmctl.py`, `docs/CLI.md` regenerated)
Context: 7.1. Do: `update --bootloader` with both paths (in-firmware, `--via-rom`), the self-repair,
the info in `version` / `diag`, the hint in `update`, the coredump message, the Python checker over
the shared vectors, the 10.1 behaviour as decided. HW: `--via-rom` against the current release
firmware; the in-firmware path against T3's build; a torn commit (T3's `cut_at`) repaired. Done:
unit tests green, those HW runs pass.

**T5 — Bench part `bootarea`** (`tools/bench_test.py`)
Context: 7.2. Done: the part passes twice in a row on the C build.

**T6 — Pipelines** (`.gitea/workflows/release.yml`, `release-rust.yml`, `tools/release.py`)
Context: 4.1, section 3. Do: standalone `debug-mate-fw-bootloader-<tag>.bin` and
`debug-mate-fw-partition-table-<tag>.bin` (+ `SHA256SUMS`) in both; `release-rust.yml` builds them
with `idf.py bootloader partition-table` in the same `espressif/idf` image from the `rust` tree;
the workflow checks the bootloader's generation is ≥ 2; `release.py` checks the assets and, when the
boot area changed since the previous release, that the bench log has a passed `bootarea` part.
Done: a manual workflow run on a test tag gives both assets, equal SHA-256 for C and Rust of the
same sources.

**T7 — Docs** (`docs/RELEASING.md` new, `docs/USAGE.md`, `README.md`, `skills/debug-mate/SKILL.md`,
`AGENTS.md`)
Do: `docs/RELEASING.md` — the release procedure now spread over AGENTS / AGENTS.local (bench log,
`tools/release.py`, the assets incl. the boot area ones, when the `bootarea` part is required,
bumping the bootloader generation, the Rust pre-release), with AGENTS.md pointing to it; USAGE
"Boot area update" (when, the command, `--via-rom`, what to do if it fails: BOOT + replug, the A → B
note about Rust settings); a README "What it does" row; a SKILL recipe. Done: `dmctl docs` current,
the public export check passes (no private identifiers or issue references).

**T8 — Rust firmware** (branch off `rust`: `crates/dm-core`, `crates/dm-fw`, `docs/RUST.md`)
Context: section 6. Do: T2's logic in `dm-core` (an `appimage` bootloader mode, the
table checker, commit plans, ota targets) tested over the same vectors; `dm-fw/src/ota.rs`
staging/verify/commit through `esp-storage` (check it allows writes below `0x9000`; otherwise a raw
SPI flash path for the commit only), the whole commit inside one `flash` lock; same requests and
status bytes as C; `docs/RUST.md` without "the bootloader only from the C zip". HW: the bench part
`bootarea` passes on the Rust build. Done: that run passes, plus `ota` and `rollback`.

## 9. Owner's decisions (2026-12-14)

1. The *valid but broken bootloader* risk (repair only with BOOT) is accepted.
2. Explicit command only; a plain `dmctl update` never updates the boot area.
3. `--via-rom` and the in-firmware path are built together.
4. The partition table is updated by the same mechanism, now.
5. No hub with switchable port power: a software-simulated cut is enough.
6. The bootloader generation is numbered by hand; `docs/RELEASING.md` is created.

## 10. Open questions (for the owner)

1. **Rust settings on A → B.** Table A → B erases `storage`, which holds the Rust firmware's
   settings (C keeps its own in NVS, untouched). Options: (a) accept the loss, `dmctl` warns and
   asks for `--force`; (b) `dmctl` reads the settings before and writes them back after (needs a
   "settings blob" request in Rust); (c) the Rust firmware moves its settings to a partition no
   table change touches. Recommendation: (a) — only Mates still on table A *and* running Rust
   are affected, and the settings are few.
2. **One command for both?** `dmctl update --bootloader` updates the bootloader and the table
   (`--only` for one of them). Alternatively separate `--bootloader` / `--partition-table`.
   Recommendation: one command, the user should not have to know the order.
3. **App / `nvs` / `otadata` layout changes stay ROM-only** (5.1): confirm that no planned layout
   (e.g. a bigger app slot for Rust) needs them; otherwise that is a separate, much riskier design.
