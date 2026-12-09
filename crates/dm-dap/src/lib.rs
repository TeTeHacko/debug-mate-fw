//! CMSIS-DAP v2 over bit-banged SWD, without hardware access: a `no_std`, allocation-free port of
//! ARM's reference implementation for the XIAO Debug Mate firmware.
//!
//! The firmware implements [`SwdIo`] with its GPIOs and the USB bulk transport; everything else
//! (the command processor, the SWD line protocol) lives here and runs in `cargo test` on the host
//! against a simulated SWD target.
//!
//! # Origin and license
//!
//! This crate is a Rust port of parts of the CMSIS-DAP reference implementation
//! (`DAP.c`, `SW_DP.c`, `DAP_vendor.c`, `DAP.h`, in this repository under
//! `components/cmsis_dap/vendor/`):
//!
//! ```text
//! Copyright (c) 2013-2022 ARM Limited. All rights reserved.
//! SPDX-License-Identifier: Apache-2.0
//! Licensed under the Apache License, Version 2.0; https://www.apache.org/licenses/LICENSE-2.0
//! ```
//!
//! It is a derived work under that license (the repository's `NOTICE` lists CMSIS-DAP). Each function
//! names its C original; the configuration values come from `components/cmsis_dap/port/DAP_config.h`
//! ([`Config::default`]).
//!
//! # What is implemented
//!
//! SWD only (`DAP_JTAG = 0`, as in `DAP_config.h`): `Info`, `HostStatus`, `Connect`, `Disconnect`,
//! `TransferConfigure`, `Transfer`, `TransferBlock`, `WriteABORT`, `Delay`, `ResetTarget`, `SWJ_Pins`,
//! `SWJ_Clock`, `SWJ_Sequence`, `SWD_Configure`, `SWD_Sequence`, `ExecuteCommands`, and
//! `QueueCommands` (see [`Dap::pop_queued`]). `TransferAbort` is handled outside the processor, in
//! the USB callback, through the [`AbortFlag`], exactly like the C firmware does with
//! `DAP_TransferAbort`.
//!
//! # What is omitted
//!
//! * JTAG: capability bit 1 is clear; `JTAG_Sequence` / `JTAG_Configure` / `JTAG_IDCODE` answer
//!   `DAP_ERROR` (with the request length DAP.c computes without JTAG), `Connect` to JTAG answers
//!   "port disabled". TDI / TDO / nTRST read as 0 in `SWJ_Pins` and ignore writes.
//! * SWO (UART / Manchester) and the DAP UART commands: capability bits clear, the commands answer
//!   `ID_DAP_Invalid`, the matching `Info` ids return length 0.
//! * `DAP_SETUP` (GPIO configuration at boot) and `Delayms`: board code, not protocol.
//! * Vendor commands `0x80..=0x9F` echo their id like `DAP_vendor.c`.
//!
//! Deliberate deviations from the C code: the `SWJ_Pins` wait compares single bits (the C comparison
//! `(value >> n) ^ pin` also looks at the other bits of `value`, so a wait on SWCLK / SWDIO with nRESET
//! set in the same request could never match); `Info` strings are cut to fit one packet.
#![no_std]

mod dap;
mod io;
pub mod proto;
pub mod session;
mod swd;

pub use dap::{AbortFlag, Config, Dap, Info, PACKET_COUNT, PACKET_SIZE};
pub use io::SwdIo;
pub use session::{Error, Session};
