// SPDX-License-Identifier: GPL-3.0-only
//! Safe parsing of Android native package data. No executable memory or native calls.
#![forbid(unsafe_code)]
pub mod abi_scan;
pub mod elf64;
pub mod obb;
pub mod reloc;
