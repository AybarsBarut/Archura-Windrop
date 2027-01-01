// SPDX-License-Identifier: GPL-2.0-only
//! Native AirDrop engine for Windrop: a drop-in for airdrop/engine.py.

pub mod beacon;
pub mod cli;
pub mod common;
mod control;
pub mod cpio;
pub mod dvzip;
pub mod engine;
pub mod extract;
pub mod http;
pub mod identity;
pub mod looking;
pub mod mdns;
pub mod netif;
mod proof;
pub mod receiver;
pub mod sender;
pub mod zip;
