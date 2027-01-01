// SPDX-License-Identifier: GPL-2.0-only
// Modified by Archura (2027) for Archura Windrop v2.0.0.
//! Headless Rust core library for Windrop (zero UI/WPF dependency).

pub mod airdrop_engine;
mod worker_output;
pub mod appleid;
pub mod cameras;
pub mod daemon;
pub mod default_target;
pub mod device_roster;
pub mod linked_devices;
pub mod firmware;
pub mod history;
pub mod identity;
pub mod l10n;
mod l10n_strings;
pub mod media_and_folders;
pub mod modules;
pub mod networking;
pub mod persistence;
pub mod platform_hooks;
pub mod plugin_host;
pub mod plugin_installer;
pub mod plugin_runtime;
pub mod protocols;
pub mod receive_sort;
pub mod relay;
pub mod runtime;
pub mod sandbox;
pub mod service_link;
pub mod settings;
pub mod store;
pub mod system;
pub mod transfers;
pub mod trusted_senders;
mod transport;
pub mod updater;
pub mod xiaomi_account;
pub mod xiaomi_pairing;

pub use platform_hooks::{
    ClashController, DpapiCipher, NoopClashController, NoopDpapiCipher, NoopPluginPlatformHooks,
    PluginPlatformHooks, APP_VERSION, WINDROP_COMPAT_VERSION,
};
