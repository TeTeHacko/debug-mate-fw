//! The shared protocol test vectors (`tests/vectors/proto` of the firmware repository) embedded as
//! bytes, so the crates that build on this one can check themselves against the same data the C
//! reference generated: [`MANIFEST`] (`vectors.json`: cases, expected outcomes, semantics) and the
//! binary inputs through [`file`]. Nothing here is for firmware builds (feature `vectors`).

/// `vectors.json`: what each case contains and the outcome every implementation must reach.
pub const MANIFEST: &str = include_str!("../../../tests/vectors/proto/vectors.json");

macro_rules! files {
    ($($name:literal),* $(,)?) => {
        /// Every vector file (name, bytes), `vectors.json` excluded.
        pub const FILES: &[(&str, &[u8])] = &[
            $(($name, include_bytes!(concat!("../../../tests/vectors/proto/", $name)))),*
        ];
    };
}

files!(
    "autobaud_failed.bin",
    "autobaud_prefix5.bin",
    "autobaud_short.bin",
    "autobaud_typical.bin",
    "display_bad_packets.bin",
    "display_damaged.bin",
    "display_deflate.bin",
    "display_frame_gap.bin",
    "display_frame_wrap.bin",
    "display_raw.bin",
    "display_text_between.bin",
    "prefs_full.bin",
    "prefs_old3.bin",
    "prefs_old4.bin",
    "prefs_old5.bin",
    "prefs_old6.bin",
    "prefs_short.bin",
    "sampler_extremes.bin",
    "sampler_old28.bin",
    "sampler_old36.bin",
    "sampler_short.bin",
    "sampler_typical.bin",
    "sampler_zero.bin",
    "status_empty.bin",
    "status_extremes.bin",
    "status_loopback.bin",
    "status_old44.bin",
    "status_short.bin",
    "status_typical.bin",
    "status_version2.bin",
    "status_zero.bin",
    "stream_bad_count.bin",
    "stream_bad_magic.bin",
    "stream_gap.bin",
    "stream_garbage_prefix.bin",
    "stream_ok.bin",
    "stream_seq_backwards.bin",
    "stream_seq_wrap.bin",
    "stream_stale_session.bin",
    "stream_truncated.bin",
    "stream_two_bad_runs.bin",
    "view_board_pins.bin",
    "view_legacy.bin",
    "view_menu.bin",
    "view_port_live_logic.bin",
    "view_port_settings.bin",
    "view_power_graph.bin",
    "view_short.bin",
    "view_version2.bin",
);

/// The bytes of the vector file `name` (as `file` is named in [`MANIFEST`]).
#[must_use]
pub fn file(name: &str) -> Option<&'static [u8]> {
    FILES.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}
