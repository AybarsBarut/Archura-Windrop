// SPDX-License-Identifier: GPL-2.0-only
//! Quick Share (Android Nearby Share): mDNS discovery and transfers on the LAN
//! or over Bluetooth, interoperable with Android and Google's Windows app.

pub mod bt_proxy;
pub mod cli;
pub mod engine;
pub mod lan;
pub mod mdns;
pub mod nearby;
pub mod proto;
pub mod selftest;
pub mod session;
pub mod transfer;
pub mod ukey2;

pub use engine::{Config, Engine};

/// The port this PC listens on for Quick Share.
pub const PORT: u16 = 53318;
