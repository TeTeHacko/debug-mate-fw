//! Hardware-independent logic of the XIAO Debug Mate firmware — the Rust port of
//! `components/dm_core`.
//!
//! `no_std`, no allocation, no hardware access: everything here runs on the ESP32-S3 and in
//! `cargo test` on the host. Modules keep the names and the semantics of their C counterparts
//! (`dm_current.c` → [`current`], …) so the two can be compared side by side while both exist.
#![no_std]

// The wire protocols live in `dm-proto` (shared with dmctl and the Android app); the paths stay.
pub use dm_proto::{display, stream};

pub mod appimage;
pub mod bootarea;
pub mod bridge;
pub mod bytering;
pub mod chart;
pub mod client;
pub mod coredump;
pub mod current;
pub mod dark;
pub mod hash;
pub mod health;
pub mod i2ccensus;
pub mod i2cdev;
pub mod i2cemu;
pub mod i2csniff;
pub mod i2cwatch;
pub mod ina228;
pub mod input;
pub mod io;
pub mod la;
pub mod leds;
pub mod nrfpins;
pub mod nvs;
pub mod ota;
pub mod panel;
pub mod pcbar;
pub mod power;
pub mod remote;
pub mod rxsense;
pub mod sampler;
pub mod saver;
pub mod settings;
pub mod steps;
pub mod swi2c;
pub mod target;
pub mod targetprobe;
pub mod uartlog;
pub mod uartrx;
pub mod ui;
