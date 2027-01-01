// SPDX-License-Identifier: GPL-2.0-only
//! Shared transfer primitives for Windrop protocols.
pub mod adverts;
pub mod atomic;
pub mod disk;
pub mod media;
pub mod names;
pub mod netif;
pub mod paths;
pub mod progress;
pub mod restart_gate;
pub mod store;
pub mod time;
pub mod tuning;
pub mod sample;

#[cfg(test)]
mod tests;
