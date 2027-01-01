// SPDX-License-Identifier: GPL-2.0-only
//! System-level helpers matching `Wake.cs`, `WifiPortal.cs`, `QuickModeSelection.cs`,
//! and `ClashTun.cs` in `app/Windrop.Core`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// RAII sleep-prevention guard matching `app/Windrop.Core/Networking/Wake.cs`.
/// Holds `ES_CONTINUOUS | ES_SYSTEM_REQUIRED` on Windows until dropped.
pub struct WakeGuard {
    active: bool,
}

impl WakeGuard {
    pub fn acquire() -> Self {
        #[cfg(windows)]
        {
            const ES_CONTINUOUS: u32 = 0x8000_0000;
            const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
            #[link(name = "kernel32")]
            extern "system" {
                fn SetThreadExecutionState(es_flags: u32) -> u32;
            }
            let prev = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            Self { active: prev != 0 }
        }
        #[cfg(not(windows))]
        {
            Self { active: true }
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }
}

impl Drop for WakeGuard {
    fn drop(&mut self) {
        if self.active {
            #[cfg(windows)]
            {
                const ES_CONTINUOUS: u32 = 0x8000_0000;
                #[link(name = "kernel32")]
                extern "system" {
                    fn SetThreadExecutionState(es_flags: u32) -> u32;
                }
                unsafe {
                    SetThreadExecutionState(ES_CONTINUOUS);
                }
            }
            self.active = false;
        }
    }
}

/// Captive portal detection helpers matching `app/Windrop.Core/Networking/WifiPortal.cs`.
pub mod wifi_portal {
    pub const PROBE_URL: &str = "http://www.msftconnecttest.com/connecttest.txt";
    pub const EXPECTED_BODY: &str = "Microsoft Connect Test";

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum PortalState {
        Online,
        CaptivePortal { redirect_url: Option<String> },
        Unreachable,
    }

    /// Classifies an HTTP probe response to `PROBE_URL`.
    pub fn classify_probe(status: u16, location_header: Option<&str>, body: &str) -> PortalState {
        if (300..400).contains(&status) {
            return PortalState::CaptivePortal {
                redirect_url: location_header
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string),
            };
        }
        if status == 200 {
            if body.trim() == EXPECTED_BODY {
                PortalState::Online
            } else {
                PortalState::CaptivePortal { redirect_url: None }
            }
        } else {
            PortalState::Unreachable
        }
    }
}

/// Recommended operating mode selection matching `app/Windrop.Core/Settings/QuickModeSelection.cs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuickMode {
    Concurrent,
    Dedicated,
    OnDemand,
    Off,
}

impl QuickMode {
    pub fn as_wire_str(self) -> &'static str {
        match self {
            QuickMode::Concurrent => "concurrent",
            QuickMode::Dedicated => "dedicated",
            QuickMode::OnDemand => "ondemand",
            QuickMode::Off => "off",
        }
    }
}

/// Picks the safest effective mode given adapter concurrent-Wi-Fi capability and user intent.
pub fn select_quick_mode(
    requested: QuickMode,
    supports_concurrent: bool,
    has_fallback_reason: bool,
) -> QuickMode {
    match requested {
        QuickMode::Concurrent if !supports_concurrent || has_fallback_reason => {
            QuickMode::OnDemand
        }
        other => other,
    }
}

/// Clash TUN watcher CLI helper matching `app/Windrop.Core/Networking/ClashTun.cs`.
pub mod clash_tun {
    use super::*;

    pub const WATCHER_EXE: &str = "windrop-flclash-link.exe";
    pub const RUN_VALUE_NAME: &str = "windrop-clash-egress";

    pub fn watcher_path(app_dir: &Path) -> Option<PathBuf> {
        let p = app_dir.join(WATCHER_EXE);
        p.exists().then_some(p)
    }

    pub fn args_for_enable() -> &'static [&'static str] {
        &["--enable"]
    }

    pub fn args_for_disable() -> &'static [&'static str] {
        &["--disable"]
    }

    pub fn args_for_stop() -> &'static [&'static str] {
        &["--stop"]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captive_portal_classification() {
        assert_eq!(
            wifi_portal::classify_probe(200, None, "Microsoft Connect Test"),
            wifi_portal::PortalState::Online
        );
        assert_eq!(
            wifi_portal::classify_probe(302, Some("http://portal.local/login"), ""),
            wifi_portal::PortalState::CaptivePortal {
                redirect_url: Some("http://portal.local/login".into())
            }
        );
        assert_eq!(
            wifi_portal::classify_probe(200, None, "<html>Login</html>"),
            wifi_portal::PortalState::CaptivePortal { redirect_url: None }
        );
    }

    #[test]
    fn quick_mode_downgrades_when_unsupported() {
        assert_eq!(
            select_quick_mode(QuickMode::Concurrent, false, false),
            QuickMode::OnDemand
        );
        assert_eq!(
            select_quick_mode(QuickMode::Concurrent, true, false),
            QuickMode::Concurrent
        );
        assert_eq!(
            select_quick_mode(QuickMode::Concurrent, true, true),
            QuickMode::OnDemand
        );
        assert_eq!(
            select_quick_mode(QuickMode::Dedicated, false, false),
            QuickMode::Dedicated
        );
    }

    #[test]
    fn wake_guard_acquires_and_drops_cleanly() {
        let g = WakeGuard::acquire();
        assert!(g.is_active());
        drop(g);
    }
}
