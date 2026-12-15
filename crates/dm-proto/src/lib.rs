//! The XIAO Debug Mate's wire protocols, pure and `no_std`: the sample stream ([`stream`]), the
//! display protocol ([`display`]), the vendor control requests on EP0 ([`remote`]) and the USB
//! identifiers they travel on ([`usb`]).
//!
//! One crate for everyone who speaks to a Mate: the ESP32-S3 firmware (`dm-core` re-exports it),
//! the PC tools and the Android app (through a thin binding crate). No ESP / embassy dependency,
//! no allocation (the `alloc` feature adds owned helpers for hosts, `std` the error traits), and
//! no `unsafe`. Whatever arrives from USB or a serial line is untrusted: every decoder returns
//! counters or `None`, never panics (property-tested).
//! The optional `uniffi` feature exposes record converters for host bindings.
//!
//! The C code in `components/dm_core` is the reference; the byte layouts are checked against the
//! vectors it generates (`tests/vectors/proto`, [`vectors`] with the `vectors` feature).
#![no_std]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();

pub mod display;
pub mod remote;
pub mod stream;
pub mod usb;
#[cfg(feature = "vectors")]
pub mod vectors;
