// SPDX-License-Identifier: GPL-2.0-only
//! Embedded shell binary assets from `app/assets/`.

pub const TRAY_BACKGROUND_PNG: &[u8] = include_bytes!("../../../../app/assets/tray-background.png");
pub const TRAY_WAITING_PNG: &[u8] = include_bytes!("../../../../app/assets/tray-waiting.png");
pub const TRAY_RECEIVING_PNG: &[u8] = include_bytes!("../../../../app/assets/tray-receiving.png");
pub const CAT_MARK_SVG: &str = include_str!("../../../../app/assets/cat-mark.svg");
pub const WINDROP_ICO: &[u8] = include_bytes!("../../../../app/assets/windrop.ico");
