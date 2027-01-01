// SPDX-License-Identifier: GPL-2.0-only
//! Native Win32/Direct2D GUI shell for Windrop (zero WebView2 / wry / tao / tauri deps).

#[cfg(windows)]
pub mod assets;

#[cfg(windows)]
pub mod chrome;

#[cfg(windows)]
pub mod clipboard;

#[cfg(windows)]
pub mod contract;

#[cfg(windows)]
pub mod d2d;

#[cfg(windows)]
pub mod drag_watcher;

#[cfg(windows)]
pub mod hotkey;

#[cfg(windows)]
pub mod ole_drop;

#[cfg(windows)]
pub mod shell_reg;

#[cfg(windows)]
pub mod single_instance;

#[cfg(windows)]
pub mod toast;

#[cfg(windows)]
pub mod host;
#[cfg(windows)]
pub mod tray;
