# Releasing

How a release is made. The checks that can be automated are in `tools/release.py` (private tree) and
the release workflows; this page is the procedure and the reasons.

## C release (`vX.Y.Z`, from `main`)

1. `main` is pushed, its CI (pr-check, public export) is green.
2. Bench run on the Mate with the test XIAO in the socket (`AGENTS.md`: bench), output kept:
   `TARGET_DEVICEID="…" tools/bench_test.py --soak 30 --rollback debug-mate-fw-v0.2.0.zip | tee bench.log`
   (long soaks only before a release). Every part must pass, including **`bootarea`** (below).
3. Release notes in Markdown, without private issue numbers or identifiers.
4. `tools/release.py vX.Y.Z -F notes.md --bench bench.log --dry-run`, then without `--dry-run`: it tags
   the pushed, clean `main`, waits for the release workflow and checks the assets on both forges.
5. After it: `dmctl update` (the Mate, from the published release) and
   `TARGET_DEVICEID="…" tools/xiao-console/run.sh --release vX.Y.Z` (the test console).

### Assets

`debug-mate-fw-<tag>.zip` (bootloader, partition table, otadata, app: an update that keeps the settings),
`-merged.bin` (a clean install), `.elf` (decodes crashes), **`debug-mate-fw-bootloader-<tag>.bin`** and
**`debug-mate-fw-partition-table-<tag>.bin`** (the boot area alone, for `dmctl update --bootloader`),
`xiao-console-<tag>.uf2/.hex`, `splash.gif`, screenshots, `SHA256SUMS` (covers the files that matter
to the updater). The workflow refuses a bootloader below generation 2.

## The boot area (bootloader + partition table)

A plain `dmctl update` never touches it. `dmctl update --bootloader` does, on request
([USAGE](USAGE.md#updates-crashes-and-troubleshooting); design:
`docs/design/bootloader-ota.md`).

* **Bootloader generation** = `CONFIG_BOOTLOADER_PROJECT_VER` in `sdkconfig.defaults`, bumped **by hand**
  with every change of `bootloader_components/`, of the bootloader's config or of the ESP-IDF pin that
  changes the image. The image itself is reproducible (no build date; pr-check builds it twice and
  compares), so "differs" is a hash compare. A firmware refuses generations below 2.
* **When the boot area changed since the previous release** (`bootloader_components/`, `sdkconfig.defaults*`,
  `partitions.csv`, the IDF pin) the bench log must contain a passed `bootarea` part; `tools/release.py`
  checks it. Run it alone while developing: `tools/bench_test.py --only bootarea`.
* The part saves flash `0x0–0x8FFF` over the ROM first and puts it back if it fails. A *valid but broken*
  bootloader (passes the checksum, never starts the app) is the one thing nothing repairs without hands
  (BOOT + replug, `dmctl update --bootloader --via-rom`): only release bootloaders that passed the bench.
* Changes to the layout of `nvs`, `otadata`, `phy_init` or the app slots are refused by the updater: such a
  release needs everybody to reinstall through the ROM (`-merged.bin`). Avoid them.
* Partition table layouts released so far: A (v0.1.0, v0.2.0), B (v0.3.0 on). A new layout is added to
  `tools/dmbootarea.py` (`KNOWN_LAYOUTS`) and the shared vectors regenerated
  (`tools/gen_bootarea_vectors.py`).

## Rust pre-release (`vX.Y.Z-rust.N`, from `rust`)

`tools/release.py` from the `rust` worktree; `release-rust.yml` builds `debug-mate-fw-rust-<tag>.bin`
and, with `idf.py` in the ESP-IDF image, the same boot area assets as the C release of the same
sources. It is a pre-release: `dmctl update` keeps installing C. The same `bootarea` rule applies.

1. Wait for `pr-check.yml` and `public-export.yml` to pass on the pushed head of `rust`.
   Run `tools/rust.sh` there and build the console assets with
   `CONSOLE_IMPL=rust tools/xiao-console/run.sh --build <output-directory>`.
2. Verify the Mate and the test XIAO with `dmctl board --json` and `dmctl status`, confirm the
   backups and take the Mate lease. Install the local Mate app (`target/dm-fw.bin`) over OTA
   and the local Rust console over SWD (`run.sh --hex <file>`). Save a passing smoke log
   with `identify,uart,uartrx,uartecho,fastbaud,stream,screen,display` in `bench_test.py --only`.
   Check that the console's `panel` command opens the pattern menu on the Mate at 1 Mbaud.
3. Run `tools/release.py <tag> -F notes.md --bench bench.log --dry-run` from the clean `rust`
   worktree. Repeat without `--dry-run` to push the tag and start `release-rust.yml`. If the
   tag run fails, record the run and fix the cause through review before retrying.
4. On both forges, check that the release is published as a pre-release, the tag resolves to the
   public export of the source, and the stable release is still latest. Download every asset
   from both forges, compare their SHA-256 digests, and run `sha256sum -c SHA256SUMS` on each set.
   Expect the Mate app, the two boot area binaries, the console HEX and UF2, `splash.gif` and
   `SHA256SUMS`.
5. Check that `dmctl update --rust --check` selects the new tag, install it with
   `dmctl update --rust`, then install the published console with
   `TARGET_DEVICEID="…" tools/xiao-console/run.sh --release <tag>`. Verify that both devices
   report the release version.

Include these installation instructions in the Rust release notes, using the release's tag
in the filenames and SWD command:

- Mate OTA: `dmctl update --rust --check` to check, `dmctl update --rust` to install, and
  `dmctl update --force` to return to stable C. A downloaded `debug-mate-fw-rust-<tag>.bin`
  can also be passed directly to `dmctl update`.
- XIAO nRF52840 console: double-tap RESET and copy `xiao-console-rs-<tag>.uf2` to
  the UF2 drive (`XIAO-SENSE` or `XIAO-BOOT`), or run `tools/xiao-console/run.sh --release <tag>` over SWD with the target's
  `TARGET_DEVICEID` and a backup. Use `--hex` with a local copy of the HEX asset.
- The console starts at 115200 after a reset. Use `help` to list the commands and `panel`
  for the pattern menu. Set both ends to 1000000 Bd when switching the console to 1 Mbaud.
