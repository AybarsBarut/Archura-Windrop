// SPDX-License-Identifier: GPL-2.0-only
//! Shared helpers: everything a sender in radio range controls (names, sizes,
//! paths) passes through here before it touches the disk.
pub mod disk;
pub mod logger;
pub mod names;
pub mod store;
pub mod time;

pub const KIB: u64 = 1024;
pub const MIB: u64 = 1024 * KIB;
pub const GIB: u64 = 1024 * MIB;
