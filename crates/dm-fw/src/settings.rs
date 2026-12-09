//! Persistent settings on the `storage` partition — the Rust counterpart of `main/settings.c`.
//!
//! The record ([`dm_core::settings::Settings::to_bytes`], version byte first) is stored with
//! `sequential-storage`'s map under a single key, wear-levelled over the whole partition. It is
//! the `storage` partition (data/fat, unused by the C firmware), never `nvs`: the C firmware's NVS
//! settings stay untouched, so C and Rust images can be flashed over each other. Without a record
//! of its own (the first boot after C) the Rust side takes the C firmware's values over, reading
//! its NVS ([`dm_core::nvs`], read-only); from the first change on, each side keeps its own. All access is
//! confined to the partition: the map works on offsets relative to its start through
//! `FlashRegion::as_nor_flash`, which refuses anything outside it.
//!
//! The flash is blocking (`FlashStorage`), `sequential-storage` is async: [`BlockingAsync`]
//! adapts it and the calls are driven to completion here (they never actually wait).
//!
//! Flash writes stall the CPU's cache: erasing a sector (~45 ms) pauses the sampler and USB, so
//! save rarely (`dm_core::settings::Saver` defers it) and not while a transfer must not glitch.

use dm_core::settings::{RECORD_SIZE, Settings};
use embassy_embedded_hal::adapter::BlockingAsync;
use embassy_futures::block_on;
use esp_bootloader_esp_idf::partitions::{self, DataPartitionSubType, FlashRegion, PartitionType};
use esp_storage::FlashStorage;
use sequential_storage::cache::Cache;
use sequential_storage::map::{MapConfig, MapStorage};

/// Label of the partition in `partitions.csv`.
const LABEL: &str = "storage";
/// The map key of the settings record.
const KEY: u8 = 0;
/// Scratch for one item: key + header + record, rounded up to the flash word (see the crate docs).
const SCRATCH: usize = 32;
const _: () = assert!(RECORD_SIZE + 16 <= SCRATCH);

/// Why a save failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The partition table has no `storage` data partition (or is unreadable).
    NoPartition,
    /// The partition is not usable as a map (size, encryption).
    Config,
    /// The flash or the map refused the write.
    Storage,
}

/// The `storage` partition: a data/fat entry labelled `storage`.
fn find<'a, 'd>(
    flash: &'a mut FlashStorage<'d>,
    pt_buf: &mut [u8],
) -> Result<FlashRegion<'a, 'd>, Error> {
    let pt = partitions::read_partition_table(flash, pt_buf).map_err(|_| Error::NoPartition)?;
    let entry = pt
        .iter()
        .find(|e| {
            e.label_as_str() == LABEL
                && e.partition_type() == PartitionType::Data(DataPartitionSubType::Fat)
        })
        .ok_or(Error::NoPartition)?;
    Ok(entry.as_flash_region(flash))
}

/// Opens the map (relative offsets, exactly the partition's range) and runs `$body` with it as
/// `$map`. A macro because the map's type names the region's three lifetimes.
macro_rules! with_map {
    ($flash:expr, $map:ident, $body:expr) => {{
        let mut pt_buf = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
        let mut region = find($flash, &mut pt_buf)?;
        let size = region.partition_size() as u32;
        let nor = BlockingAsync::new(region.as_nor_flash().map_err(|_| Error::Config)?);
        let config = MapConfig::try_new(0..size).map_err(|_| Error::Config)?;
        let mut $map = MapStorage::<u8, _, _>::new(nor, config, Cache::new_uncached());
        $body
    }};
}

fn load_record(flash: &mut FlashStorage<'_>) -> Result<Option<Settings>, Error> {
    with_map!(flash, map, {
        let mut buf = [0u8; SCRATCH];
        let rec = block_on(map.fetch_item::<&[u8]>(&mut buf, &KEY)).map_err(|_| Error::Storage)?;
        Ok(rec.and_then(Settings::from_bytes))
    })
}

/// The stored settings, sanitized; the defaults when nothing valid is stored (first boot, the
/// C → Rust migration, a record of another version) or the partition cannot be read.
pub fn load(flash: &mut FlashStorage<'_>) -> Settings {
    let mut s = match load_record(flash) {
        Ok(Some(s)) => s,
        _ => load_c_nvs(flash).unwrap_or_default(),
    };
    s.sanitize();
    s
}

/// The C firmware's settings from its `nvs` partition (read, never written), or `None`. The
/// partition is read into PSRAM (only on a boot without a Rust record).
fn load_c_nvs(flash: &mut FlashStorage<'_>) -> Option<Settings> {
    let mut pt_buf = [0u8; partitions::PARTITION_TABLE_MAX_LEN];
    let pt = partitions::read_partition_table(flash, &mut pt_buf).ok()?;
    let part = pt
        .find_partition(PartitionType::Data(DataPartitionSubType::Nvs))
        .ok()??;
    let mut region = part.as_flash_region(flash);
    let size = (region.partition_size() as usize).min(MAX_NVS);
    let buf = crate::psram::take(size, 0u8)?;
    region.read(0, buf).ok()?;
    Settings::from_c_nvs(buf)
}

/// The most of the `nvs` partition read (`partitions.csv`: 24 KB).
const MAX_NVS: usize = 64 * 1024;

/// Stores `s`. Erases a sector
/// now and then — see the module docs about the cache stall.
pub fn save(flash: &mut FlashStorage<'_>, s: &Settings) -> Result<(), Error> {
    let rec = s.to_bytes();
    with_map!(flash, map, {
        let mut buf = [0u8; SCRATCH];
        block_on(map.store_item(&mut buf, &KEY, &rec.as_slice())).map_err(|_| Error::Storage)
    })
}

/// How often the current settings are compared with the saved ones.
const POLL_MS: u64 = 500;

/// Saves the settings once a change has been stable for `dm_core::settings::SAVE_DELAY_MS`
/// (`Saver`), so spinning through baud rates does not wear the flash. It watches the bridge's
/// target and baud and the UI's Power view, backlight and corner radius.
#[embassy_executor::task]
pub async fn task(loaded: Settings) -> ! {
    let mut saver = dm_core::settings::Saver::new(&loaded);
    let mut current = loaded;
    loop {
        embassy_time::Timer::after(embassy_time::Duration::from_millis(POLL_MS)).await;
        current.grove = crate::bridge::grove();
        current.baud = crate::bridge::baud();
        crate::ui::persisted(&mut current);
        let now_ms = embassy_time::Instant::now().as_millis() as u32;
        if saver.update(&current, now_ms) {
            let pending = saver.pending;
            if crate::flash::with(|f| save(f, &pending)).await.is_ok() {
                saver.saved();
            }
        }
    }
}
