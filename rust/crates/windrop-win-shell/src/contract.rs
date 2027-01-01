// SPDX-License-Identifier: GPL-2.0-only
//! Shared channel/snapshot contract between `windrop-win-shell` and `windrop-desktop` (SPEC §3.3 & §3.5.5).

use windrop_core::l10n::L;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tokio::sync::oneshot;

/// RGBA color token (8-bit per channel, straight alpha).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RgbaColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Default for RgbaColor {
    fn default() -> Self {
        Self::rgba(0, 0, 0, 255)
    }
}

impl RgbaColor {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_argb(argb: u32) -> Self {
        Self {
            a: ((argb >> 24) & 0xFF) as u8,
            r: ((argb >> 16) & 0xFF) as u8,
            g: ((argb >> 8) & 0xFF) as u8,
            b: (argb & 0xFF) as u8,
        }
    }

    pub const fn with_alpha(self, alpha: f32) -> Self {
        let scaled = ((self.a as f32) * alpha).round();
        let a = if scaled < 0.0 {
            0
        } else if scaled > 255.0 {
            255
        } else {
            scaled as u8
        };
        Self { a, ..self }
    }

    pub fn to_colorref(self) -> u32 {
        (self.r as u32) | ((self.g as u32) << 8) | ((self.b as u32) << 16)
    }
}

/// Resolved native Direct2D & DWM theme tokens (SPEC §3.5.5).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NativeThemeTokens {
    pub theme_id: String,
    pub base_skin: String, // "fluent" | "framed"
    pub dark: bool,
    pub use_mica: bool,
    pub backdrop_mode: String,   // "mica" | "acrylic" | "tabbed" | "solid"
    pub window_corners: String,  // "round" | "roundSmall" | "square"
    pub title_bar_style: String, // "windows" | "macos"
    pub use_cat_mark: bool,
    pub skin_step: bool,
    pub framed_cards: bool,
    pub shadow_scale: f64,
    pub ui_font: String,
    pub brand_mark: Option<Vec<u8>>,

    // Colors
    pub window: RgbaColor,
    pub mica_solid: RgbaColor,
    pub dialog_surface: RgbaColor,
    pub card: RgbaColor,
    pub card_hover: RgbaColor,
    pub border: RgbaColor,
    pub border_strong: RgbaColor,
    pub frame: RgbaColor,
    pub text: RgbaColor,
    pub text_2: RgbaColor,
    pub text_3: RgbaColor,
    pub accent: RgbaColor,
    pub accent_subtle: RgbaColor,
    pub on_accent: RgbaColor,
    pub success: RgbaColor,
    pub success_bg: RgbaColor,
    pub warn: RgbaColor,
    pub warn_bg: RgbaColor,
    pub error: RgbaColor,
    pub error_bg: RgbaColor,
    pub sending: RgbaColor,
    pub asking: RgbaColor,
    pub asking_bg: RgbaColor,
    pub declined: RgbaColor,
    pub failed_text: RgbaColor,
    pub send_disc: RgbaColor,
    pub tray_open_bg: RgbaColor,
    pub float_pill_bg: RgbaColor,
    pub float_card_bg: RgbaColor,

    // Geometry
    pub popup_radius: f32,
    pub menu_item_radius: f32,
    pub card_radius: f32,
    pub button_radius: f32,
    pub skin_line: f32,
}

impl Default for NativeThemeTokens {
    fn default() -> Self {
        Self::fluent(false)
    }
}

impl NativeThemeTokens {
    /// Default Fluent Light or Dark palette matching `Theme.cs`.
    pub fn fluent(dark: bool) -> Self {
        let accent = if dark {
            RgbaColor::from_argb(0xFF4CC2FF)
        } else {
            RgbaColor::from_argb(0xFF0067C0)
        };
        let on_accent = if dark {
            RgbaColor::from_argb(0xFF002038)
        } else {
            RgbaColor::from_argb(0xFFFFFFFF)
        };
        let window = if dark {
            RgbaColor::from_argb(0xFF202226)
        } else {
            RgbaColor::from_argb(0xFFF3F5F9)
        };
        let dialog_surface = if dark {
            RgbaColor::from_argb(0xFF2B2D31)
        } else {
            RgbaColor::from_argb(0xFFFFFFFF)
        };
        let card = if dark {
            RgbaColor::rgba(255, 255, 255, 17)
        } else {
            RgbaColor::rgba(255, 255, 255, 204)
        };
        let card_hover = if dark {
            RgbaColor::rgba(255, 255, 255, 28)
        } else {
            RgbaColor::rgba(255, 255, 255, 245)
        };
        let border = if dark {
            RgbaColor::rgba(255, 255, 255, 23)
        } else {
            RgbaColor::rgba(0, 0, 0, 20)
        };
        let border_strong = if dark {
            RgbaColor::rgba(255, 255, 255, 46)
        } else {
            RgbaColor::rgba(0, 0, 0, 41)
        };
        let text = if dark {
            RgbaColor::from_argb(0xFFFFFFFF)
        } else {
            RgbaColor::from_argb(0xFF1A1A1A)
        };
        let text_2 = if dark {
            RgbaColor::from_argb(0xFFC8C8C8)
        } else {
            RgbaColor::from_argb(0xFF595959)
        };
        let text_3 = if dark {
            RgbaColor::from_argb(0xFF9E9E9E)
        } else {
            RgbaColor::from_argb(0xFF6E6E6E)
        };
        let success = if dark {
            RgbaColor::from_argb(0xFF6CCB5F)
        } else {
            RgbaColor::from_argb(0xFF0F7B0F)
        };
        let warn = if dark {
            RgbaColor::from_argb(0xFFFCE100)
        } else {
            RgbaColor::from_argb(0xFF9D5D00)
        };
        let error = if dark {
            RgbaColor::from_argb(0xFFFF99A4)
        } else {
            RgbaColor::from_argb(0xFFC42B1C)
        };
        let accent_subtle = accent.with_alpha(if dark { 0.16 } else { 0.11 });

        Self {
            theme_id: if dark { "system-dark" } else { "system" }.to_string(),
            base_skin: "fluent".to_string(),
            dark,
            use_mica: true,
            backdrop_mode: "mica".to_string(),
            window_corners: "round".to_string(),
            title_bar_style: "windows".to_string(),
            use_cat_mark: false,
            skin_step: false,
            framed_cards: false,
            shadow_scale: 1.0,
            ui_font: "Segoe UI Variable Text".to_string(),
            brand_mark: None,
            window,
            mica_solid: window,
            dialog_surface,
            card,
            card_hover,
            border,
            border_strong,
            frame: border,
            text,
            text_2,
            text_3,
            accent,
            accent_subtle,
            on_accent,
            success,
            success_bg: if dark {
                success.with_alpha(0.15)
            } else {
                RgbaColor::from_argb(0xFFDFF6DD)
            },
            warn,
            warn_bg: if dark {
                warn.with_alpha(0.14)
            } else {
                RgbaColor::from_argb(0xFFFFF4CE)
            },
            error,
            error_bg: if dark {
                error.with_alpha(0.16)
            } else {
                RgbaColor::from_argb(0xFFFDE7E9)
            },
            sending: accent,
            asking: accent,
            asking_bg: accent_subtle,
            declined: warn,
            failed_text: error,
            send_disc: card_hover,
            tray_open_bg: card,
            float_pill_bg: dialog_surface,
            float_card_bg: window,
            popup_radius: 10.0,
            menu_item_radius: 5.0,
            card_radius: 8.0,
            button_radius: 6.0,
            skin_line: 1.0,
        }
    }

    /// Preset matching `app/client/Themes/macos.windroptheme`.
    pub fn macos(dark: bool) -> Self {
        let mut t = Self::fluent(dark);
        t.theme_id = "macos".to_string();
        t.title_bar_style = "macos".to_string();
        t.backdrop_mode = "acrylic".to_string();
        t.shadow_scale = 1.05;
        t.popup_radius = 12.0;
        t.menu_item_radius = 6.0;
        t.card_radius = 12.0;
        t.button_radius = 14.0;
        if dark {
            t.accent = RgbaColor::from_argb(0xFF0A84FF);
            t.on_accent = RgbaColor::from_argb(0xFFFFFFFF);
            t.window = RgbaColor::from_argb(0xFF1C1C1E);
            t.mica_solid = RgbaColor::from_argb(0xFF242426);
            t.dialog_surface = RgbaColor::from_argb(0xFF262629);
            t.card = RgbaColor::rgba(255, 255, 255, 0x24);
            t.card_hover = RgbaColor::rgba(255, 255, 255, 0x33);
            t.border = RgbaColor::rgba(255, 255, 255, 0x20);
            t.border_strong = RgbaColor::rgba(255, 255, 255, 0x33);
            t.text = RgbaColor::from_argb(0xFFF5F5F7);
            t.text_2 = RgbaColor::from_argb(0xFFAEAEB2);
            t.text_3 = RgbaColor::from_argb(0xFF8E8E93);
            t.tray_open_bg = RgbaColor::rgba(255, 255, 255, 0x22);
        } else {
            t.accent = RgbaColor::from_argb(0xFF007AFF);
            t.on_accent = RgbaColor::from_argb(0xFFFFFFFF);
            t.window = RgbaColor::from_argb(0xFFEEF2F8);
            t.mica_solid = RgbaColor::from_argb(0xFFF5F7FB);
            t.dialog_surface = RgbaColor::from_argb(0xFFFAFBFD);
            t.card = RgbaColor::rgba(255, 255, 255, 0xCC);
            t.card_hover = RgbaColor::rgba(255, 255, 255, 0xF2);
            t.border = RgbaColor::rgba(0, 0, 0, 0x1A);
            t.border_strong = RgbaColor::rgba(0, 0, 0, 0x2A);
            t.text = RgbaColor::from_argb(0xFF1D1D1F);
            t.text_2 = RgbaColor::from_argb(0xFF515154);
            t.text_3 = RgbaColor::from_argb(0xFF86868B);
            t.tray_open_bg = RgbaColor::rgba(255, 255, 255, 0xE6);
        }
        t.accent_subtle = t.accent.with_alpha(if dark { 0.18 } else { 0.12 });
        t.sending = t.accent;
        t.asking = if dark {
            RgbaColor::from_argb(0xFFFF9F0A)
        } else {
            RgbaColor::from_argb(0xFFFF9500)
        };
        t.asking_bg = t.asking.with_alpha(0.16);
        t.frame = t.border;
        t.float_pill_bg = t.dialog_surface;
        t.float_card_bg = t.window;
        t
    }

    /// Preset matching `app/client/Themes/ink.windroptheme` (framed manga skin).
    pub fn ink_manga() -> Self {
        let mut t = Self::fluent(false);
        t.theme_id = "ink".to_string();
        t.base_skin = "framed".to_string();
        t.dark = false;
        t.use_mica = false;
        t.backdrop_mode = "solid".to_string();
        t.use_cat_mark = true;
        t.skin_step = true;
        t.framed_cards = true;
        t.shadow_scale = 0.0;
        t.accent = RgbaColor::from_argb(0xFF111111);
        t.accent_subtle = RgbaColor::from_argb(0xFFEDEDED);
        t.on_accent = RgbaColor::from_argb(0xFFFFFFFF);
        t.window = RgbaColor::from_argb(0xFFFAFAFA);
        t.mica_solid = RgbaColor::from_argb(0xFFFFFFFF);
        t.dialog_surface = RgbaColor::from_argb(0xFFFFFFFF);
        t.card = RgbaColor::from_argb(0xFFFFFFFF);
        t.card_hover = RgbaColor::from_argb(0xFFF1F1F1);
        t.border = RgbaColor::from_argb(0xFF111111).with_alpha(0.18);
        t.border_strong = RgbaColor::from_argb(0xFF111111);
        t.frame = RgbaColor::from_argb(0xFF111111);
        t.text = RgbaColor::from_argb(0xFF111111);
        t.text_2 = RgbaColor::from_argb(0xFF4A4A4A);
        t.text_3 = RgbaColor::from_argb(0xFF8A8A8A);
        t.success = RgbaColor::from_argb(0xFF111111);
        t.success_bg = RgbaColor::from_argb(0xFFEDEDED);
        t.sending = RgbaColor::from_argb(0xFF111111);
        t.asking = RgbaColor::from_argb(0xFF111111);
        t.asking_bg = RgbaColor::from_argb(0xFFEDEDED);
        t.tray_open_bg = t.accent_subtle;
        t.float_pill_bg = t.mica_solid;
        t.float_card_bg = t.window;
        t.popup_radius = 10.0;
        t.menu_item_radius = 6.0;
        t.card_radius = 10.0;
        t.button_radius = 7.0;
        t.skin_line = 1.5;
        t
    }
}

/// Pre-resolved localized strings for `TrayMenu` and `DragFloatWindow`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ShellLocalizedStrings {
    // Tray menu
    pub tray_open: String,
    pub tray_receive: String,
    pub tray_auto_accept: String,
    pub tray_mode: String,
    pub wifi_tray: String,
    pub tray_settings: String,
    pub tray_report: String,
    pub tray_quit: String,
    pub mode_concurrent_short: String,
    pub mode_dedicated_short: String,
    pub mode_ondemand_short: String,
    pub mode_off_short: String,
    pub mode_effective_ondemand: String,

    // Tray tooltip / receive status
    pub req_waiting: String,
    pub req_receiving: String,
    pub req_receiving_pct_fmt: String, // e.g. "Receiving {0:P0}"
    pub status_ready: String,
    pub status_starting: String,
    pub status_standby: String,
    pub status_error: String,
    pub status_no_service: String,
    pub status_no_card: String,
    pub status_off: String,

    // Drag float window
    pub drag_pill: String,
    pub drag_pill_default_one: String, // "Drop here to send straight to {0}"
    pub drag_pill_default_many: String, // "Drop here to send straight to {0} default devices"
    pub drag_online_count: String,     // "{0} online"
    pub drag_standby_tag: String,
    pub drag_title: String,
    pub drag_append_hint: String,
    pub drag_direct_hint: String,
    pub drag_nearby_count: String, // "{0} nearby"
    pub drag_waking_short: String,
    pub drag_scanning_short: String,
    pub drag_waking_title: String,
    pub drag_stage_anyway: String,
    pub drag_stage_zone: String,
    pub drag_stage_zone_hot: String,
    pub drag_stage_sub: String,
    pub drag_disable_hint: String,
    pub drag_go_settings: String,
    pub drag_add: String,
    pub send_clear: String,
    pub drag_links_tag: String,
    pub drag_show_chips: String,
    pub drag_hide_chips: String,
    pub drag_pick_devices: String,
    pub drag_selected_ratio: String, // "{0}/{1} selected"
    pub drag_select_all: String,
    pub drag_unselect_all: String,
    pub drag_fix_files_first: String,
    pub drag_send_one: String,     // "Send to {0}"
    pub drag_send_many: String,    // "Send to {0} devices"
    pub drag_send_more: String,    // "Also send to {0} device(s)"
    pub drag_sending_many: String, // "Sending to {0} device(s)…"
    pub drag_retry_failed: String, // "Retry unfinished ({0})"
    pub drag_all_done: String,     // "All sent ({0}) · Close"
    pub drag_pick_device_first: String,
    pub drag_drop_now: String,
    pub drag_pin: String,
    pub drag_unpin: String,
    pub drag_remove_invalid: String,
    pub send_more: String,
    pub send_sent: String,
    pub send_summary: String, // "{0} and {2} more"
    pub done_items: String,   // "{0} item(s)"
    pub pick_files: String,
    pub transfer_confirm_cancel: String,
    pub radar_looking: String,
    pub radar_looking_hint: String,
    pub radar_standby: String,
    pub radar_wake: String,
    pub radar_off_hint: String,
    pub radar_turn_on: String,
    pub radar_retry: String,
    pub radar_service_hint: String,
    pub radar_start_service: String,
    pub radar_no_card: String,
    pub radar_no_card_hint: String,
    pub radar_choose_card: String,
}

impl ShellLocalizedStrings {
    pub fn from_core_l10n() -> Self {
        Self::from_lang(L::code())
    }

    pub fn from_lang(code: &str) -> Self {
        let t = |k: &str| L::t_for(code, k);
        Self {
            tray_open: t("tray.open"),
            tray_receive: t("tray.receive"),
            tray_auto_accept: t("tray.autoAccept"),
            tray_mode: t("tray.mode"),
            wifi_tray: t("wifi.tray"),
            tray_settings: t("tray.settings"),
            tray_report: t("tray.report"),
            tray_quit: t("tray.quit"),
            mode_concurrent_short: t("mode.concurrent.short"),
            mode_dedicated_short: t("mode.dedicated.short"),
            mode_ondemand_short: t("mode.ondemand.short"),
            mode_off_short: t("mode.off.short"),
            mode_effective_ondemand: t("mode.effectiveOnDemand"),
            req_waiting: t("req.waiting"),
            req_receiving: t("req.receiving"),
            req_receiving_pct_fmt: t("req.receivingPct"),
            status_ready: t("pill.ready"),
            status_starting: t("status.starting"),
            status_standby: t("status.standby"),
            status_error: t("status.error"),
            status_no_service: t("status.noService"),
            status_no_card: t("radar.noCard"),
            status_off: t("status.off"),
            drag_pill: t("drag.pill"),
            drag_pill_default_one: t("drag.pillDefaultOne"),
            drag_pill_default_many: t("drag.pillDefaultMany"),
            drag_online_count: t("drag.onlineCount"),
            drag_standby_tag: t("drag.standbyTag"),
            drag_title: t("drag.title"),
            drag_append_hint: t("drag.appendHint"),
            drag_direct_hint: t("drag.directHint"),
            drag_nearby_count: t("drag.nearbyCount"),
            drag_waking_short: t("drag.wakingShort"),
            drag_scanning_short: t("drag.scanningShort"),
            drag_waking_title: t("drag.wakingTitle"),
            drag_stage_anyway: t("drag.stageAnyway"),
            drag_stage_zone: t("drag.stageZone"),
            drag_stage_zone_hot: t("drag.stageZoneHot"),
            drag_stage_sub: t("drag.stageSub"),
            drag_disable_hint: t("drag.disableHint"),
            drag_go_settings: t("drag.goSettings"),
            drag_add: t("drag.add"),
            send_clear: t("send.clear"),
            drag_links_tag: t("drag.linksTag"),
            drag_show_chips: t("drag.showChips"),
            drag_hide_chips: t("drag.hideChips"),
            drag_pick_devices: t("drag.pickDevices"),
            drag_selected_ratio: t("drag.selectedRatio"),
            drag_select_all: t("drag.selectAll"),
            drag_unselect_all: t("drag.unselectAll"),
            drag_fix_files_first: t("drag.fixFilesFirst"),
            drag_send_one: t("drag.sendOne"),
            drag_send_many: t("drag.sendMany"),
            drag_send_more: t("drag.sendMore"),
            drag_sending_many: t("drag.sendingMany"),
            drag_retry_failed: t("drag.retryFailed"),
            drag_all_done: t("drag.allDone"),
            drag_pick_device_first: t("drag.pickDeviceFirst"),
            drag_drop_now: t("drag.dropNow"),
            drag_pin: t("drag.pin"),
            drag_unpin: t("drag.unpin"),
            drag_remove_invalid: t("drag.removeInvalid"),
            send_more: t("send.more"),
            send_sent: t("send.sent"),
            send_summary: t("send.summary"),
            done_items: t("done.items"),
            pick_files: t("pick.files"),
            transfer_confirm_cancel: t("transfer.confirmCancel"),
            radar_looking: t("radar.looking"),
            radar_looking_hint: t("radar.lookingHint"),
            radar_standby: t("radar.standby"),
            radar_wake: t("radar.wake"),
            radar_off_hint: t("radar.offHint"),
            radar_turn_on: t("radar.turnOn"),
            radar_retry: t("radar.retry"),
            radar_service_hint: t("radar.serviceHint"),
            radar_start_service: t("radar.startService"),
            radar_no_card: t("radar.noCard"),
            radar_no_card_hint: t("radar.noCardHint"),
            radar_choose_card: t("radar.chooseCard"),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ShellPeerCard {
    pub id: String,
    pub name: String,
    pub model: String,
    pub protocol: String,
    pub protocol_label: String,
    pub status: String,
    pub progress: f64,
    pub busy: bool,
    pub state: String, // "" | "asking" | "sending" | "finishing" | "sent" | "declined" | "failed" | "partial"
    pub is_default: bool,
    pub can_cancel: bool,
    pub confirm_cancel: bool,
    pub for_ask: bool,
    pub receive_waiting: bool,
    pub receive_receiving: bool,
    pub receive_progress: f64,
    pub receive_progress_known: bool,
}

impl ShellPeerCard {
    pub fn is_busy(&self) -> bool {
        self.busy || matches!(self.state.as_str(), "asking" | "sending" | "finishing")
    }

    pub fn is_error(&self) -> bool {
        !self.is_busy() && matches!(self.state.as_str(), "declined" | "failed" | "partial")
    }

    pub fn device_glyph(&self) -> &'static str {
        let model = &self.model;
        let name = &self.name;
        let lower_model = model.to_ascii_lowercase();
        let lower_name = name.to_ascii_lowercase();
        let is_pc = lower_model.contains("windows")
            || lower_model.contains("linux")
            || lower_model.contains("computer");
        if lower_model.starts_with("mac") || is_pc {
            return "\u{E7F8}";
        }
        if lower_model.starts_with("ipad")
            || lower_model.contains("tablet")
            || lower_model.contains("pad")
        {
            return "\u{E70A}";
        }
        if lower_model.starts_with("iphone") {
            return "\u{E8EA}";
        }
        if lower_name.contains("ipad") || lower_name.contains("pad") {
            return "\u{E70A}";
        }
        if lower_name.contains("mac") {
            return "\u{E7F8}";
        }
        "\u{E8EA}"
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ShellDefaultTarget {
    pub protocol: String,
    pub key: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ShellPluginMenuItem {
    pub id: String,
    pub label: String,
    pub checked: bool,
    pub enabled: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ShellPluginMenuGroup {
    pub plugin_id: String,
    pub display_name: String,
    pub items: Vec<ShellPluginMenuItem>, // max 3 items per plugin
}

/// Snapshot consumed by native Direct2D TrayMenu & DragFloatWindow + TrayGlyph (SPEC §3.3).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShellUiSnapshot {
    #[serde(default)]
    pub staged: Vec<String>,
    pub air_state: String, // "on" | "ready" | "starting" | "standby" | "off" | "error" | "service_stopped" | "no_adapter"
    pub allow_discoverable: bool,
    pub auto_accept_mode: String, // "off" | "contacts" | "everyone"
    pub mode: String,             // "concurrent" | "dedicated" | "ondemand" | "off"
    pub effective_mode: String,   // "concurrent" | "dedicated" | "ondemand" | "off"
    pub mode_notice: String,
    pub mode_requested: Option<String>,
    pub tray_icon_mode: String, // "auto" | "colour" | "mono"
    pub finder_look: bool,
    pub drag_float_enabled: bool,
    pub drag_float_dock: String, // "right" | "left" | "top" | "bottom" | "custom"
    pub drag_float_anchor: f64,
    pub drag_float_x: f64,
    pub drag_float_y: f64,
    pub drag_float_pinned: bool,
    /// Staged paths that no longer point at a sendable file (missing, directory or not a regular file).
    /// Filled by the frontend so the native host stays dumb; not part of the wire shape.
    #[serde(skip)]
    pub invalid_staged: Vec<String>,
    /// Open windows that take dropped files themselves. While the user can see
    /// one of them, a drag does not also bring up the floating pill.
    #[serde(skip)]
    pub drop_windows: Vec<isize>,
    pub devices: Vec<ShellPeerCard>,
    /// Requests not selectable as drop targets (temporary peers or stale discovery).
    #[serde(default)]
    pub tray_only: Vec<ShellPeerCard>,
    pub default_targets: Vec<ShellDefaultTarget>,
    pub plugin_tray_menus: Vec<ShellPluginMenuGroup>,
    pub theme: NativeThemeTokens,
    pub strings: ShellLocalizedStrings,
}

impl Default for ShellUiSnapshot {
    fn default() -> Self {
        Self {
            staged: vec![],
            air_state: "service_stopped".to_string(),
            allow_discoverable: true,
            auto_accept_mode: "off".to_string(),
            mode: "concurrent".to_string(),
            effective_mode: "concurrent".to_string(),
            mode_notice: String::new(),
            mode_requested: None,
            tray_icon_mode: "auto".to_string(),
            finder_look: false,
            drag_float_enabled: true,
            drag_float_dock: "right".to_string(),
            drag_float_anchor: -1.0,
            drag_float_x: -1.0,
            drag_float_y: -1.0,
            drag_float_pinned: false,
            invalid_staged: Vec::new(),
            drop_windows: Vec::new(),
            devices: Vec::new(),
            tray_only: Vec::new(),
            default_targets: Vec::new(),
            plugin_tray_menus: Vec::new(),
            theme: NativeThemeTokens::default(),
            strings: ShellLocalizedStrings::from_core_l10n(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WebViewWindowKind {
    Main,
    Finder,
    Send,
    Settings,
    Wifi,
    History,
    Confirm,
    Warning,
    ModuleDialog,
    AppleId,
    MacImport,
    XiaomiPair,
    XiaomiLogin,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DropHitTarget {
    pub accepted: bool,
    pub device_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToastPayload {
    Ask {
        id: String,
        sender: String,
        what: String,
        protocol: String,
        hero_image_path: Option<PathBuf>,
        allow_always: bool,
        title_text: String,
        accept_label: String,
        always_accept_label: String,
        decline_label: String,
    },
    Update {
        version: String,
        preview: bool,
        title_text: String,
        body_text: String,
        now_label: String,
        later_label: String,
    },
    Done {
        id: String,
        title: String,
        body: String,
        folder: Option<PathBuf>,
    },
    Received {
        id: String,
        title: String,
        body: String,
        folder: PathBuf,
        record_id: Option<String>,
        hero_image_path: Option<PathBuf>,
        is_link: bool,
        batch_id: Option<String>,
        subtitle: Option<String>,
        open_link_label: String,
        copy_link_label: String,
        copy_label: String,
        open_folder_label: String,
    },
    Plugin {
        plugin: String,
        title: String,
        body: String,
    },
    Copied {
        title: String,
        body: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardResult {
    pub ok: bool,
    pub label: String,
    pub error: String,
}

#[derive(Debug)]
pub enum ShellCommand {
    UpdateSnapshot(ShellUiSnapshot),
    ShowDragFloatPeek,
    NotifyGlobalDragEnded,
    RepositionDragFloat,
    ShutDragFloatImmediate,
    RegisterShell {
        start_with_windows: bool,
        language: String,
        send_menu_title: String,
    },
    RegisterHotkey {
        enabled: bool,
        keys: String,
        reply: oneshot::Sender<bool>,
    },
    AttachWebViewDropTarget {
        hwnd: isize,
        window_kind: WebViewWindowKind,
    },
    SyncWindowChrome {
        hwnd: isize,
        theme: NativeThemeTokens,
    },
    ShowToast(ToastPayload),
    SetClipboardDual {
        paths: Vec<PathBuf>,
        url: Option<String>,
        prefer_text: bool,
        reply: oneshot::Sender<ClipboardResult>,
    },
    SetClipboardText {
        text: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
    ReadClipboardText {
        reply: oneshot::Sender<Result<String, String>>,
    },
    CanPasteClipboard {
        reply: oneshot::Sender<bool>,
    },
    ExtractClipboardPayload {
        reply: oneshot::Sender<Vec<String>>,
    },
    QuitTray,
}

#[derive(Debug)]
pub enum ShellEvent {
    SecondInstanceArgs(Vec<String>),
    TrayLeftClick,
    TrayOpenMain,
    TrayToggleDiscoverable(bool),
    TrayToggleAutoAccept,
    TraySelectMode(String),
    TrayOpenWifi,
    TrayOpenSettings(String),
    TrayRunReport,
    TrayQuit,
    TrayPluginAction {
        plugin_id: String,
        action_id: String,
    },
    HotkeyTriggered {
        selected_files: Vec<PathBuf>,
    },
    DragFloatLookingChanged(bool),
    DragFloatSend {
        target_ids: Vec<String>,
        items: Vec<String>,
    },
    DragFloatAddFiles,
    DragFloatClear,
    /// Remove one staged path (the × on a staged chip).
    DragFloatRemoveStaged(String),
    /// Remove every staged path that no longer points at a sendable file.
    DragFloatStripInvalid,
    DragFloatCancelDevice(String),
    DragFloatPinChanged(bool),
    HotkeyRejected(String),
    DragFloatPlacementChanged {
        dock: String,
        anchor: f64,
        x: f64,
        y: f64,
    },
    WebViewDropQuery {
        hwnd: isize,
        x_client: i32,
        y_client: i32,
        reply: oneshot::Sender<DropHitTarget>,
    },
    WebViewDragLeft {
        hwnd: isize,
    },
    WebViewDropped {
        hwnd: isize,
        x_client: i32,
        y_client: i32,
        items: Vec<String>,
        too_many_virtual: bool,
    },
    AppDeactivated {
        active_hwnd: isize,
    },
}
